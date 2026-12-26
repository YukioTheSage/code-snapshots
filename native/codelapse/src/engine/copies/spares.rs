//! Copies made in advance. A spare is a finished copy that has no name yet, under a
//! hidden name next to where copies go. A new copy takes one, brings it to the files the
//! copy is to begin with, and renames it.
//!
//! So a spare may be older than the project. It is compared with what it should be file
//! by file, as in every restore, and nothing in it is taken for granted. What makes
//! that quick is that few files differ.
//!
//! One takes as long to make as a copy. The project is locked only at the start and at
//! the end of that. In between, the lock on the store of the spare shows that somebody
//! is still at work on it. If nobody is, it was given up and gets deleted.

use super::{Copy, CopyOf, Point, Project, adopt, details, fill, has_link_above, write_copy_of};
use crate::engine::compare::differing;
use crate::engine::objects::NO_HASH;
use crate::engine::restore::restore;
use crate::engine::{Config, Hash, Snapshot, Store, save, store};
use crate::fs;
use crate::path::{is_full, is_safe, join, parent};
use crate::util::{crash_point, random_hex, warn};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Each takes as much room as the files of the project.
pub const MOST: usize = 20;
/// The name of a copy cannot begin like this.
const NAME: &str = ".spare";

/// What the user asked for.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Wanted {
    pub count: usize,
    pub include: Vec<String>,
    /// Installed packages come along as well.
    pub packages: bool,
}

impl Default for Wanted {
    fn default() -> Wanted {
        Wanted {
            count: 0,
            include: Vec::new(),
            packages: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Spare {
    id: String,
    /// The folder that it is in.
    folder: String,
    /// It is being made or deleted.
    #[serde(skip_serializing_if = "super::is_false")]
    unfinished: bool,
    /// Everything in the snapshot could be written here, and nothing else is saved.
    is_exact: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    included: Vec<Included>,
}

/// Something that snapshots leave out and that was copied as well.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Included {
    pub path: String,
    /// What it was like in the project. This changes with any file in it.
    pub print: String,
}

/// What a new copy got from a spare besides the files.
pub struct Extras {
    /// These are here, under the same paths as in the project.
    pub folder: String,
    pub included: Vec<Included>,
}

/// Where spares keep what snapshots leave out. No scan looks in there, so it does not
/// matter which files are ignored by the time the spare is used.
pub fn extras_in(path: &str, config: &Config) -> String {
    join(&join(path, &config.location), "included")
}

pub fn hidden_path(folder: &str, id: &str) -> String {
    join(folder, &format!("{NAME}.codelapse-{id}"))
}

impl Spare {
    pub fn is_right(&self) -> bool {
        let mut included = self.included.iter();
        super::is_id(&self.id)
            && is_full(&self.folder)
            && included.all(|included| is_safe(&included.path))
    }

    fn path(&self) -> String {
        hidden_path(&self.folder, &self.id)
    }

    /// Whether it was made for this project. A duplicate of the project has the same
    /// list, and must leave the spares alone.
    fn is_of(&self, project: &Store, config: &Config) -> bool {
        CopyOf::read(&join(&join(&self.path(), &config.location), "store")).is_some_and(|of| {
            of.id == self.id && (of.project == project.workspace || !fs::exists(&of.project))
        })
    }
}

/// How many there are.
pub struct Count {
    pub ready: usize,
    pub wanted: Wanted,
    /// Why there are fewer than there should be.
    pub problem: String,
}

/// A spare that is being made. Its store stays locked until this is dropped.
pub struct Building {
    id: String,
    pub path: String,
    store: Store,
    config: Config,
    began: Snapshot,
    is_exact: bool,
    included: Vec<Included>,
}

impl Building {
    /// Writes the files. This takes long, and needs nothing from the project.
    pub fn write(&mut self) -> Result<()> {
        let state = fill(&mut self.store, &self.config, &self.began)?;
        self.is_exact = state.root == self.began.root;
        crash_point();
        Ok(())
    }

    /// Where what is to be included goes.
    pub fn extras_folder(&self) -> Result<String> {
        let folder = extras_in(&self.path, &self.config);
        fs::make_dirs(&folder).with_context(|| format!("Cannot create {folder}"))?;
        Ok(folder)
    }

    pub fn set_included(&mut self, included: Vec<Included>) {
        // It can be used long after a power cut, when nobody would think that files are
        // empty because they never reached the drive.
        let _ = fs::sync_all(&self.path);
        self.included = included;
    }
}

impl Project {
    pub fn spares(&self) -> Count {
        let ready = self.list.spares.iter().filter(|spare| !spare.unfinished);
        Count {
            ready: ready.count(),
            wanted: self.list.wanted.clone(),
            problem: self.list.problem.clone(),
        }
    }

    pub fn lacks_spares(&self) -> bool {
        self.list.spares.len() < self.list.wanted.count.min(MOST)
    }

    /// Keeps this many ready from now on. With 0 there are none any more.
    pub fn want_spares(
        &mut self,
        count: usize,
        include: Vec<String>,
        packages: bool,
    ) -> Result<()> {
        if count > MOST {
            bail!("At most {MOST} spare copies can be kept ready");
        }
        if count > 0 {
            // They begin with the newest snapshot.
            self.folder
                .state("Before making spare copies".into(), false)?;
        }
        self.list.wanted = Wanted {
            count,
            include,
            packages,
        };
        self.list.problem.clear();
        self.drop_surplus(None);
        self.save_list()?;
        self.tidy()
    }

    /// Marks those that are too many, best the ones that lack what is to be included.
    fn drop_surplus(&mut self, included: Option<&[Included]>) {
        let wanted = self.list.wanted.count;
        let ready = self.list.spares.iter().filter(|spare| !spare.unfinished);
        let mut surplus = ready.count().saturating_sub(wanted);
        for only_stale in [true, false] {
            for spare in &mut self.list.spares {
                let is_stale = included.is_some_and(|included| spare.included != included);
                if surplus > 0 && !spare.unfinished && (is_stale || !only_stale) {
                    spare.unfinished = true;
                    surplus -= 1;
                }
            }
        }
    }

    pub fn note_problem(&mut self, problem: String) -> Result<()> {
        if self.list.problem == problem {
            return Ok(());
        }
        self.list.problem = problem;
        self.save_list()
    }

    /// Begins to make a spare in the folder, if one is missing. Those that do not have
    /// what is to be included as it is now count as missing.
    pub fn start_spare(&mut self, folder: &str, included: &[Included]) -> Result<Option<Building>> {
        let is_good = |spare: &&Spare| spare.unfinished || spare.included == included;
        let count = self.list.spares.iter().filter(is_good).count();
        if count >= self.list.wanted.count.min(MOST) {
            return Ok(None);
        }
        let Some(from) = self.folder.store.last_full_snapshot().cloned() else {
            return Ok(None);
        };
        let spare = Spare {
            id: random_hex::<16>(),
            folder: folder.to_owned(),
            unfinished: true,
            ..Spare::default()
        };
        self.list.spares.push(spare.clone());
        self.save_list()?;
        let began = began(from, 1, NAME);
        let path = spare.path();
        let store = self.new_store(&path, &spare.id, &began);
        if store.is_err() {
            // Nobody is at work on it, so this deletes it.
            self.tidy()?;
        }
        Ok(Some(Building {
            id: spare.id,
            path,
            store: store?,
            config: self.folder.config.clone(),
            began,
            is_exact: false,
            included: Vec::new(),
        }))
    }

    /// From now on the spare can be used.
    pub fn finish_spare(&mut self, building: Building) -> Result<()> {
        let mut spares = self.list.spares.iter_mut();
        let Some(spare) = spares.find(|spare| spare.id == building.id) else {
            bail!("{} was deleted while it was made", building.path);
        };
        spare.unfinished = false;
        spare.is_exact = building.is_exact;
        spare.included = building.included.clone();
        self.list.problem.clear();
        // It can be that none are wanted any more.
        self.drop_surplus(Some(&building.included));
        drop(building);
        self.save_list()?;
        self.tidy()
    }

    /// Deletes those that a stopped command has left. Returns whether the list changed.
    pub(super) fn tidy_spares(&mut self) -> bool {
        let before = self.list.spares.len();
        let config = &self.folder.config;
        let project = &self.folder.store;
        self.list.spares.retain(|spare| {
            let path = spare.path();
            if !spare.unfinished {
                // It is not there if the project came from another computer.
                return fs::exists(&path);
            }
            let store = join(&join(&path, &config.location), "store");
            if store::is_in_use(&store) {
                return true;
            }
            let is_other = CopyOf::read(&store).is_some() && !spare.is_of(project, config);
            if !is_other && let Err(err) = fs::remove_tree(&path) {
                warn(format!("Warning: {path} cannot be deleted yet: {err}"));
                return true;
            }
            false
        });
        self.list.spares.len() != before
    }

    // ---- Using one ----

    /// Makes the copy out of a spare. Without a result there is none that can be used,
    /// and nothing has changed for the copy.
    pub(super) fn take_spare(
        &mut self,
        copy: &Copy,
        from: &Snapshot,
    ) -> Result<Option<(Copy, Extras)>> {
        loop {
            let mut spares = self.list.spares.iter();
            let Some(at) = spares.position(|spare| !spare.unfinished) else {
                return Ok(None);
            };
            let spare = self.list.spares[at].clone();
            // Until its files are right it stays a spare. If this is stopped, whoever
            // takes it next does the same again.
            let point = match self.bring_up(&spare, &copy.name, from) {
                Ok(point) => point,
                Err(err) => {
                    warn(format!("Warning: a spare copy could not be used: {err:#}"));
                    self.list.spares[at].unfinished = true;
                    self.save_list()?;
                    self.tidy()?;
                    if self.list.spares.get(at).is_some_and(|s| s.id == spare.id) {
                        return Ok(None);
                    }
                    continue;
                }
            };
            self.list.spares.remove(at);
            self.list.copies.push(Copy {
                id: spare.id.clone(),
                spare_in: spare.folder.clone(),
                points: vec![point],
                ..copy.clone()
            });
            self.save_list()?;
            let place = self.list.copies.len() - 1;
            return match self.put_in_place(place) {
                Ok(copy) => {
                    let extras = Extras {
                        folder: extras_in(&copy.path, &self.folder.config),
                        included: spare.included,
                    };
                    Ok(Some((copy, extras)))
                }
                Err(_) if fs::exists(&spare.path()) => {
                    // The copy goes on another drive, or a program uses the spare.
                    self.list.copies.remove(place);
                    self.list.spares.push(spare);
                    self.save_list()?;
                    Ok(None)
                }
                Err(err) => Err(err),
            };
        }
    }

    /// Gives a spare the files of the snapshot, and no others.
    fn bring_up(&mut self, spare: &Spare, name: &str, from: &Snapshot) -> Result<Point> {
        let config = &self.folder.config;
        let project = &self.folder.store;
        if !spare.is_of(project, config) {
            bail!("{} is not a spare copy of this project", spare.path());
        }
        let mut store = Store::open(&spare.path(), config, crate::engine::Access::Write)?;
        if store.project() != project.workspace {
            write_copy_of(&store, &project.workspace, &spare.id)?;
            store.copy_of = CopyOf::read(&store.path(""));
        }
        let had: Vec<(String, Hash)> = store
            .snapshots()
            .iter()
            .map(|snapshot| (snapshot.id.clone(), snapshot.root))
            .collect();
        let last = store.last_full_snapshot().map_or(NO_HASH, |last| last.root);
        adopt(&store, project, from.root, last)?;
        if from.rules != NO_HASH && !store.objects.has(&from.rules) {
            store.objects.put(&project.objects.get(&from.rules)?);
        }
        store.objects.finish()?;
        for (_, root) in had.iter().filter(|(_, root)| *root != from.root) {
            delete_missing(&store, *root, from.root)?;
        }

        // It is as if the store had begun with this one.
        let sequence = match &had[..] {
            [(id, _)] if *id == from.id => store.next_sequence() - 1,
            _ => store.next_sequence(),
        };
        let began = began(from.clone(), sequence, name);
        store.save_record(began.clone())?;
        let restored = restore(&mut store, config, &began, &[], false)?;
        crash_point();
        let is_as_before = last == from.root
            && restored.files + restored.deleted + restored.skipped.len() == 0
            && restored.backup_id.is_none();
        let (root, sequence) = if is_as_before && spare.is_exact {
            (began.root, began.sequence)
        } else {
            let about = details(began.description.clone());
            let state = save::state_as_written(&mut store, config, about, began.root)?;
            (state.root, state.sequence)
        };
        for (id, _) in had.iter().filter(|(id, _)| *id != began.id) {
            store.delete_record(id)?;
        }
        let project = &mut self.folder.store;
        adopt(project, &store, root, from.root)?;
        project.objects.finish()?;
        Ok(Point {
            base: root,
            project_at: self.folder.newest(),
            copy_at: sequence,
            ..Point::default()
        })
    }
}

/// The first snapshot of a copy.
pub(super) fn began(from: Snapshot, sequence: i64, name: &str) -> Snapshot {
    Snapshot {
        sequence,
        description: format!("Copy {name} began here"),
        tags: details(String::new()).tags,
        notes: String::new(),
        task_reference: String::new(),
        is_favorite: false,
        step: None,
        ..from
    }
}

/// Deletes the files that only the old listing has. A restore leaves what is ignored by
/// now, but a new copy does not get that.
fn delete_missing(store: &Store, old: Hash, new: Hash) -> Result<()> {
    let top = &store.workspace;
    for (path, _, now) in differing(store, old, new)? {
        let full = join(top, &path);
        // It may have been replaced by a link to a folder that is not ours.
        if now.is_some() || has_link_above(top, &path) {
            continue;
        }
        match fs::lstat(&full) {
            Err(fs::Error::NotFound) => {}
            Ok(stat) if stat.is_dir() => {}
            _ => fs::remove(&full).with_context(|| format!("Cannot delete {full}"))?,
        }
        let mut folder = parent(&path);
        while !folder.is_empty() && fs::remove_dir(&join(top, folder)).is_ok() {
            folder = parent(folder);
        }
    }
    Ok(())
}
