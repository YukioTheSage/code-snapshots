//! What differs between two snapshots.

use super::tree::FileMap;
use super::{Hash, Kind, NO_HASH, Snapshot, Store, TreeEntry};
use crate::path::join;
use crate::util::start_threads;
use anyhow::Result;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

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

/// The folders read for the last two comparisons. A long history is compared
/// step by step, and what was the new folder is then the old one.
struct Trees<'a> {
    store: &'a Store,
    now: HashMap<Hash, Rc<Vec<TreeEntry>>>,
    before: HashMap<Hash, Rc<Vec<TreeEntry>>>,
}

impl<'a> Trees<'a> {
    fn new(store: &'a Store) -> Trees<'a> {
        Trees {
            store,
            now: HashMap::new(),
            before: HashMap::new(),
        }
    }

    fn read(&mut self, hash: Hash) -> Result<Rc<Vec<TreeEntry>>> {
        if hash == NO_HASH {
            return Ok(Rc::default());
        }
        if let Some(known) = self.now.get(&hash) {
            return Ok(known.clone());
        }
        let tree = match self.before.remove(&hash) {
            Some(known) => known,
            None => Rc::new(self.store.read_tree(&hash)?),
        };
        self.now.insert(hash, tree.clone());
        Ok(tree)
    }

    fn next(&mut self) {
        self.before = std::mem::take(&mut self.now);
    }
}

/// Calls each(path, difference) for every file that differs between two
/// folders, and steps over folders that are equal. NO_HASH stands for a folder
/// that is not there.
fn each_difference(
    trees: &mut Trees,
    (old, new): (Hash, Hash),
    imported: bool,
    base: &str,
    each: &mut impl FnMut(String, Difference),
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let (old, new) = (trees.read(old)?, trees.read(new)?);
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
        each_difference(trees, (folder(old), folder(new)), imported, &path, each)?;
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

/// So many snapshots are compared in a row by one thread.
const STEPS: usize = 16;

#[derive(Clone, Copy, Default)]
pub struct Counts {
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
}

/// How many files `changes` would name for each snapshot, without listing all
/// the others.
pub fn count_changes(store: &Store, snapshots: &[&Snapshot]) -> Vec<Result<Counts>> {
    start_threads();
    let count = |part: &[&Snapshot]| {
        let mut trees = Trees::new(store);
        let count = |snapshot: &&Snapshot| {
            trees.next();
            count_one(&mut trees, snapshot)
        };
        part.iter().map(count).collect::<Vec<_>>()
    };
    snapshots.par_chunks(STEPS).flat_map_iter(count).collect()
}

fn count_one(trees: &mut Trees, snapshot: &Snapshot) -> Result<Counts> {
    let store = trees.store;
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
        trees,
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
    let roots: Vec<Hash> = snapshots.iter().map(|snapshot| snapshot.root).collect();
    let steps = steps(store, &roots).unwrap_or_else(|_| steps_past_damage(store, &roots));
    let mut spans = Spans::new();
    for (i, found) in steps.into_iter().enumerate() {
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

/// What was added or deleted with one snapshot.
type Step = Vec<(String, Difference)>;

fn step(trees: &mut Trees, before: Hash, root: Hash) -> Result<Step> {
    let mut found = Step::new();
    trees.next();
    each_difference(trees, (before, root), false, "", &mut |path, difference| {
        if difference != Difference::Modified {
            found.push((path, difference));
        }
    })?;
    Ok(found)
}

fn steps(store: &Store, roots: &[Hash]) -> Result<Vec<Step>> {
    start_threads();
    let part = |(number, part): (usize, &[Hash])| {
        let mut trees = Trees::new(store);
        let first = number * STEPS;
        let mut before = first.checked_sub(1).map_or(NO_HASH, |i| roots[i]);
        let step = |root: &Hash| {
            let old = std::mem::replace(&mut before, *root);
            step(&mut trees, old, *root)
        };
        part.iter().map(step).collect::<Vec<_>>()
    };
    let parts = roots.par_chunks(STEPS).enumerate();
    parts.flat_map_iter(part).collect()
}

fn steps_past_damage(store: &Store, roots: &[Hash]) -> Vec<Step> {
    let mut trees = Trees::new(store);
    let mut before = NO_HASH;
    let step = |root: &Hash| match step(&mut trees, before, *root) {
        Ok(found) => {
            before = *root;
            found
        }
        Err(_) => Step::new(),
    };
    roots.iter().map(step).collect()
}
