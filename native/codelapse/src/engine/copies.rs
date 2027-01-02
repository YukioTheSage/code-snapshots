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
//! The same goes for what git takes back, see went_back.rs.
//!
//! A copy and its project name each other, and both must agree before anything is
//! read or deleted: either can come from a stranger, in a cloned repository.
//! Whoever needs both stores locks that of the project first.

pub mod exchanges;
pub mod listed;
pub mod others;
mod reasons;
pub mod removed;
pub mod spares;
mod went_back;

use super::bring::{self, Clash, Kept, Moved, Unsettled, Wish};
use super::change::{Files, State, Writing, is_same, write};
use super::compare::{Differing, differing_across};
use super::objects::{NO_HASH, sha256};
use super::restore::restore;
use super::save::{self, Details};
use super::snapshot::{COPY, Step, as_hex};
use super::tree::{FileMap, encode};
use super::{Access, Config, Hash, Kind, Skipped, Snapshot, Store, TreeEntry, steps};
use crate::diff::{as_text, count, merge};
use crate::fs::{self, Mode, Sync};
use crate::git::size_of_log;
use crate::path::{base_name, is_full, is_under, join, parent};
use crate::settings::DEFAULT_LOCATION;
use crate::setup;
use crate::util::{crash_point, now_ms, random_hex, start_threads, warn};
use anyhow::{Context, Result, anyhow, bail};
use exchanges::{Common, Exchange, Past, Start};
use rayon::prelude::*;
use reasons::bring_requests;
use removed::Removed;
use serde::{Deserialize, Serialize};
use spares::{Extras, Spare, Wanted, began};
use std::collections::{BTreeMap, BTreeSet};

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
    pub id: String,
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
    /// Files that one side deleted and the other changed. They are in the copy, and
    /// nobody has said yet whether they are to stay.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    undecided: Vec<Undecided>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
struct Undecided {
    path: String,
    /// The project stands for the other side, whichever that was.
    deleted_in: Side,
    /// The copy that it was taken from. Empty for the project.
    #[serde(skip_serializing_if = "String::is_empty")]
    from: String,
    /// As the update left it. Whoever edits or deletes the file has decided.
    #[serde(with = "as_hex")]
    hash: Hash,
}

impl Undecided {
    fn shown(&self) -> Open {
        Open {
            path: self.path.clone(),
            deleted_in: match self.deleted_in {
                Side::Copy => bring::COPY,
                Side::Project if self.from.is_empty() => bring::PROJECT,
                Side::Project => bring::OTHER,
            },
            from: self.from.clone(),
        }
    }

    fn is_open(&self, workspace: &str) -> bool {
        fs::read(&join(workspace, &self.path)).is_ok_and(|data| sha256(&data) == self.hash)
    }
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
    /// Files that the other side had renamed, by both names. What the changed side had
    /// in the old one was put in the new one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    moved: Vec<String>,
    /// The change came from another copy, and the project may not have it.
    #[serde(skip_serializing_if = "is_false")]
    taken: bool,
    /// It was taken back, and the points after it know that. It can still come back.
    #[serde(skip_serializing_if = "is_false")]
    gone: bool,
}

/// Nothing if it is not text. A file that is not there is an empty one.
fn text_of(data: Option<Option<Vec<u8>>>) -> Option<String> {
    match data {
        Some(data) => as_text(&data?).map(str::to_owned),
        None => Some(String::new()),
    }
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
    /// What went from one folder to another, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    exchanges: Vec<Exchange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    spares: Vec<Spare>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    removed: Vec<Removed>,
    wanted: Wanted,
    /// Why there are fewer spares than there should be.
    #[serde(skip_serializing_if = "String::is_empty")]
    problem: String,
}

fn load(store: &Store) -> Result<List> {
    load_from(&store.path(""))
}

fn load_from(store_dir: &str) -> Result<List> {
    let path = join(store_dir, LIST);
    let data = match fs::read(&path) {
        Err(fs::Error::NotFound) => return Ok(List::default()),
        other => other.with_context(|| format!("Cannot read {path}"))?,
    };
    let mut list: List =
        serde_json::from_slice(&data).with_context(|| format!("{path} is damaged"))?;
    // It can be made by a stranger, and folders are named after these.
    let mut copies = list.copies.iter();
    let is_right =
        copies.all(|copy| is_id(&copy.id) && is_full(&copy.path) && check_name(&copy.name).is_ok());
    if !is_right
        || !list.spares.iter().all(Spare::is_right)
        || !list.removed.iter().all(Removed::is_right)
    {
        bail!("{path} is damaged");
    }
    list.complete();
    Ok(list)
}

/// The store of the copy with this name. The list can be made by a stranger, so the copy
/// has to name this project, too.
pub fn store_of(project: &Store, name: &str) -> Option<String> {
    let list = load(project).ok()?;
    let copy = list.copies.into_iter().find(|copy| copy.name == name)?;
    let dir = project.path("");
    let place = crate::path::inside(&project.workspace, dir.trim_end_matches('/'))?;
    let dir = join(&copy.path, &place);
    let of = CopyOf::read(&dir)?;
    (of.id == copy.id && fs::is_same_folder(&of.project, &project.workspace)).then_some(dir)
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
    // One that comes back is merged like any other.
    let removed = list.removed.iter().map(|removed| &removed.copy);
    let points = list.copies.iter().chain(removed);
    let points = points.flat_map(|copy| &copy.points);
    let hashes = points.flat_map(|point| [point.base, point.before, point.after]);
    let exchanged = list.exchanges.iter();
    let exchanged = exchanged.flat_map(|one| [one.files, one.before, one.after]);
    let hashes = hashes.chain(exchanged);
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

    /// The names of all copies but this one.
    pub fn others(&self, name: &str) -> Vec<String> {
        let names = self.list.copies.iter().map(|copy| &copy.name);
        let others = names.filter(|other| !other.eq_ignore_ascii_case(name));
        others.cloned().collect()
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
        changed |= self.settle_removed();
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
            None => {
                let state = self.folder.state(format!("Before copy {name}"), false)?;
                self.notice_git(&state, false)?;
                state
            }
        };
        let project = Past::new(exchanges::PROJECT, &self.folder.store);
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
        let project = match self.folder.newest() {
            newest if newest == from.sequence => project,
            _ => project.at(from.sequence),
        };
        if let Some((copy, extras)) = self.take_spare(&copy, &from)? {
            self.note_begin(&copy, &project, from.sequence)?;
            return Ok((copy, Some(extras)));
        }
        self.list.copies.push(copy.clone());
        self.save_list()?;
        let sequence = from.sequence;
        let made = self.make(&copy, from);
        if made.is_err() {
            // It has no name yet, so this deletes it.
            if let Err(err) = self.tidy() {
                warn(format!("Warning: {err:#}"));
            }
        }
        let made = made?;
        self.note_begin(&made, &project, sequence)?;
        Ok((made, None))
    }

    /// Notes what a new copy got from the project. If this is stopped before, only that
    /// is known which its first point says.
    fn note_begin(&mut self, copy: &Copy, project: &Past, sequence: i64) -> Result<()> {
        let Some(point) = copy.points.last() else {
            return Ok(());
        };
        let start = Start {
            from: exchanges::PROJECT.into(),
            to: copy.id.clone(),
            from_at: sequence,
            knows: project.known(&self.list.exchanges),
            known: exchanges::Known::default(),
        };
        self.list.note(
            start,
            point.base,
            point.copy_at,
            String::new(),
            [NO_HASH; 2],
        );
        self.save_list()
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
        self.notice_git(&state, true)?;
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
        let (folder, now, base) = self.last_common(copy, config_of)?;
        let differing = |from, to| -> Result<Vec<Differing>> {
            differing_across(project, Some(&folder.store), from, to)
        };
        let workspace = &folder.store.workspace;
        let mut open = copy.unsettled.clone();
        open.retain(|one| one.is_open(workspace));
        let mut undecided = copy.undecided.clone();
        undecided.retain(|one| one.is_open(workspace));
        let changed = differing(base, now.root)?;
        let changed_at = changed.iter().filter(|(_, _, now)| now.is_some());
        let changed_at = changed_at.filter_map(|(path, ..)| {
            let stat = fs::lstat(&join(workspace, path)).ok()?;
            Some(stat.mtime / 1_000_000)
        });
        let changed_at = changed_at.max();
        let agents: BTreeSet<_> = steps::of_agents(&folder.store)
            .map(|(_, step)| step.agent.clone())
            .collect();
        Ok(Work {
            changed_at,
            changed: paths(changed),
            behind: differing(base, state.root)?.len(),
            unsettled: open,
            undecided: undecided.iter().map(Undecided::shown).collect(),
            agents: agents.into_iter().collect(),
            under_way: steps::under_way(&folder.store),
            only_here: self.only_in_copy(&copy.id, state, (&folder.store, &now))?,
            skipped: now.skipped,
        })
    }

    /// Opens a copy. Returns it with its files as they are now, and the ones that both had last.
    fn last_common(&self, copy: &Copy, config_of: ConfigOf) -> Result<(Folder, Snapshot, Hash)> {
        let project = &self.folder.store;
        if copy.removing {
            bail!("It is being deleted");
        }
        let mut folder = copy.open(&project.workspace, config_of)?;
        let now = folder.state(String::new(), true)?;
        let base = Since {
            project,
            copy: &folder.store,
        }
        .last_common(&mut copy.points.clone())?;
        Ok((folder, now, base))
    }

    /// What was changed in a copy, file by file, and by which agents.
    /// Only the first files are read.
    pub fn compare(
        &mut self,
        name: &str,
        most_read: usize,
        config_of: ConfigOf,
    ) -> Result<Compared> {
        /// Every step is read for this.
        const STEPS: usize = 500;
        let copy = self.list.copies[self.find(name)?].clone();
        let state = self.folder.state(String::new(), true)?;
        self.notice_git(&state, true)?;
        let (folder, now, base) = self.last_common(&copy, config_of)?;
        let (project, store) = (&self.folder.store, &folder.store);

        let mut agents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (_, step) in steps::of_agents(store).take(STEPS) {
            for listing in [step.before, step.after] {
                for path in store.flatten(&listing)?.into_keys() {
                    agents.entry(path).or_default().insert(step.agent.clone());
                }
            }
        }
        let mut files = Vec::new();
        for (path, before, after) in differing_across(project, Some(store), base, now.root)? {
            let agents = agents.remove(&path).unwrap_or_default();
            let is_read = files.len() < most_read;
            let read = |entry: &TreeEntry| {
                if !is_read {
                    return None;
                }
                let mut stores = [store, project].into_iter();
                let has = stores.find(|store| store.objects.has(&entry.hash));
                let data = match has {
                    Some(store) => store.objects.get(&entry.hash).ok(),
                    None => fs::read(&join(&store.workspace, &path)).ok(),
                };
                data.filter(|_| entry.kind.is_regular())
            };
            files.push(Changed {
                is_new: before.is_none(),
                is_gone: after.is_none(),
                before: text_of(before.as_ref().map(read)),
                after: text_of(after.as_ref().map(read)),
                agents: agents.into_iter().collect(),
                path,
            });
        }
        Ok(Compared { copy, files })
    }

    // ---- Conflicts ----

    /// Takes the version of one side where a file in a copy has two, or where only one
    /// side still has the file. Everything else in the file stays.
    pub fn settle(
        &mut self,
        name: &str,
        path: &str,
        keep_copy: bool,
        config_of: ConfigOf,
    ) -> Result<Settled> {
        let place = self.find(name)?;
        let entry = self.list.copies[place].clone();
        let mut copy = entry.open(self.path(), config_of)?;
        let workspace = copy.store.workspace.clone();
        let mut two = entry.unsettled.iter();
        let two = two.find(|one| one.path == path && one.is_open(&workspace));
        let mut undecided = entry.undecided.iter();
        let undecided = undecided.find(|one| one.path == path && one.is_open(&workspace));
        let from = two.map(|one| &one.from[..]);
        let from = from.or(undecided.map(|one| &one.from[..]));
        let side = match from.unwrap_or_default() {
            _ if keep_copy => bring::COPY.to_owned(),
            "" => bring::PROJECT.to_owned(),
            name => format!("copy {name}"),
        };
        let title = format!("Settled {path} with the version of the {side}");
        let near = copy.state(format!("Before: {title}"), false)?;

        let mut files = Files::new(&copy.store, None);
        let none = FileMap::new();
        let by_hand = || anyhow!("Nothing was changed. {path} has to be settled by hand");
        let now = |files: &mut Files, path: &str| files.now(path, &none).map_err(|_| by_hand());
        if let Some(two) = two {
            if two.beside.is_empty() {
                let file = now(&mut files, path)?.with_context(by_hand)?;
                let data = files.content(path, &file.hash)?;
                let text = as_text(&data).and_then(|text| two.take_version(text, keep_copy));
                let text = text.with_context(|| {
                    format!(
                        "Nothing was changed. The lines around the versions in {path} were edited, so finish it by hand"
                    )
                })?;
                let (hash, size) = files.make(text.into_bytes());
                files
                    .wanted
                    .insert(path.to_owned(), Some(TreeEntry { hash, size, ..file }));
            } else {
                let other = now(&mut files, &two.beside)?;
                if !keep_copy {
                    now(&mut files, path)?;
                    files.wanted.insert(path.to_owned(), other);
                }
                files.wanted.insert(two.beside.clone(), None);
            }
        } else if let Some(one) = undecided {
            if (one.deleted_in == Side::Copy) == keep_copy {
                now(&mut files, path)?;
                files.wanted.insert(path.to_owned(), None);
            } else {
                let list = &mut self.list.copies[place].undecided;
                list.retain(|one| one.path != path);
                self.save_list()?;
            }
        } else {
            bail!("Copy {} has no conflict in {path}", entry.name);
        }

        let changes = files.changes();
        let mut snapshot = None;
        if !changes.is_empty() {
            files.store_contents(&changes)?;
            let wish = Writing {
                near: &near,
                before: format!("Before: {title}"),
                after: details(title),
                step: Step {
                    agent: COPY.into(),
                    session: entry.name.clone(),
                    tool: "settle".into(),
                    ..Step::default()
                },
            };
            snapshot = write(&mut copy.store, &copy.config, changes, wish)?.snapshot;
        }
        let entry = &self.list.copies[place];
        let two = entry.unsettled.iter().filter(|one| one.is_open(&workspace));
        let undecided = entry.undecided.iter().filter(|one| one.is_open(&workspace));
        Ok(Settled {
            left: two.count() + undecided.count(),
            copy: entry.clone(),
            snapshot,
        })
    }

    // ---- Bringing changes over ----

    /// Brings what was done in a copy into the project, or changes nothing if both
    /// changed the same.
    pub fn merge(&mut self, name: &str, config_of: ConfigOf, for_show: bool) -> Result<Brought> {
        self.bring(name, Side::Project, None, config_of, for_show)
    }

    /// Brings what is new in the project into a copy. Where both changed the same, the
    /// copy gets both versions.
    pub fn update(&mut self, name: &str, config_of: ConfigOf, for_show: bool) -> Result<Brought> {
        self.bring(name, Side::Copy, None, config_of, for_show)
    }

    /// Brings what was done in another copy so far into a copy, like an update.
    pub fn take(
        &mut self,
        name: &str,
        from: &str,
        config_of: ConfigOf,
        for_show: bool,
    ) -> Result<Brought> {
        self.bring(name, Side::Copy, Some(from), config_of, for_show)
    }

    fn bring(
        &mut self,
        name: &str,
        into: Side,
        other: Option<&str>,
        config_of: ConfigOf,
        for_show: bool,
    ) -> Result<Brought> {
        let place = self.find(name)?;
        let mut entry = self.list.copies[place].clone();
        let name = entry.name.clone();
        let other = other.map(|other| self.find(other)).transpose()?;
        if other == Some(place) {
            bail!("Copy {name} is the one that this is for. Name another one");
        }
        let other = other.map(|other| self.list.copies[other].clone());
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

        if let Some(other) = &other {
            let mut open = other.unsettled.iter();
            if open.any(|one| one.is_open(&other.path)) {
                bail!(
                    "Nothing was changed. Copy {0} still has two versions of some files, which have to be settled there first. \"codelapse copy list\" names them",
                    other.name
                );
            }
        }

        let title = match (into, &other) {
            (_, Some(other)) => format!("copy {} into copy {name}", other.name),
            (Side::Project, _) => format!("copy {name} into the project"),
            (Side::Copy, _) => format!("the project into copy {name}"),
        };
        let of_copy = copy.state(format!("Before merging {title}"), for_show)?;
        // The side that is not this copy.
        let mut taken = match &other {
            Some(other) => Some(other.open(self.path(), config_of)?),
            None => None,
        };
        let of_other = taken
            .as_mut()
            .unwrap_or(&mut self.folder)
            .state(format!("Before merging {title}"), for_show)?;
        if taken.is_none() {
            brought.gone_by_git = self.notice_git(&of_other, for_show)?;
        }
        let shared = Since {
            project: &self.folder.store,
            copy: &copy.store,
        }
        .last_common(&mut entry.points)?;

        let other_folder = taken.as_ref().unwrap_or(&self.folder);
        let other_id = other
            .as_ref()
            .map_or(exchanges::PROJECT, |other| &other.id[..]);
        let sides = [
            (&copy.store, &of_copy, &entry.id[..]),
            (&other_folder.store, &of_other, other_id),
        ];
        let [(to, now, to_id), (from, state, from_id)] = match into {
            Side::Copy => sides,
            Side::Project => [sides[1], sides[0]],
        };
        let start = Start {
            from: from_id.to_owned(),
            to: to_id.to_owned(),
            from_at: state.sequence,
            knows: Past::new(from_id, from).known(&self.list.exchanges),
            known: Past::new(to_id, to).known(&self.list.exchanges),
        };
        let is_at_work = |copy: &Copy| {
            let config = config_of(&copy.path).ok();
            let dir = config.map(|config| join(&join(&copy.path, &config.location), "store"));
            let task = dir.and_then(|dir| steps::last_task(&dir));
            task.is_some_and(|task| task.is_at_work)
        };
        brought.is_from_at_work = other.as_ref().is_some_and(is_at_work);
        if into == Side::Project {
            let others = start.others(&self.list.exchanges);
            let copies = self.list.copies.iter();
            let copies = copies.filter(|copy| others.contains(&copy.id));
            let along = copies.map(|copy| Along {
                name: copy.name.clone(),
                is_at_work: is_at_work(copy),
            });
            brought.along = along.collect();
            let carriers = start.carriers(&self.list.exchanges);
            let copies = self.list.copies.iter();
            let copies = copies.filter(|copy| carriers.contains(&copy.id));
            brought.carried_by = copies.map(|copy| copy.name.clone()).collect();
        }
        let project = &self.folder.store;
        let folders = [(to_id, to), (from_id, from)];
        let all = self.list.with_places_gone_back_to(project, folders)?;
        let known = folders.map(|(id, store)| Past::new(id, store).known(&all));
        let common = Common::new(
            project,
            to,
            [to.current().clone(), from.current().clone()],
            &all,
            [&known[0], &known[1]],
        );
        let base = match &other {
            Some(_) => common.files(now.root)?,
            None => shared,
        };
        let plan = bring::plan(&Wish {
            to,
            from,
            state,
            base,
            files: now.root,
            into_copy: into == Side::Copy,
            other: other.as_ref().map_or("", |other| &other.name),
            common: &common,
        })?;
        let changes = plan.files.changes();
        brought.added = changes.added.clone();
        brought.modified = changes.modified.clone();
        brought.deleted = changes.deleted.clone();
        brought.merged = changes.those_in(&plan.merged);
        brought.skipped = state.skipped.clone();
        let unsettled = plan.unsettled();
        let undecided = plan.clashes.iter().filter_map(|clash| {
            let file = plan.files.wanted.get(&clash.path)?.as_ref()?;
            let is_kept = clash.kept == Some(Kept::Only);
            is_kept.then(|| Undecided {
                path: clash.path.clone(),
                from: other
                    .as_ref()
                    .map_or(String::new(), |other| other.name.clone()),
                hash: file.hash,
                deleted_in: match clash.deleted_in {
                    Some(bring::COPY) => Side::Copy,
                    _ => Side::Project,
                },
            })
        });
        let undecided: Vec<_> = undecided.collect();
        let moved = plan.moved.iter().filter(|moved| moved.is_theirs);
        let moved = moved.flat_map(|moved| [moved.from.clone(), moved.to.clone()]);
        let moved: Vec<_> = moved.collect();
        let same = plan.same();
        brought.moved = plan.moved;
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
        let root = state.root;
        let mut next = root;
        let project = &self.folder.store;
        if into == Side::Project {
            adopt(project, &copy.store, next, base)?;
        } else if let Some(taken) = &taken {
            adopt(project, &taken.store, next, shared)?;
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
        // A third copy can have work of this one that it has taken back since. Then it
        // counts that the other side has seen it without.
        let is_seen = start.is_seen(&self.list.exchanges);
        if next == base && changes.is_empty() && is_seen {
            return Ok(brought);
        }
        project.also_needed = vec![shared, next];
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
            moved,
            ..Point::default()
        };
        if taken.is_some() {
            // The project does not have it yet.
            point.base = shared;
            point.taken = true;
            point.same.clear();
        }
        if !changes.is_empty() {
            let target = match into {
                Side::Project => &mut self.folder,
                Side::Copy => &mut copy,
            };
            let near = match into {
                Side::Project => &of_other,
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
                        _ if taken.is_some() => "take".into(),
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
        if let Some(merge) = &brought.snapshot {
            let (from, to) = match into {
                Side::Project => (&copy, &self.folder),
                Side::Copy => (taken.as_ref().unwrap_or(&self.folder), &copy),
            };
            // The files are there. Why they are so is less important.
            if to.config.save_requests
                && let Err(err) =
                    bring_requests(&from.store, &root, &to.store, merge, &brought.moved)
            {
                warn(format!(
                    "Warning: it is not known here for which requests these lines were written: {err:#}"
                ));
            }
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
        let to_at = match into {
            Side::Project => point.project_at,
            Side::Copy => point.copy_at,
        };
        let around = [point.before, point.after];
        self.list
            .note(start, next, to_at, point.step.clone(), around);
        if let (Side::Project, Some(last)) = (into, self.list.exchanges.last_mut()) {
            last.git_log = size_of_log(&self.folder.store.workspace);
        }
        entry.points.push(point);
        forget_oldest(&mut entry.points);
        match into {
            // The project has the files as they were left, so that is decided.
            Side::Project => entry.undecided.clear(),
            Side::Copy => {
                let is_new = |one: &Undecided| undecided.iter().all(|new| new.path != one.path);
                entry
                    .undecided
                    .retain(|one| is_new(one) && one.is_open(&copy.store.workspace));
                entry.undecided.extend(undecided);
            }
        }
        self.list.copies[place] = entry;
        self.save_list()?;
        Ok(brought)
    }

    // ---- Deleting one ----

    /// Deletes a copy. What exists only there is kept, and returned, unless it is to be
    /// deleted for good. Without force it refuses if the project does not have all the
    /// work in it.
    pub fn remove(
        &mut self,
        name: &str,
        force: bool,
        for_good: bool,
        here: &str,
        config_of: ConfigOf,
    ) -> Result<(Copy, Option<Removed>)> {
        let place = self.find(name)?;
        let copy = self.list.copies[place].clone();
        if is_under(here, &copy.path) {
            bail!("You are inside {}. Go to another folder first", copy.path);
        }
        if !fs::lstat(&copy.path).is_ok_and(|stat| stat.is_dir()) {
            self.list.copies.remove(place);
            self.save_list()?;
            return Ok((copy, None));
        }
        // Closed again at once, as Windows does not rename a folder in use.
        drop(
            copy.open(self.path(), config_of)
                .context("Nothing was deleted")?,
        );
        if setup::is_running(&self.notes(&copy.path)) {
            bail!(
                "The setup command is still running in copy {}. Wait until it is done, or stop it",
                copy.name
            );
        }
        let (work, only_here) = match self.unmerged(&copy, config_of) {
            Ok((work, only_here)) => (Ok(work), only_here),
            Err(err) => (Err(err), Vec::new()),
        };
        if !force {
            let lost = work.as_ref().map_err(|err| {
                anyhow!("It is not known what is in copy {name}: {err:#}. Use --force to remove it anyway, which you can undo for 30 days")
            })?;
            if !lost.is_empty() {
                bail!(
                    "Copy {name} has work that is not in the project: {}. Merge it first with: codelapse copy merge {name}. Or use --force, which you can undo for 30 days",
                    crate::util::name_some(lost)
                );
            }
        }
        if !for_good {
            let (found, _) = self.look_at_left_out(&copy, config_of)?;
            let is_known = work.is_ok();
            let mut changed = work.unwrap_or_default();
            // It was merged, but the project does not have it any more.
            changed.extend(only_here);
            let is_all_known = is_known && changed.is_empty();
            if !is_all_known || !found.at_risk.is_empty() || found.is_unsure {
                let removed = self.keep(place, changed, found, config_of)?;
                return Ok((copy, Some(removed)));
            }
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
        Ok((copy, None))
    }

    /// The files in a copy that the project does not have like this, and then those that
    /// it had and somebody took out again.
    fn unmerged(&mut self, copy: &Copy, config_of: ConfigOf) -> Result<(Vec<String>, Vec<String>)> {
        let state = self.folder.state(String::new(), true)?;
        self.notice_git(&state, true)?;
        let work = self.look_at(copy, &state, config_of)?;
        let mut lost = work.changed;
        lost.extend(work.skipped.into_iter().map(|skipped| skipped.path));
        let mut only_here = work.only_here;
        only_here.retain(|path| !lost.contains(path));
        Ok((lost, only_here))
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
}

impl Since<'_> {
    fn store_of(&self, side: Side) -> &Store {
        match side {
            Side::Project => self.project,
            Side::Copy => self.copy,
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
            [Side::Project, Side::Copy].map(|side| steps::undos_for_copies(self.store_of(side)));
        let current = |side| self.store_of(side).current();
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
                let is_renamed = point.moved.contains(path);
                let state = if is_renamed && (is_gone || is_file_gone(point, path)) {
                    // One side had it with the changes of the other, which both never had.
                    older(path)
                } else if is_renamed {
                    continue;
                } else if is_gone || is_file_gone(point, path) {
                    self.without(with, new, old, older(path))?
                } else if is_moved && point.taken {
                    // It came back in the copy, and the project may still lack it.
                    continue;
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
            Kept::InFile
        } else {
            Kept::Beside(open.beside.clone())
        }),
        is_outside: false,
        deleted_in: None,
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
    pub unsettled: Vec<Unsettled>,
    /// Files that one side deleted and the other changed.
    pub undecided: Vec<Open>,
    /// When a changed file was last written, in ms. Unknown if files were only deleted.
    pub changed_at: Option<i64>,
    /// The agents that worked in it, if their steps are saved.
    pub agents: Vec<String>,
    /// What they are doing at this moment.
    pub under_way: Vec<String>,
    /// Files that were merged, and that somebody took out of the project again.
    pub only_here: Vec<String>,
    /// Files that no snapshot has, so that they cannot be merged.
    pub skipped: Vec<Skipped>,
}

/// A file of which nobody has said yet whether it is to stay.
pub struct Open {
    pub path: String,
    /// The side that deleted it.
    pub deleted_in: &'static str,
    /// The copy that it was taken from. Empty for the project.
    pub from: String,
}

pub struct Compared {
    pub copy: Copy,
    pub files: Vec<Changed>,
}

/// A file that was changed in a copy.
pub struct Changed {
    pub path: String,
    pub is_new: bool,
    pub is_gone: bool,
    /// The text that both had last, and the one in the copy. Nothing if it is not text.
    pub before: Option<String>,
    pub after: Option<String>,
    pub agents: Vec<String>,
}

impl Changed {
    pub fn lines(&self) -> Option<(usize, usize)> {
        Some(count(self.before.as_ref()?, self.after.as_ref()?))
    }
}

pub struct Settled {
    pub copy: Copy,
    /// So many conflicts are left in the copy.
    pub left: usize,
    pub snapshot: Option<Snapshot>,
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
    /// Files with a new name on one side, that also have the changes of the other.
    pub moved: Vec<Moved>,
    pub clashes: Vec<Clash>,
    pub skipped: Vec<Skipped>,
    pub snapshot: Option<Snapshot>,
    /// Other copies whose work came along and is new to the project.
    pub along: Vec<Along>,
    /// Copies that brought some of this work into the project before.
    pub carried_by: Vec<String>,
    /// The agent in the copy that this was taken from has not given its answer yet.
    pub is_from_at_work: bool,
    /// Files with merged work that git has taken out of the project since. Said once.
    pub gone_by_git: Vec<String>,
}

/// Another copy whose work is part of what was merged.
pub struct Along {
    pub name: String,
    /// Its agent has not given its answer yet.
    pub is_at_work: bool,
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
