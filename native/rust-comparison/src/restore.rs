//! A full restore, in the same steps as the Odin version:
//!
//!   1. Compare the snapshot with the workspace, stepping over every folder
//!      that is the same in both, and list what has to change.
//!   2. Check that the store has all the content that is needed.
//!   3. If a file about to be replaced or deleted is in no snapshot yet, take
//!      a backup snapshot.
//!   4. Write the list of changes to restore.journal.
//!   5. Delete, create and overwrite files where they are, on several threads.
//!   6. Make sure it has all reached the drive, then remove restore.journal.
//!
//! Undoing a restore that failed or was cut short is left to the Odin program,
//! which reads the same journal.

use crate::fs::{self, MODE_EXEC, Overwrite, Stat, StatKind, base_name, error_text, is_under, join, missing, parent_path};
use crate::ignore::{self, Rules};
use crate::scan::{self, Folder, Item, Scan};
use crate::store::{Current, Hash, Kind, Map, Set, Skipped, Snapshot, Store, TreeEntry, hex, sha256};
use crate::{Config, Res, crash_point, fail_point, save};
use rayon::prelude::*;
use serde::{Serialize, Serializer};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Restored {
    pub files: usize,
    pub deleted: usize,
    pub skipped: Vec<Skipped>,
    pub backup_id: Option<String>,
}

#[derive(Serialize, Clone, Copy, Default)]
struct State {
    kind: Kind,
    #[serde(serialize_with = "optional_hex", skip_serializing_if = "Option::is_none")]
    hash: Option<Hash>,
    #[serde(skip_serializing_if = "is_zero")]
    mode: u32,
}

#[derive(Serialize)]
struct Change {
    path: String,
    before: State,
    after: State,
    #[serde(skip)]
    stat: Stat,
    /// The old content is known to be in a snapshot.
    #[serde(skip)]
    saved: bool,
}

/// A folder that is missing as a whole is one entry, however much is in it.
#[derive(Serialize)]
struct NewFolder {
    path: String,
    #[serde(serialize_with = "as_hex")]
    hash: Hash,
}

#[derive(Serialize)]
struct Journal<'a> {
    target: &'a str,
    previous: &'a Current,
    deletes: &'a [Change],
    writes: &'a [Change],
    created: &'a [NewFolder],
    folders: &'a [String],
}

fn is_zero(mode: &u32) -> bool {
    *mode == 0
}

fn as_hex<S: Serializer>(hash: &Hash, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(&hex(hash))
}

fn optional_hex<S: Serializer>(hash: &Option<Hash>, out: S) -> Result<S::Ok, S::Error> {
    as_hex(&hash.unwrap_or_default(), out)
}

#[derive(Clone, Copy)]
struct Found {
    kind: Kind,
    hash: Hash,
    stat: Stat,
    saved: bool,
}

#[derive(Default)]
struct Plan {
    /// Only what differs between the snapshot and the workspace.
    want: Vec<(String, TreeEntry)>,
    have: Map<String, Found>,
    created: Vec<NewFolder>,
    deletes: Vec<Change>,
    writes: Vec<Change>,
    /// Paths in deletes, for quick lookup.
    leaving: Set<String>,
    /// Other folders that did not exist before, deepest last.
    folders: Vec<String>,
    seen: Set<String>,
    skipped: Vec<Skipped>,
}

thread_local! {
    static CONTENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub fn restore(store: &mut Store, config: &Config, id: &str, backup: bool) -> Res<Restored> {
    let target = store.find_snapshot(id)?;
    if target.is_selective || target.imported {
        return Err("This comparison only restores full snapshots made by the new program".into());
    }
    let mut plan = Plan { skipped: target.skipped.clone(), ..Plan::default() };
    let scan = scan::scan(store, config, false, &[])?;
    plan.compare(store, &scan, Some(&scan.root), Some(&target.root), "")?;
    plan.want.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    plan.plan_deletes(store, &target);
    plan.plan_writes(store)?;
    plan.check_stored(store)?;
    let backup_id = plan.keep_unsaved_work(store, config, &target, backup)?;
    // The program ends soon, so taking the tree apart would be wasted time.
    std::mem::forget(scan);

    let mut result = Restored { backup_id, deleted: plan.deletes.len(), ..Restored::default() };
    if plan.deletes.is_empty() && plan.writes.is_empty() && plan.created.is_empty() {
        store.set_current(&target.id, target.sequence)?;
    } else {
        let journal = store.path("restore.journal");
        let data = serde_json::to_vec(&Journal {
            target: &target.id,
            previous: &store.current,
            deletes: &plan.deletes,
            writes: &plan.writes,
            created: &plan.created,
            folders: &plan.folders,
        })
        .map_err(|err| err.to_string())?;
        fs::write_safely(&journal, &data, &store.path("tmp")).map_err(|err| {
            format!("Nothing was changed. The restore could not be prepared: {}", error_text(err))
        })?;
        crash_point();
        result.files = apply(store, &plan)
            .and_then(|files| store.set_current(&target.id, target.sequence).map(|()| files))
            .map_err(|err| format!("The restore failed: {err}. Run any command of the Odin program to undo it."))?;
        crash_point();
        fs::remove(&journal)
            .map_err(|err| format!("The restore could not be completed: {}", error_text(err)))?;
        let _ = fs::sync_dir(&store.dir);
    }
    result.skipped = std::mem::take(&mut plan.skipped);
    std::mem::forget(plan);
    Ok(result)
}

impl Plan {
    /// Walks through both trees together. have is None where the workspace has
    /// no such folder, and want where the snapshot has none.
    fn compare(&mut self, store: &Store, scan: &Scan, have: Option<&Folder>, want: Option<&Hash>, path: &str) -> Res<()> {
        if let (Some(have), Some(want)) = (have, want)
            && have.hash == *want
        {
            return Ok(());
        }
        if let (None, Some(want)) = (have, want)
            && fs::lstat(&join(&store.workspace, path)).is_err_and(missing)
        {
            self.created.push(NewFolder { path: path.to_owned(), hash: *want });
            return Ok(());
        }
        let entries = want.map_or(Ok(Vec::new()), |want| store.read_tree(want))?;
        let mut items = have.map_or(&[][..], |have| &have.items).iter().peekable();
        for entry in entries {
            while let Some(item) = items.next_if(|item| item.name < entry.name) {
                self.add_have(store, scan, path, item)?;
            }
            let item = items.next_if(|item| item.name == entry.name).filter(|item| !item.gone);
            if item.is_some_and(|item| item.hash == entry.hash && item.kind == entry.kind) {
                continue;
            }
            let here = join(path, &entry.name);
            if entry.kind == Kind::Dir {
                let child = item.and_then(|item| item.child.as_deref());
                self.compare(store, scan, child, Some(&entry.hash), &here)?;
                if let (Some(item), None) = (item, child) {
                    self.add_have(store, scan, path, item)?;
                }
            } else {
                if let Some(item) = item {
                    self.add_have(store, scan, path, item)?;
                }
                self.want.push((here, entry));
            }
        }
        for item in items {
            self.add_have(store, scan, path, item)?;
        }
        Ok(())
    }

    fn add_have(&mut self, store: &Store, scan: &Scan, path: &str, item: &Item) -> Res<()> {
        if item.gone {
            return Ok(());
        }
        let here = join(path, &item.name);
        if let Some(child) = &item.child {
            return self.compare(store, scan, Some(child), None, &here);
        }
        let saved = item.known && scan.manifest_live;
        self.have.insert(here, Found { kind: item.kind, hash: item.hash, stat: item.stat, saved });
        Ok(())
    }

    fn plan_deletes(&mut self, store: &Store, target: &Snapshot) {
        let mut rules = Map::new();
        let extra: Vec<_> = self
            .have
            .iter()
            .filter(|(path, _)| self.want.binary_search_by(|(want, _)| want.cmp(path)).is_err())
            .filter(|(path, _)| !target.skipped.iter().any(|skipped| is_under(path, &skipped.path)))
            .map(|(path, file)| (path.clone(), *file))
            .collect();
        for (path, file) in extra {
            // A file the snapshot ignored was never saved, and it being absent
            // there says nothing. A .env file is the usual case.
            if was_ignored(store, &target.root, &mut rules, &path) {
                let reason = "the snapshot ignored this file".into();
                self.skipped.push(Skipped { path, reason, kept: false });
            } else {
                self.add_delete(&path, file);
            }
        }
    }

    fn plan_writes(&mut self, store: &Store) -> Res<()> {
        for i in 0..self.created.len() {
            let path = self.created[i].path.clone();
            self.check_parents(store, &path)?;
        }
        for (path, entry) in std::mem::take(&mut self.want) {
            let mut change = Change {
                path,
                before: State::default(),
                after: State { kind: entry.kind, hash: Some(entry.hash), mode: 0 },
                stat: Stat::default(),
                saved: false,
            };
            if let Some(file) = self.have.get(&change.path) {
                change.set_before(*file);
            } else {
                // Ignored, skipped or absent.
                match look_at(store, &change.path)? {
                    Some(present) if present.kind == Kind::Dir => self.clear_folder(store, &change.path)?,
                    Some(present) if present.hash == entry.hash && present.kind == entry.kind => continue,
                    Some(present) => change.set_before(present),
                    None => {}
                }
            }
            self.check_parents(store, &change.path)?;
            self.writes.push(change);
        }
        self.deletes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }

    fn add_delete(&mut self, path: &str, file: Found) {
        if !self.leaving.insert(path.to_owned()) {
            return;
        }
        let mut change = Change {
            path: path.to_owned(),
            before: State::default(),
            after: State::default(),
            stat: Stat::default(),
            saved: false,
        };
        change.set_before(file);
        self.deletes.push(change);
    }

    /// Every folder above path must be a real folder. Following a link here
    /// would write outside the workspace.
    fn check_parents(&mut self, store: &Store, path: &str) -> Res<()> {
        let folder = parent_path(path);
        if folder.is_empty() || self.seen.contains(folder) {
            return Ok(());
        }
        self.check_parents(store, folder)?;
        self.seen.insert(folder.to_owned());
        match fs::lstat(&join(&store.workspace, folder)) {
            Ok(stat) if stat.kind == StatKind::Dir => return Ok(()),
            Ok(_) => {
                self.folders.push(folder.to_owned());
                if !self.leaving.contains(folder)
                    && let Some(file) = look_at(store, folder)?
                {
                    self.add_delete(folder, file);
                }
            }
            Err(err) if missing(err) => self.folders.push(folder.to_owned()),
            Err(err) => {
                return Err(format!("Nothing was changed. {folder} cannot be opened: {}", error_text(err)));
            }
        }
        Ok(())
    }

    /// A file is to take the place of a folder. That is only right when
    /// everything in the folder is being removed anyway.
    fn clear_folder(&mut self, store: &Store, folder: &str) -> Res<()> {
        let entries = fs::list(&join(&store.workspace, folder))
            .map_err(|err| format!("Nothing was changed. {folder} cannot be opened: {}", error_text(err)))?;
        for entry in entries {
            let path = join(folder, &entry.name.unwrap_or_else(|name| name.into()));
            if entry.stat.is_ok_and(|stat| stat.kind == StatKind::Dir) {
                self.clear_folder(store, &path)?;
            } else if let Some(file) = self.have.get(&path) {
                self.add_delete(&path, *file);
            } else if !self.leaving.contains(&path) {
                return Err(format!(
                    "Nothing was changed. The snapshot has a file at {folder}, but there is a folder there now, and {path} in it would be lost"
                ));
            }
        }
        Ok(())
    }

    /// Finds missing content before anything is touched. Damaged content shows
    /// when it is read.
    fn check_stored(&self, store: &Store) -> Res<()> {
        fn check_folder(store: &Store, hash: &Hash, path: &str) -> Res<()> {
            for entry in store.read_tree(hash)? {
                if entry.kind == Kind::Dir {
                    check_folder(store, &entry.hash, &join(path, &entry.name))?;
                } else if !store.has(&entry.hash) {
                    return Err(format!("{} is missing from the store", join(path, &entry.name)));
                }
            }
            Ok(())
        }
        let folders = self.created.iter().try_for_each(|f| check_folder(store, &f.hash, &f.path));
        folders
            .and_then(|()| match self.writes.iter().find(|change| !store.has(&change.wanted())) {
                Some(change) => Err(format!("{} is missing from the store", change.path)),
                None => Ok(()),
            })
            .map_err(|err| format!("Nothing was changed. The snapshot cannot be restored: {err}"))
    }

    /// Content that is about to disappear must be in some snapshot first.
    fn keep_unsaved_work(&self, store: &mut Store, config: &Config, target: &Snapshot, always: bool) -> Res<Option<String>> {
        let replaced = || {
            let all = self.deletes.iter().chain(&self.writes);
            all.filter_map(|change| Some((change, change.before.hash?)))
        };
        let mut needed = always;
        if !needed && replaced().any(|(change, _)| !change.saved) {
            // If a listing cannot be read, take the backup to be sure.
            needed = store.reachable().map_or(true, |live| {
                replaced().any(|(change, hash)| !change.saved && !live.contains(&hash))
            });
        }
        let mut backup_id = None;
        if needed {
            let backup = Snapshot {
                description: format!("Before restoring \"{}\"", target.description),
                tags: vec!["backup".into()],
                ..Snapshot::default()
            };
            let extra: Vec<_> = replaced().map(|(change, _)| change.path.clone()).collect();
            let backup = save::back_up(store, config, backup, &extra, &target.id)
                .map_err(|err| format!("Nothing was changed. The backup could not be saved: {err}"))?;
            backup_id = Some(backup);
        }
        match replaced().find(|(_, hash)| !store.has(hash)) {
            Some((change, _)) => Err(format!(
                "Nothing was changed. {} was edited while the restore was being prepared. Try again.",
                change.path
            )),
            None => Ok(backup_id),
        }
    }
}

impl Change {
    fn set_before(&mut self, file: Found) {
        self.before = State { kind: file.kind, hash: Some(file.hash), mode: file.stat.mode };
        self.stat = file.stat;
        self.saved = file.saved;
        // Keep unusual permissions, such as a file only its owner may read.
        if file.kind == self.after.kind && file.kind != Kind::Link {
            self.after.mode = file.stat.mode;
        }
    }

    fn wanted(&self) -> Hash {
        self.after.hash.unwrap_or_default()
    }

    /// False if the file is no longer the one that was looked at.
    fn unchanged_since(&self, full: &str) -> bool {
        match fs::lstat(full) {
            Ok(stat) => self.before.kind != Kind::None && stat.same_state(&self.stat),
            Err(err) => self.before.kind == Kind::None && missing(err),
        }
    }
}

fn look_at(store: &Store, path: &str) -> Res<Option<Found>> {
    let full = join(&store.workspace, path);
    let cannot = |reason| format!("Nothing was changed. {path} cannot be replaced: {reason}");
    let failed = |err| cannot(error_text(err));
    let stat = match fs::lstat(&full) {
        Ok(stat) => stat,
        Err(err) if missing(err) => return Ok(None),
        Err(err) => return Err(failed(err)),
    };
    let (kind, hash, stat) = match stat.kind {
        StatKind::Dir => (Kind::Dir, Hash::default(), stat),
        StatKind::File => {
            let mut data = Vec::new();
            let stat = fs::read_into(&full, &mut data).map_err(failed)?;
            (if stat.exec { Kind::Exec } else { Kind::File }, sha256(&data), stat)
        }
        StatKind::Link => (Kind::Link, sha256(&fs::read_link(&full).map_err(failed)?), stat),
        _ => return Err(cannot("it is not a regular file")),
    };
    Ok(Some(Found { kind, hash, stat, saved: false }))
}

/// Whether the .gitignore files inside the snapshot leave this path out.
fn was_ignored(store: &Store, root: &Hash, known: &mut Map<String, Arc<Rules>>, path: &str) -> bool {
    fn rules_for(store: &Store, root: &Hash, known: &mut Map<String, Arc<Rules>>, folder: &str) -> Arc<Rules> {
        if let Some(rules) = known.get(folder) {
            return rules.clone();
        }
        let mut rules = if folder.is_empty() {
            ignore::built_in()
        } else {
            rules_for(store, root, known, parent_path(folder))
        };
        let entry = store.find_entry(root, &join(folder, ".gitignore"));
        if let Some(entry) = entry.filter(|entry| matches!(entry.kind, Kind::File | Kind::Exec)) {
            let mut text = Vec::new();
            if store.get_into(&entry.hash, &mut text).is_ok() {
                rules = ignore::parse(Some(rules), folder, &text);
            }
        }
        known.insert(folder.to_owned(), rules.clone());
        rules
    }
    let ends = path.match_indices('/').map(|(i, _)| i).chain([path.len()]);
    ends.into_iter().any(|end| {
        let (folder, name) = (parent_path(&path[..end]), base_name(&path[..end]));
        rules_for(store, root, known, folder).ignores(folder, name, end < path.len())
    })
}

/// What the threads share while files are being changed.
struct Apply<'a> {
    store: &'a Store,
    files: AtomicUsize,
    failed: AtomicBool,
    /// The first error. The other threads stop when they see it.
    err: Mutex<Option<String>>,
}

fn apply(store: &Store, plan: &Plan) -> Res<usize> {
    let apply = Apply {
        store,
        files: AtomicUsize::new(0),
        failed: AtomicBool::new(false),
        err: Mutex::new(None),
    };
    // Writing to the drive while files are still being created takes less time
    // than doing it all afterwards.
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        if !plan.created.is_empty() || !plan.writes.is_empty() {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) && fs::sync_drive(&store.workspace).is_ok() {}
            });
        }
        let result = apply.change_files(plan);
        stop.store(true, Ordering::Relaxed);
        result
    })?;
    fs::sync_drive(&store.workspace)
        .map_err(|err| format!("The restored files could not be made permanent: {}", error_text(err)))?;
    Ok(apply.files.into_inner())
}

impl Apply<'_> {
    fn full(&self, path: &str) -> String {
        join(&self.store.workspace, path)
    }

    fn change_files(&self, plan: &Plan) -> Res<()> {
        for change in &plan.deletes {
            let full = self.full(&change.path);
            if !change.unchanged_since(&full) {
                return Err(format!("{} was edited during the restore", change.path));
            }
            let mut result = fs::remove(&full).map_err(error_text);
            if fail_point() {
                result = Err("the system reported an error");
            }
            result.map_err(|err| format!("{} could not be deleted: {err}", change.path))?;
            crash_point();
        }
        for change in &plan.deletes {
            self.remove_empty_folders(parent_path(&change.path));
        }
        for change in &plan.writes {
            let full = self.full(&change.path);
            if fs::lstat(&full).is_ok_and(|s| s.kind == StatKind::Dir) && change.before.kind == Kind::None {
                remove_folder_tree(&full);
            }
            self.make_parent(&change.path)?;
        }
        for folder in &plan.created {
            self.make_parent(&folder.path)?;
        }
        if !plan.created.is_empty() {
            let threads = (crate::cores() * 2).clamp(2, 8);
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .map_err(|err| err.to_string())?;
            pool.scope(|scope| {
                for folder in &plan.created {
                    scope.spawn(move |scope| self.create_folder(scope, folder.path.clone(), folder.hash));
                }
            });
        }
        plan.writes.par_iter().with_max_len(1).for_each(|change| {
            if !self.failed.load(Ordering::Relaxed)
                && let Err(err) = self.write_change(change)
            {
                self.fail(err);
            }
        });
        self.err.lock().unwrap().take().map_or(Ok(()), Err)
    }

    fn fail(&self, err: String) {
        self.err.lock().unwrap().get_or_insert(err);
        self.failed.store(true, Ordering::Relaxed);
    }

    fn make_parent(&self, path: &str) -> Res<()> {
        let folder = parent_path(path);
        fs::make_dirs(&self.full(folder))
            .map_err(|err| format!("The folder {folder} could not be created: {}", error_text(err)))
    }

    /// Creates a folder that does not exist and the files directly in it. The
    /// folders in it are left to whichever thread is free.
    fn create_folder<'s>(&'s self, scope: &rayon::Scope<'s>, path: String, hash: Hash) {
        if self.failed.load(Ordering::Relaxed) {
            return;
        }
        let create = || -> Res<()> {
            fs::mkdir(&self.full(&path))
                .map_err(|err| format!("The folder {path} could not be created: {}", error_text(err)))?;
            crash_point();
            for entry in self.store.read_tree(&hash)? {
                let here = join(&path, &entry.name);
                if entry.kind == Kind::Dir {
                    scope.spawn(move |scope| self.create_folder(scope, here, entry.hash));
                    continue;
                }
                CONTENT.with_borrow_mut(|data| {
                    self.store.get_into(&entry.hash, data).map_err(|err| format!("{here}: {err}"))?;
                    let state = State { kind: entry.kind, hash: None, mode: 0 };
                    self.write_new(&here, &self.full(&here), data, state)
                })?;
            }
            Ok(())
        };
        if let Err(err) = create() {
            self.fail(err);
        }
    }

    fn write_change(&self, change: &Change) -> Res<()> {
        let path = &change.path;
        let full = self.full(path);
        CONTENT.with_borrow_mut(|data| {
            self.store.get_into(&change.wanted(), data).map_err(|err| format!("{path}: {err}"))?;
            let edited = || format!("{path} was edited during the restore");
            let replaces = change.before.kind != Kind::None;
            if replaces && change.before.kind == change.after.kind && change.after.kind != Kind::Link {
                match fs::overwrite(&full, data, &change.stat) {
                    Ok(Overwrite::NotPossible) => {}
                    Ok(Overwrite::Changed) => return Err(edited()),
                    done => return self.finish(path, done.map(|_| ())),
                }
            }
            if !change.unchanged_since(&full) {
                return Err(edited());
            }
            if replaces {
                fs::remove(&full).map_err(|err| format!("{path} could not be replaced: {}", error_text(err)))?;
                crash_point();
            }
            self.write_new(path, &full, data, change.after)
        })
    }

    fn write_new(&self, path: &str, full: &str, data: &[u8], state: State) -> Res<()> {
        let mode = match state {
            State { mode: 0, kind: Kind::Exec, .. } => MODE_EXEC,
            State { mode, .. } => mode,
        };
        let result = if state.kind == Kind::Link {
            fs::make_link(full, data)
        } else {
            fs::create(full, data, mode)
        };
        self.finish(path, result)
    }

    fn finish(&self, path: &str, result: fs::Fs<()>) -> Res<()> {
        let mut result = result.map_err(error_text);
        if fail_point() {
            result = Err("the system reported an error");
        }
        result.map_err(|err| format!("{path} could not be written: {err}"))?;
        self.files.fetch_add(1, Ordering::Relaxed);
        crash_point();
        Ok(())
    }

    fn remove_empty_folders(&self, mut path: &str) {
        while !path.is_empty() {
            if fs::remove_dir(&self.full(path)).is_err_and(|err| !missing(err)) {
                return;
            }
            path = parent_path(path);
        }
    }
}

/// Only ever removes empty folders: removing a folder with files in it fails.
fn remove_folder_tree(full: &str) {
    for entry in fs::list(full).unwrap_or_default() {
        if let (Ok(name), Ok(StatKind::Dir)) = (&entry.name, entry.stat.map(|stat| stat.kind)) {
            remove_folder_tree(&join(full, name));
        }
    }
    let _ = fs::remove_dir(full);
}
