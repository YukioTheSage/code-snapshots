//! Copies of a project for agents that work at the same time. Each is a folder of
//! its own that begins with the files of a snapshot, and has a store of its own.
//! `merge` brings what was done in a copy into the project, and `update` brings
//! what is new in the project into a copy.
//!
//! The project keeps the list of its copies. For each it knows the files that both
//! had last, which is what later changes on either side are measured from. Every
//! merge and update moves that on. If what one of them brought is taken back, by an
//! undo or by restoring an older snapshot, it is taken out of these files too. Without
//! this the next merge would take the work of others for something the copy removed.
//!
//! A copy and its project name each other, and both must agree before anything is
//! read or deleted: either can come from a stranger, in a cloned repository.
//! Whoever needs both stores locks that of the project first.

pub mod spares;

use super::bring::{self, Clash, Unsettled, Wish};
use super::change::{State, Writing, is_same, write};
use super::compare::{Differing, differing_across};
use super::objects::NO_HASH;
use super::restore::restore;
use super::save::{self, Details};
use super::snapshot::{COPY, Step, as_hex};
use super::tree::{FileMap, encode};
use super::{Access, Config, Hash, Kind, Skipped, Snapshot, Store, TreeEntry, steps};
use crate::diff::{as_text, merge};
use crate::fs::{self, Mode, Sync};
use crate::path::{base_name, is_full, is_under, join, parent};
use crate::settings::DEFAULT_LOCATION;
use crate::util::{crash_point, now_ms, random_hex, start_threads, warn};
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spares::{Extras, Spare, Wanted, began};
use std::collections::BTreeSet;

const LIST: &str = "copies";
const COPY_OF: &str = "copy-of";
/// The limits delete these before what somebody saved on purpose.
const TAGS: [&str; 2] = ["auto", "copy"];

/// Reads the settings of a folder.
pub type ConfigOf<'a> = &'a dyn Fn(&str) -> Result<Config>;

// ---- What is written down ----

/// In a copy: where it came from.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct CopyOf {
    pub project: String,
    id: String,
}

impl CopyOf {
    pub fn read(store_dir: &str) -> Option<CopyOf> {
        let data = fs::read(&join(store_dir, COPY_OF)).ok()?;
        let of: CopyOf = serde_json::from_slice(&data).ok()?;
        (is_full(&of.project) && is_id(&of.id)).then_some(of)
    }
}

fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|c| c.is_ascii_hexdigit())
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Copy {
    pub name: String,
    pub path: String,
    id: String,
    pub created_at: i64,
    /// The snapshot it began with.
    pub from: String,
    /// It is being made. Its folder does not have its name yet.
    #[serde(skip_serializing_if = "is_false")]
    unfinished: bool,
    /// The folder with the spare that it is being made of.
    #[serde(skip_serializing_if = "String::is_empty")]
    spare_in: String,
    /// It is being deleted.
    #[serde(skip_serializing_if = "is_false")]
    removing: bool,
    /// The files that both had, the last ones last.
    points: Vec<Point>,
    /// Files in the copy that still hold two versions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unsettled: Vec<Unsettled>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
enum Side {
    #[default]
    Project,
    Copy,
}

/// The project and the copy both had these files, and may have changed them since.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
struct Point {
    /// Not there if a change that it holds was taken back since.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    base: Hash,
    /// Which side was changed to get there.
    into: Side,
    /// The snapshot after that change, on that side.
    #[serde(skip_serializing_if = "String::is_empty")]
    step: String,
    /// The sequence of the newest snapshot on either side.
    project_at: i64,
    copy_at: i64,
    /// The files that were changed, as they were and as they became.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    before: Hash,
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    after: Hash,
    /// Files that already had what was to be brought.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    same: Vec<String>,
    /// It was taken back, and the points after it know that. It can still come back.
    #[serde(skip_serializing_if = "is_false")]
    gone: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_no_hash(hash: &Hash) -> bool {
    *hash == NO_HASH
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct List {
    copies: Vec<Copy>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    spares: Vec<Spare>,
    wanted: Wanted,
    /// Why there are fewer spares than there should be.
    #[serde(skip_serializing_if = "String::is_empty")]
    problem: String,
}

fn load(store: &Store) -> Result<List> {
    let path = store.path(LIST);
    let data = match fs::read(&path) {
        Err(fs::Error::NotFound) => return Ok(List::default()),
        other => other.with_context(|| format!("Cannot read {path}"))?,
    };
    let list: List = serde_json::from_slice(&data).with_context(|| format!("{path} is damaged"))?;
    // It can be made by a stranger, and folders are named after these.
    let mut copies = list.copies.iter();
    let is_right =
        copies.all(|copy| is_id(&copy.id) && is_full(&copy.path) && check_name(&copy.name).is_ok());
    if !is_right || !list.spares.iter().all(Spare::is_right) {
        bail!("{path} is damaged");
    }
    Ok(list)
}

/// The nearest folder, from this one up, that is a copy or has copies. A folder in a
/// project can look like a project itself.
pub fn find(folder: &str, config_of: ConfigOf) -> Option<String> {
    const LEVELS: usize = 20;
    let above = std::iter::successors(Some(folder), |folder| Some(parent(folder)));
    let mut above = above.take(LEVELS).take_while(|folder| !folder.is_empty());
    let found = above.find(|folder| {
        let has = |location: &str| {
            let store = join(&join(folder, location), "store");
            [LIST, COPY_OF]
                .iter()
                .any(|name| fs::exists(&join(&store, name)))
        };
        has(DEFAULT_LOCATION)
            || fs::exists(&join(folder, ".vscode/codelapse.json"))
                && config_of(folder).is_ok_and(|config| has(&config.location))
    });
    found.map(str::to_owned)
}

/// The folders in the project's store that its copies need.
pub fn needed(store: &Store) -> Result<Vec<Hash>> {
    let list = load(store)?;
    let points = list.copies.iter().flat_map(|copy| &copy.points);
    let hashes = points.flat_map(|point| [point.base, point.before, point.after]);
    Ok(hashes.filter(|hash| *hash != NO_HASH).collect())
}

pub fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if name.is_empty()
        || name.len() > 60
        || !name.chars().all(is_plain)
        || name.starts_with(['.', '-'])
        || name.ends_with('.')
    {
        bail!(
            "{name:?} cannot be the name of a copy. Use letters, digits, \"-\", \"_\" and \".\", and begin with a letter or digit"
        );
    }
    Ok(())
}

impl Copy {
    /// Where its files are while it is made or deleted. Nobody else has folders with
    /// such a name.
    fn hidden_path(&self) -> String {
        if !self.spare_in.is_empty() {
            return spares::hidden_path(&self.spare_in, &self.id);
        }
        let name = format!(".{}.codelapse-{}", base_name(&self.path), self.id);
        join(parent(&self.path), &name)
    }

    /// Opens its store, if the folder is this copy of this project.
    fn open(&self, project: &str, config_of: ConfigOf) -> Result<Folder> {
        let path = &self.path;
        if !fs::lstat(path).is_ok_and(|stat| stat.is_dir()) {
            bail!(
                "The folder of copy {0} is gone: {path}. If you do not need it any more, run: codelapse copy remove {0}",
                self.name
            );
        }
        let config = config_of(path)?;
        let dir = join(&join(path, &config.location), "store");
        let of = CopyOf::read(&dir).filter(|of| of.id == self.id);
        let Some(of) = of else {
            bail!("{path} is not copy {} any more", self.name);
        };
        if of.project != project && fs::exists(&of.project) {
            bail!("{path} is a copy of {}, not of {project}", of.project);
        }
        let store = Store::open(path, &config, Access::Write)?;
        if of.project != project {
            // The project was moved.
            write_copy_of(&store, project, &self.id)?;
        }
        Ok(Folder { store, config })
    }

    fn is_at(&self, path: &str, config: &Config) -> bool {
        let dir = join(&join(path, &config.location), "store");
        CopyOf::read(&dir).is_some_and(|of| of.id == self.id)
    }
}

fn write_copy_of(store: &Store, project: &str, id: &str) -> Result<()> {
    let of = CopyOf {
        project: project.to_owned(),
        id: id.to_owned(),
    };
    store
        .write_safely(COPY_OF, &serde_json::to_vec(&of)?)
        .context("Cannot write in the copy")
}

/// A folder with its store.
pub struct Folder {
    store: Store,
    config: Config,
}

impl Folder {
    /// The files as they are now, as a snapshot. If it is only to look, what it
    /// refers to is gone once the store is closed.
    fn state(&mut self, description: String, for_show: bool) -> Result<Snapshot> {
        if for_show {
            return save::look(&self.store, &self.config);
        }
        save::state(&mut self.store, &self.config, details(description))
    }

    fn newest(&self) -> i64 {
        self.store
            .snapshots()
            .last()
            .map_or(0, |last| last.sequence)
    }
}

fn details(description: String) -> Details {
    Details {
        description,
        tags: TAGS.map(str::to_owned).to_vec(),
        ..Details::default()
    }
}

// ---- The project ----

pub struct Project {
    folder: Folder,
    list: List,
    /// The copy the command was run in.
    pub here: Option<String>,
}

impl Project {
    /// Opens the project that this folder is, or is a copy of.
    pub fn open(folder: &str, config_of: ConfigOf) -> Result<Project> {
        let own = config_of(folder)?;
        let of = CopyOf::read(&join(&join(folder, &own.location), "store"));
        let project = of.as_ref().map_or(folder, |of| &of.project);
        let config = match &of {
            None => own,
            Some(_) => {
                let config = config_of(project);
                let has_list = config.as_ref().is_ok_and(|config| {
                    let store = join(&join(project, &config.location), "store");
                    fs::exists(&join(&store, LIST))
                });
                if !has_list {
                    bail!(
                        "This folder is a copy of {project}, which is gone, was moved or does not know it. If the project was moved, run this there"
                    );
                }
                config?
            }
        };
        let store = Store::open(project, &config, Access::Write)?;
        let mut project = Project {
            list: load(&store)?,
            folder: Folder { store, config },
            here: None,
        };
        project.tidy()?;
        if let Some(of) = of {
            let mut copies = project.list.copies.iter();
            let here = copies.find(|copy| copy.id == of.id);
            let Some(here) = here else {
                bail!(
                    "This folder is a copy of {}, which does not know it",
                    of.project
                );
            };
            if !fs::is_same_folder(&here.path, folder) {
                bail!(
                    "This folder was made by copying {}, so the project does not know it. Make a new one with: codelapse copy add",
                    here.path
                );
            }
            project.here = Some(here.name.clone());
        }
        Ok(project)
    }

    pub fn path(&self) -> &str {
        &self.folder.store.workspace
    }

    pub fn store(&self) -> &Store {
        &self.folder.store
    }

    fn save_list(&self) -> Result<()> {
        let data = serde_json::to_vec(&self.list)?;
        self.folder
            .store
            .write_safely(LIST, &data)
            .context("Cannot save the list of copies")?;
        crash_point();
        Ok(())
    }

    fn find(&self, name: &str) -> Result<usize> {
        let mut copies = self.list.copies.iter();
        copies
            .position(|copy| copy.name.eq_ignore_ascii_case(name))
            .with_context(|| {
                let names: Vec<_> = self.list.copies.iter().map(|copy| &copy.name[..]).collect();
                match names[..] {
                    [] => format!("There is no copy {name}. This project has none"),
                    _ => format!("There is no copy {name}. There are: {}", names.join(", ")),
                }
            })
    }

    /// Finishes what a command that was stopped has left.
    fn tidy(&mut self) -> Result<()> {
        let mut changed = false;
        let mut kept = Vec::new();
        for mut copy in std::mem::take(&mut self.list.copies) {
            if copy.unfinished || copy.removing {
                changed = true;
                let is_there = copy.is_at(&copy.path, &self.folder.config);
                if !is_there || copy.points.is_empty() {
                    if let Err(err) = fs::remove_tree(&copy.hidden_path()) {
                        let path = copy.hidden_path();
                        warn(format!("Warning: {path} cannot be deleted yet: {err}"));
                        copy.removing = true;
                        kept.push(copy);
                    }
                    continue;
                }
                copy.unfinished = false;
                copy.removing = false;
                copy.spare_in.clear();
            }
            kept.push(copy);
        }
        self.list.copies = kept;
        changed |= self.tidy_spares();
        if changed {
            self.save_list()?;
        }
        Ok(())
    }

    // ---- Making one ----

    /// Makes a copy of the snapshot, or of the project as it is now. If there is a spare
    /// it is made of that, and also gets what the spare has besides.
    pub fn add(
        &mut self,
        name: &str,
        path: &str,
        from: Option<&str>,
    ) -> Result<(Copy, Option<Extras>)> {
        if self
            .list
            .copies
            .iter()
            .any(|copy| copy.name.eq_ignore_ascii_case(name))
        {
            bail!("There is a copy {name} already");
        }
        let store = &mut self.folder.store;
        let from = match from {
            Some(typed) => store.find_snapshot(typed)?.clone(),
            None => self.folder.state(format!("Before copy {name}"), false)?,
        };
        if from.is_selective {
            bail!("Snapshot {} has only some of the files", from.id);
        }
        let copy = Copy {
            name: name.to_owned(),
            path: path.to_owned(),
            id: random_hex::<16>(),
            created_at: now_ms(),
            from: from.id.clone(),
            unfinished: true,
            ..Copy::default()
        };
        if let Some((copy, extras)) = self.take_spare(&copy, &from)? {
            return Ok((copy, Some(extras)));
        }
        self.list.copies.push(copy.clone());
        self.save_list()?;
        let made = self.make(&copy, from);
        if made.is_err() {
            // It has no name yet, so this deletes it.
            if let Err(err) = self.tidy() {
                warn(format!("Warning: {err:#}"));
            }
        }
        Ok((made?, None))
    }

    /// A folder with nothing but a store, which has this snapshot of the project.
    fn new_store(&self, path: &str, id: &str, began: &Snapshot) -> Result<Store> {
        fs::mkdir(path).with_context(|| format!("Cannot create a folder in {}", parent(path)))?;
        crash_point();
        let project = &self.folder.store;
        let mut store = Store::open(path, &self.folder.config, Access::Write)?;
        write_copy_of(&store, &project.workspace, id)?;
        // Asked again, so that the rules of the project count from the start.
        store.copy_of = CopyOf::read(&store.path(""));
        store.objects.take_all_of(&project.objects)?;
        store.save_record(began.clone())?;
        Ok(store)
    }

    fn make(&mut self, copy: &Copy, from: Snapshot) -> Result<Copy> {
        let hidden = copy.hidden_path();
        let began = began(from, 1, &copy.name);
        let mut store = self.new_store(&hidden, &copy.id, &began)?;
        let state = fill(&mut store, &self.folder.config, &began)?;
        let project = &mut self.folder.store;
        adopt(project, &store, state.root, began.root)?;
        project.objects.finish()?;
        let project_at = project.snapshots().last().map_or(0, |last| last.sequence);
        // Windows does not rename a folder in which files are open.
        drop(store);

        let place = self.find(&copy.name)?;
        self.list.copies[place].points.push(Point {
            base: state.root,
            project_at,
            copy_at: state.sequence,
            ..Point::default()
        });
        self.save_list()?;
        self.put_in_place(place)
    }

    /// Gives a complete copy its name.
    fn put_in_place(&mut self, place: usize) -> Result<Copy> {
        let copy = &self.list.copies[place];
        let hidden = copy.hidden_path();
        crash_point();
        // Nobody else can have put something there, unless without CodeLapse.
        if fs::exists(&copy.path) {
            fs::remove_dir(&copy.path).with_context(|| format!("{} exists already", copy.path))?;
        }
        fs::rename_folder(&hidden, &copy.path)
            .with_context(|| format!("Cannot create {}", copy.path))?;
        crash_point();
        let (from, to) = (parent(&hidden), parent(&copy.path));
        let _ = fs::sync_dir(to);
        if from != to {
            let _ = fs::sync_dir(from);
        }
        let copy = &mut self.list.copies[place];
        copy.unfinished = false;
        copy.spare_in.clear();
        self.save_list()?;
        Ok(self.list.copies[place].clone())
    }

    // ---- Looking at them ----

    pub fn look(&mut self, config_of: ConfigOf) -> Result<Vec<Seen>> {
        let state = self.folder.state(String::new(), true)?;
        let mut seen = Vec::new();
        for copy in &self.list.copies {
            let found = self.look_at(copy, &state, config_of);
            seen.push(Seen {
                copy: copy.clone(),
                found,
            });
        }
        Ok(seen)
    }

    fn look_at(&self, copy: &Copy, state: &Snapshot, config_of: ConfigOf) -> Result<Work> {
        let project = &self.folder.store;
        if copy.removing {
            bail!("It is being deleted");
        }
        let mut folder = copy.open(&project.workspace, config_of)?;
        let now = folder.state(String::new(), true)?;
        let base = Since {
            project,
            copy: &folder.store,
            project_root: state.root,
            copy_root: now.root,
        }
        .last_common(&mut copy.points.clone())?;
        let differing = |from, to| -> Result<Vec<Differing>> {
            differing_across(project, Some(&folder.store), from, to)
        };
        let mut open = copy.unsettled.clone();
        open.retain(|one| one.is_open(&folder.store.workspace));
        Ok(Work {
            changed: paths(differing(base, now.root)?),
            behind: differing(base, state.root)?.len(),
            unsettled: open.into_iter().map(|one| one.path).collect(),
            skipped: now.skipped,
        })
    }

    // ---- Bringing changes over ----

    /// Brings what was done in a copy into the project, or changes nothing if both
    /// changed the same.
    pub fn merge(&mut self, name: &str, config_of: ConfigOf, for_show: bool) -> Result<Brought> {
        self.bring(name, Side::Project, config_of, for_show)
    }

    /// Brings what is new in the project into a copy. Where both changed the same, the
    /// copy gets both versions.
    pub fn update(&mut self, name: &str, config_of: ConfigOf, for_show: bool) -> Result<Brought> {
        self.bring(name, Side::Copy, config_of, for_show)
    }

    fn bring(
        &mut self,
        name: &str,
        into: Side,
        config_of: ConfigOf,
        for_show: bool,
    ) -> Result<Brought> {
        let place = self.find(name)?;
        let mut entry = self.list.copies[place].clone();
        let name = entry.name.clone();
        let mut copy = entry.open(self.path(), config_of)?;
        let mut brought = Brought {
            copy: entry.clone(),
            ..Brought::default()
        };
        entry
            .unsettled
            .retain(|one| one.is_open(&copy.store.workspace));
        if !entry.unsettled.is_empty() {
            brought.outcome = Outcome::Unsettled;
            brought.clashes = entry.unsettled.iter().map(still_open).collect();
            return Ok(brought);
        }

        let title = match into {
            Side::Project => format!("copy {name} into the project"),
            Side::Copy => format!("the project into copy {name}"),
        };
        let of_copy = copy.state(format!("Before merging {title}"), for_show)?;
        let of_project = self
            .folder
            .state(format!("Before merging {title}"), for_show)?;
        let base = Since {
            project: &self.folder.store,
            copy: &copy.store,
            project_root: of_project.root,
            copy_root: of_copy.root,
        }
        .last_common(&mut entry.points)?;

        let (from, state) = match into {
            Side::Project => (&copy.store, &of_copy),
            Side::Copy => (&self.folder.store, &of_project),
        };
        let to = match into {
            Side::Project => &self.folder.store,
            Side::Copy => &copy.store,
        };
        let plan = bring::plan(&Wish {
            to,
            from,
            state,
            base,
            files: match into {
                Side::Project => of_project.root,
                Side::Copy => of_copy.root,
            },
            into_copy: into == Side::Copy,
        })?;
        let changes = plan.files.changes();
        brought.added = changes.added.clone();
        brought.modified = changes.modified.clone();
        brought.deleted = changes.deleted.clone();
        brought.merged = changes.those_in(&plan.merged);
        brought.skipped = state.skipped.clone();
        let unsettled = plan.unsettled();
        let same = plan.same();
        let is_refused = plan.is_blocked || into == Side::Project && !plan.clashes.is_empty();
        brought.clashes = plan.clashes;
        if is_refused {
            brought.outcome = Outcome::Refused;
            if !for_show {
                for list in [
                    &mut brought.added,
                    &mut brought.modified,
                    &mut brought.deleted,
                    &mut brought.merged,
                ] {
                    list.clear();
                }
            }
            return Ok(brought);
        }
        if for_show {
            return Ok(brought);
        }
        plan.files.store_contents(&changes)?;

        // What both have from now on, unless one side only seems to have deleted it.
        let mut next = state.root;
        let project = &self.folder.store;
        if into == Side::Project {
            adopt(project, &copy.store, next, base)?;
        }
        if !plan.left_out.is_empty() {
            let mut files = project.flatten(&next)?;
            files.extend(
                plan.left_out
                    .into_iter()
                    .filter_map(|(path, state)| Some((path, state?))),
            );
            next = project.put_files(&files);
        }
        let project = &mut self.folder.store;
        project.objects.finish()?;
        if next == base && changes.is_empty() {
            return Ok(brought);
        }
        project.also_needed = vec![base, next];
        if !unsettled.is_empty() {
            // First, so that two versions never look like a finished file.
            entry.unsettled = unsettled;
            self.list.copies[place].unsettled = entry.unsettled.clone();
            self.save_list()?;
        }

        let mut point = Point {
            base: next,
            into,
            same,
            ..Point::default()
        };
        if !changes.is_empty() {
            let target = match into {
                Side::Project => &mut self.folder,
                Side::Copy => &mut copy,
            };
            let near = match into {
                Side::Project => &of_project,
                Side::Copy => &of_copy,
            };
            let wish = Writing {
                near,
                before: format!("Before merging {title}"),
                after: details(format!("Merged {title}")),
                step: Step {
                    agent: COPY.into(),
                    session: name.clone(),
                    tool: match into {
                        Side::Project => "merge".into(),
                        Side::Copy => "update".into(),
                    },
                    ..Step::default()
                },
            };
            let written = write(&mut target.store, &target.config, changes, wish)?;
            crash_point();
            if let Some(Snapshot {
                id,
                step: Some(step),
                ..
            }) = &written.snapshot
            {
                point.step = id.clone();
                (point.before, point.after) = (step.before, step.after);
            }
            brought.snapshot = written.snapshot;
        }
        let project = &mut self.folder.store;
        if into == Side::Copy {
            for listing in [point.before, point.after] {
                adopt(project, &copy.store, listing, NO_HASH)?;
            }
            project.objects.finish()?;
        }
        point.project_at = self.folder.newest();
        point.copy_at = copy.newest();
        entry.points.push(point);
        forget_oldest(&mut entry.points);
        self.list.copies[place] = entry;
        self.save_list()?;
        Ok(brought)
    }

    // ---- Deleting one ----

    /// Deletes a copy. Without force it refuses if the project does not have all the
    /// work in it.
    pub fn remove(
        &mut self,
        name: &str,
        force: bool,
        here: &str,
        config_of: ConfigOf,
    ) -> Result<Copy> {
        let place = self.find(name)?;
        let copy = self.list.copies[place].clone();
        if is_under(here, &copy.path) {
            bail!("You are inside {}. Go to another folder first", copy.path);
        }
        if fs::lstat(&copy.path).is_ok_and(|stat| stat.is_dir()) {
            // Closed again at once, as Windows does not rename a folder in use.
            drop(
                copy.open(self.path(), config_of)
                    .context("Nothing was deleted")?,
            );
            if !force {
                self.check_nothing_lost(&copy, config_of)?;
            }
            self.list.copies[place].removing = true;
            self.save_list()?;
            let hidden = copy.hidden_path();
            if let Err(err) = fs::rename_folder(&copy.path, &hidden) {
                self.list.copies[place].removing = false;
                self.save_list()?;
                return Err(err).with_context(|| {
                    format!(
                        "Cannot delete {}, and nothing was changed. A program may be using it",
                        copy.path
                    )
                });
            }
            crash_point();
            self.tidy()?;
        } else {
            self.list.copies.remove(place);
            self.save_list()?;
        }
        Ok(copy)
    }

    fn check_nothing_lost(&mut self, copy: &Copy, config_of: ConfigOf) -> Result<()> {
        let name = &copy.name;
        let state = self.folder.state(String::new(), true)?;
        let work = self.look_at(copy, &state, config_of).with_context(|| {
            format!("It is not known what is in copy {name}. Use --force to delete it anyway")
        })?;
        let mut lost = work.changed;
        lost.extend(work.skipped.into_iter().map(|skipped| skipped.path));
        if !lost.is_empty() {
            bail!(
                "Copy {name} has work that is not in the project: {}. Merge it first with: codelapse copy merge {name}. Or use --force to lose it",
                crate::util::name_some(&lost)
            );
        }
        Ok(())
    }
}

/// Writes the files of its only snapshot into a new copy, and returns what is there then.
/// Not all of a snapshot can be restored everywhere, such as links on Windows. What did
/// not get here was not deleted by the copy.
fn fill(store: &mut Store, config: &Config, began: &Snapshot) -> Result<Snapshot> {
    restore(store, config, began, &[], false)?;
    crash_point();
    let about = details(began.description.clone());
    save::state_as_written(store, config, about, began.root)
}

/// Copies what a folder listing refers to from one store to another, apart from what
/// is as in a listing that the other one has.
fn adopt(to: &Store, from: &Store, root: Hash, known: Hash) -> Result<()> {
    if root == known || root == NO_HASH {
        return Ok(());
    }
    start_threads();
    let known = match known {
        NO_HASH => Vec::new(),
        known => to.read_tree(&known)?,
    };
    adopt_folder(to, from, root, &known)?;
    to.objects.check()
}

fn adopt_folder(to: &Store, from: &Store, root: Hash, known: &[TreeEntry]) -> Result<()> {
    let entries = from.read_tree(&root)?;
    entries.par_iter().try_for_each(|entry| {
        let had = known.binary_search_by(|had| had.name.cmp(&entry.name));
        let had = had.ok().map(|i| &known[i]);
        if had.is_some_and(|had| had.hash == entry.hash && had.kind == entry.kind) {
            return Ok(());
        }
        if entry.kind == Kind::Dir {
            // What is known can be a file there.
            let had = had.filter(|had| had.kind == Kind::Dir);
            let had = had.map(|had| to.read_tree(&had.hash)).transpose()?;
            return adopt_folder(to, from, entry.hash, &had.unwrap_or_default());
        }
        if !to.objects.has(&entry.hash) {
            to.objects.put(&from.objects.get(&entry.hash)?);
        }
        Ok(())
    })?;
    to.objects.put_listing(&encode(&entries));
    Ok(())
}

/// Each keeps content in the store that nothing else may need any more.
fn forget_oldest(points: &mut Vec<Point>) {
    const MOST: usize = 40;
    let old = points.len().saturating_sub(MOST);
    points.drain(..old);
}

// ---- What both had last ----

struct Since<'a> {
    project: &'a Store,
    copy: &'a Store,
    project_root: Hash,
    copy_root: Hash,
}

impl Since<'_> {
    fn store_of(&self, side: Side) -> (&Store, Hash) {
        match side {
            Side::Project => (self.project, self.project_root),
            Side::Copy => (self.copy, self.copy_root),
        }
    }

    /// The files that both sides had last, as a listing in the project's store, which
    /// may not be there for good yet. It notes in the points which of them are gone.
    ///
    /// If what a merge or an update brought is gone again, it was not deleted by the
    /// other side. So it is taken out of these files as well, and put in again if it
    /// comes back.
    fn last_common(&self, points: &mut [Point]) -> Result<Hash> {
        let Some(last) = points.last() else {
            bail!("It is not known where this copy began");
        };
        let base = last.base;
        let since = [last.project_at, last.copy_at];
        let undos =
            [Side::Project, Side::Copy].map(|side| steps::undos_for_copies(self.store_of(side).0));
        let current = |side| self.store_of(side).0.current();
        // Which steps are undone, going by the undos that these files build on.
        let undone = |side: Side, counts: &dyn Fn(i64) -> bool| {
            let undos = undos[side as usize].iter().cloned();
            steps::still_undone(undos.filter(|undo| counts(undo.sequence)))
        };
        let undone_now = [Side::Project, Side::Copy]
            .map(|side| undone(side, &|sequence| current(side).builds_on(sequence)));
        let at = |point: &Point| [point.project_at, point.copy_at][point.into as usize];
        let is_gone = |point: &Point| {
            undone_now[point.into as usize].contains(&point.step)
                || !current(point.into).builds_on(at(point))
        };
        // The last point knows already what happened to single files before it.
        let is_file_gone = |point: &Point, path: &str| {
            let since = since[point.into as usize];
            let builds_on = |sequence| current(point.into).file_builds_on(path, sequence, since);
            !builds_on(at(point)) || undone(point.into, &builds_on).contains(&point.step)
        };

        let mut files: Option<FileMap> = None;
        for i in (1..points.len()).rev() {
            let point = &points[i];
            let is_gone = is_gone(point);
            let is_moved = is_gone != point.gone;
            let has_files_back = current(point.into).has_files_back(since[point.into as usize]);
            if !is_moved && (is_gone || !has_files_back) {
                continue;
            }
            let read = |listing| match listing {
                NO_HASH => Ok(FileMap::new()),
                listing => self.project.flatten(&listing),
            };
            let (before, after) = (read(point.before)?, read(point.after)?);
            let mut common = match files.take() {
                Some(files) => files,
                None => self.project.flatten(&base)?,
            };
            let mut bases = points[..i].iter().rev().map(|point| point.base);
            let known = bases.find(|base| *base != NO_HASH);
            let older = |path: &str| self.project.find_file(&known?, path);
            let changed: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
            for path in changed {
                let with = common.get(path).cloned();
                let (old, new) = (before.get(path), after.get(path));
                let state = if is_gone || is_file_gone(point, path) {
                    self.without(with, new, old, older(path))?
                } else if is_moved {
                    // It came back. If that cannot be put in, less is known, as before.
                    self.without(with.clone(), old, new, with)?
                } else {
                    continue;
                };
                set(&mut common, path, state);
            }
            // The side had these by itself, and what happened to them is not known.
            for path in &point.same {
                if is_gone || !is_moved && is_file_gone(point, path) {
                    set(&mut common, path, older(path));
                }
            }
            files = Some(common);
            if is_moved {
                points[i].gone = is_gone;
                if is_gone {
                    // These hold what is gone now.
                    points[i..]
                        .iter_mut()
                        .for_each(|point| point.base = NO_HASH);
                }
            }
        }
        Ok(match files {
            Some(files) => self.project.put_files(&files),
            None => base,
        })
    }

    /// A file without a change that was once made to it, or else as it was at an older
    /// point, which is as right but knows less.
    fn without(
        &self,
        file: State,
        after: Option<&TreeEntry>,
        before: Option<&TreeEntry>,
        older: State,
    ) -> Result<State> {
        if is_same(file.as_ref(), after) {
            return Ok(before.cloned());
        }
        if is_same(file.as_ref(), before) {
            return Ok(file);
        }
        let (Some(mut file), Some(after), Some(before)) = (file, after, before) else {
            return Ok(older);
        };
        if ![file.kind, after.kind, before.kind]
            .iter()
            .all(|kind| kind.is_regular())
        {
            return Ok(older);
        }
        let read = |entry: &TreeEntry| self.project.objects.get(&entry.hash);
        let (now, new, old) = (read(&file)?, read(after)?, read(before)?);
        let (Some(now), Some(new), Some(old)) = (as_text(&now), as_text(&new), as_text(&old))
        else {
            return Ok(older);
        };
        let Some(text) = merge(new, now, old) else {
            return Ok(older);
        };
        if file.kind == after.kind {
            file.kind = before.kind;
        }
        file.size = text.len() as i64;
        file.hash = self.project.objects.put(text.as_bytes());
        Ok(Some(file))
    }
}

fn set(files: &mut FileMap, path: &str, state: State) {
    match state {
        Some(state) => files.insert(path.to_owned(), state),
        None => files.remove(path),
    };
}

fn paths(differing: Vec<Differing>) -> Vec<String> {
    differing.into_iter().map(|(path, ..)| path).collect()
}

fn still_open(open: &Unsettled) -> Clash {
    Clash {
        path: open.path.clone(),
        reason: "it still has two versions".into(),
        kept: Some(if open.beside.is_empty() {
            bring::Kept::InFile
        } else {
            bring::Kept::Beside(open.beside.clone())
        }),
        is_outside: false,
    }
}

// ---- Answers ----

pub struct Seen {
    pub copy: Copy,
    pub found: Result<Work>,
}

/// What was done in a copy.
pub struct Work {
    /// Files that are not in the project like this.
    pub changed: Vec<String>,
    /// So many files are newer in the project.
    pub behind: usize,
    /// Files that hold two versions.
    pub unsettled: Vec<String>,
    /// Files that no snapshot has, so that they cannot be merged.
    pub skipped: Vec<Skipped>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    #[default]
    Done,
    /// Both sides changed the same, so nothing was changed.
    Refused,
    /// The copy still has files with two versions.
    Unsettled,
}

#[derive(Default)]
pub struct Brought {
    pub copy: Copy,
    pub outcome: Outcome,
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    /// Those of the modified ones that both sides had changed.
    pub merged: Vec<String>,
    pub clashes: Vec<Clash>,
    pub skipped: Vec<Skipped>,
    pub snapshot: Option<Snapshot>,
}

/// Whether a folder that the path goes through is a link, which can lead out of top.
pub fn has_link_above(top: &str, path: &str) -> bool {
    let mut ends = path.match_indices('/').map(|(end, _)| end);
    ends.any(|end| {
        let part = join(top, &path[..end]);
        fs::lstat(&part).is_ok_and(|stat| stat.kind == fs::StatKind::Link)
    })
}

/// Copies a file that snapshots do not have from the project into a new copy, unless
/// there is one already. Links are not followed.
pub fn carry(project: &str, copy: &str, path: &str) -> Result<()> {
    let to = join(copy, path);
    if fs::exists(&to) || has_link_above(copy, path) {
        return Ok(());
    }
    let data = match fs::read(&join(project, path)) {
        Err(fs::Error::NotFound | fs::Error::IsLink) => return Ok(()),
        other => other?,
    };
    let mode = match fs::lstat(&join(project, path)) {
        Ok(stat) if cfg!(unix) => Mode::Exact(stat.mode),
        _ => Mode::File,
    };
    fs::make_dirs(parent(&to))?;
    Ok(fs::create(&to, &data, mode, Sync::Batch)?)
}
