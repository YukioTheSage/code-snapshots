//! The store on disk and the lock around it.
//!
//! ```text
//! .gitignore           keeps all of this out of git
//! format               version of this layout
//! lock                 held while a command uses the store
//! packs/<n>.pack       file contents and folder listings; never changed
//! snapshots/<id>.json  one record per snapshot; there is no central index
//! current              the snapshot the workspace was last moved to
//! records              copy of all records in one file, only ever a speed-up
//! manifest             file states seen by the last save, only ever a speed-up
//! agents               what AI agents are doing now, see steps
//! requests/<id>.json   what agents were asked for, if the user wants that kept
//! peers/<id>.did/.seen  what each agent changed, and which files it knows, see peers
//! told                 what agents here have heard of the work of others, see told
//! copies               the copies of this project, see copies
//! copy-of              in a copy: the project it was made from
//! restore.journal      present only while a restore is under way
//! imported             old snapshots that need not be looked at again
//! tmp/                 unfinished work, emptied by the next writer
//! ```

use super::cleanup::{Cleaned, InUse};
use super::copies::CopyOf;
use super::objects::{Hash, Objects};
use super::records::{self, Known};
use super::snapshot::{Current, Snapshot};
use super::{Config, legacy, requests, restore};
use crate::fs::{self, DirEntry, Mode, Prepared, Sync};
use crate::path::{join, parent};
use crate::settings::DEFAULT_LOCATION;
use crate::util::{crash_point, now_ns, warn};
use anyhow::{Context, Result, bail};
use compact_str::CompactString;
use std::fs::{File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

const FORMAT: &str = "1";
pub const JOURNAL: &str = "restore.journal";
/// Everything in the store that is a folder.
const FOLDERS: [&str; 6] = ["packs", "snapshots", "tmp", "search", "requests", "peers"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    /// Shared with other readers. A store that does not exist looks empty.
    Read,
    /// Nobody else can use the store, which is created when it is missing.
    Write,
}

pub struct Store {
    pub workspace: String,
    dir: String,
    /// Whether names on this drive that differ only in case are the same.
    pub case_insensitive: bool,
    pub objects: Objects,
    /// Oldest first.
    snapshots: Vec<Snapshot>,
    /// Records that cannot be read.
    damaged_records: Vec<String>,
    current: Current,
    /// What the limits did to older snapshots since the store was opened.
    pub cleaned: Cleaned,
    /// Read when a limit is kept, unless it is known already.
    pub in_use: Option<InUse>,
    /// Folders that the cleanup must keep, though nothing refers to them yet.
    pub also_needed: Vec<Hash>,
    /// Set if the workspace is a copy of a project.
    pub copy_of: Option<CopyOf>,
    /// Last, so that it is given back after everything else is closed.
    lock: Option<Lock>,
}

/// Whether a command uses the store in this folder now.
pub fn is_in_use(dir: &str) -> bool {
    let file = File::open(join(dir, "lock"));
    file.is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

struct Lock {
    _file: File,
    access: Access,
}

impl Store {
    /// Opens the store, undoes a restore that was cut short, and moves in what
    /// older versions left beside it.
    pub fn open(workspace: &str, config: &Config, access: Access) -> Result<Store> {
        let dir = join(&join(workspace, &config.location), "store");
        check_folders(workspace, &dir)?;
        check_holds_nothing_else(workspace, &config.location)?;
        let mut store = Store {
            workspace: workspace.to_owned(),
            objects: Objects::new(&dir),
            case_insensitive: false,
            snapshots: Vec::new(),
            damaged_records: Vec::new(),
            current: Current::default(),
            cleaned: Cleaned::default(),
            in_use: None,
            also_needed: Vec::new(),
            copy_of: CopyOf::read(&dir),
            dir,
            lock: None,
        };
        let has_old = !legacy::find_new(&store).is_empty();
        let missing = !fs::exists(&store.dir);
        if access == Access::Write || (has_old && missing) {
            match store.create_folders() {
                Err(err) if access == Access::Read => {
                    warn(format!(
                        "Warning: the snapshots of the older version cannot be shown: {err:#}"
                    ));
                    return Ok(store);
                }
                other => other?,
            }
        } else if missing {
            return Ok(store);
        }

        let first = if missing { Access::Write } else { access };
        store.lock = Some(store.wait_for_lock(first, config.timeout)?);
        if first == Access::Read && (has_old || store.has_journal()) {
            // Both change the store.
            store.lock = None;
            store.lock = Some(store.wait_for_lock(Access::Write, config.timeout)?);
        }
        store.load()?;
        if store.has_journal()
            && let Err(err) = restore::recover(&mut store)
        {
            if access == Access::Write {
                return Err(err);
            }
            // Reading stays possible when a restore cannot be undone yet.
            warn(format!("Warning: {err:#}"));
            return Ok(store);
        }
        if has_old {
            // Another command may have moved them while this one waited.
            let found = legacy::find_new(&store);
            if let Err(err) = legacy::import(&mut store, found) {
                store.objects.discard();
                let err = err.context(
                    "The snapshots of the older version could not be moved into the store",
                );
                if access == Access::Write {
                    return Err(err);
                }
                warn(format!("Warning: {err:#}"));
            }
        }
        Ok(store)
    }

    pub fn path(&self, name: &str) -> String {
        join(&self.dir, name)
    }

    /// The snapshot folder, which holds the store and what older versions made.
    pub fn outer_dir(&self) -> &str {
        parent(&self.dir)
    }

    pub fn tmp_dir(&self) -> String {
        self.path("tmp")
    }

    /// The project itself, also when the workspace is a copy of it.
    pub fn project(&self) -> &str {
        let of = self.copy_of.as_ref().map(|of| &of.project[..]);
        of.filter(|project| fs::exists(project))
            .unwrap_or(&self.workspace)
    }

    fn has_journal(&self) -> bool {
        fs::exists(&self.path(JOURNAL))
    }

    fn create_folders(&self) -> Result<()> {
        for name in ["", "packs", "snapshots", "tmp"] {
            fs::make_dirs(&self.path(name))
                .with_context(|| format!("Cannot create the snapshot folder {}", self.dir))?;
        }
        Ok(())
    }

    /// Keeps the store out of git, since it holds what ignored files once held.
    /// It is only about the store itself, as snapshotLocation can name a folder
    /// with other things in it. Somebody who wants the store in git can leave an
    /// empty file here.
    fn keep_out_of_git(&self) {
        if !fs::exists(&self.path(".gitignore"))
            && let Err(err) = self.write_safely(".gitignore", b"*\n")
        {
            warn(format!(
                "Warning: the snapshots are not kept out of git: {err}"
            ));
        }
    }

    fn wait_for_lock(&self, access: Access, timeout: Duration) -> Result<Lock> {
        let path = self.path("lock");
        let mut options = OpenOptions::new();
        options.read(true);
        let file = match options.open(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                options.write(true).create(true).open(&path)
            }
            other => other,
        };
        let file = file
            .map_err(fs::Error::from)
            .with_context(|| format!("Cannot open {path}"))?;
        let started = Instant::now();
        let mut wait = Duration::from_millis(1);
        loop {
            let locked = match access {
                Access::Read => file.try_lock_shared(),
                Access::Write => file.try_lock(),
            };
            match locked {
                Ok(()) => {
                    return Ok(Lock {
                        _file: file,
                        access,
                    });
                }
                Err(TryLockError::Error(err)) => {
                    return Err(fs::Error::from(err))
                        .with_context(|| format!("Cannot lock {path}"));
                }
                Err(TryLockError::WouldBlock) if started.elapsed() > timeout => {
                    bail!("The snapshot store is busy: another CodeLapse command is still running");
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(wait),
            }
            wait = (wait * 2).min(Duration::from_millis(50));
        }
    }

    fn load(&mut self) -> Result<()> {
        let can_write = self
            .lock
            .as_ref()
            .is_some_and(|lock| lock.access == Access::Write);
        let format_path = self.path("format");
        match fs::read(&format_path) {
            Err(fs::Error::NotFound) if can_write => {
                // The command that made the store may not have made all of its
                // folders yet, because it does that before it has the lock.
                self.create_folders()?;
                self.write_safely("format", FORMAT.as_bytes())
                    .with_context(|| format!("Cannot write {format_path}"))?;
            }
            Err(fs::Error::NotFound) => {}
            Err(err) => return Err(err).with_context(|| format!("Cannot read {format_path}")),
            Ok(text) if text.trim_ascii() == FORMAT.as_bytes() => {}
            Ok(text) => bail!(
                "This snapshot store has format {:?}, made by a newer CodeLapse. Update CodeLapse to use it.",
                String::from_utf8_lossy(&text)
            ),
        }
        self.case_insensitive = fs::exists(&self.path("FORMAT"));
        if can_write {
            let tmp = self.tmp_dir();
            let left_over = fs::list(&tmp).unwrap_or_default();
            for name in left_over.into_iter().filter_map(|entry| entry.name.ok()) {
                let _ = fs::remove(&join(&tmp, &name));
            }
            self.keep_out_of_git();
        }
        self.load_contents()
    }

    /// The packs and the records. With a long history they are read side by side.
    fn load_contents(&mut self) -> Result<()> {
        const LONG: i64 = 64 * 1024;
        let dir = self.path("snapshots");
        let copy = self.path("records");
        let is_long = fs::lstat(&copy).is_ok_and(|stat| stat.size > LONG);
        let list = || fs::list(&dir);
        let load = || Known::load(&copy);
        let (entries, known) = if is_long {
            std::thread::scope(|scope| {
                let entries = scope.spawn(list);
                let known = scope.spawn(load);
                self.objects.load()?;
                let entries = entries.join().expect("a panic ends the program");
                let known = known.join().expect("a panic ends the program");
                anyhow::Ok((entries, known))
            })?
        } else {
            self.objects.load()?;
            (list(), load())
        };
        let entries = match entries {
            Err(fs::Error::NotFound) => Vec::new(),
            other => other.with_context(|| format!("Cannot read {dir}"))?,
        };
        self.load_records(&dir, entries, known);
        Ok(())
    }

    fn load_records(&mut self, dir: &str, entries: Vec<DirEntry>, mut known: Known) {
        let id_of = |entry: DirEntry| {
            let id = entry.name.ok()?.strip_suffix(".json")?.into();
            Some((id, entry.stat))
        };
        let mut entries: Vec<(CompactString, _)> = entries.into_iter().filter_map(id_of).collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        self.snapshots.reserve(entries.len() + 2);
        let mut stats = Vec::with_capacity(entries.len());
        let mut read = Vec::new();
        let mut data = Vec::new();
        for (id, stat) in entries {
            if let Ok(stat) = stat {
                stats.push((id.clone(), stat));
                if let Some(snapshot) = known.take(&id, &stat) {
                    self.snapshots.push(snapshot);
                    continue;
                }
                read.push(id.clone());
            }
            let path = format!("{dir}/{id}.json");
            let snapshot = fs::read_into(&path, &mut data)
                .ok()
                .and_then(|_| serde_json::from_slice::<Snapshot>(&data).ok())
                .filter(|snapshot| snapshot.id == id && snapshot.is_whole());
            match snapshot {
                Some(snapshot) => self.snapshots.push(snapshot),
                None => self.damaged_records.push(path),
            }
        }
        self.snapshots
            .sort_unstable_by(|a, b| (a.sequence, &a.id).cmp(&(b.sequence, &b.id)));
        records::save_if_useful(self, &stats, &read, now_ns());
        for path in self.damaged() {
            warn(format!("Warning: {path} is damaged and was left out"));
        }
        self.current = fs::read(&self.path("current"))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
    }

    /// Packs and records that cannot be read. Cleanup stays off while there are
    /// any, because it can no longer tell what is still needed.
    pub fn damaged(&self) -> impl Iterator<Item = &String> {
        self.objects.damaged().iter().chain(&self.damaged_records)
    }

    pub fn is_damaged(&self) -> bool {
        self.damaged().next().is_some()
    }

    /// Oldest first.
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.snapshots
    }

    pub fn current(&self) -> &Current {
        &self.current
    }

    pub fn snapshot(&self, id: &str) -> Option<&Snapshot> {
        self.snapshots.iter().find(|snapshot| snapshot.id == id)
    }

    /// The snapshot a user means, who may type only a part of its ID.
    pub fn find_snapshot(&self, typed: &str) -> Result<&Snapshot> {
        if let Some(found) = self.snapshot(typed) {
            return Ok(found);
        }
        let mut matches = self
            .snapshots
            .iter()
            .filter(|snapshot| !typed.is_empty() && snapshot.id.contains(typed));
        let Some(found) = matches.next() else {
            bail!("Snapshot {typed} not found");
        };
        match matches.count() {
            0 => Ok(found),
            more => bail!(
                "{typed:?} matches {} snapshots. Type more of the ID.",
                more + 1
            ),
        }
    }

    /// The workspace is at the current snapshot, or else follows the newest one.
    pub fn last_full_snapshot(&self) -> Option<&Snapshot> {
        self.snapshot(&self.current.id)
            .filter(|current| !current.is_selective)
            .or_else(|| self.newest_full_snapshot())
    }

    pub fn newest_full_snapshot(&self) -> Option<&Snapshot> {
        self.snapshots
            .iter()
            .rev()
            .find(|other| !other.is_selective)
    }

    pub fn full_snapshot_before(&self, snapshot: &Snapshot) -> Option<&Snapshot> {
        let mut newest_first = self.snapshots.iter().rev();
        newest_first.find(|other| other.sequence < snapshot.sequence && !other.is_selective)
    }

    pub fn next_sequence(&self) -> i64 {
        let last = self.snapshots.last().map_or(0, |last| last.sequence);
        last.max(self.current.sequence) + 1
    }

    /// Writes a small file in the store.
    pub fn write_safely(&self, name: &str, data: &[u8]) -> fs::Result<()> {
        fs::write_safely(&self.path(name), data, &self.tmp_dir(), Mode::File)
    }

    /// Adds a snapshot, or changes the record of one. Its content must be
    /// permanent by now.
    pub fn save_record(&mut self, snapshot: Snapshot) -> Result<()> {
        let data = serde_json::to_vec(&snapshot)?;
        self.write_safely(&format!("snapshots/{}.json", snapshot.id), &data)
            .context("Cannot save the snapshot")?;
        match self
            .snapshots
            .iter_mut()
            .find(|other| other.id == snapshot.id)
        {
            Some(old) => *old = snapshot,
            None => self.snapshots.push(snapshot),
        }
        Ok(())
    }

    /// The content stays until the next cleanup.
    pub fn delete_record(&mut self, id: &str) -> Result<()> {
        if let Some(snapshot) = self.snapshot(id) {
            requests::note_lines(self, snapshot);
        }
        fs::remove(&self.path(&format!("snapshots/{id}.json")))
            .with_context(|| format!("Cannot delete snapshot {id}"))?;
        let _ = fs::sync_dir(&self.path("snapshots"));
        crash_point();
        self.snapshots.retain(|snapshot| snapshot.id != id);
        Ok(())
    }

    pub fn set_current(&mut self, current: Current) -> Result<()> {
        let data = serde_json::to_vec(&current)?;
        self.write_safely("current", &data)
            .context("Cannot save the current position")?;
        self.current = current;
        Ok(())
    }

    /// For as long as this store is open, without writing it down.
    pub fn assume_current(&mut self, current: Current) {
        self.current = current;
    }

    /// After a save. A power cut may lose this, and then only the snapshot before
    /// it is shown as the current one, so the save does not wait for the drive.
    ///
    /// This only writes it down, on whichever thread runs the answer. put_current must
    /// follow.
    pub fn preparing_current(
        &self,
        current: Current,
    ) -> impl FnOnce() -> Result<(Prepared, Current)> + use<> {
        let (path, tmp_dir) = (self.path("current"), self.tmp_dir());
        move || {
            let data = serde_json::to_vec(&current)?;
            let prepared = Prepared::write(&path, &data, &tmp_dir, Mode::File, Sync::Batch)
                .context("Cannot save the current position")?;
            Ok((prepared, current))
        }
    }

    pub fn put_current(&mut self, (prepared, current): (Prepared, Current)) -> Result<()> {
        prepared
            .put_in_place()
            .context("Cannot save the current position")?;
        self.current = current;
        Ok(())
    }

    /// Back to the state before there was a first position.
    pub fn clear_current(&mut self) {
        let _ = fs::remove(&self.path("current"));
        self.current = Current::default();
    }
}

/// Nothing in the snapshot folder is saved, so a folder such as "src" would
/// disappear from all snapshots. A store that is there already is used, also
/// with other things beside it.
pub fn check_holds_nothing_else(workspace: &str, location: &str) -> Result<()> {
    const KNOWN: [&str; 8] = [
        "store",
        "exports",
        "quarantine",
        "index.json",
        ".gitignore",
        ".gitkeep",
        ".DS_Store",
        "desktop.ini",
    ];
    let folder = join(workspace, location);
    if location == DEFAULT_LOCATION || fs::exists(&join(&folder, "store/format")) {
        return Ok(());
    }
    let is_known = |name: &str| KNOWN.contains(&name) || name.starts_with("snapshot-");
    let others = fs::list(&folder).unwrap_or_default().into_iter();
    let mut others = others.map(|entry| entry.name.unwrap_or_else(|shown| shown.into()));
    if let Some(other) = others.find(|name| !is_known(name)) {
        bail!(
            "Refusing to keep snapshots in {location} (snapshotLocation): it holds other files, such as {other}, and they would be in no snapshot. Name a new or an empty folder."
        );
    }
    Ok(())
}

/// A cloned repository must not be able to point the store elsewhere.
fn check_folders(workspace: &str, dir: &str) -> Result<()> {
    let ends = dir[workspace.len() + 1..].match_indices('/');
    let ends = ends
        .map(|(i, _)| workspace.len() + 1 + i)
        .chain([dir.len()]);
    let above = ends.map(|end| dir[..end].to_owned());
    let inside = FOLDERS.map(|name| join(dir, name));
    for path in above.chain(inside) {
        match fs::lstat(&path) {
            Err(fs::Error::NotFound) => {}
            Err(err) => {
                return Err(err).with_context(|| format!("Cannot open the snapshot folder {path}"));
            }
            Ok(stat) if !stat.is_dir() => {
                bail!("Refusing to use {path}: it is not a normal folder");
            }
            Ok(_) => {}
        }
    }
    Ok(())
}
