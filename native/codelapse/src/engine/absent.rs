//! Tells what it means that a file is not in a snapshot. Only sometimes does
//! that say that the file was not there.

use super::ignore::Rules;
use super::rule_files::RuleFiles;
use super::{Snapshot, Store};
use crate::path::{base_name, is_under, join, parent};
use anyhow::Result;
use hashbrown::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    /// There was no such file.
    Gone,
    /// The snapshot says that it could not save it, or is not about it.
    NotSaved,
    /// It was never meant to be saved. A .env file is the usual case.
    Ignored,
    /// The older version, which made the snapshot, may have left it out.
    MaybeLeftOut,
}

pub struct Absences<'a> {
    store: &'a Store,
    snapshot: &'a Snapshot,
    /// The rules that held for all of the snapshot.
    top: Arc<Rules>,
    use_gitignore: bool,
    /// The rules in the snapshot for each folder.
    rules: HashMap<String, Arc<Rules>>,
    /// Every file in a snapshot of the older version, once it is needed.
    old_paths: Option<HashSet<String>>,
}

impl<'a> Absences<'a> {
    pub fn new(store: &'a Store, snapshot: &'a Snapshot) -> Result<Absences<'a>> {
        let rule_files = match snapshot.rules() {
            Some(hash) => RuleFiles::decode(&store.objects.get(&hash)?)?,
            None => RuleFiles::default(),
        };
        let top = rule_files.on_built_in(store.case_insensitive);
        Ok(Absences {
            store,
            snapshot,
            top,
            use_gitignore: !rule_files.replace_git,
            rules: HashMap::new(),
            old_paths: None,
        })
    }

    /// For a path that is not in the snapshot.
    pub fn reason(&mut self, path: &str) -> Result<Reason> {
        let mut skipped = self.snapshot.skipped.iter();
        if !self.snapshot.covers(path) || skipped.any(|skipped| is_under(path, &skipped.path)) {
            return Ok(Reason::NotSaved);
        }
        // Earlier versions left out every name like this, so also those that
        // are saved now. No snapshot says which version made it.
        let was_built_in = path.split('/').any(|name| name.contains(".backup-"));
        if was_built_in || self.is_ignored(path) {
            return Ok(Reason::Ignored);
        }
        if self.snapshot.imported {
            let old_paths = match self.old_paths.take() {
                Some(paths) => paths,
                None => paths_in_old_snapshots(self.store)?,
            };
            if !self.old_paths.insert(old_paths).contains(path) {
                return Ok(Reason::MaybeLeftOut);
            }
        }
        Ok(Reason::Gone)
    }

    /// Whether the rules of that time left this path out.
    fn is_ignored(&mut self, path: &str) -> bool {
        let mut ends = path.match_indices('/').map(|(i, _)| i).chain([path.len()]);
        ends.any(|end| {
            let (folder, name) = (parent(&path[..end]), base_name(&path[..end]));
            self.rules_for(folder)
                .ignores(folder, name, end < path.len())
        })
    }

    fn rules_for(&mut self, folder: &str) -> Arc<Rules> {
        if let Some(rules) = self.rules.get(folder) {
            return rules.clone();
        }
        let mut rules = if folder.is_empty() {
            self.top.clone()
        } else {
            self.rules_for(parent(folder))
        };
        let entry = self
            .store
            .find_entry(&self.snapshot.root, &join(folder, ".gitignore"))
            .filter(|entry| self.use_gitignore && entry.kind.is_regular());
        if let Some(Ok(text)) = entry.map(|entry| self.store.objects.get(&entry.hash)) {
            rules = rules.with(folder, &text);
        }
        self.rules.insert(folder.to_owned(), rules.clone());
        rules
    }
}

/// An old snapshot did not say which files it left out. A file that another
/// old snapshot has is one it could save, so there its absence means something.
fn paths_in_old_snapshots(store: &Store) -> Result<HashSet<String>> {
    let mut seen = HashSet::new();
    let mut paths = HashSet::new();
    for snapshot in store.snapshots() {
        if snapshot.imported && seen.insert(snapshot.root) {
            store.each_file(&snapshot.root, "", &mut |path, _| {
                paths.insert(path);
            })?;
        }
    }
    Ok(paths)
}
