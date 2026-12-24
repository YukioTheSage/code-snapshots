//! Reads the workspace into a tree of folders. Files that look the same as in
//! the manifest of the last save are not opened, and a folder in which nothing
//! changed keeps the hash it had.

use crate::fs::{self, Stat, StatKind, error_text, join, missing};
use crate::ignore::{self, Rules};
use crate::manifest::{Manifest, SavedFolder};
use crate::store::{Hash, Kind, NO_HASH, Skipped, Snapshot, Store, TreeEntry, encode_tree, sha256};
use crate::{Config, Res};
use compact_str::CompactString;
use rayon::prelude::*;
use rustix::io::Errno;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::SystemTime;

pub struct Item {
    pub name: CompactString,
    pub kind: Kind,
    pub stat: Stat,
    pub size: i64,
    pub hash: Hash,
    /// The state matches the manifest, so the hash is known.
    pub known: bool,
    /// The file did not change while it was read.
    pub settled: bool,
    pub gone: bool,
    pub child: Option<Box<Folder>>,
}

pub struct Folder {
    pub path: String,
    pub hash: Hash,
    rules: Arc<Rules>,
    /// Sorted by name once the scan is done.
    pub items: Vec<Item>,
    unchanged: bool,
    err: Option<Errno>,
    problems: Vec<Problem>,
}

struct Problem {
    name: String,
    reason: &'static str,
    /// Keep the last saved version, as the present one cannot be read.
    keep: bool,
}

pub struct Scan {
    pub root: Folder,
    pub skipped: Vec<Skipped>,
    /// The manifest describes a snapshot that still exists, so everything in
    /// it is known to be in the store.
    pub manifest_live: bool,
    pub started: i64,
    pub file_count: usize,
    pub total_bytes: i64,
}

struct Scanner<'a> {
    store: &'a Store,
    config: &'a Config,
    manifest: Manifest,
    manifest_live: bool,
    /// The last full snapshot, used for files that cannot be read now.
    previous: Option<&'a Snapshot>,
    save: bool,
    use_gitignore: bool,
}

thread_local! {
    static CONTENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// extra are ignored files that a restore is about to replace.
pub fn scan(store: &Store, config: &Config, save: bool, extra: &[String]) -> Res<Scan> {
    let started = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos() as i64);
    let mut rules = ignore::built_in();
    let use_gitignore = match fs::read(&join(&store.workspace, ".snapshotignore")) {
        Ok(text) => {
            rules = ignore::parse(Some(rules), "", &text);
            false
        }
        Err(err) if missing(err) => true,
        Err(err) => return Err(format!("Cannot read .snapshotignore: {}", error_text(err))),
    };
    let manifest = Manifest::load(store);
    let manifest_live = store.damaged.is_empty()
        && manifest
            .root()
            .is_some_and(|root| store.snapshots.iter().any(|s| s.root == root.hash));
    let scanner = Scanner {
        store,
        config,
        manifest_live,
        previous: store.snapshots.iter().rev().find(|s| !s.is_selective),
        save,
        use_gitignore,
        manifest,
    };
    let mut skipped = Vec::new();
    let mut root = scanner.folder(String::new(), rules, scanner.manifest.root());
    if let Some(err) = root.err {
        return Err(format!("Cannot read the workspace {}: {}", store.workspace, error_text(err)));
    }
    for path in extra {
        if let Err(reason) = scanner.add_path(&mut root, path) {
            skipped.push(Skipped { path: path.clone(), reason: reason.into(), kept: false });
        }
    }
    scanner.settle_problems(&mut root, &mut skipped);
    scanner.hash_files(&mut root, &mut skipped);
    let (mut file_count, mut total_bytes) = (0, 0);
    scanner.hash_folder(&mut root, true, &mut |size| {
        file_count += 1;
        total_bytes += size;
    });
    if let (true, Some(err)) = (save, store.writer_error()) {
        return Err(err);
    }
    Ok(Scan { root, skipped, manifest_live, started, file_count, total_bytes })
}

impl Scan {
    pub fn save_manifest(&self, store: &Store) {
        if !(self.root.unchanged && self.manifest_live) {
            Manifest::save(store, &self.root, self.started, self.file_count);
        }
    }
}

impl Scanner<'_> {
    /// Git's own data and snapshot stores are never part of a snapshot.
    fn is_store_folder(&self, folder: &str, name: &str) -> bool {
        fs::is_git_name(name)
            || name == ".snapshots"
            || self
                .config
                .location
                .strip_suffix(name)
                .is_some_and(|rest| rest.strip_suffix('/').unwrap_or(rest) == folder)
                && join(folder, name) == self.config.location
    }

    /// Lists a folder and, on other threads, the folders in it. The saved list
    /// and the one read now are both sorted, so they are compared side by side.
    fn folder(&self, path: String, rules: Arc<Rules>, saved: Option<&SavedFolder>) -> Folder {
        let mut folder = Folder {
            path,
            hash: saved.map_or(NO_HASH, |saved| saved.hash),
            rules,
            items: Vec::new(),
            unchanged: false,
            err: None,
            problems: Vec::new(),
        };
        let mut entries = match fs::list(&join(&self.store.workspace, &folder.path)) {
            Ok(entries) => entries,
            Err(err) => {
                folder.err = Some(err);
                return folder;
            }
        };
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let has_rules = entries.iter().any(|entry| {
            entry.name.as_deref() == Ok(".gitignore")
                && entry.stat.is_ok_and(|stat| stat.kind == StatKind::File)
        });
        if has_rules && let Err(err) = self.read_rules(&mut folder) {
            folder.err = Some(err);
            return folder;
        }

        let before = self.manifest.items(saved);
        let (mut at, mut same) = (0, 0);
        let mut inside = Vec::new();
        folder.items.reserve_exact(entries.len());
        for entry in entries {
            let name = match entry.name {
                Ok(name) if fs::valid_name(&name) => name,
                Ok(name) => {
                    folder.problem(&name, "the name is not valid text", false);
                    continue;
                }
                Err(name) => {
                    folder.problem(&name, "the name is not valid text", false);
                    continue;
                }
            };
            if entry.stat.is_err_and(missing) || self.is_store_folder(&folder.path, &name) {
                continue;
            }
            let is_dir = entry.stat.is_ok_and(|stat| stat.kind == StatKind::Dir);
            if folder.rules.ignores(&folder.path, &name, is_dir) {
                continue;
            }
            let stat = match entry.stat {
                Ok(stat) => stat,
                Err(err) => {
                    folder.problem(&name, error_text(err), true);
                    continue;
                }
            };
            while at < before.len() && self.manifest.name(&before[at]) < name.as_bytes() {
                at += 1;
            }
            let known = before.get(at).filter(|item| self.manifest.name(item) == name.as_bytes());
            if is_dir {
                let child = known.and_then(|item| self.manifest.folder(item));
                same += child.is_some() as usize;
                inside.push((folder.items.len(), child));
                folder.items.push(Item::new(name, Kind::Dir, Stat::default()));
            } else if let Some(mut item) = self.new_item(&mut folder, name, stat, self.config.max_file_bytes) {
                if let Some(known) = known.filter(|known| known.matches(item.kind, &item.stat)) {
                    item.hash = known.hash;
                    item.known = true;
                    item.settled = true;
                    same += 1;
                }
                folder.items.push(item);
            }
        }
        folder.unchanged = saved.is_some()
            && folder.problems.is_empty()
            && same == before.len()
            && same == folder.items.len();

        let visit = |&(i, saved): &(usize, Option<&SavedFolder>)| {
            let path = join(&folder.path, &folder.items[i].name);
            Box::new(self.folder(path, folder.rules.clone(), saved))
        };
        let children: Vec<_> = if inside.len() > 1 {
            inside.par_iter().with_max_len(1).map(visit).collect()
        } else {
            inside.iter().map(visit).collect()
        };
        for ((i, _), child) in inside.iter().zip(children) {
            folder.items[*i].child = Some(child);
        }
        folder
    }

    fn read_rules(&self, folder: &mut Folder) -> Result<(), Errno> {
        if !self.use_gitignore {
            return Ok(());
        }
        match fs::read(&join(&self.store.workspace, &join(&folder.path, ".gitignore"))) {
            Ok(text) => {
                folder.rules = ignore::parse(Some(folder.rules.clone()), &folder.path, &text);
                Ok(())
            }
            Err(err) if missing(err) || err == Errno::LOOP => Ok(()),
            // Guessing here could save secrets the file was meant to keep out.
            Err(err) => Err(err),
        }
    }

    fn new_item(&self, folder: &mut Folder, name: CompactString, stat: Stat, max_bytes: i64) -> Option<Item> {
        let kind = match stat.kind {
            StatKind::File if max_bytes > 0 && stat.size > max_bytes => {
                folder.problem(&name, "the file is larger than the size limit", false);
                return None;
            }
            StatKind::File if stat.exec => Kind::Exec,
            StatKind::File => Kind::File,
            StatKind::Link => Kind::Link,
            _ => {
                folder.problem(&name, "not a regular file", false);
                return None;
            }
        };
        Some(Item::new(name, kind, stat))
    }

    /// Lists what could not be read as skipped and, where possible, keeps what
    /// the last full snapshot had there, so that "could not read" never looks
    /// like "deleted".
    fn settle_problems(&self, folder: &mut Folder, skipped: &mut Vec<Skipped>) {
        for i in 0..folder.items.len() {
            let Some(child) = &mut folder.items[i].child else {
                continue;
            };
            let Some(err) = child.err else {
                self.settle_problems(child, skipped);
                continue;
            };
            folder.items[i].gone = true;
            if !missing(err) {
                let name = folder.items[i].name.to_string();
                folder.problem(&name, error_text(err), true);
            }
        }
        for problem in std::mem::take(&mut folder.problems) {
            self.keep_last_version(folder, &problem, skipped);
        }
    }

    fn keep_last_version(&self, folder: &mut Folder, problem: &Problem, skipped: &mut Vec<Skipped>) {
        let path = join(&folder.path, &problem.name);
        let kept = self
            .previous
            .filter(|_| problem.keep && self.save)
            .and_then(|previous| self.store.find_entry(&previous.root, &path));
        skipped.push(Skipped { path, reason: problem.reason.into(), kept: kept.is_some() });
        if let Some(entry) = kept {
            let mut item = Item::new(entry.name, entry.kind, Stat::default());
            item.hash = entry.hash;
            item.size = entry.size;
            item.known = true;
            folder.items.push(item);
        }
        folder.unchanged = false;
    }

    /// Adds one path that was asked for by name, even if it is ignored.
    fn add_path(&self, mut folder: &mut Folder, path: &str) -> Result<(), &'static str> {
        let mut rest = path;
        while !rest.is_empty() {
            let (name, after) = rest.split_once('/').unwrap_or((rest, ""));
            rest = after;
            if self.is_store_folder(&folder.path, name) {
                return Err("belongs to git or CodeLapse");
            }
            if let Some(i) = folder.items.iter().position(|item| item.name == name) {
                let item = &mut folder.items[i];
                match &mut item.child {
                    Some(child) if !rest.is_empty() => folder = child,
                    _ => return Ok(()),
                }
                continue;
            }
            let here = join(&folder.path, name);
            let stat = fs::lstat(&join(&self.store.workspace, &here)).map_err(error_text)?;
            folder.unchanged = false;
            if stat.kind != StatKind::Dir {
                if !rest.is_empty() {
                    return Err("is inside a link or file");
                }
                let item = self.new_item(folder, name.into(), stat, 0);
                folder.items.extend(item);
                return Ok(());
            }
            let mut item = Item::new(name.into(), Kind::Dir, Stat::default());
            let mut child = if rest.is_empty() {
                self.folder(here, folder.rules.clone(), None)
            } else {
                Folder {
                    path: here,
                    hash: NO_HASH,
                    rules: folder.rules.clone(),
                    items: Vec::new(),
                    unchanged: false,
                    err: None,
                    problems: Vec::new(),
                }
            };
            if !rest.is_empty() {
                child.err = self.read_rules(&mut child).err();
            }
            item.child = Some(Box::new(child));
            folder.items.push(item);
            folder = folder.items.last_mut().unwrap().child.as_mut().unwrap();
        }
        Ok(())
    }

    fn hash_files(&self, root: &mut Folder, skipped: &mut Vec<Skipped>) {
        fn collect<'a>(scanner: &Scanner, folder: &'a mut Folder, work: &mut Vec<(&'a str, &'a mut Item)>) {
            let live = !scanner.save || scanner.manifest_live;
            for item in &mut folder.items {
                if item.gone {
                    continue;
                }
                if item.child.is_some() {
                    collect(scanner, item.child.as_mut().unwrap(), work);
                } else if item.kind != Kind::Dir
                    && !(folder.unchanged && live)
                    && !(item.known && (live || scanner.store.has(&item.hash)))
                {
                    work.push((&folder.path, item));
                }
            }
        }
        let mut work = Vec::new();
        collect(self, root, &mut work);
        let failed: Vec<(String, String, Errno)> = work
            .par_iter_mut()
            .with_max_len(1)
            .filter_map(|(folder, item)| {
                let err = self.hash_file(folder, item).err()?;
                item.gone = true;
                Some((folder.to_string(), item.name.to_string(), err))
            })
            .collect();
        for (path, name, err) in failed {
            let mut folder = &mut *root;
            for part in path.split('/').filter(|part| !part.is_empty()) {
                let item = folder.items.iter_mut().find(|item| item.name == part && item.child.is_some());
                folder = item.unwrap().child.as_mut().unwrap();
            }
            let problem = Problem { name, reason: error_text(err), keep: true };
            self.keep_last_version(folder, &problem, skipped);
        }
    }

    fn put(&self, data: &[u8]) -> Hash {
        if self.save { self.store.put(data, true) } else { sha256(data) }
    }

    fn hash_file(&self, folder: &str, item: &mut Item) -> Result<(), Errno> {
        let path = join(&join(&self.store.workspace, folder), &item.name);
        if item.kind == Kind::Link {
            match fs::read_link(&path) {
                Ok(target) => {
                    item.hash = self.put(&target);
                    item.size = target.len() as i64;
                    item.settled = true;
                }
                Err(err) if missing(err) => item.gone = true,
                Err(err) => return Err(err),
            }
            return Ok(());
        }
        CONTENT.with_borrow_mut(|data| {
            for attempt in 0..3 {
                let stat = match fs::read_into(&path, data) {
                    Ok(stat) => stat,
                    Err(err) if missing(err) => {
                        item.gone = true;
                        return Ok(());
                    }
                    Err(err) => return Err(err),
                };
                item.settled = item.stat.same_state(&stat);
                item.stat = stat;
                if item.settled || attempt == 2 {
                    item.hash = self.put(data);
                    item.kind = if stat.exec { Kind::Exec } else { Kind::File };
                    item.size = data.len() as i64;
                    return Ok(());
                }
            }
            Ok(())
        })
    }

    /// Works out the hash of every folder from the bottom up. Folders without
    /// any files in them are left out, as in git.
    fn hash_folder(&self, folder: &mut Folder, is_root: bool, count: &mut impl FnMut(i64)) {
        for item in folder.items.iter_mut().filter(|item| !item.gone) {
            if let Some(child) = &mut item.child {
                self.hash_folder(child, false, count);
                folder.unchanged &= child.unchanged;
                item.hash = child.hash;
                item.gone = child.hash == NO_HASH;
            } else if item.kind == Kind::Dir {
                let _ = self.store.each_file(&item.hash, &mut |entry| count(entry.size));
            } else {
                count(item.size);
            }
        }
        if !folder.items.is_sorted_by(|a, b| a.name <= b.name) {
            folder.items.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if folder.unchanged && (!self.save || self.manifest_live) {
            return; // It still has the hash from the manifest.
        }
        let entries: Vec<_> = folder
            .items
            .iter()
            .filter(|item| !item.gone)
            .map(|item| TreeEntry { name: item.name.clone(), kind: item.kind, hash: item.hash, size: item.size })
            .collect();
        folder.hash = if entries.is_empty() && !is_root {
            NO_HASH
        } else if self.save {
            // Listings are mostly hashes, which do not get smaller.
            self.store.put(&encode_tree(&entries), false)
        } else {
            sha256(&encode_tree(&entries))
        };
    }
}

impl Folder {
    fn problem(&mut self, name: &str, reason: &'static str, keep: bool) {
        self.problems.push(Problem { name: name.to_owned(), reason, keep });
    }
}

impl Item {
    fn new(name: CompactString, kind: Kind, stat: Stat) -> Item {
        Item {
            name,
            kind,
            stat,
            size: stat.size,
            hash: NO_HASH,
            known: false,
            settled: false,
            gone: false,
            child: None,
        }
    }
}
