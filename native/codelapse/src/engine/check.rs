//! Finds damage before it is needed.

use super::objects::Hash;
use super::tree::FileMap;
use super::{Snapshot, Store};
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
    let mut broken = Vec::new();
    let mut trees = Vec::new();
    let mut hashes = HashSet::new();
    for snapshot in snapshots {
        let mut files = FileMap::new();
        let read = store.each_file(&snapshot.root, "", &mut |path, entry| {
            hashes.insert(entry.hash);
            files.insert(path, entry);
        });
        if let Err(err) = read {
            broken.push(BrokenFile {
                snapshot: snapshot.id.clone(),
                path: String::new(),
                reason: format!("{err:#}"),
                missing: false,
            });
        }
        trees.push((snapshot, files));
    }
    start_threads();
    let hashes: Vec<Hash> = hashes.into_iter().collect();
    let bad: BTreeMap<Hash, String> = hashes
        .par_iter()
        .map_init(Vec::new, |data, hash| {
            let err = store.objects.get_into(hash, data).err()?;
            Some((*hash, format!("{err:#}")))
        })
        .flatten_iter()
        .collect();
    for (snapshot, files) in trees {
        for (path, entry) in files {
            if let Some(reason) = bad.get(&entry.hash) {
                broken.push(BrokenFile {
                    snapshot: snapshot.id.clone(),
                    path,
                    reason: reason.clone(),
                    missing: !store.objects.is_stored(&entry.hash),
                });
            }
        }
    }
    broken
}
