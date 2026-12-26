//! What happened to one file from snapshot to snapshot.

use super::{Hash, Snapshot, Store, TreeEntry};
use crate::diff;
use crate::util::start_threads;
use rayon::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Added,
    Modified,
    Deleted,
    Unchanged,
}

impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Modified => "modified",
            Status::Deleted => "deleted",
            Status::Unchanged => "unchanged",
        }
    }
}

/// A file in a snapshot, next to what it was in the full one before.
pub struct Version {
    pub status: Status,
    pub file: Option<TreeEntry>,
    pub before: Option<TreeEntry>,
}

impl Version {
    /// Nothing when the snapshot does not say anything about the file.
    fn new(
        path: &str,
        snapshot: &Snapshot,
        file: Option<TreeEntry>,
        before: Option<TreeEntry>,
    ) -> Option<Version> {
        let status = match (&file, &before) {
            (None, None) => return None,
            (None, Some(_)) if !snapshot.covers(path) => return None,
            (None, Some(_)) => Status::Deleted,
            (Some(_), None) => Status::Added,
            (Some(file), Some(before))
                if file.hash == before.hash && file.kind.same(before.kind, snapshot.imported) =>
            {
                Status::Unchanged
            }
            _ => Status::Modified,
        };
        Some(Version {
            status,
            file,
            before,
        })
    }

    /// The content before and after, if there are both.
    pub fn change(&self) -> Option<(Hash, Hash)> {
        let (before, file) = (self.before.as_ref()?, self.file.as_ref()?);
        (before.hash != file.hash).then_some((before.hash, file.hash))
    }
}

/// Every snapshot that says something about the file, oldest first.
pub fn versions<'a>(store: &'a Store, path: &str) -> Vec<(&'a Snapshot, Version)> {
    let mut before = None;
    let mut versions = Vec::new();
    for snapshot in store.snapshots() {
        let file = store.find_file(&snapshot.root, path);
        if let Some(version) = Version::new(path, snapshot, file.clone(), before.clone()) {
            versions.push((snapshot, version));
        }
        if !snapshot.is_selective {
            before = file;
        }
    }
    versions
}

pub fn version_in(store: &Store, snapshot: &Snapshot, path: &str) -> Option<Version> {
    let before = store.full_snapshot_before(snapshot);
    Version::new(
        path,
        snapshot,
        store.find_file(&snapshot.root, path),
        before.and_then(|before| store.find_file(&before.root, path)),
    )
}

#[derive(Clone, Copy, Debug)]
pub struct LineCounts {
    pub added: usize,
    pub removed: usize,
}

/// Lines added and removed in each of these changes, for content that is text.
pub fn count_lines(store: &Store, changes: Vec<Option<(Hash, Hash)>>) -> Vec<Option<LineCounts>> {
    start_threads();
    let count = |change: Option<(Hash, Hash)>| {
        let (old, new) = change?;
        let old = store.objects.get(&old).ok()?;
        let new = store.objects.get(&new).ok()?;
        count_between(&old, &new)
    };
    changes.into_par_iter().map(count).collect()
}

pub fn count_between(old: &[u8], new: &[u8]) -> Option<LineCounts> {
    let (added, removed) = diff::count(diff::as_text(old)?, diff::as_text(new)?);
    Some(LineCounts { added, removed })
}
