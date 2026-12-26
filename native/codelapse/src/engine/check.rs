//! Finds damage before it is needed.

use super::objects::Hash;
use super::{Snapshot, Store};
use crate::util::start_threads;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::fmt;

pub struct BrokenFile {
    pub snapshot: String,
    /// Empty when a folder or the ignore rules cannot be read.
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
    let mut has_bad_folder = false;
    let roots = snapshots.iter().flat_map(|snapshot| snapshot.roots());
    let found = store.all_under(roots, |_| {
        has_bad_folder = true;
        Ok(())
    });
    let mut files = found.map_or_else(|_| Default::default(), |(_, files)| files);
    files.extend(snapshots.iter().filter_map(|snapshot| snapshot.rules()));
    let files: Vec<Hash> = files.into_iter().collect();
    start_threads();
    let bad: BTreeMap<Hash, String> = files
        .par_iter()
        .map_init(Vec::new, |data, hash| {
            let err = store.objects.get_into(hash, data).err()?;
            Some((*hash, format!("{err:#}")))
        })
        .flatten_iter()
        .collect();
    if bad.is_empty() && !has_bad_folder {
        return Vec::new();
    }
    // Only now is it worth finding out where each content is used.
    let broken = snapshots
        .iter()
        .flat_map(|snapshot| broken_in(store, snapshot, &bad));
    broken.collect()
}

fn broken_in(store: &Store, snapshot: &Snapshot, bad: &BTreeMap<Hash, String>) -> Vec<BrokenFile> {
    let mut broken = Vec::new();
    if let Some(hash) = snapshot.rules()
        && let Some(reason) = bad.get(&hash)
    {
        broken.push(BrokenFile {
            snapshot: snapshot.id.clone(),
            path: String::new(),
            reason: format!("the ignore rules: {reason}"),
            missing: !store.objects.is_stored(&hash),
        });
    }
    for root in snapshot.roots() {
        let read = store.each_file(&root, "", &mut |path, entry| {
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
    }
    broken.sort_by(|a, b| a.path.cmp(&b.path));
    // What a step left behind is in the snapshot itself as well.
    broken.dedup_by(|a, b| a.path == b.path && a.reason == b.reason);
    broken
}
