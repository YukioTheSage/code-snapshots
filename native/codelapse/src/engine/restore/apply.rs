//! Makes the changes of a journal, on several threads. Whatever goes wrong is
//! undone afterwards, so everything stops at the first error.

use super::journal::{Change, FileState, Journal};
use crate::engine::{Hash, Kind, Store};
use crate::fs::{self, Overwrite, Sync};
use crate::path::{join, parent};
use crate::util::{cores, crash_point, fail_point, start_threads};
use anyhow::{Context, Error, Result, bail};
use hashbrown::HashSet;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Restored files only have to be permanent before restore.journal is removed.
/// Until then a power cut is undone like any other interruption.
///
/// Where one call can do that for all files, it also writes out what other programs have
/// left to write. For a few files it takes less to sync each.
fn syncs_drive(journal: &Journal) -> bool {
    const FEW: usize = 24;
    let is_small = journal.folders.is_empty()
        && journal.created.is_empty()
        && journal.writes.len() + journal.deletes.len() <= FEW;
    fs::CAN_SYNC_DRIVE && !is_small
}

thread_local! {
    static CONTENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// What the threads share.
struct Apply<'a> {
    store: &'a Store,
    /// How each file is written.
    sync: Sync,
    files: AtomicUsize,
    /// The first error. The other threads stop when they see it.
    err: OnceLock<Error>,
}

/// Returns how many files were written.
pub fn apply(store: &Store, journal: &Journal) -> Result<usize> {
    start_threads();
    let syncs_drive = syncs_drive(journal);
    let mut apply = Apply {
        store,
        sync: if syncs_drive { Sync::None } else { Sync::Batch },
        files: AtomicUsize::new(0),
        err: OnceLock::new(),
    };
    let changed = if syncs_drive && !(journal.created.is_empty() && journal.writes.is_empty()) {
        apply.change_files_while_syncing(journal)
    } else {
        apply.change_files(journal)
    };
    changed?;
    if let Some(err) = apply.err.take() {
        return Err(err);
    }
    if syncs_drive {
        sync(store, journal)?;
    } else {
        sync_folders(store, journal)?;
    }
    Ok(apply.files.into_inner())
}

/// Makes the changes permanent.
pub fn sync(store: &Store, journal: &Journal) -> Result<()> {
    if fs::CAN_SYNC_DRIVE && fs::sync_drive(&store.workspace).is_ok() {
        return Ok(());
    }
    sync_folders(store, journal)
}

/// Enough if each file was synced when it was written.
fn sync_folders(store: &Store, journal: &Journal) -> Result<()> {
    let changes = journal.writes.iter().chain(&journal.deletes);
    let paths = changes
        .map(|change| &change.path)
        .chain(journal.created.iter().map(|folder| &folder.path));
    let folders: BTreeSet<&str> = paths.map(|path| parent(path)).collect();
    let sync_all = || {
        for mut folder in folders {
            // An emptied folder is gone, also if a link has its name now. The one above it
            // has to say so.
            loop {
                match fs::sync_dir(&join(&store.workspace, folder)) {
                    Err(fs::Error::NotFound | fs::Error::IsLink) if !folder.is_empty() => {
                        folder = parent(folder);
                    }
                    other => break other?,
                }
            }
        }
        fs::finish_batch(&store.tmp_dir())
    };
    sync_all().context("The restored files could not be made permanent")
}

/// Whether nothing happened to the file since the change was planned.
fn is_as_planned(change: &Change, full: &str) -> bool {
    match fs::lstat(full) {
        Ok(stat) => change.before.kind != Kind::None && stat.same_state(&change.stat),
        Err(err) => change.before.kind == Kind::None && err == fs::Error::NotFound,
    }
}

impl Apply<'_> {
    fn full(&self, path: &str) -> String {
        join(&self.store.workspace, path)
    }

    /// Writing to the drive while files are still being created takes about
    /// half the time of doing it afterwards.
    fn change_files_while_syncing(&self, journal: &Journal) -> Result<()> {
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if fs::sync_drive(&self.store.workspace).is_err() {
                        break;
                    }
                }
            });
            let result = self.change_files(journal);
            done.store(true, Ordering::Relaxed);
            result
        })
    }

    fn change_files(&self, journal: &Journal) -> Result<()> {
        for change in &journal.deletes {
            self.delete(change)?;
        }
        for change in &journal.deletes {
            self.remove_empty_folders(parent(&change.path));
        }
        let mut made = HashSet::new();
        for change in &journal.writes {
            if change.before.kind == Kind::None {
                let full = self.full(&change.path);
                if fs::lstat(&full).is_ok_and(|stat| stat.is_dir()) {
                    remove_folder_tree(&full);
                }
            }
            if made.insert(parent(&change.path)) {
                self.make_parent(&change.path)?;
            }
        }
        for folder in &journal.created {
            self.make_parent(&folder.path)?;
        }
        if !journal.created.is_empty() {
            // Creating files is mostly waiting, so more threads than cores help.
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads((cores() * 2).clamp(2, 8))
                .build()?;
            pool.scope(|scope| {
                for folder in &journal.created {
                    scope
                        .spawn(|scope| self.create_folder(scope, folder.path.clone(), folder.hash));
                }
            });
        }
        // In the order in which the files lie on the drive, as far as their
        // numbers tell. Overwriting them by path can take a third longer.
        let mut writes: Vec<_> = journal.writes.iter().collect();
        writes.sort_by_key(|change| change.stat.inode);
        writes
            .par_iter()
            .with_max_len(1)
            .for_each(|change| self.unless_failed(|| self.write_change(change)));
        Ok(())
    }

    fn unless_failed(&self, action: impl FnOnce() -> Result<()>) {
        if self.err.get().is_none()
            && let Err(err) = action()
        {
            let _ = self.err.set(err);
        }
    }

    fn delete(&self, change: &Change) -> Result<()> {
        let full = self.full(&change.path);
        if !is_as_planned(change, &full) {
            bail!("{} was edited during the restore", change.path);
        }
        let mut result = fs::remove(&full);
        if fail_point() {
            result = Err(fs::Error::Other);
        }
        result.with_context(|| format!("{} could not be deleted", change.path))?;
        crash_point();
        Ok(())
    }

    fn make_parent(&self, path: &str) -> Result<()> {
        let folder = parent(path);
        fs::make_dirs(&self.full(folder))
            .with_context(|| format!("The folder {folder} could not be created"))
    }

    /// Creates a folder that does not exist and the files directly in it. The
    /// folders in it are left to whichever thread is free.
    fn create_folder<'s>(&'s self, scope: &rayon::Scope<'s>, path: String, hash: Hash) {
        self.unless_failed(|| {
            let full = self.full(&path);
            fs::mkdir(&full).with_context(|| format!("The folder {path} could not be created"))?;
            crash_point();
            for entry in self.store.read_tree(&hash)? {
                let here = join(&path, &entry.name);
                if entry.kind == Kind::Dir {
                    scope.spawn(move |scope| self.create_folder(scope, here, entry.hash));
                } else if entry.kind != Kind::Link || cfg!(unix) {
                    let state = FileState {
                        kind: entry.kind,
                        ..FileState::default()
                    };
                    self.with_content(&here, &entry.hash, |data| {
                        self.write_new(&here, data, &state)
                    })?;
                }
            }
            if self.sync != Sync::None {
                fs::sync_dir(&full).context(path)?;
            }
            Ok(())
        });
    }

    /// Every thread reads into its own memory, which it uses again.
    fn with_content(
        &self,
        path: &str,
        hash: &Hash,
        action: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<()> {
        CONTENT.with_borrow_mut(|data| {
            self.store
                .objects
                .get_into(hash, data)
                .with_context(|| path.to_owned())?;
            action(data)
        })
    }

    fn write_change(&self, change: &Change) -> Result<()> {
        self.with_content(&change.path, &change.after.hash, |data| {
            let path = &change.path;
            let full = self.full(path);
            let edited = || format!("{path} was edited during the restore");
            let kind = change.before.kind;
            if kind == change.after.kind && kind.is_regular() {
                match fs::overwrite(&full, data, &change.stat, self.sync) {
                    Ok(Overwrite::NotPossible) => {}
                    Ok(Overwrite::Changed) => bail!(edited()),
                    Ok(Overwrite::Done) => return self.count(path, Ok(())),
                    Err(err) => return self.count(path, Err(err)),
                }
            }
            if !is_as_planned(change, &full) {
                bail!(edited());
            }
            if kind != Kind::None {
                fs::remove(&full).with_context(|| format!("{path} could not be replaced"))?;
                crash_point();
            }
            self.write_new(path, data, &change.after)
        })
    }

    fn write_new(&self, path: &str, data: &[u8], state: &FileState) -> Result<()> {
        let full = self.full(path);
        let result = if state.kind == Kind::Link {
            fs::make_link(&full, data)
        } else {
            fs::create(&full, data, state.write_mode(), self.sync)
        };
        self.count(path, result)
    }

    fn count(&self, path: &str, mut result: fs::Result<()>) -> Result<()> {
        if fail_point() {
            result = Err(fs::Error::Other);
        }
        result.with_context(|| format!("{path} could not be written"))?;
        self.files.fetch_add(1, Ordering::Relaxed);
        crash_point();
        Ok(())
    }

    fn remove_empty_folders(&self, mut path: &str) {
        while !path.is_empty() {
            match fs::remove_dir(&self.full(path)) {
                Ok(()) | Err(fs::Error::NotFound) => path = parent(path),
                Err(_) => return,
            }
        }
    }
}

/// Only ever removes empty folders: removing a folder with files in it fails.
pub fn remove_folder_tree(full: &str) {
    for entry in fs::list(full).unwrap_or_default() {
        if let (Ok(name), Ok(true)) = (&entry.name, entry.stat.map(|stat| stat.is_dir())) {
            remove_folder_tree(&join(full, name));
        }
    }
    let _ = fs::remove_dir(full);
}
