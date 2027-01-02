//! Changes some files and leaves everything else in the workspace as it is.
//! `Files` tells what is there now and collects what is wanted instead, and
//! `write` carries that out like a restore: with a backup, a journal, and a
//! snapshot after it that can be undone as a step.

use super::objects::sha256;
use super::restore::{Found, Journal, Planner, carry_out, keep_unsaved_work, look_at};
use super::save::{self, Details};
use super::snapshot::Step;
use super::steps;
use super::tree::FileMap;
use super::{Config, Hash, Kind, Snapshot, Store, TreeEntry};
use crate::fs;
use crate::path::{is_under, join};
use crate::util::{crash_point, start_threads, warn};
use anyhow::{Context, Result, bail};
use hashbrown::HashMap;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// A file, or none.
pub type State = Option<TreeEntry>;

pub fn is_same(a: Option<&TreeEntry>, b: Option<&TreeEntry>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.kind == b.kind && a.hash == b.hash,
        _ => false,
    }
}

/// Why there is no telling what a file is like now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InTheWay {
    /// A folder above it is something else.
    Above,
    /// There is a folder at its path.
    Folder,
    Unreadable,
}

/// Files as they are, and as they are to be.
pub struct Files<'a> {
    pub store: &'a Store,
    /// Another store that has some of the content.
    other: Option<&'a Store>,
    /// What was looked at in advance. An error is looked at again.
    ahead: HashMap<String, Option<Found>>,
    found: BTreeMap<String, Option<Found>>,
    pub wanted: BTreeMap<String, State>,
    /// Text that no snapshot has.
    made: HashMap<Hash, Vec<u8>>,
}

impl<'a> Files<'a> {
    pub fn new(store: &'a Store, other: Option<&'a Store>) -> Files<'a> {
        Files {
            store,
            other,
            ahead: HashMap::new(),
            found: BTreeMap::new(),
            wanted: BTreeMap::new(),
            made: HashMap::new(),
        }
    }

    /// Reads files that now will be asked for, on several threads.
    pub fn look_ahead(&mut self, paths: &[&String]) {
        const WORTH_SHARING: usize = 8;
        if paths.len() < WORTH_SHARING {
            return;
        }
        start_threads();
        let look = |path: &&String| Some(((*path).clone(), look_at(self.store, path).ok()?));
        let found: Vec<_> = paths.par_iter().filter_map(look).collect();
        self.ahead = found.into_iter().collect();
    }

    /// What is at a path, as far as the changes collected so far go. known has the
    /// files that are being changed, as they were expected to be.
    pub fn now(&mut self, path: &str, known: &FileMap) -> std::result::Result<State, InTheWay> {
        if let Some(state) = self.wanted.get(path) {
            return Ok(state.clone());
        }
        // A folder can have become a file, or a link to somewhere else.
        for (end, _) in path.match_indices('/') {
            let folder = &path[..end];
            match fs::lstat(&join(&self.store.workspace, folder)) {
                Ok(stat) if stat.is_dir() => continue,
                Ok(_) if !known.contains_key(folder) => return Err(InTheWay::Above),
                Ok(_) | Err(fs::Error::NotFound) => {}
                Err(_) => return Err(InTheWay::Unreadable),
            }
            return Ok(self.remember(path, None));
        }
        // "readme" and "README" are one file here. It was renamed.
        let folded = path.to_lowercase();
        let is_renamed = self.store.case_insensitive
            && !known.contains_key(path)
            && known.keys().any(|other| other.to_lowercase() == folded);
        if is_renamed {
            return Ok(self.remember(path, None));
        }
        let found = match self.ahead.remove(path) {
            Some(found) => found,
            None => look_at(self.store, path).map_err(|_| InTheWay::Unreadable)?,
        };
        if found.is_some_and(|found| found.kind == Kind::Dir) {
            let has_known = known
                .keys()
                .any(|other| other != path && is_under(other, path));
            return if has_known || is_empty(&join(&self.store.workspace, path)) {
                Ok(self.remember(path, None))
            } else {
                Err(InTheWay::Folder)
            };
        }
        Ok(self.remember(path, found))
    }

    /// Whether there is to be a file where there is none now.
    pub fn is_new(&self, path: &str) -> bool {
        let is_there = self.found.get(path).is_some_and(Option::is_some);
        !is_there && matches!(self.wanted.get(path), Some(Some(_)))
    }

    pub fn is_as_wanted(&self, path: &str) -> bool {
        let found = self.found.get(path).copied().flatten().map(state_of);
        let wanted = self.wanted.get(path);
        wanted.is_some_and(|wanted| is_same(found.as_ref(), wanted.as_ref()))
    }

    fn remember(&mut self, path: &str, found: Option<Found>) -> State {
        self.found.insert(path.to_owned(), found);
        let state = found.map(state_of);
        self.wanted.insert(path.to_owned(), state.clone());
        state
    }

    pub fn content(&self, path: &str, hash: &Hash) -> Result<Vec<u8>> {
        if let Some(data) = self.made.get(hash) {
            return Ok(data.clone());
        }
        let mut stores = [Some(self.store), self.other].into_iter().flatten();
        if let Some(store) = stores.find(|store| store.objects.has(hash)) {
            return store.objects.get(hash);
        }
        let full = join(&self.store.workspace, path);
        let data = match fs::read(&full) {
            Err(fs::Error::IsLink) => fs::read_link(&full),
            other => other,
        };
        let data = data.with_context(|| format!("{path} cannot be read"))?;
        if sha256(&data) != *hash {
            bail!("Nothing was changed. {path} was edited in this moment. Try again.");
        }
        Ok(data)
    }

    /// Takes a content that no snapshot has. Returns its hash and size.
    pub fn make(&mut self, data: Vec<u8>) -> (Hash, i64) {
        let (hash, size) = (sha256(&data), data.len() as i64);
        self.made.insert(hash, data);
        (hash, size)
    }

    /// What is wanted and is not so yet.
    pub fn changes(&self) -> Changes {
        let mut changes = Changes::default();
        for (path, wanted) in &self.wanted {
            let now = self.found.get(path).copied().flatten();
            let state = now.map(state_of);
            if is_same(state.as_ref(), wanted.as_ref()) {
                continue;
            }
            let list = match (&state, wanted) {
                (None, _) => &mut changes.added,
                (_, None) => &mut changes.deleted,
                _ => &mut changes.modified,
            };
            list.push(path.clone());
            let named = |state: &TreeEntry| (path.clone(), state.clone());
            changes.old.extend(state.iter().map(named));
            changes.new.extend(wanted.iter().map(named));
            changes.all.push((path.clone(), now, wanted.clone()));
        }
        changes
    }

    /// Puts all that will be written in the store. The undo, if the writing is cut
    /// short, needs it too.
    pub fn store_contents(&self, changes: &Changes) -> Result<()> {
        start_threads();
        changes.new.par_iter().try_for_each(|(path, entry)| {
            if !self.store.objects.has(&entry.hash) {
                self.store.objects.put(&self.content(path, &entry.hash)?);
            }
            Ok(())
        })
    }
}

/// Whether there is nothing in a folder but empty folders. No snapshot knows of those.
fn is_empty(folder: &str) -> bool {
    fs::list(folder).is_ok_and(|entries| {
        entries.into_iter().all(|entry| {
            let is_folder = entry.stat.is_ok_and(|stat| stat.is_dir());
            is_folder && entry.name.is_ok_and(|name| is_empty(&join(folder, &name)))
        })
    })
}

fn state_of(found: Found) -> TreeEntry {
    TreeEntry {
        kind: found.kind,
        hash: found.hash,
        size: found.stat.size,
        ..TreeEntry::default()
    }
}

/// What is to change. Paths are in order.
#[derive(Default)]
pub struct Changes {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    all: Vec<(String, Option<Found>, State)>,
    old: FileMap,
    new: FileMap,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Those of the changed files that are still there afterwards.
    pub fn those_in(&self, paths: &BTreeSet<String>) -> Vec<String> {
        let there = self.new.keys().filter(|path| paths.contains(*path));
        there.cloned().collect()
    }
}

/// How the snapshots around a change are described.
pub struct Writing<'a> {
    /// A snapshot that the limits must not delete meanwhile.
    pub near: &'a Snapshot,
    /// The backup, if one is needed.
    pub before: String,
    pub after: Details,
    /// Which files it changed is filled in.
    pub step: Step,
}

pub struct Written {
    pub backup_id: Option<String>,
    /// It can be undone like any step of an agent.
    pub snapshot: Option<Snapshot>,
}

/// Makes the changes, or none of them.
pub fn write(
    store: &mut Store,
    config: &Config,
    changes: Changes,
    wish: Writing,
) -> Result<Written> {
    let Changes { all, old, new, .. } = changes;
    store.objects.finish()?;
    let target = Snapshot {
        id: wish.near.id.clone(),
        root: wish.near.root,
        ..Snapshot::default()
    };
    let mut planner = Planner::new(store, &target, false);
    planner.set(all)?;
    planner.plan_writes()?;
    let mut plan = planner.finish()?;
    let backup_id = keep_unsaved_work(store, config, wish.before, &target.id, &plan, None, false)?;
    carry_out(store, &mut plan.journal)?;
    crash_point();
    Journal::remove(store)?;

    let during_command = steps::is_command_under_way(store);
    let saved = save::create_for_step(store, config, wish.after, |store: &Store, _| {
        let step = Step {
            before: store.put_files(&old),
            after: store.put_files(&new),
            ..wish.step
        };
        Ok((Some(step), during_command))
    });
    let snapshot = saved.unwrap_or_else(|err| {
        // The files are as they should be, so this can only warn.
        warn(format!(
            "Warning: the files were changed, but no snapshot was made after it: {err:#}"
        ));
        None
    });
    Ok(Written {
        backup_id,
        snapshot,
    })
}
