//! What differs between two snapshots.

use super::tree::FileMap;
use super::{Snapshot, Store};
use anyhow::Result;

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
