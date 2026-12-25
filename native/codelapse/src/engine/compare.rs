//! What differs between two snapshots.

use super::tree::FileMap;
use super::{Hash, Kind, NO_HASH, Snapshot, Store, TreeEntry};
use crate::path::join;
use anyhow::Result;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Paths are in order.
#[derive(Default)]
pub struct Comparison {
    pub added: Vec<String>,
    pub deleted: Vec<String>,
    pub modified: Vec<String>,
    pub identical: usize,
    pub from: FileMap,
    pub to: FileMap,
}

/// A selective snapshot says nothing about files outside its selection, so
/// only the files both sides cover are compared.
pub fn compare(store: &Store, a: &Snapshot, b: &Snapshot) -> Result<Comparison> {
    let mut result = Comparison {
        from: store.flatten(&a.root)?,
        to: store.flatten(&b.root)?,
        ..Comparison::default()
    };
    let imported = a.imported || b.imported;
    for (path, old) in result.from.iter().filter(|(path, _)| b.covers(path)) {
        match result.to.get(path) {
            None => result.deleted.push(path.clone()),
            Some(new) if new.hash == old.hash && new.kind.same(old.kind, imported) => {
                result.identical += 1;
            }
            Some(_) => result.modified.push(path.clone()),
        }
    }
    let new = result
        .to
        .keys()
        .filter(|path| !result.from.contains_key(*path));
    result.added = new.filter(|path| a.covers(path)).cloned().collect();
    Ok(result)
}

/// What changed since the full snapshot before this one. Without one,
/// everything is new.
pub fn changes(store: &Store, snapshot: &Snapshot) -> Result<Comparison> {
    if let Some(before) = store.full_snapshot_before(snapshot) {
        return compare(store, before, snapshot);
    }
    let to = store.flatten(&snapshot.root)?;
    Ok(Comparison {
        added: to.keys().cloned().collect(),
        to,
        ..Comparison::default()
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Difference {
    Added,
    Modified,
    Deleted,
}

/// Calls each(path, difference) for every file that differs between two
/// folders, and steps over folders that are equal. NO_HASH stands for a folder
/// that is not there.
fn each_difference(
    store: &Store,
    (old, new): (Hash, Hash),
    imported: bool,
    base: &str,
    each: &mut impl FnMut(String, Difference),
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let read = |hash: Hash| match hash {
        NO_HASH => Ok(Vec::new()),
        hash => store.read_tree(&hash),
    };
    let (old, new) = (read(old)?, read(new)?);
    let (mut old, mut new) = (old.iter().peekable(), new.iter().peekable());
    loop {
        // The entries with the next name, on one side or on both.
        let order = match (old.peek(), new.peek()) {
            (Some(old), Some(new)) => old.name.cmp(&new.name),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => return Ok(()),
        };
        let old = old.next_if(|_| order.is_le());
        let new = new.next_if(|_| order.is_ge());
        let name = &old.or(new).expect("one side has the name").name;
        let path = join(base, name);
        let folder = |entry: Option<&TreeEntry>| {
            entry
                .filter(|entry| entry.kind == Kind::Dir)
                .map_or(NO_HASH, |entry| entry.hash)
        };
        each_difference(store, (folder(old), folder(new)), imported, &path, each)?;
        let is_file = |entry: &&TreeEntry| entry.kind != Kind::Dir;
        match (old.filter(is_file), new.filter(is_file)) {
            (Some(old), Some(new)) if old.hash == new.hash && new.kind.same(old.kind, imported) => {
            }
            (Some(_), Some(_)) => each(path, Difference::Modified),
            (None, Some(_)) => each(path, Difference::Added),
            (Some(_), None) => each(path, Difference::Deleted),
            (None, None) => {}
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
}

/// How many files `changes` would name, without listing all the others.
pub fn count_changes(store: &Store, snapshot: &Snapshot) -> Result<Counts> {
    if snapshot.is_selective {
        let found = changes(store, snapshot)?;
        return Ok(Counts {
            added: found.added.len(),
            modified: found.modified.len(),
            deleted: found.deleted.len(),
        });
    }
    let before = store.full_snapshot_before(snapshot);
    let old = before.map_or(NO_HASH, |before| before.root);
    let imported = snapshot.imported || before.is_some_and(|before| before.imported);
    let mut counts = Counts::default();
    each_difference(
        store,
        (old, snapshot.root),
        imported,
        "",
        &mut |_, found| match found {
            Difference::Added => counts.added += 1,
            Difference::Modified => counts.modified += 1,
            Difference::Deleted => counts.deleted += 1,
        },
    )?;
    Ok(counts)
}

/// For every path, from which to which of some snapshots there was a file. The
/// snapshot that a file went away with is the last one.
pub type Spans = BTreeMap<String, Vec<(usize, usize)>>;

/// The snapshots must be full ones, oldest first. One that cannot be read counts
/// as equal to the one before it.
pub fn file_spans(store: &Store, snapshots: &[&Snapshot]) -> Spans {
    let mut spans = Spans::new();
    let mut before = NO_HASH;
    for (i, snapshot) in snapshots.iter().enumerate() {
        let mut found = Vec::new();
        let roots = (before, snapshot.root);
        let read = each_difference(store, roots, false, "", &mut |path, difference| {
            found.push((path, difference));
        });
        if read.is_err() {
            continue;
        }
        before = snapshot.root;
        for (path, difference) in found {
            match difference {
                Difference::Added => spans
                    .entry(path)
                    .or_default()
                    .push((i, snapshots.len() - 1)),
                Difference::Deleted => {
                    if let Some(last) = spans.get_mut(&path).and_then(|spans| spans.last_mut()) {
                        last.1 = i;
                    }
                }
                Difference::Modified => {}
            }
        }
    }
    spans
}
