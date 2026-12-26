//! Moves snapshots made by older versions into the store. They are folders next
//! to it, .snapshots/snapshot-*/snapshot.json, in which a file is given in
//! full, as a difference from an earlier snapshot, or as "the same as in" one.
//!
//! Every record is read once, oldest first. By then the files of the snapshots
//! it builds on are known by hash, so "the same" is a lookup and a difference
//! is applied once, however long the chain behind it is. The old folders are
//! never changed. store/imported names the ones that are done with, so opening
//! the store costs one directory listing from then on.

mod patch;
mod record;

use super::objects::NO_HASH;
use super::snapshot::Current;
use super::tree::{self, FileMap};
use super::{Hash, Kind, Skipped, Snapshot, Store, TreeEntry};
use crate::fs;
use crate::json;
use crate::path::join;
use crate::util::{start_threads, warn};
use anyhow::{Context, Result};
use hashbrown::{HashMap, HashSet};
use rayon::prelude::*;
use record::{Content, Entry, Record, State, file_state, is_id};
use serde_json::Value;
use std::sync::Arc;

const QUARANTINE: &str = "quarantine/";

/// What a snapshot that others build on holds.
#[derive(Default)]
pub struct OldFiles {
    files: FileMap,
    /// What the older version read where that is something else: a few texts it
    /// got wrong, and the last content of files that were deleted. Whatever
    /// builds on this snapshot builds on what was read.
    misread: FileMap,
}

/// Old snapshots that are not in the store yet. Without any old ones this is a
/// single listing of the snapshot folder.
pub fn find_new(store: &Store) -> Vec<Record> {
    let dir = store.outer_dir();
    let done = std::cell::LazyCell::new(|| read_imported(store));
    let is_new = |name: &str| match done.get(name).map(String::as_str) {
        None => true,
        Some("") => false,
        // Damaged when last seen. Look again only if it was repaired.
        Some(state) => {
            fs::lstat(&record::path(dir, name)).is_ok_and(|stat| state != file_state(&stat))
        }
    };
    let mut found = Vec::new();
    for entry in fs::list(dir).unwrap_or_default() {
        let (Ok(name), Ok(true)) = (entry.name, entry.stat.map(|stat| stat.is_dir())) else {
            continue;
        };
        if name == "quarantine" {
            // Older versions moved records here that they could not read, also
            // for being larger than 10 MB.
            let moved = fs::list(&join(dir, &name)).unwrap_or_default();
            for item in moved.into_iter().filter_map(|item| item.name.ok()) {
                let name = format!("{QUARANTINE}{item}");
                if is_id(&item) && item.starts_with("snapshot") && is_new(&name) {
                    found.push(Record::new(dir, name));
                }
            }
        } else if name.starts_with("snapshot-") && is_id(&name) && is_new(&name) {
            found.push(Record::new(dir, name.into()));
        }
    }
    found
}

/// What need not be looked at again, and for damaged records the state of the
/// file.
fn read_imported(store: &Store) -> HashMap<String, String> {
    fs::read_text(&store.path("imported"))
        .lines()
        .map(|line| line.split_once('\t').unwrap_or((line, "")))
        .map(|(name, state)| (name.to_owned(), state.to_owned()))
        .collect()
}

struct Import<'a> {
    store: &'a Store,
    dir: &'a str,
    /// By the ID of the snapshot.
    records: HashMap<String, Record>,
}

pub fn import(store: &mut Store, found: Vec<Record>) -> Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    start_threads();
    let dir = store.outer_dir().to_owned();
    let mut import = Import {
        store,
        dir: &dir,
        records: HashMap::new(),
    };
    let mut finished = Vec::new();
    let mut order = Vec::new();
    // The records in quarantine do not say whose they are until they are read.
    let (moved, listed): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|record| record.name.starts_with(QUARANTINE));
    for mut record in listed.into_iter().chain(moved) {
        let id = if record.name.starts_with(QUARANTINE) {
            record.read();
            record.content().map(|content| content.snapshot.id.clone())
        } else {
            Some(record.name.clone())
        };
        match id {
            Some(id)
                if import.store.snapshot(&id).is_none() && !import.records.contains_key(&id) =>
            {
                order.push(id.clone());
                import.records.insert(id, record);
            }
            _ => finished.push(record),
        }
    }
    let index = json::parse(&fs::read_text(&join(&dir, "index.json"))).unwrap_or_default();
    let order = import.sort(order, &index);

    const AHEAD: usize = 8;
    let mut sequence = import.store.next_sequence();
    let mut snapshots = Vec::new();
    for ids in order.chunks(AHEAD) {
        let mut chunk: Vec<_> = ids
            .iter()
            .filter_map(|id| import.records.remove_entry(id))
            .collect();
        chunk
            .par_iter_mut()
            .with_max_len(1)
            .for_each(|(_, record)| record.read());
        import.records.extend(chunk);
        for id in ids {
            import.resolve(id);
            import.store.objects.check()?;
            let record = import.records.get_mut(id).expect("it was put back");
            if let State::Ready { snapshot, files } = &mut record.state
                && let Some(mut snapshot) = snapshot.take()
            {
                snapshot.sequence = sequence;
                sequence += 1;
                snapshot.file_count = files.files.len();
                snapshot.total_bytes = files.files.values().map(|file| file.size).sum();
                snapshot.root = put_files(import.store, &files.files);
                snapshots.push(*snapshot);
            }
        }
    }
    let mut records = import.records;
    finished.extend(order.iter().filter_map(|id| records.remove(id)));

    store.objects.finish()?;
    let count = snapshots.len();
    for snapshot in snapshots {
        store.save_record(snapshot)?;
    }
    if store.current().id.is_empty()
        && let Some(snapshot) = store.snapshot(old_current(&index))
    {
        store.set_current(Current::from(snapshot))?;
    }
    note_imported(store, &finished)?;
    if count > 0 {
        warn(format!(
            "Moved {count} snapshots made by an older version into the new store. The old files were not changed."
        ));
    }
    Ok(())
}

/// Remembers what need not be looked at again. A snapshot that is deleted later
/// stays in the list, so it does not come back.
fn note_imported(store: &Store, finished: &[Record]) -> Result<()> {
    let again: HashSet<&str> = finished.iter().map(|record| &*record.name).collect();
    let mut list = String::new();
    let mut add = |name: &str, state: &str| {
        let tab = if state.is_empty() { "" } else { "\t" };
        list.extend([name, tab, state, "\n"]);
    };
    let mut old: Vec<_> = read_imported(store).into_iter().collect();
    old.sort_unstable();
    for (name, state) in old.iter().filter(|(name, _)| !again.contains(&**name)) {
        add(name, state);
    }
    for record in finished {
        let name = &record.name;
        match &record.state {
            State::Unreadable(reason) => warn(format!(
                "Warning: the old snapshot {name} could not be read and will be tried again: {reason}"
            )),
            State::Damaged(reason) => {
                warn(format!(
                    "Warning: the old snapshot {name} is damaged and was left out: {reason}"
                ));
                add(name, &file_state(&record.stat));
            }
            _ => add(name, ""),
        }
    }
    store
        .write_safely("imported", list.as_bytes())
        .with_context(|| format!("Cannot write {}", store.path("imported")))
}

/// The extension names the current snapshot, with null for "none". The CLI only
/// kept a position in the list.
fn old_current(index: &Value) -> &str {
    if index.get("activeSnapshotId").is_some() {
        return json::text(index, "activeSnapshotId");
    }
    let at = index.get("currentIndex").and_then(Value::as_u64);
    at.and_then(|at| json::list(index, "snapshots").get(at as usize))
        .map_or("", |item| json::text(item, "id"))
}

impl Import<'_> {
    /// The order of the old index, which is the order of creation. Snapshots
    /// that are missing from it go where their time puts them.
    fn sort(&self, ids: Vec<String>, index: &Value) -> Vec<String> {
        let list = json::list(index, "snapshots");
        let places: HashMap<&str, usize> = list
            .iter()
            .enumerate()
            .map(|(i, item)| (json::text(item, "id"), i))
            .collect();
        let time_of = |id: &str| {
            let known = self.records[id]
                .content()
                .map(|content| content.snapshot.timestamp);
            let listed = || {
                places
                    .get(id)
                    .map(|&i| record::number(&list[i], "timestamp"))
            };
            // snapshot-<time>-<random>
            let named = || {
                id.strip_prefix("snapshot-")?
                    .split('-')
                    .next()?
                    .parse()
                    .ok()
            };
            let is_known = |time: &i64| *time != 0;
            known
                .filter(is_known)
                .or_else(|| listed().filter(is_known))
                .or_else(named)
                .unwrap_or(0)
        };
        let (mut listed, mut others): (Vec<_>, Vec<_>) = ids
            .into_iter()
            .map(|id| (time_of(&id), id))
            .partition(|(_, id)| places.contains_key(&**id));
        listed.sort_by_key(|(_, id)| places[&**id]);
        others.sort();
        let mut others = others.into_iter().peekable();
        let mut order = Vec::new();
        for (time, id) in listed {
            while let Some((_, other)) = others.next_if(|(other, _)| *other < time) {
                order.push(other);
            }
            order.push(id);
        }
        order.extend(others.map(|(_, id)| id));
        order
    }

    /// The files of a snapshot that others build on, which may be in the store,
    /// about to be moved, or moved once and deleted since.
    fn files_of(&mut self, id: &str) -> Arc<OldFiles> {
        if !self.records.contains_key(id) {
            let stored = self.store.snapshot(id).filter(|snapshot| !snapshot.misread);
            if let Some(snapshot) = stored {
                return Arc::new(OldFiles {
                    files: self.store.flatten(&snapshot.root).unwrap_or_default(),
                    misread: FileMap::new(),
                });
            }
            if !is_id(id) {
                return Arc::default();
            }
            self.records
                .insert(id.to_owned(), Record::new(self.dir, id.to_owned()));
        }
        self.resolve(id);
        match &self.records[id].state {
            State::Ready { files, .. } => files.clone(),
            _ => Arc::default(),
        }
    }

    /// Puts the files of a record in the store.
    fn resolve(&mut self, id: &str) {
        let Some(record) = self.records.get_mut(id) else {
            return;
        };
        record.read();
        if record.content().is_none() {
            return;
        }
        // A snapshot that builds on itself finds no files while it is Working.
        let State::Read(content) = std::mem::replace(&mut record.state, State::Working) else {
            return;
        };
        let Content {
            mut snapshot,
            mut entries,
        } = *content;
        let mut bases = HashMap::new();
        for entry in entries.iter().filter(|entry| entry.needs_base()) {
            if !bases.contains_key(&entry.base) {
                bases.insert(entry.base.clone(), self.files_of(&entry.base));
            }
        }
        let store = self.store;
        entries
            .par_iter_mut()
            .for_each(|entry| entry.put(store, bases.get(&entry.base).map(|files| &**files)));

        let mut files = OldFiles::default();
        for entry in entries {
            match entry.problem {
                Some(_) if entry.deleted => {}
                Some(reason) => snapshot.skipped.push(Skipped::new(entry.path, reason)),
                None if entry.deleted => {
                    files.misread.insert(entry.path, entry.file);
                }
                None => {
                    if let Some(misread) = entry.misread {
                        files.misread.insert(entry.path.clone(), misread);
                    }
                    files.files.insert(entry.path, entry.file);
                }
            }
        }
        snapshot.misread = !files.misread.is_empty();
        let record = self
            .records
            .get_mut(id)
            .expect("records are never removed here");
        record.state = State::Ready {
            snapshot: Some(Box::new(snapshot)),
            files: Arc::new(files),
        };
    }
}

fn file(hash: Hash, size: usize) -> TreeEntry {
    TreeEntry {
        kind: Kind::File,
        hash,
        size: size as i64,
        ..TreeEntry::default()
    }
}

impl Entry {
    fn put(&mut self, store: &Store, base: Option<&OldFiles>) {
        if self.problem.is_some() {
            return;
        }
        if let Some(content) = &self.content {
            self.file = file(store.objects.put(content.as_bytes()), content.len());
            return;
        }
        let known = base.and_then(|base| {
            base.misread
                .get(&self.path)
                .or_else(|| base.files.get(&self.path))
        });
        let Some(known) = known else {
            self.problem = Some("the older snapshot it builds on is missing");
            return;
        };
        self.file = known.clone();
        if !self.diff.is_empty()
            && let Err(problem) = self.apply_diff(store)
        {
            self.problem = Some(problem);
        }
    }

    fn apply_diff(&mut self, store: &Store) -> Result<(), &'static str> {
        let old = store.objects.get(&self.file.hash);
        let old = old.ok().and_then(|data| String::from_utf8(data).ok());
        let old = old.ok_or("the older snapshot it builds on is damaged")?;
        let right = patch::apply(&old, &self.diff);
        let as_before = if right.is_none() || patch::may_be_misread(&old, &self.diff) {
            patch::apply_as_before(&old, &self.diff)
        } else {
            None
        };
        if let (Some(right), Some(before)) = (&right, &as_before)
            && right != before
        {
            self.misread = Some(file(store.objects.put(before.as_bytes()), before.len()));
        }
        let text = right
            .or(as_before)
            .ok_or("its stored difference does not fit")?;
        self.file = file(store.objects.put(text.as_bytes()), text.len());
        Ok(())
    }
}

/// Builds the folder listings and returns the hash of the top one.
fn put_files(store: &Store, files: &FileMap) -> Hash {
    #[derive(Default)]
    struct Node {
        files: Vec<TreeEntry>,
        folders: HashMap<String, Node>,
    }
    fn put(store: &Store, node: Node) -> Hash {
        let folders = node.folders.into_iter().map(|(name, folder)| TreeEntry {
            name: name.into(),
            kind: Kind::Dir,
            hash: put(store, folder),
            size: 0,
        });
        let mut entries = node.files;
        entries.extend(folders);
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        store.objects.put_listing(&tree::encode(&entries))
    }
    let mut root = Node::default();
    for (path, file) in files {
        let mut parts = path.split('/');
        let name = parts.next_back().unwrap_or_default();
        let node = parts.fold(&mut root, |node, part| {
            node.folders.entry_ref(part).or_default()
        });
        debug_assert!(file.hash != NO_HASH);
        node.files.push(TreeEntry {
            name: name.into(),
            ..file.clone()
        });
    }
    put(store, root)
}

impl Snapshot {
    /// The details of an old snapshot, without its files.
    fn from_old(value: &Value, id: &str) -> Snapshot {
        let list = |name| {
            json::list(value, name)
                .iter()
                .filter_map(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        let selected_files: Vec<_> = list("selectedFiles")
            .map(|path| path.replace('\\', "/"))
            .collect();
        let text = |name| json::text(value, name).to_owned();
        Snapshot {
            id: id.to_owned(),
            timestamp: record::number(value, "timestamp"),
            description: text("description"),
            git_branch: text("gitBranch"),
            git_commit_hash: text("gitCommitHash"),
            tags: list("tags").map(str::to_owned).collect(),
            notes: text("notes"),
            task_reference: text("taskReference"),
            is_favorite: json::is_true(value, "isFavorite"),
            // Selecting nothing meant everything.
            is_selective: json::is_true(value, "isSelective") && !selected_files.is_empty(),
            selected_files,
            imported: true,
            ..Snapshot::default()
        }
    }
}
