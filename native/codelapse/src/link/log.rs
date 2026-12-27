//! What became of each file on this computer since it was linked.
//!
//! A merge needs to know what both sides had last. Here nobody sees both folders at the
//! same time, and files also get from one computer to the other by git or by hand. So
//! each computer notes the versions that a file went through, and also those of another
//! computer whose work it took over. What both have in their notes, they both had.
//!
//! What was taken over stops counting when that is undone, or when the project goes back
//! to before it. Otherwise the work of others would look as if it had been deleted here.
//! The versions made here in between hold that work too, so they are given up as well. If
//! another computer has one of them already, the notes say what it would have been without
//! that work.

use super::Link;
use super::common::{Base, merge_items};
use super::state::{
    Builds, Item, LARGEST, Listing, Maybe, NOW, Version, decode, encode, is_shared, item_of, key,
};
use crate::engine::compare::differing;
use crate::engine::objects::sha256;
use crate::engine::snapshot::{Current, Undo, as_hex};
use crate::engine::{Hash, Kind, NO_HASH, Store, TreeEntry, steps};
use crate::fs;
use crate::util::{now_ms, start_threads};
use anyhow::{Context, Result};
use hashbrown::HashSet;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const LOG: &str = "log";
const FILES: &str = "files";
/// So many versions of a file are kept.
const MOST: usize = 60;

/// A take: the snapshot that it made, and the sequence of that. If it changed nothing
/// here, it has no name.
type Take = (String, i64);

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
struct Entry {
    #[serde(flatten)]
    version: Version,
    /// The takes that this has something of.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    with: Vec<Take>,
    /// It was never here like this, but came with this take.
    #[serde(skip_serializing_if = "Option::is_none")]
    taken: Option<Take>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Log {
    /// The files that were looked at last, and the sequence of that snapshot.
    #[serde(with = "as_hex")]
    root: Hash,
    sequence: i64,
    /// The number of the newest version. Those that were there at first have 0.
    count: u64,
    /// Of the list of files that goes with this.
    #[serde(with = "as_hex")]
    list: Hash,
    /// Files that never changed since then are not in here.
    files: BTreeMap<String, Vec<Entry>>,
}

/// The files of this computer.
pub struct Own {
    log: Log,
    /// What others call this computer in their notes.
    by: String,
    pub list: Listing,
    current: Current,
    undone: HashSet<String>,
}

impl Own {
    /// Looks at all snapshots that are new since the last time.
    pub fn load(link: &Link, store: &Store) -> Result<Own> {
        let log: Log = link.read(LOG).unwrap_or_default();
        let list = fs::read(&link.path(FILES)).ok();
        let list = list.filter(|data| sha256(data) == log.list);
        let list = list.and_then(|data| decode(&data).ok());
        let current = store.current().clone();
        let undos = steps::undos_for_copies(store);
        let mut own = Own {
            current,
            undone: HashSet::new(),
            log,
            by: short(&link.settings.device),
            list: Listing::new(),
        };
        own.stand_at(store, &undos, i64::MAX);
        let Some(now) = store.last_full_snapshot() else {
            return Ok(own);
        };
        let before = (own.log.root, own.log.sequence);
        let is_first = own.log.root == NO_HASH;
        if is_first {
            own.list = read_list(store, now.root)?;
            (own.log.root, own.log.sequence) = (now.root, now.sequence);
        } else {
            own.list = match list {
                Some(list) => list,
                // It was not written whole, or is not of the same time as the log.
                None => read_list(store, own.log.root)?,
            };
            let new = store.snapshots().iter();
            let new = new.filter(|new| new.sequence > own.log.sequence && !new.is_selective);
            let new: Vec<_> = new.cloned().collect();
            for snapshot in new {
                // The files can have gone back to an older one before they were changed.
                let went_back = store.current().jumps.iter().filter(|jump| {
                    jump.files.is_empty()
                        && jump.at > own.log.sequence
                        && jump.at <= snapshot.sequence
                });
                let went_back: Vec<_> = went_back.map(|jump| (jump.at, jump.to)).collect();
                for (at, to) in went_back {
                    own.stand_at(store, &undos, at);
                    let mut all = store.snapshots().iter();
                    if let Some(old) = all.find(|old| old.sequence == to && !old.is_selective) {
                        own.follow(link, store, old.root, at - 1, snapshot.timestamp - 1)?;
                    }
                }
                own.stand_at(store, &undos, snapshot.sequence);
                own.follow(
                    link,
                    store,
                    snapshot.root,
                    snapshot.sequence,
                    snapshot.timestamp,
                )?;
            }
            own.stand_at(store, &undos, i64::MAX);
            if own.log.root != now.root {
                own.follow(link, store, now.root, own.log.sequence, now_ms())?;
            }
        }
        let has_new = own.renew(link);
        if has_new || (own.log.root, own.log.sequence) != before {
            own.save(link)?;
        }
        Ok(own)
    }

    /// What had been undone, and where the files had gone back, when this snapshot was made.
    fn stand_at(&mut self, store: &Store, undos: &[Undo], sequence: i64) {
        self.current = store.current().clone();
        self.current.jumps.retain(|jump| jump.at <= sequence);
        let undos = undos.iter().filter(|undo| undo.sequence <= sequence);
        let undos = undos.filter(|undo| self.current.builds_on(undo.sequence));
        self.undone = steps::still_undone(undos.cloned());
    }

    pub fn save(&mut self, link: &Link) -> Result<()> {
        let list = encode(&self.list);
        self.log.list = sha256(&list);
        link.write_soon(FILES, &list)?;
        // This has the numbers of versions that others get to know.
        link.write(LOG, &self.log)
    }

    fn follow(
        &mut self,
        link: &Link,
        store: &Store,
        root: Hash,
        sequence: i64,
        at: i64,
    ) -> Result<()> {
        if root != self.log.root {
            for (path, before, after) in changes(store, self.log.root, root, &self.list)? {
                if !is_shared(&path) {
                    continue;
                }
                // What was there before may be gone from the store later.
                if let Some(before) = &before {
                    let _ = read_item(Some(link), store, before);
                }
                let item = after.map(|after| read_item(Some(link), store, &after));
                self.changed(link, &path, item.transpose()?, at);
            }
        }
        self.log.root = root;
        self.log.sequence = sequence;
        Ok(())
    }

    /// The notes on a file. The last one that was made here is what it is now.
    fn entries(&mut self, path: &str) -> &mut Vec<Entry> {
        let first = Entry {
            version: self.first(path),
            ..Entry::default()
        };
        let entries = self.log.files.entry(path.to_owned());
        entries.or_insert_with(|| vec![first])
    }

    /// A file that never changed.
    fn first(&self, path: &str) -> Version {
        Version {
            item: self.list.get(path).copied(),
            until: NOW,
            by: self.by.clone(),
            ..Version::default()
        }
    }

    fn changed(&mut self, link: &Link, path: &str, item: Maybe, at: i64) {
        if key(&self.list.get(path).copied()) != key(&item) {
            self.add(link, path, item, at);
        }
        match item {
            Some(item) => self.list.insert(path.to_owned(), item),
            None => self.list.remove(path),
        };
    }

    /// Gives a new number to files that no longer have something of what was taken over.
    fn renew(&mut self, link: &Link) -> bool {
        let is_lost = |(path, entries): (&String, &Vec<Entry>)| {
            let last = entries.iter().rfind(|entry| entry.taken.is_none());
            last.is_some_and(|last| !self.counts(path, last))
                .then(|| path.clone())
        };
        let lost: Vec<String> = self.log.files.iter().filter_map(is_lost).collect();
        for path in &lost {
            self.add(link, path, self.list.get(path).copied(), now_ms());
        }
        !lost.is_empty()
    }

    fn counts(&self, path: &str, entry: &Entry) -> bool {
        let mut takes = entry.with.iter().chain(&entry.taken);
        takes.all(|(step, sequence)| {
            !self.undone.contains(step) && self.current.file_builds_on(path, *sequence, *sequence)
        })
    }

    /// Notes a new version of a file.
    fn add(&mut self, link: &Link, path: &str, item: Maybe, at: i64) {
        self.log.count += 1;
        let number = self.log.count;
        let mut entries = std::mem::take(self.entries(path));
        let last = entries.iter().rposition(|entry| entry.taken.is_none());
        let last = last.expect("there is always one");
        entries[last].version.until = at - 1;
        let before = entries[last].clone();

        let (mut kept, lost): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|entry| self.counts(path, entry));
        // Newer ones come later, and only they can be known to others by the same number.
        let mut without: Vec<Entry> = Vec::new();
        for mut entry in lost
            .iter()
            .rev()
            .filter(|entry| entry.taken.is_none())
            .cloned()
        {
            let mut known = kept.iter().chain(&without);
            if self.counts(path, &before) || known.any(|one| one.version.is_same(&entry.version)) {
                continue;
            }
            let base = Base::Known(before.version.item);
            let Some(item) = merge_items(link, base, &entry.version.item, &item) else {
                continue;
            };
            entry.version.item = item;
            entry.version.is_without = true;
            // It builds only on what still counts.
            let mut builds_on = Builds::new();
            kept.iter()
                .for_each(|entry| entry.version.add_to(&mut builds_on));
            entry.version.builds_on.retain(|by, number| {
                let last = builds_on.get(by).copied();
                *number = last.unwrap_or_default().min(*number);
                last.is_some()
            });
            entry.with.retain(|take| !self.is_lost(path, take));
            without.push(entry);
        }
        kept.extend(without.into_iter().rev());
        // They count again if the files go to where they had that work.
        let real = lost.into_iter().filter(|entry| !entry.version.is_without);
        let mut entries: Vec<Entry> = real.chain(kept).collect();

        let mut new = Entry {
            version: Version {
                item,
                until: NOW,
                by: self.by.clone(),
                number,
                ..Version::default()
            },
            ..Entry::default()
        };
        self.build(path, &entries, &mut new);
        entries.push(new);
        shorten(&mut entries);
        self.log.files.insert(path.to_owned(), entries);
    }

    /// Notes what a version builds on: all that counts of these.
    fn build(&self, path: &str, entries: &[Entry], new: &mut Entry) {
        for entry in entries.iter().filter(|entry| self.counts(path, entry)) {
            entry.version.add_to(&mut new.version.builds_on);
            for take in entry.with.iter().chain(&entry.taken) {
                if !take.0.is_empty() && !new.with.contains(take) {
                    new.with.push(take.clone());
                }
            }
        }
    }

    fn is_lost(&self, path: &str, take: &Take) -> bool {
        self.undone.contains(&take.0) || !self.current.file_builds_on(path, take.1, take.1)
    }

    /// What this file was, as far as it still counts. The one that it is now is last.
    /// ahead is how far the clock of the server is ahead of the one here.
    pub fn versions(&self, path: &str, ahead: i64) -> Vec<Version> {
        let Some(entries) = self.log.files.get(path) else {
            return vec![self.first(path)];
        };
        let counting = entries.iter().filter(|entry| self.counts(path, entry));
        let versions = counting.map(|entry| {
            let mut version = entry.version.clone();
            if version.until != NOW {
                version.until += ahead;
            }
            version
        });
        versions.collect()
    }

    /// The files that changed last.
    pub fn newest(&self, count: usize) -> Vec<&String> {
        let newest = |entries: &Vec<Entry>| {
            let own = entries.iter().filter(|entry| entry.taken.is_none());
            own.map(|entry| entry.version.number).max()
        };
        let mut files: Vec<_> = self
            .log
            .files
            .iter()
            .map(|(path, all)| (newest(all), path))
            .collect();
        files.sort_unstable_by(|a, b| b.cmp(a));
        files
            .into_iter()
            .take(count)
            .map(|(_, path)| path)
            .collect()
    }

    /// Notes that all of these versions are part of what the file is now.
    pub fn took(&mut self, path: &str, versions: &[Version], take: &Take, at: i64, ahead: i64) {
        let mut entries = std::mem::take(self.entries(path));
        let last = entries.iter().rposition(|entry| entry.taken.is_none());
        let mut now = entries.remove(last.expect("there is always one"));
        for version in versions {
            let mut known = entries.iter().filter(|entry| self.counts(path, entry));
            let is_known = known.any(|entry| entry.version.is_same(version));
            if version.by.is_empty()
                || version.is_without
                || is_known
                || version.is_same(&now.version)
            {
                continue;
            }
            entries.push(Entry {
                version: Version {
                    until: at.min(version.until.saturating_sub(ahead)),
                    ..version.clone()
                },
                with: Vec::new(),
                taken: Some(take.clone()),
            });
        }
        if !take.0.is_empty() {
            // It was made by this take, and nobody else knows it yet.
            self.build(path, &entries, &mut now);
            if !now.with.contains(take) {
                now.with.push(take.clone());
            }
        }
        entries.push(now);
        shorten(&mut entries);
        self.log.files.insert(path.to_owned(), entries);
    }

    /// The hashes of everything that may be asked for later.
    pub fn hashes(&self) -> impl Iterator<Item = Hash> {
        let entries = self.log.files.values().flatten();
        entries.filter_map(|entry| Some(entry.version.item?.hash))
    }

    /// Makes sure that the content of a file as it is now is at hand.
    pub fn keep_content(&self, link: &Link, store: &Store, path: &str) -> Result<()> {
        let Some(item) = self.list.get(path) else {
            return Ok(());
        };
        if item.size <= LARGEST && !link.has_blob(&item.hash) {
            let entry = store.find_file(&self.log.root, path);
            let entry = entry.with_context(|| format!("{path} is not in the snapshot"))?;
            read_item(Some(link), store, &entry)?;
        }
        Ok(())
    }
}

/// What a computer is called in the notes on files, where it stands very often.
pub fn short(device: &str) -> String {
    device.chars().take(12).collect()
}

/// Forgets the oldest.
fn shorten(entries: &mut Vec<Entry>) {
    let old = entries.len().saturating_sub(MOST);
    entries.drain(..old);
}

/// All files of a snapshot.
fn read_list(store: &Store, root: Hash) -> Result<Listing> {
    start_threads();
    let files = store.flatten(&root)?;
    let files = files.par_iter().filter(|(path, _)| is_shared(path));
    let list = files.map(|(path, entry)| Ok((path.clone(), read_item(None, store, entry)?)));
    list.collect()
}

type Change = (String, Option<TreeEntry>, Option<TreeEntry>);

/// What changed between two listings. If the first is gone from the store, as limits can
/// delete it, all files are compared with those that are known.
fn changes(store: &Store, old: Hash, new: Hash, known: &Listing) -> Result<Vec<Change>> {
    if store.objects.has(&old)
        && let Ok(changes) = differing(store, old, new)
    {
        return Ok(changes);
    }
    let now = store.flatten(&new)?;
    let gone = known.keys().filter(|path| !now.contains_key(*path));
    let mut all: Vec<Change> = gone.map(|path| (path.clone(), None, None)).collect();
    all.extend(
        now.into_iter()
            .map(|(path, entry)| (path, None, Some(entry))),
    );
    Ok(all)
}

/// A file of a snapshot as it is exchanged. With a link its content is kept there.
fn read_item(link: Option<&Link>, store: &Store, entry: &TreeEntry) -> Result<Item> {
    if entry.size > LARGEST {
        return Ok(Item {
            kind: entry.kind,
            hash: entry.hash,
            size: entry.size,
            crlf: false,
        });
    }
    let kind = if entry.kind == Kind::Dir {
        Kind::File
    } else {
        entry.kind
    };
    let (item, data) = item_of(kind, store.objects.get(&entry.hash)?);
    if let Some(link) = link {
        link.put_blob(&item.hash, &data)?;
    }
    Ok(item)
}
