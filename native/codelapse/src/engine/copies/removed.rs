//! Removed copies that can come back. The folder is moved aside whole, with its store,
//! which has all files that snapshots can hold. So those are deleted, and written again
//! from there if the copy comes back. The store is in the folder that was moved, so no
//! limit or cleanup in the project deletes anything in it.

use super::{ConfigOf, Copy, Project, Seen, has_link_above};
use crate::aside::{OUTSIDE, delete_folder, delete_rest, make_outside, remove_outside, until};
use crate::at_risk::{self, Found, Look};
use crate::engine::restore::restore;
use crate::engine::{Access, Store, save};
use crate::fs;
use crate::path::{base_name, is_full, join, parent};
use crate::setup::{self, Note, pick_port};
use crate::util::{crash_point, now_ms, warn};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
enum State {
    /// It is still in the list of copies too. Its folder is there or here.
    #[default]
    Leaving,
    Kept,
    /// Its folder is on its way back. `restore` goes on with it.
    Returning,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Removed {
    pub copy: Copy,
    /// In ms.
    pub removed_at: i64,
    state: State,
    /// The folder that its folder is in.
    place: String,
    /// The snapshot in its store that has its files.
    snapshot: String,
    /// What comes back anyway was deleted.
    small: bool,
    /// Folders that a tool makes again.
    pub again: Vec<String>,
    /// Those of which something was deleted, or was about to be.
    incomplete: Vec<String>,
    /// Packages in those that are complete, as somebody made them.
    own: Vec<String>,
    /// The first files that exist only here, and how many there are.
    pub at_risk: Vec<String>,
    pub at_risk_count: usize,
    pub at_risk_bytes: u64,
}

impl Removed {
    pub(super) fn is_right(&self) -> bool {
        super::is_id(&self.copy.id)
            && is_full(&self.copy.path)
            && super::check_name(&self.copy.name).is_ok()
            && is_full(&self.place)
            && base_name(&self.place) == self.copy.id
            && base_name(parent(&self.place)) == OUTSIDE
    }

    fn files(&self) -> String {
        join(&self.place, "files")
    }

    pub fn until(&self) -> i64 {
        until(self.removed_at)
    }

    pub fn is_returning(&self) -> bool {
        self.state == State::Returning
    }
}

/// So many files are named.
const NAMED: usize = 20;

pub struct Restored {
    pub copy: Copy,
    /// What was not kept and has to be made again.
    pub missing: Vec<String>,
    /// Those of them that are there, with files that somebody edited.
    pub partly: Vec<String>,
    /// Packages in those that are complete.
    pub own: Vec<String>,
    pub port: Option<u16>,
    pub skipped: Vec<crate::engine::Skipped>,
}

impl Project {
    /// The removed copies that can come back, the newest first.
    pub fn removed(&self) -> Vec<&Removed> {
        let mut all: Vec<_> = self.list.removed.iter().collect();
        all.sort_by_key(|one| std::cmp::Reverse(one.removed_at));
        all
    }

    /// The folder with notes about a copy.
    pub fn notes(&self, path: &str) -> String {
        join(&join(path, &self.folder.config.location), "store")
    }

    /// Gives a copy ports of its own, or those that it had.
    pub fn give_port(&self, path: &str, had: Option<u16>) -> Option<u16> {
        let others = self.list.copies.iter().filter(|copy| copy.path != path);
        let ports = others.filter_map(|copy| Note::read(&self.notes(&copy.path)).port);
        let mut taken: HashSet<u16> = ports.collect();
        if let Ok(repo) = crate::worktree::Repo::find(self.path()) {
            let own = Note::read(&self.notes(path)).port;
            let used = crate::worktree::note::ports(&repo).into_iter();
            taken.extend(used.filter(|port| Some(*port) != own));
        }
        let port = had
            .filter(|port| !taken.contains(port) && setup::is_free(*port))
            .or_else(|| pick_port(path, &taken));
        let notes = self.notes(path);
        let note = Note::read(&notes);
        Note { port, ..note }.write(&notes);
        port
    }

    /// Looks at the files in a copy that are not as in the snapshot of its store with
    /// this listing.
    pub fn look_at_left_out(&self, copy: &Copy, config_of: ConfigOf) -> Result<(Found, u64)> {
        let folder = copy.open(self.path(), config_of)?;
        let now = save::look(&folder.store, &folder.config)?;
        let files = folder.store.flatten(&now.root)?;
        let known_bytes = files.values().map(|file| file.size.max(0) as u64).sum();
        let look = Look {
            top: &copy.path,
            known: files.into_keys().collect(),
            others: vec![self.path().to_owned()],
            skip: vec![folder.config.location.clone()],
            filled: Note::read(&folder.store.path("")).filled,
            ..Look::default()
        };
        Ok((at_risk::look(&look, &[String::new()]), known_bytes))
    }

    /// Moves the folder of a copy aside. changed is the work that the project lacks.
    pub(super) fn keep(
        &mut self,
        place: usize,
        changed: Vec<String>,
        found: Found,
        config_of: ConfigOf,
    ) -> Result<Removed> {
        let copy = self.list.copies[place].clone();
        let snapshot = {
            let mut folder = copy.open(self.path(), config_of)?;
            let about = format!("Before copy {} was removed", copy.name);
            folder.state(about, false)?.id
            // Closed now, as Windows does not rename a folder in use.
        };
        let left_out = found.at_risk.into_iter();
        let left_out = left_out.filter(|path| !changed.contains(path));
        let mut at_risk = changed.clone();
        at_risk.extend(left_out);
        let mut removed = Removed {
            removed_at: now_ms(),
            place: make_outside(parent(&copy.path), &copy.id)?,
            snapshot,
            again: found.again,
            at_risk_count: at_risk.len(),
            at_risk_bytes: found.at_risk_bytes,
            copy: copy.clone(),
            ..Removed::default()
        };
        at_risk.truncate(NAMED);
        removed.at_risk = at_risk;
        self.list.removed.push(removed.clone());
        let moved = self.save_list().and_then(|()| {
            fs::rename_folder(&copy.path, &removed.files()).with_context(|| {
                format!(
                    "Cannot remove {}, and nothing was changed. A program may be using it",
                    copy.path
                )
            })
        });
        if let Err(err) = moved {
            self.list.removed.pop();
            let _ = remove_outside(&removed.place);
            self.save_list()?;
            return Err(err);
        }
        crash_point();
        self.settle_removed();
        self.save_list()?;
        if let Err(err) = self.shrink(config_of) {
            warn(format!("Warning: the room was not all freed: {err:#}"));
        }
        let mut all = self.list.removed.iter();
        let removed = all.find(|one| one.copy.id == copy.id).cloned();
        removed.context("The copy is gone")
    }

    /// Finishes removals that were stopped, and deletes what nobody wanted back. Returns
    /// whether the list changed.
    pub(super) fn settle_removed(&mut self) -> bool {
        let mut changed = false;
        let mut kept = Vec::new();
        for mut one in std::mem::take(&mut self.list.removed) {
            if one.state == State::Leaving {
                changed = true;
                if !fs::exists(&one.files()) {
                    // The copy is where it was.
                    let _ = remove_outside(&one.place);
                    continue;
                }
                self.list.copies.retain(|copy| copy.id != one.copy.id);
                one.state = State::Kept;
            }
            if one.state == State::Kept && one.until() < now_ms() {
                match remove_outside(&one.place) {
                    Ok(()) => {
                        changed = true;
                        continue;
                    }
                    Err(err) => {
                        warn(format!(
                            "Warning: {} cannot be deleted yet: {err}",
                            one.place
                        ));
                    }
                }
            }
            kept.push(one);
        }
        self.list.removed = kept;
        changed
    }

    /// Deletes the files that the store of a removed copy has, and what a tool makes again.
    pub(super) fn shrink(&mut self, config_of: ConfigOf) -> Result<()> {
        let main = self.path().to_owned();
        for i in 0..self.list.removed.len() {
            let one = self.list.removed[i].clone();
            if one.small || one.state != State::Kept {
                continue;
            }
            let top = one.files();
            let store = Store::open(&top, &config_of(&top)?, Access::Write)?;
            let saved = store.find_snapshot(&one.snapshot)?.root;
            let saved = store.flatten(&saved)?;
            let config = config_of(&top)?;
            let now = save::look(&store, &config)?;
            let mut known = HashSet::new();
            let mut changed = HashSet::new();
            for (path, file) in store.flatten(&now.root)? {
                let same = |saved: &crate::engine::TreeEntry| {
                    saved.hash == file.hash && saved.kind == file.kind
                };
                match saved.get(&path).is_some_and(same) {
                    true => known.insert(path),
                    false => changed.insert(path),
                };
            }
            // What could not be read is in the listing as it was before.
            for skipped in now.skipped {
                known.remove(&skipped.path);
                changed.insert(skipped.path);
            }
            let look = Look {
                top: &top,
                known,
                changed,
                skip: vec![config.location.clone()],
                filled: Note::read(&store.path("")).filled,
                main: Some(&main),
                ..Look::default()
            };
            let found = at_risk::look(&look, &[String::new()]);
            drop(store);
            let now = &mut self.list.removed[i];
            now.incomplete = found.incomplete(&look);
            now.again = found.again;
            now.own = found.own;
            at_risk::Edited::add_to(
                found.edited,
                &mut now.at_risk,
                &mut now.at_risk_count,
                &mut now.at_risk_bytes,
            );
            now.at_risk.truncate(NAMED);
            self.save_list()?;
            crash_point();
            delete_rest(&one.place).with_context(|| format!("Cannot delete in {}", one.place))?;
            for path in found.spare {
                let full = join(&top, &path);
                match fs::lstat(&full).is_ok_and(|stat| stat.is_dir()) {
                    true => delete_folder(&one.place, &full),
                    false => fs::remove_tree(&full),
                }
                .with_context(|| format!("Cannot delete {full}"))?;
                crash_point();
            }
            self.list.removed[i].small = true;
            self.save_list()?;
        }
        Ok(())
    }

    fn find_removed(&self, name: &str) -> Result<usize> {
        let all = self.removed();
        let found = match name {
            "" => all.first(),
            name => all
                .iter()
                .find(|one| one.copy.name.eq_ignore_ascii_case(name) || one.copy.id == name),
        };
        let Some(found) = found else {
            let names: Vec<_> = all.iter().map(|one| &one.copy.name[..]).collect();
            match names[..] {
                [] => bail!("No removed copy is kept. One that had nothing of its own is not"),
                _ => bail!(
                    "No removed copy {name} is kept. There are: {}",
                    names.join(", ")
                ),
            }
        };
        let id = found.copy.id.clone();
        let mut list = self.list.removed.iter();
        list.position(|one| one.copy.id == id)
            .context("The copy is gone")
    }

    /// Deletes for good what was kept of a removed copy.
    pub fn forget(&mut self, name: &str) -> Result<Removed> {
        let at = self.find_removed(name)?;
        let one = self.list.removed[at].clone();
        if one.is_returning() {
            bail!("Copy {} is being brought back", one.copy.name);
        }
        remove_outside(&one.place).with_context(|| format!("Cannot delete {}", one.place))?;
        self.list.removed.remove(at);
        self.save_list()?;
        Ok(one)
    }

    /// Brings a removed copy back, with all that was in it.
    pub fn restore(
        &mut self,
        name: &str,
        new_name: Option<&str>,
        path: Option<&str>,
        config_of: ConfigOf,
    ) -> Result<Restored> {
        let at = self.find_removed(name)?;
        let mut one = self.list.removed[at].clone();
        if !one.is_returning() || fs::exists(&one.files()) {
            if let Some(new_name) = new_name {
                super::check_name(new_name)?;
                one.copy.name = new_name.to_owned();
            }
            if let Some(path) = path {
                one.copy.path = path.to_owned();
            }
            let Copy { name, path, .. } = &one.copy;
            let mut copies = self.list.copies.iter();
            if copies.any(|copy| copy.name.eq_ignore_ascii_case(name)) {
                bail!("There is a copy {name} again. Give this one another name with --as");
            }
            if !crate::worktree::is_free(path) {
                bail!("{path} exists already and is not empty. Name another folder with --path");
            }
            one.state = State::Returning;
            self.list.removed[at] = one.clone();
            self.save_list()?;
            if let Err(err) = put_back(&one.files(), path) {
                self.list.removed[at].state = State::Kept;
                self.save_list()?;
                return Err(err);
            }
            crash_point();
        }
        let path = &one.copy.path;
        let skipped = write_missing(path, &one, config_of)?;
        crash_point();
        // What is left there is only what was to be deleted.
        let _ = remove_outside(&one.place);
        self.list.copies.push(one.copy.clone());
        self.list.removed.remove(at);
        self.save_list()?;
        let had = Note::read(&self.notes(path)).port;
        let partly = one.incomplete.iter();
        let partly = partly.filter(|name| fs::exists(&join(path, name)));
        Ok(Restored {
            partly: partly.cloned().collect(),
            missing: one.incomplete.clone(),
            own: one.own.clone(),
            port: self.give_port(path, had),
            copy: one.copy.clone(),
            skipped,
        })
    }

    /// What a list shows of the copies besides their work.
    pub fn note_of(&self, seen: &Seen) -> (Note, Option<String>) {
        let notes = self.notes(&seen.copy.path);
        (Note::read(&notes), setup::state(&notes))
    }
}

fn put_back(files: &str, path: &str) -> Result<()> {
    let above = parent(path);
    fs::make_dirs(above).with_context(|| format!("Cannot create {above}"))?;
    if fs::exists(path) {
        fs::remove_dir(path).with_context(|| format!("{path} is not empty"))?;
    }
    match fs::rename_folder(files, path) {
        Err(fs::Error::CrossDevice) => bail!(
            "{path} is on another drive than what was kept. Name a folder next to the old one with --path"
        ),
        other => other.with_context(|| format!("Cannot move the files to {path}")),
    }
}

/// Writes only the files that are gone, so nothing that was kept is touched.
fn write_missing(
    path: &str,
    one: &Removed,
    config_of: ConfigOf,
) -> Result<Vec<crate::engine::Skipped>> {
    let config = config_of(path)?;
    let mut store = Store::open(path, &config, Access::Write)?;
    let snapshot = store.find_snapshot(&one.snapshot)?.clone();
    let files = store.flatten(&snapshot.root)?;
    let gone: Vec<String> = files
        .into_keys()
        .filter(|file| !has_link_above(path, file) && !fs::exists(&join(path, file)))
        .collect();
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let restored = restore(&mut store, &config, &snapshot, &gone, false)?;
    Ok(restored.skipped)
}
