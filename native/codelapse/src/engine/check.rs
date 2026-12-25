//! Finds damage before it is needed.

use super::objects::Hash;
use super::{Kind, Snapshot, Store};
use crate::util::start_threads;
use hashbrown::HashSet;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::fmt;

pub struct BrokenFile {
    pub snapshot: String,
    /// Empty when a folder cannot be read.
    pub path: String,
    pub reason: String,
    pub missing: bool,
}

impl fmt::Display for BrokenFile {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}: ", self.snapshot)?;
        if !self.path.is_empty() {
            write!(f, "{}: ", self.path)?;
        }
        f.write_str(&self.reason)
    }
}

/// Reads all content of these snapshots and checks it. What several of them
/// share is read once.
pub fn check<'a>(
    store: &Store,
    snapshots: impl IntoIterator<Item = &'a Snapshot>,
) -> Vec<BrokenFile> {
    let snapshots: Vec<_> = snapshots.into_iter().collect();
    let mut seen = Seen::default();
    for snapshot in &snapshots {
        seen.add_folder(store, &snapshot.root);
    }
    start_threads();
    let files: Vec<Hash> = seen.files.into_iter().collect();
    let bad: BTreeMap<Hash, String> = files
        .par_iter()
        .map_init(Vec::new, |data, hash| {
            let err = store.objects.get_into(hash, data).err()?;
            Some((*hash, format!("{err:#}")))
        })
        .flatten_iter()
        .collect();
    if bad.is_empty() && !seen.has_bad_folder {
        return Vec::new();
    }
    // Only now is it worth finding out where each content is used.
    let broken = snapshots
        .iter()
        .flat_map(|snapshot| broken_in(store, snapshot, &bad));
    broken.collect()
}

/// What the snapshots hold, each once.
#[derive(Default)]
struct Seen {
    folders: HashSet<Hash>,
    files: HashSet<Hash>,
    has_bad_folder: bool,
}

impl Seen {
    fn add_folder(&mut self, store: &Store, hash: &Hash) {
        if !self.folders.insert(*hash) {
            return;
        }
        let Ok(entries) = store.read_tree(hash) else {
            self.has_bad_folder = true;
            return;
        };
        for entry in entries {
            if entry.kind == Kind::Dir {
                self.add_folder(store, &entry.hash);
            } else {
                self.files.insert(entry.hash);
            }
        }
    }
}

fn broken_in(store: &Store, snapshot: &Snapshot, bad: &BTreeMap<Hash, String>) -> Vec<BrokenFile> {
    let mut broken = Vec::new();
    let read = store.each_file(&snapshot.root, "", &mut |path, entry| {
        if let Some(reason) = bad.get(&entry.hash) {
            broken.push(BrokenFile {
                snapshot: snapshot.id.clone(),
                path,
                reason: reason.clone(),
                missing: !store.objects.is_stored(&entry.hash),
            });
        }
    });
    if let Err(err) = read {
        broken.push(BrokenFile {
            snapshot: snapshot.id.clone(),
            path: String::new(),
            reason: format!("{err:#}"),
            missing: false,
        });
    }
    broken.sort_by(|a, b| a.path.cmp(&b.path));
    broken
}
