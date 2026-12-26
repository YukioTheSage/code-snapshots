//! Reads the workspace into a tree of folders. Files that look the same as in
//! the manifest of the last save are not opened, and a folder in which nothing
//! changed keeps the hash it had.

use super::ignore::Rules;
use super::manifest::{Manifest, SavedFolder, is_older};
use super::objects::sha256;
use super::rule_files::RuleFiles;
use super::{
    CONNECTION_FILE, Config, Hash, Kind, NO_HASH, Skipped, Snapshot, Store, TreeEntry, tree,
};
use crate::fs::{self, Stat, StatKind};
use crate::git::is_linked_worktree;
use crate::path::{base_name, is_git_name, is_valid_name, join, parent};
use crate::util::{now_ns, start_threads};
use anyhow::{Context, Result};
use compact_str::CompactString;
use rayon::prelude::*;
use std::cell::RefCell;
use std::sync::Arc;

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
    /// It cannot be read, and the last saved version stands in for it.
    pub kept: bool,
    pub child: Option<Box<Folder>>,
}

pub struct Folder {
    path: String,
    pub hash: Hash,
    rules: Arc<Rules>,
    /// Sorted by name once the scan is done.
    pub items: Vec<Item>,
    unchanged: bool,
    /// Something in it is kept, so the hash is not that of the workspace.
    pub kept: bool,
    /// It is another worktree of a git repository, which has files and
    /// snapshots of its own. It counts as empty.
    is_worktree: bool,
    err: Option<fs::Error>,
    problems: Vec<Problem>,
}

struct Problem {
    name: CompactString,
    reason: &'static str,
    /// Keep the last saved version, as the present one cannot be read.
    keep: bool,
}

pub struct Scan {
    pub root: Folder,
    /// The rules that are not in the workspace, or NO_HASH.
    pub rules: Hash,
    pub skipped: Vec<Skipped>,
    /// Folders that are other worktrees, which are never touched.
    pub worktrees: Vec<String>,
    /// The manifest describes a snapshot that still exists, so everything in
    /// it is known to be in the store.
    pub manifest_live: bool,
    /// Only some paths were looked at.
    partial: bool,
    started: i64,
    pub file_count: usize,
    pub total_bytes: i64,
}

#[derive(Default, Clone, Copy)]
pub struct Options<'a> {
    /// Put everything in the store. Otherwise only the hashes are worked out.
    /// Whether that worked shows when the store is asked to finish.
    pub save: bool,
    /// Look at these paths and nothing else.
    pub only: Option<&'a [String]>,
    /// Also look at these, even if they are ignored.
    pub extra: &'a [String],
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
    /// The snapshot folder, in lower case where case does not matter.
    location: String,
}

thread_local! {
    /// Each thread reads files into the same memory over and over.
    static CONTENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

pub fn scan(store: &Store, config: &Config, options: Options) -> Result<Scan> {
    start_threads();
    let started = now_ns();
    let rule_files = RuleFiles::find(&store.workspace, store.project(), store.case_insensitive)?;
    let rules = rule_files.on_built_in(store.case_insensitive);
    let manifest = Manifest::load(store);
    let is_root = |hash| {
        store
            .snapshots()
            .iter()
            .any(|snapshot| snapshot.root == hash)
    };
    let manifest_live =
        !store.is_damaged() && manifest.root().is_some_and(|root| is_root(root.hash));
    let scanner = Scanner {
        store,
        config,
        manifest_live,
        previous: store.newest_full_snapshot(),
        save: options.save,
        use_gitignore: !rule_files.replace_git,
        manifest,
        location: if store.case_insensitive {
            config.location.to_lowercase()
        } else {
            config.location.clone()
        },
    };

    let mut root = if options.only.is_some() {
        let mut root = Folder::new(String::new(), rules);
        root.err = scanner.read_rules(&mut root).err();
        root
    } else {
        scanner.folder(String::new(), rules, scanner.manifest.root())
    };
    if let Some(err) = root.err {
        return Err(err).with_context(|| format!("Cannot read the workspace {}", store.workspace));
    }
    let mut skipped = Vec::new();
    for path in options.only.unwrap_or_default().iter().chain(options.extra) {
        if let Err(reason) = scanner.add_path(&mut root, path) {
            skipped.push(Skipped::new(path, reason));
        }
    }
    scanner.settle_problems(&mut root, &mut skipped);
    scanner.hash_files(&mut root, &mut skipped);
    let (mut file_count, mut total_bytes) = (0, 0);
    scanner.hash_folder(&mut root, true, &mut |size| {
        file_count += 1;
        total_bytes += size;
    });
    let rules = rule_files.encode()?;
    Ok(Scan {
        worktrees: root.worktrees(),
        root,
        rules: rules.map_or(NO_HASH, |rules| scanner.put(&rules)),
        skipped,
        manifest_live,
        partial: options.only.is_some(),
        started,
        file_count,
        total_bytes,
    })
}

impl Scan {
    /// Whether a later change to the file is sure to show in its state. One
    /// made in the same moment as the file was read may not.
    pub fn is_settled(&self, item: &Item) -> bool {
        item.known || (item.settled && is_older(&item.stat, self.started))
    }

    /// Remembers the state of all files for the next scan. Their content must be
    /// in the store for good by now.
    pub fn save_manifest(&self, store: &Store) {
        if !self.partial && !(self.root.unchanged && self.manifest_live) {
            Manifest::save(store, &self.root, self.started, self.file_count);
        }
    }
}

impl Scanner<'_> {
    /// Git's own data, snapshot stores and the connection file are never part
    /// of a snapshot.
    fn is_never_saved(&self, folder: &str, name: &str) -> bool {
        let is = |path: &str| name == base_name(path) && folder == parent(path);
        is_git_name(name)
            || name == ".snapshots"
            || is(CONNECTION_FILE)
            || if self.store.case_insensitive {
                join(folder, name).to_lowercase() == self.location
            } else {
                is(&self.location)
            }
    }

    /// Lists a folder and, on other threads, the folders in it. The saved list
    /// and the one read now are both sorted, so they are compared side by side.
    fn folder(&self, path: String, rules: Arc<Rules>, saved: Option<&SavedFolder>) -> Folder {
        let mut folder = Folder::new(path, rules);
        folder.hash = saved.map_or(NO_HASH, |saved| saved.hash);
        let mut entries = match fs::list(&join(&self.store.workspace, &folder.path)) {
            Ok(entries) => entries,
            Err(err) => {
                folder.err = Some(err);
                return folder;
            }
        };
        let mut names = entries.iter().map(|entry| entry.name.as_deref());
        if !folder.path.is_empty()
            && names.any(|name| name == Ok(".git"))
            && is_linked_worktree(&join(&self.store.workspace, &folder.path))
        {
            folder.is_worktree = true;
            folder.hash = NO_HASH;
            return folder;
        }
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let has_rules = entries.iter().any(|entry| {
            entry.name.as_deref() == Ok(".gitignore") && entry.stat.is_ok_and(|stat| stat.is_file())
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
            let (name, is_valid) = match entry.name {
                Ok(name) => {
                    let is_valid = is_valid_name(&name);
                    (name, is_valid)
                }
                Err(shown) => (shown.into(), false),
            };
            if matches!(entry.stat, Err(fs::Error::NotFound))
                || self.is_never_saved(&folder.path, &name)
            {
                continue;
            }
            let is_dir = entry.stat.is_ok_and(|stat| stat.is_dir());
            if folder.rules.ignores(&folder.path, &name, is_dir) {
                continue;
            }
            if !is_valid {
                folder.add_problem(name, "the name is not valid text", false);
                continue;
            }
            let stat = match entry.stat {
                Ok(stat) => stat,
                Err(err) => {
                    folder.add_problem(name, err.text(), true);
                    continue;
                }
            };
            while at < before.len() && self.manifest.name(&before[at]) < name.as_bytes() {
                at += 1;
            }
            let known = before
                .get(at)
                .filter(|item| self.manifest.name(item) == name.as_bytes());
            if is_dir {
                let child = known.and_then(|item| self.manifest.folder(item));
                same += child.is_some() as usize;
                inside.push((folder.items.len(), child));
                folder
                    .items
                    .push(Item::new(name, Kind::Dir, Stat::default()));
            } else if let Some(mut item) =
                self.new_item(&mut folder, name, stat, self.config.max_file_bytes)
            {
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

    fn read_rules(&self, folder: &mut Folder) -> fs::Result<()> {
        if !self.use_gitignore {
            return Ok(());
        }
        match fs::read(&join(
            &self.store.workspace,
            &join(&folder.path, ".gitignore"),
        )) {
            Ok(text) => {
                folder.rules = folder.rules.with(&folder.path, &text);
                Ok(())
            }
            Err(fs::Error::NotFound | fs::Error::IsLink) => Ok(()),
            // Guessing here could save secrets the file was meant to keep out.
            Err(err) => Err(err),
        }
    }

    fn new_item(
        &self,
        folder: &mut Folder,
        name: CompactString,
        stat: Stat,
        max_bytes: i64,
    ) -> Option<Item> {
        let kind = match stat.kind {
            StatKind::File if max_bytes > 0 && stat.size > max_bytes => {
                folder.add_problem(name, "the file is larger than the size limit", false);
                return None;
            }
            StatKind::File if stat.exec => Kind::Exec,
            StatKind::File => Kind::File,
            StatKind::Link if cfg!(windows) => {
                folder.add_problem(name, "links are not saved on Windows", true);
                return None;
            }
            StatKind::Link => Kind::Link,
            _ => {
                folder.add_problem(name, "not a regular file", false);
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
            if err != fs::Error::NotFound {
                let name = folder.items[i].name.clone();
                folder.add_problem(name, err.text(), true);
            }
        }
        for problem in std::mem::take(&mut folder.problems) {
            self.keep_last_version(folder, &problem, skipped);
        }
    }

    fn keep_last_version(
        &self,
        folder: &mut Folder,
        problem: &Problem,
        skipped: &mut Vec<Skipped>,
    ) {
        let path = join(&folder.path, &problem.name);
        let kept = self
            .previous
            .filter(|_| problem.keep && self.save)
            .and_then(|previous| self.store.find_entry(&previous.root, &path));
        skipped.push(Skipped {
            kept: kept.is_some(),
            ..Skipped::new(path, problem.reason)
        });
        if let Some(entry) = kept {
            let mut item = Item::new(entry.name, entry.kind, Stat::default());
            item.hash = entry.hash;
            item.size = entry.size;
            item.known = true;
            item.kept = true;
            folder.items.push(item);
            folder.kept = true;
        }
        folder.unchanged = false;
    }

    /// Adds one path that was asked for by name, even if it is ignored.
    fn add_path(
        &self,
        mut folder: &mut Folder,
        path: &str,
    ) -> std::result::Result<(), &'static str> {
        let mut rest = path;
        while !rest.is_empty() {
            let (name, after) = rest.split_once('/').unwrap_or((rest, ""));
            rest = after;
            if self.is_never_saved(&folder.path, name) {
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
            let stat = fs::lstat(&join(&self.store.workspace, &here)).map_err(fs::Error::text)?;
            folder.unchanged = false;
            if !stat.is_dir() {
                if !rest.is_empty() {
                    return Err("is inside a link or file");
                }
                let item = self.new_item(folder, name.into(), stat, 0);
                folder.items.extend(item);
                return Ok(());
            }
            let item = Item::new(name.into(), Kind::Dir, Stat::default());
            let child = if rest.is_empty() {
                self.folder(here, folder.rules.clone(), None)
            } else {
                let mut child = Folder::new(here, folder.rules.clone());
                child.err = self.read_rules(&mut child).err();
                child
            };
            folder.items.push(item);
            let item = folder.items.last_mut().expect("it was just added");
            folder = item.child.insert(Box::new(child));
        }
        Ok(())
    }

    fn hash_files(&self, root: &mut Folder, skipped: &mut Vec<Skipped>) {
        fn collect<'a>(
            scanner: &Scanner,
            folder: &'a mut Folder,
            work: &mut Vec<(&'a str, &'a mut Item)>,
        ) {
            let live = !scanner.save || scanner.manifest_live;
            for item in &mut folder.items {
                if item.gone {
                    continue;
                }
                if item.kind == Kind::Dir {
                    if let Some(child) = &mut item.child {
                        collect(scanner, child, work);
                    }
                } else if !(folder.unchanged && live)
                    && !(item.known && (live || scanner.store.objects.has(&item.hash)))
                {
                    work.push((&folder.path, item));
                }
            }
        }
        let mut work = Vec::new();
        collect(self, root, &mut work);
        let failed: Vec<(String, CompactString, fs::Error)> = work
            .par_iter_mut()
            .with_max_len(1)
            .filter_map(|(folder, item)| {
                let err = self.hash_file(folder, item).err()?;
                item.gone = true;
                Some((folder.to_string(), item.name.clone(), err))
            })
            .collect();
        for (path, name, err) in failed {
            let folder = root.inside(&path);
            let problem = Problem {
                name,
                reason: err.text(),
                keep: true,
            };
            self.keep_last_version(folder, &problem, skipped);
        }
    }

    fn put(&self, data: &[u8]) -> Hash {
        if self.save {
            self.store.objects.put(data)
        } else {
            sha256(data)
        }
    }

    fn hash_file(&self, folder: &str, item: &mut Item) -> fs::Result<()> {
        let path = join(&join(&self.store.workspace, folder), &item.name);
        if item.kind == Kind::Link {
            match fs::read_link(&path) {
                Ok(target) => {
                    item.hash = self.put(&target);
                    item.size = target.len() as i64;
                    item.settled = true;
                }
                Err(fs::Error::NotFound) => item.gone = true,
                Err(err) => return Err(err),
            }
            return Ok(());
        }
        CONTENT.with_borrow_mut(|data| {
            for attempt in 0..3 {
                let stat = match fs::read_into(&path, data) {
                    Ok(stat) => stat,
                    Err(fs::Error::NotFound) => {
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
                folder.kept |= child.kept;
                item.hash = child.hash;
                item.gone = child.hash == NO_HASH;
            } else if item.kind == Kind::Dir {
                let _ = self
                    .store
                    .each_file(&item.hash, "", &mut |_, entry| count(entry.size));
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
            .map(|item| TreeEntry {
                name: item.name.clone(),
                kind: item.kind,
                hash: item.hash,
                size: item.size,
            })
            .collect();
        folder.hash = if entries.is_empty() && !is_root {
            NO_HASH
        } else if self.save {
            self.store.objects.put_listing(&tree::encode(&entries))
        } else {
            sha256(&tree::encode(&entries))
        };
    }
}

impl Folder {
    fn new(path: String, rules: Arc<Rules>) -> Folder {
        Folder {
            path,
            hash: NO_HASH,
            rules,
            items: Vec::new(),
            unchanged: false,
            kept: false,
            is_worktree: false,
            err: None,
            problems: Vec::new(),
        }
    }

    fn add_problem(&mut self, name: CompactString, reason: &'static str, keep: bool) {
        self.problems.push(Problem { name, reason, keep });
    }

    fn worktrees(&self) -> Vec<String> {
        if self.is_worktree {
            return vec![self.path.clone()];
        }
        let children = self.items.iter().filter_map(|item| item.child.as_ref());
        children.flat_map(|child| child.worktrees()).collect()
    }

    /// Whether the scan found a file there.
    pub fn has(&self, path: &str) -> bool {
        let (name, rest) = path.split_once('/').unwrap_or((path, ""));
        let mut items = self.items.iter().filter(|item| !item.gone);
        items.any(|item| {
            item.name == name
                && match &item.child {
                    Some(child) => !rest.is_empty() && child.has(rest),
                    None => rest.is_empty(),
                }
        })
    }

    /// The folder at path, which must be one that was scanned.
    fn inside(&mut self, path: &str) -> &mut Folder {
        let mut folder = self;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            let child = folder
                .items
                .iter_mut()
                .find_map(|item| item.child.as_deref_mut().filter(|_| item.name == part));
            folder = child.expect("the folder was scanned");
        }
        folder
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
            kept: false,
            child: None,
        }
    }

    /// Whether the workspace has it, and it could be read.
    pub fn is_there(&self) -> bool {
        !self.gone && !self.kept
    }
}
