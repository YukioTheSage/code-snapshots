//! Works out what a restore has to change. Nothing here touches the workspace.

use super::journal::{Change, FileState, Journal, NewFolder};
use crate::engine::absent::{Absences, Reason};
use crate::engine::manifest::is_older;
use crate::engine::objects::sha256;
use crate::engine::scan::{Folder, Item, Options, Scan, scan};
use crate::engine::tree::FileMap;
use crate::engine::{Config, Hash, Kind, NO_HASH, Skipped, Snapshot, Store, TreeEntry};
use crate::fs::{self, Stat, StatKind};
use crate::path::{is_under, join, parent};
use crate::util::{drop_later, now_ns};
use anyhow::{Context, Result, bail};
use hashbrown::{HashMap, HashSet};

const NO_LINKS: &str = "links are not restored on Windows";

pub struct Plan {
    pub journal: Journal,
    /// What the snapshot does not have, or what is left alone.
    pub skipped: Vec<Skipped>,
    /// Some files that are to go were not part of the scan.
    pub has_unscanned: bool,
}

/// A file as it is in the workspace.
#[derive(Clone, Copy)]
pub struct Found {
    pub kind: Kind,
    pub hash: Hash,
    pub stat: Stat,
    /// The content is known to be in a snapshot.
    pub saved: bool,
    /// An edit after the file was read is sure to show in stat.
    pub settled: bool,
}

pub struct Planner<'a> {
    store: &'a Store,
    target: &'a Snapshot,
    /// List the files in missing folders one by one.
    by_file: bool,
    /// Only what differs between the snapshot and the workspace.
    pub want: FileMap,
    pub have: HashMap<String, Found>,
    journal: Journal,
    /// Paths in journal.deletes, for quick lookup.
    leaving: HashSet<String>,
    /// Folders that check_parents is done with, and whether they are there now.
    seen: HashMap<String, bool>,
    skipped: Vec<Skipped>,
    has_unscanned: bool,
    /// Folders in the workspace that are other worktrees.
    worktrees: Vec<String>,
}

impl<'a> Planner<'a> {
    pub fn new(store: &'a Store, target: &'a Snapshot, by_file: bool) -> Planner<'a> {
        Planner {
            store,
            target,
            by_file,
            want: FileMap::new(),
            have: HashMap::new(),
            journal: Journal {
                target: target.id.clone(),
                ..Journal::default()
            },
            leaving: HashSet::new(),
            seen: HashMap::new(),
            skipped: target.skipped.clone(),
            has_unscanned: false,
            worktrees: Vec::new(),
        }
    }

    fn full(&self, path: &str) -> String {
        join(&self.store.workspace, path)
    }

    fn skip(&mut self, path: String, reason: &str) {
        self.skipped.push(Skipped::new(path, reason));
    }

    /// Checks that the store has all of the content, before anything is
    /// touched. Damaged content shows when it is read; the restore is then
    /// undone.
    pub fn finish(mut self) -> Result<Plan> {
        self.check_stored()
            .context("Nothing was changed. The snapshot cannot be restored")?;
        drop_later(self.have);
        Ok(Plan {
            journal: self.journal,
            skipped: self.skipped,
            has_unscanned: self.has_unscanned,
        })
    }

    // ---- What differs ----

    /// Restores only some files, or all that a selective snapshot has. Nothing
    /// else is looked at and nothing is deleted.
    pub fn select(&mut self, files: &[String]) -> Result<()> {
        let root = &self.target.root;
        if files.is_empty() {
            self.want = self.store.flatten(root)?;
        }
        for selected in files {
            let Some(entry) = self.store.find_entry(root, selected) else {
                bail!("{selected} is not in snapshot {}", self.target.id);
            };
            if entry.kind == Kind::Dir {
                let want = &mut self.want;
                self.store
                    .each_file(&entry.hash, selected, &mut |path, file| {
                        want.insert(path, file);
                    })?;
            } else {
                self.want.insert(selected.clone(), entry);
            }
        }
        self.check_same_names(self.want.keys())
    }

    /// Changes these files alone, from what they are now to what they should be.
    pub fn set(&mut self, changes: Vec<(String, Option<Found>, Option<TreeEntry>)>) -> Result<()> {
        for (path, now, wanted) in changes {
            match (now, wanted) {
                (Some(file), None) => {
                    self.add_delete(&path, &file);
                    self.have.insert(path, file);
                }
                (now, Some(entry)) => {
                    if let Some(file) = now {
                        self.have.insert(path.clone(), file);
                    }
                    self.want.insert(path, entry);
                }
                (None, None) => {}
            }
        }
        // None of this was scanned.
        self.has_unscanned = true;
        self.check_same_names(self.want.keys())
    }

    /// Compares all of the workspace with the snapshot. With save, what is read
    /// goes to the store at once, so a backup does not have to read it again.
    pub fn compare(&mut self, config: &Config, save: bool) -> Result<Scan> {
        let options = Options {
            save,
            ..Options::default()
        };
        let scan = scan(self.store, config, options)?;
        self.worktrees = scan.worktrees.clone();
        self.compare_folders(&scan, Some(&scan.root), self.target.root, "")?;
        Ok(scan)
    }

    /// Walks through both trees together. have is None where the workspace has
    /// no such folder, and want is NO_HASH where the snapshot has none.
    fn compare_folders(
        &mut self,
        scan: &Scan,
        have: Option<&Folder>,
        want: Hash,
        path: &str,
    ) -> Result<()> {
        if have.is_some_and(|have| have.hash == want && !have.kept) {
            return Ok(());
        }
        if have.is_none()
            && !self.by_file
            && fs::lstat(&self.full(path)).err() == Some(fs::Error::NotFound)
        {
            let path = path.to_owned();
            self.journal.created.push(NewFolder { path, hash: want });
            return Ok(());
        }
        let entries = if want == NO_HASH {
            Vec::new()
        } else {
            self.read_folder(&want)?
        };
        let mut items = have.map_or(&[][..], |have| &have.items).iter().peekable();
        for entry in entries {
            while let Some(item) = items.next_if(|item| item.name < entry.name) {
                self.add_have(scan, path, item)?;
            }
            let item = items
                .next_if(|item| item.name == entry.name)
                .filter(|item| item.is_there());
            let is_same = |item: &Item| {
                item.hash == entry.hash
                    && item.kind.same(entry.kind, self.target.imported)
                    && !item.child.as_ref().is_some_and(|child| child.kept)
            };
            if item.is_some_and(is_same) {
                continue;
            }
            let here = join(path, &entry.name);
            let mut child = None;
            if entry.kind == Kind::Dir {
                child = item.and_then(|item| item.child.as_deref());
                self.compare_folders(scan, child, entry.hash, &here)?;
            }
            if let (Some(item), None) = (item, child) {
                self.add_have(scan, path, item)?;
            }
            if entry.kind != Kind::Dir {
                self.want.insert(here, entry);
            }
        }
        for item in items {
            self.add_have(scan, path, item)?;
        }
        Ok(())
    }

    fn add_have(&mut self, scan: &Scan, path: &str, item: &Item) -> Result<()> {
        if !item.is_there() {
            return Ok(());
        }
        let here = join(path, &item.name);
        if let Some(child) = &item.child {
            return self.compare_folders(scan, Some(child), NO_HASH, &here);
        }
        let found = Found {
            kind: item.kind,
            hash: item.hash,
            stat: item.stat,
            saved: item.known && scan.manifest_live,
            settled: scan.is_settled(item),
        };
        self.have.insert(here, found);
        Ok(())
    }

    fn read_folder(&self, hash: &Hash) -> Result<Vec<TreeEntry>> {
        let entries = self.store.read_tree(hash)?;
        self.check_same_names(entries.iter().map(|entry| entry.name.as_str()))?;
        Ok(entries)
    }

    /// "Readme.md" and "README.md" are one file on Windows and usually on
    /// macOS.
    fn check_same_names(&self, names: impl Iterator<Item = impl AsRef<str>>) -> Result<()> {
        if !self.store.case_insensitive {
            return Ok(());
        }
        let mut folded = HashMap::new();
        for name in names {
            let key = name.as_ref().to_lowercase();
            if let Some(other) = folded.insert(key, name.as_ref().to_owned()) {
                bail!(
                    "Nothing was changed. This snapshot holds both {other} and {}, which are the same file on this computer",
                    name.as_ref()
                );
            }
        }
        Ok(())
    }

    // ---- What has to go ----

    pub fn plan_deletes(&mut self) -> Result<()> {
        let mut extra: Vec<_> = self
            .have
            .iter()
            .filter(|(path, _)| !self.want.contains_key(*path))
            .map(|(path, file)| (path.clone(), *file))
            .collect();
        extra.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut absences = Absences::new(self.store, self.target)
            .context("Nothing was changed. The ignore rules of the snapshot cannot be read")?;
        for (path, file) in extra {
            match absences.reason(&path)? {
                Reason::Gone => self.add_delete(&path, &file),
                // It is in the list of the snapshot already.
                Reason::NotSaved => {}
                Reason::Ignored => self.skip(path, "the snapshot ignored this file"),
                Reason::MaybeLeftOut => self.skip(
                    path,
                    "no snapshot of the older version has this file, so it may have been left out",
                ),
            }
        }
        Ok(())
    }

    fn add_delete(&mut self, path: &str, file: &Found) {
        if self.leaving.insert(path.to_owned()) {
            let mut change = Change {
                path: path.to_owned(),
                ..Change::default()
            };
            change.set_before(file);
            self.journal.deletes.push(change);
        }
    }

    // ---- What has to be written ----

    pub fn plan_writes(&mut self) -> Result<()> {
        for i in 0..self.journal.created.len() {
            let path = self.journal.created[i].path.clone();
            self.check_parents(&path)?;
        }
        // Where case does not matter, a file that is about to go can be the one
        // that is found at a path.
        let folded: HashSet<String> = if self.store.case_insensitive {
            self.leaving
                .iter()
                .map(|path| path.to_lowercase())
                .collect()
        } else {
            HashSet::new()
        };
        for (path, entry) in std::mem::take(&mut self.want) {
            if entry.kind == Kind::Link && cfg!(windows) {
                self.skip(path, NO_LINKS);
                continue;
            }
            // Versions before 3 saved these as well.
            if self.worktrees.iter().any(|dir| is_under(&path, dir)) {
                self.skip(path, "it belongs to another worktree");
                continue;
            }
            let mut change = Change {
                after: FileState {
                    kind: entry.kind,
                    hash: entry.hash,
                    mode: 0,
                },
                path,
                ..Change::default()
            };
            // Behind a link that is about to go there is another file, not this one.
            let has_parents = self.check_parents(&change.path)?;
            if let Some(file) = self.have.get(&change.path) {
                change.set_before(file);
            } else if !has_parents {
                // Nothing can be there.
            } else if folded.is_empty() || !folded.contains(&change.path.to_lowercase()) {
                // Ignored, skipped or absent.
                match look_at(self.store, &change.path)? {
                    Some(file)
                        if file.hash == entry.hash
                            && file.kind.same(entry.kind, self.target.imported) =>
                    {
                        continue;
                    }
                    Some(file) if file.kind == Kind::Dir => self.clear_folder(&change.path)?,
                    Some(file) => {
                        self.has_unscanned = true;
                        change.set_before(&file);
                    }
                    None => {}
                }
            }
            if self.target.imported && change.before.kind == Kind::Exec {
                change.after.kind = Kind::Exec;
                change.after.mode = change.before.mode;
            }
            self.journal.writes.push(change);
        }
        self.journal
            .deletes
            .sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(())
    }

    /// Every folder above path must be a real folder. Following a link here
    /// would write outside the workspace. Returns whether they are all there now.
    fn check_parents(&mut self, path: &str) -> Result<bool> {
        let folder = parent(path);
        if folder.is_empty() {
            return Ok(true);
        }
        if let Some(is_there) = self.seen.get(folder) {
            return Ok(*is_there);
        }
        let mut is_there = self.check_parents(folder)?;
        if is_there {
            is_there = self.is_folder_now(folder)?;
        }
        if !is_there {
            self.journal.folders.push(folder.to_owned());
        }
        self.seen.insert(folder.to_owned(), is_there);
        Ok(is_there)
    }

    /// Whether folder is one. A file or link in its place has to go.
    fn is_folder_now(&mut self, folder: &str) -> Result<bool> {
        match fs::lstat(&self.full(folder)) {
            Ok(stat) if stat.is_dir() => return Ok(true),
            Ok(_) => {
                if !self.leaving.contains(folder)
                    && let Some(file) = look_at(self.store, folder)?
                {
                    self.has_unscanned = true;
                    self.add_delete(folder, &file);
                }
            }
            Err(fs::Error::NotFound) => {}
            Err(err) => return Err(err).with_context(|| cannot_open(folder)),
        }
        Ok(false)
    }

    /// A file is to take the place of a folder. That is only right when
    /// everything in the folder is being removed anyway.
    fn clear_folder(&mut self, folder: &str) -> Result<()> {
        let entries = fs::list(&self.full(folder)).with_context(|| cannot_open(folder))?;
        for entry in entries {
            let name = entry.name.unwrap_or_else(|shown| shown.into());
            let path = join(folder, &name);
            if entry.stat.is_ok_and(|stat| stat.is_dir()) {
                self.clear_folder(&path)?;
            } else if let Some(file) = self.have.get(&path).copied() {
                self.add_delete(&path, &file);
            } else if !self.leaving.contains(&path) {
                bail!(
                    "Nothing was changed. The snapshot has a file at {folder}, but there is a folder there now, and {path} in it would be lost"
                );
            }
        }
        Ok(())
    }

    fn check_stored(&mut self) -> Result<()> {
        for i in 0..self.journal.created.len() {
            let NewFolder { path, hash } = &self.journal.created[i];
            let (path, hash) = (path.clone(), *hash);
            self.check_folder(&hash, &path)?;
        }
        for change in &self.journal.writes {
            if !self.store.objects.is_stored(&change.after.hash) {
                bail!("{} is missing from the store", change.path);
            }
        }
        Ok(())
    }

    fn check_folder(&mut self, hash: &Hash, path: &str) -> Result<()> {
        for entry in self.read_folder(hash)? {
            let here = join(path, &entry.name);
            if entry.kind == Kind::Dir {
                self.check_folder(&entry.hash, &here)?;
            } else if !self.store.objects.is_stored(&entry.hash) {
                bail!("{here} is missing from the store");
            } else if entry.kind == Kind::Link && cfg!(windows) {
                self.skip(here, NO_LINKS);
            }
        }
        Ok(())
    }
}

impl Change {
    fn set_before(&mut self, file: &Found) {
        self.before = FileState {
            kind: file.kind,
            hash: file.hash,
            mode: file.stat.mode,
        };
        self.stat = file.stat;
        self.saved = file.saved;
        self.settled = file.settled;
        // Keep unusual permissions, such as a file only its owner may read.
        if file.kind == self.after.kind && file.kind != Kind::Link {
            self.after.mode = file.stat.mode;
        }
    }
}

fn cannot_open(folder: &str) -> String {
    format!("Nothing was changed. {folder} cannot be opened")
}

/// Reads what is at path now.
pub fn look_at(store: &Store, path: &str) -> Result<Option<Found>> {
    let full = join(&store.workspace, path);
    let look = || {
        let started = now_ns();
        let mut stat = fs::lstat(&full)?;
        let (kind, hash) = match stat.kind {
            StatKind::Dir => (Kind::Dir, NO_HASH),
            StatKind::Link => (Kind::Link, sha256(&fs::read_link(&full)?)),
            StatKind::Other => return Ok(None),
            StatKind::File => {
                let mut data = Vec::new();
                stat = fs::read_into(&full, &mut data)?;
                (
                    if stat.exec { Kind::Exec } else { Kind::File },
                    sha256(&data),
                )
            }
        };
        Ok(Some(Found {
            kind,
            hash,
            stat,
            saved: false,
            settled: is_older(&stat, started),
        }))
    };
    let cannot = || format!("Nothing was changed. {path} cannot be replaced");
    match look() {
        Ok(Some(file)) => Ok(Some(file)),
        Ok(None) => Err(anyhow::anyhow!("it is not a regular file")).with_context(cannot),
        Err(fs::Error::NotFound) => Ok(None),
        Err(err) => Err(err).with_context(cannot),
    }
}
