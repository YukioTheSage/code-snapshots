//! What an AI agent did, step by step, and how to take one step back.
//!
//! A step is one call of a tool: an edit, or a command. The agent's program
//! tells before and after each. Before it, the workspace is saved if anything in
//! it is new, so that work of others is not taken for the agent's. After it, the
//! workspace is saved again, and the record of that snapshot also holds which
//! files the step changed, as they were and as it left them.
//!
//! Taking a step back does not go back in time. It looks at each file the step
//! changed as it is now, and takes out what the step put in. Edits by others,
//! also in the same file, stay. Where that is not clear, nothing is changed.

use super::absent::{Absences, Reason};
use super::cleanup::InUse;
use super::compare::differing;
use super::restore::{Found, Journal, Planner, carry_out, keep_unsaved_work, look_at};
use super::save::{self, Details};
use super::snapshot::Step;
use super::tree::FileMap;
use super::{Config, Hash, Kind, Snapshot, Store, TreeEntry};
use crate::diff::{as_text, merge};
use crate::fs::{self, Mode};
use crate::path::{is_under, join};
use crate::util::{crash_point, now_ms, warn};
use anyhow::{Context, Result, bail};
use hashbrown::{HashMap, HashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The file with what is under way.
const RUNNING: &str = "agents";
/// A step that never ended, because the agent was closed, is forgotten.
const LONGEST: i64 = 24 * 60 * 60 * 1000;
/// Both let the limits delete these before what somebody saved on purpose.
const TAGS: [&str; 2] = ["auto", "agent"];
/// How the keys start of steps that the agent's program gave no ID.
pub const NO_ID: &str = "#";

/// A step as the agent's program describes it.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Work {
    /// What tells it from others in the same session.
    pub key: String,
    pub agent: String,
    pub session: String,
    /// Which helper of the agent does it. Empty for the agent itself.
    pub worker: String,
    pub turn: String,
    pub tool: String,
    /// For people: "Claude Code: Edit src/a.ts".
    pub title: String,
    /// The only files it can change. A command does not say.
    pub files: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Started {
    #[serde(flatten)]
    work: Work,
    /// The newest snapshot when it began.
    before: String,
    at: i64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Turn {
    session: String,
    id: String,
    at: i64,
}

/// What is under way. Without it only the borders between steps are less
/// certain, so a damaged file counts as an empty one.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Running {
    steps: Vec<Started>,
    /// For agents that do not number the messages of the user.
    turns: Vec<Turn>,
}

impl Running {
    fn load(store: &Store) -> Running {
        let data = fs::read(&store.path(RUNNING)).unwrap_or_default();
        let mut running: Running = serde_json::from_slice(&data).unwrap_or_default();
        let oldest = now_ms() - LONGEST;
        running.steps.retain(|step| step.at > oldest);
        running.turns.retain(|turn| turn.at > oldest);
        running
    }

    fn save(&self, store: &Store) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        fs::write_soon(&store.path(RUNNING), &data, &store.tmp_dir(), Mode::File)
            .context("Cannot save what the agent is doing")
    }

    fn turn_of(&self, work: &Work) -> String {
        if !work.turn.is_empty() {
            return work.turn.clone();
        }
        let mut turns = self.turns.iter();
        let found = turns.find(|turn| turn.session == work.session);
        found.map(|turn| turn.id.clone()).unwrap_or_default()
    }
}

/// The snapshots that a limit must not delete now, however many others are saved
/// meanwhile: what steps under way began with, and the steps since then, which
/// would else count as theirs.
pub fn in_use(store: &Store) -> HashSet<String> {
    needed(store, &Running::load(store).steps)
}

fn needed(store: &Store, steps: &[Started]) -> HashSet<String> {
    let mut ids: HashSet<String> = steps.iter().map(|step| step.before.clone()).collect();
    let began = store
        .snapshots()
        .iter()
        .find(|snapshot| ids.contains(&snapshot.id));
    if let Some(began) = began.map(|began| began.sequence) {
        let since = store.snapshots().iter();
        let since = since.filter(|other| other.sequence > began && other.step.is_some());
        ids.extend(since.map(|other| other.id.clone()));
    }
    ids
}

/// Lets go of what only a step needed that is over now. All of that may be
/// deleted at once, or the limit would not be reached again.
fn release(store: &mut Store, before: usize, running: &Running) {
    let ids = needed(store, &running.steps);
    store.in_use = Some(InUse {
        released: before.saturating_sub(ids.len()),
        ids,
    });
}

fn details(description: String) -> Details {
    Details {
        description,
        tags: TAGS.map(str::to_owned).to_vec(),
        ..Details::default()
    }
}

/// The user has sent a message. Steps that did not end were stopped, and what
/// changed since then can be the user's. Helpers go on in the background.
pub fn begin_turn(store: &mut Store, config: &Config, session: &str, id: &str) -> Result<()> {
    let mut running = Running::load(store);
    let used = needed(store, &running.steps).len();
    let is_over = |work: &Work| work.session == session && work.worker.is_empty();
    running.steps.retain(|step| !is_over(&step.work));
    running.turns.retain(|turn| turn.session != session);
    running.turns.push(Turn {
        session: session.to_owned(),
        id: id.to_owned(),
        at: now_ms(),
    });
    running.save(store)?;
    release(store, used, &running);
    tidy(store, config)
}

/// Keeps the limits when no save does it.
fn tidy(store: &mut Store, config: &Config) -> Result<()> {
    let is_needed = store.in_use.as_ref().is_some_and(|used| used.released > 0);
    let newest = store.snapshots().last().map(|newest| newest.id.clone());
    match newest {
        Some(newest) if is_needed => store.prune(config, &newest, ""),
        _ => Ok(()),
    }
}

/// Before a step: saves what is new, so that it does not count as the agent's.
pub fn begin(store: &mut Store, config: &Config, work: Work) -> Result<()> {
    let mut running = Running::load(store);
    // Some programs also run the hooks that were set up for another one.
    let is_told_twice = |step: &Started| {
        step.work.session == work.session
            && step.work.key == work.key
            && (step.work.agent != work.agent || !work.key.starts_with(NO_ID))
    };
    if running.steps.iter().any(is_told_twice) {
        return Ok(());
    }
    let saved = save::create_if_changed(store, config, details(format!("Before {}", work.title)))?;
    let before = match saved {
        Some(snapshot) => snapshot.id,
        None => match store.last_full_snapshot() {
            Some(last) => last.id.clone(),
            None => return Ok(()),
        },
    };
    running.steps.push(Started {
        work,
        before,
        at: now_ms(),
    });
    running.save(store)
}

/// After a step: saves the workspace with what the step changed. Nothing if it
/// changed no files.
pub fn end(store: &mut Store, config: &Config, work: &Work) -> Result<Option<Snapshot>> {
    let mut running = Running::load(store);
    let is_it = |step: &Started| step.work.session == work.session && step.work.key == work.key;
    // A program that gives no ID may also show its input in another way now.
    let is_like_it = |step: &Started| {
        work.key.starts_with(NO_ID)
            && step.work.session == work.session
            && step.work.agent == work.agent
            && step.work.tool == work.tool
    };
    let steps = || running.steps.iter();
    let at = steps()
        .position(is_it)
        .or_else(|| steps().position(is_like_it));
    // Without a beginning there is no telling what the step did.
    let Some(at) = at else {
        return Ok(None);
    };
    let started = running.steps.remove(at);
    let saved = finish(store, config, started, &running)?;
    running.save(store)?;
    Ok(saved)
}

/// The agent, or one of its helpers, has stopped. What it did not end was cut off,
/// and counts as done.
pub fn end_all(store: &mut Store, config: &Config, session: &str, worker: &str) -> Result<()> {
    let mut running = Running::load(store);
    let is_its = |step: &Started| step.work.session == session && step.work.worker == worker;
    while let Some(at) = running.steps.iter().position(is_its) {
        let started = running.steps.remove(at);
        finish(store, config, started, &running)?;
        running.save(store)?;
    }
    Ok(())
}

fn finish(
    store: &mut Store,
    config: &Config,
    started: Started,
    others: &Running,
) -> Result<Option<Snapshot>> {
    let Started { work, before, .. } = started;
    let turn = others.turn_of(&work);
    let title = work.title.clone();
    let used = in_use(store).len();
    release(store, used, others);
    let saved = save::create_for_step(store, config, details(title), |store, now| {
        // It can only be gone if somebody deleted it.
        let Some(before) = store.snapshot(&before) else {
            return Ok(None);
        };
        let (old, new, overlaps) = changed_by(store, before, now, &work, others)?;
        if old.is_empty() && new.is_empty() {
            return Ok(None);
        }
        Ok(Some(Step {
            before: store.put_files(&old),
            after: store.put_files(&new),
            agent: work.agent,
            session: work.session,
            turn,
            tool: work.tool,
            overlaps,
            undoes: Vec::new(),
        }))
    })?;
    if saved.is_none() {
        tidy(store, config)?;
    }
    Ok(saved.filter(|snapshot| snapshot.step.is_some()))
}

/// The files a step changed, as they were and as they are, and whether another
/// one could have changed them.
fn changed_by(
    store: &Store,
    before: &Snapshot,
    now: &Snapshot,
    work: &Work,
    others: &Running,
) -> Result<(FileMap, FileMap, bool)> {
    let mut changed: BTreeMap<String, (Option<TreeEntry>, Option<TreeEntry>)> =
        differing(store, before.root, now.root)?
            .into_iter()
            .map(|(path, old, new)| (path, (old, new)))
            .collect();

    // What other steps did in the meantime is theirs. This one starts from there.
    let mut overlaps = false;
    let since = store.snapshots().iter();
    for other in since.filter(|other| other.sequence > before.sequence) {
        let Some(step) = &other.step else { continue };
        let after = store.flatten(&step.after)?;
        let mut paths: BTreeSet<_> = after.keys().cloned().collect();
        paths.extend(store.flatten(&step.before)?.into_keys());
        for path in paths {
            if let Some((old, _)) = changed.get_mut(&path) {
                *old = after.get(&path).cloned();
            }
        }
        overlaps |= step.overlaps;
    }
    changed.retain(|_, (old, new)| !is_same(old.as_ref(), new.as_ref()));

    let is_named = |files: &[String], path: &str| {
        files.iter().any(|file| {
            is_under(path, file)
                || store.case_insensitive && is_under(&path.to_lowercase(), &file.to_lowercase())
        })
    };
    if let Some(files) = &work.files {
        changed.retain(|path, _| is_named(files, path));
        overlaps = false;
    } else {
        for other in &others.steps {
            match &other.work.files {
                Some(files) => changed.retain(|path, _| !is_named(files, path)),
                None => overlaps = true,
            }
        }
    }

    // A file can also come and go because the rules for what is saved changed.
    let mut absent_before = Absences::new(store, before)?;
    let mut absent_now = Absences::new(store, now)?;
    let (mut old_files, mut new_files) = (FileMap::new(), FileMap::new());
    for (path, (old, new)) in changed {
        let reason = match (&old, &new) {
            (None, Some(_)) => absent_before.reason(&path)?,
            (Some(_), None) => absent_now.reason(&path)?,
            _ => Reason::Gone,
        };
        if reason != Reason::Gone {
            continue;
        }
        if let Some(old) = old {
            old_files.insert(path.clone(), old);
        }
        if let Some(new) = new {
            new_files.insert(path, new);
        }
    }
    Ok((old_files, new_files, overlaps))
}

fn is_same(a: Option<&TreeEntry>, b: Option<&TreeEntry>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.kind == b.kind && a.hash == b.hash,
        _ => false,
    }
}

// ---- Looking back ----

/// The steps that were taken back, and not brought back since.
pub fn undone(store: &Store) -> HashSet<&str> {
    let mut undone = HashSet::new();
    for snapshot in store.snapshots().iter().rev() {
        if let Some(step) = &snapshot.step
            && !undone.contains(snapshot.id.as_str())
        {
            undone.extend(step.undoes.iter().map(String::as_str));
        }
    }
    undone
}

/// The step a user means by an ID or by "last", with the others of the same
/// message if whole_turn is set. Newest first.
pub fn find(store: &Store, typed: &str, whole_turn: bool) -> Result<Vec<Snapshot>> {
    let undone = undone(store);
    let is_open = |snapshot: &&Snapshot| {
        let step = snapshot.step.as_ref();
        step.is_some_and(|step| step.undoes.is_empty()) && !undone.contains(snapshot.id.as_str())
    };
    let newest_first = || store.snapshots().iter().rev();
    let found = if typed == "last" {
        let last = newest_first().find(is_open);
        last.context("There is no step of an agent to undo")?
    } else {
        store.find_snapshot(typed)?
    };
    let Some(step) = &found.step else {
        bail!(
            "Snapshot {} is not a step of an agent. \"codelapse agent steps\" lists them. To go back to a snapshot, use: codelapse snapshot restore",
            found.id
        );
    };
    if !whole_turn {
        return Ok(vec![found.clone()]);
    }
    if step.turn.is_empty() {
        bail!("It is not known which other steps belong to the same message");
    }
    let is_of_turn = |other: &&Snapshot| {
        other
            .step
            .as_ref()
            .is_some_and(|other| other.session == step.session && other.turn == step.turn)
    };
    Ok(newest_first()
        .filter(is_open)
        .filter(is_of_turn)
        .cloned()
        .collect())
}

// ---- Taking steps back ----

/// A file that somebody changed since, so that the step cannot be taken out of it.
pub struct Conflict {
    pub path: String,
    pub reason: &'static str,
}

#[derive(Default)]
pub struct Undone {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    /// Those of the modified ones that keep edits made since.
    pub merged: Vec<String>,
    pub conflicts: Vec<Conflict>,
    pub backup_id: Option<String>,
    /// The snapshot after it, which can be undone like any other step.
    pub snapshot: Option<Snapshot>,
}

/// What to do about files that cannot be told apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    ChangeNothing,
    LeaveThem,
}

type State = Option<TreeEntry>;

/// Files as they are, and as they are to be.
struct TakeBack<'a> {
    store: &'a Store,
    found: BTreeMap<String, Option<Found>>,
    wanted: BTreeMap<String, State>,
    /// Text that no snapshot has.
    made: HashMap<Hash, Vec<u8>>,
    merged: BTreeSet<String>,
    conflicts: BTreeMap<String, &'static str>,
}

impl TakeBack<'_> {
    /// What is at a path, as far as the steps undone so far go.
    fn now(
        &mut self,
        path: &str,
        after: &FileMap,
    ) -> Result<std::result::Result<State, &'static str>> {
        if let Some(state) = self.wanted.get(path) {
            return Ok(Ok(state.clone()));
        }
        // A folder can have become a file, or a link to somewhere else.
        for (end, _) in path.match_indices('/') {
            let folder = &path[..end];
            match fs::lstat(&join(&self.store.workspace, folder)) {
                Ok(stat) if stat.is_dir() => continue,
                Ok(_) if !after.contains_key(folder) => {
                    return Ok(Err("a folder above it was replaced since"));
                }
                Ok(_) | Err(fs::Error::NotFound) => {}
                Err(_) => return Ok(Err("it cannot be read")),
            }
            return Ok(Ok(self.remember(path, None)));
        }
        // "readme" and "README" are one file here. The step renamed it.
        let folded = path.to_lowercase();
        let is_renamed = self.store.case_insensitive
            && !after.contains_key(path)
            && after.keys().any(|other| other.to_lowercase() == folded);
        if is_renamed {
            return Ok(Ok(self.remember(path, None)));
        }
        let Ok(found) = look_at(self.store, path) else {
            return Ok(Err("it cannot be read"));
        };
        if found.is_some_and(|found| found.kind == Kind::Dir) {
            let has_files_of_step = after
                .keys()
                .any(|other| other != path && is_under(other, path));
            return Ok(if has_files_of_step {
                Ok(self.remember(path, None))
            } else {
                Err("there is a folder in its place")
            });
        }
        Ok(Ok(self.remember(path, found)))
    }

    fn remember(&mut self, path: &str, found: Option<Found>) -> State {
        self.found.insert(path.to_owned(), found);
        let state = found.map(|found| TreeEntry {
            kind: found.kind,
            hash: found.hash,
            size: found.stat.size,
            ..TreeEntry::default()
        });
        self.wanted.insert(path.to_owned(), state.clone());
        state
    }

    fn content(&self, path: &str, hash: &Hash) -> Result<Vec<u8>> {
        if let Some(data) = self.made.get(hash) {
            return Ok(data.clone());
        }
        if self.store.objects.is_stored(hash) {
            return self.store.objects.get(hash);
        }
        let data = fs::read(&join(&self.store.workspace, path));
        let data = data.with_context(|| format!("{path} cannot be read"))?;
        if super::objects::sha256(&data) != *hash {
            bail!("Nothing was changed. {path} was edited in this moment. Try again.");
        }
        Ok(data)
    }

    fn take_back(&mut self, step: &Step) -> Result<()> {
        let old = self.store.flatten(&step.before)?;
        let new = self.store.flatten(&step.after)?;
        let paths: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        for path in paths {
            let now = match self.now(path, &new)? {
                Ok(now) => now,
                Err(reason) => {
                    self.conflicts.insert(path.clone(), reason);
                    continue;
                }
            };
            match self.without(path, old.get(path), new.get(path), now)? {
                Ok(state) => {
                    self.wanted.insert(path.clone(), state);
                }
                Err(reason) => {
                    self.conflicts.insert(path.clone(), reason);
                }
            }
        }
        Ok(())
    }

    /// The file as it is now, without what a step did to it.
    fn without(
        &mut self,
        path: &str,
        old: Option<&TreeEntry>,
        new: Option<&TreeEntry>,
        now: State,
    ) -> Result<std::result::Result<State, &'static str>> {
        if is_same(now.as_ref(), new) {
            return Ok(Ok(old.cloned()));
        }
        if is_same(now.as_ref(), old) {
            return Ok(Ok(now));
        }
        let (old, new, now) = match (old, new, now) {
            (Some(old), Some(new), Some(now)) => (old, new, now),
            // Somebody deleted it since, and the edit went with it.
            (_, Some(_), None) => return Ok(Ok(None)),
            (None, ..) => return Ok(Err("it was edited after the step created it")),
            _ => return Ok(Err("it was created again after the step deleted it")),
        };
        let kinds = [old.kind, new.kind, now.kind];
        if !kinds.iter().all(|kind| kind.is_regular()) {
            return Ok(Err("it was replaced after the step"));
        }
        let mut state = now.clone();
        if now.kind == new.kind {
            state.kind = old.kind;
        }
        if now.hash == new.hash {
            (state.hash, state.size) = (old.hash, old.size);
        } else if now.hash != old.hash && new.hash != old.hash {
            let (old, new, now) = (
                self.content(path, &old.hash)?,
                self.content(path, &new.hash)?,
                self.content(path, &now.hash)?,
            );
            let (Some(old), Some(new), Some(now)) = (as_text(&old), as_text(&new), as_text(&now))
            else {
                return Ok(Err("it was changed after the step and is not text"));
            };
            let Some(text) = merge(new, now, old) else {
                return Ok(Err("the same lines were changed after the step"));
            };
            let data = text.into_bytes();
            state.hash = super::objects::sha256(&data);
            state.size = data.len() as i64;
            self.made.insert(state.hash, data);
            self.merged.insert(path.to_owned());
        } else if !self.store.objects.is_stored(&now.hash) {
            // Only the permissions go back, but the file is written again.
            let data = self.content(path, &now.hash)?;
            self.made.insert(now.hash, data);
        }
        Ok(Ok(Some(state)))
    }
}

/// Takes steps back, the newest first. Everything else stays as it is.
pub fn undo(
    store: &mut Store,
    config: &Config,
    steps: &[Snapshot],
    on_conflict: OnConflict,
    for_show: bool,
) -> Result<Undone> {
    let mut work = TakeBack {
        store,
        found: BTreeMap::new(),
        wanted: BTreeMap::new(),
        made: HashMap::new(),
        merged: BTreeSet::new(),
        conflicts: BTreeMap::new(),
    };
    for step in steps.iter().filter_map(|snapshot| snapshot.step.as_ref()) {
        work.take_back(step)
            .context("Nothing was changed. The step cannot be undone")?;
    }
    let TakeBack {
        mut found,
        wanted,
        made,
        merged,
        conflicts,
        ..
    } = work;

    let mut done = Undone::default();
    let mut changes = Vec::new();
    let (mut old_files, mut new_files) = (FileMap::new(), FileMap::new());
    for (path, wanted) in wanted {
        let now = found.remove(&path).flatten();
        let state = now.map(|now| TreeEntry {
            kind: now.kind,
            hash: now.hash,
            size: now.stat.size,
            ..TreeEntry::default()
        });
        if is_same(state.as_ref(), wanted.as_ref()) {
            continue;
        }
        let list = match (&state, &wanted) {
            (None, _) => &mut done.added,
            (_, None) => &mut done.deleted,
            _ => &mut done.modified,
        };
        list.push(path.clone());
        if merged.contains(&path) && wanted.is_some() {
            done.merged.push(path.clone());
        }
        old_files.extend(state.map(|state| (path.clone(), state)));
        new_files.extend(wanted.clone().map(|wanted| (path.clone(), wanted)));
        changes.push((path, now, wanted));
    }
    done.conflicts = conflicts
        .into_iter()
        .map(|(path, reason)| Conflict { path, reason })
        .collect();
    let is_refused = on_conflict == OnConflict::ChangeNothing && !done.conflicts.is_empty();
    if for_show || is_refused || changes.is_empty() {
        return Ok(done);
    }

    let newest = &steps[0];
    let title = match steps {
        [step] => step.description.clone(),
        _ => format!("{} steps up to {}", steps.len(), newest.description),
    };
    // The undo of the undo, if this is cut short, needs this too.
    for data in made.values() {
        store.objects.put(data);
    }
    store.objects.finish()?;
    let target = Snapshot {
        id: newest.id.clone(),
        root: newest.root,
        ..Snapshot::default()
    };
    let mut planner = Planner::new(store, &target, false);
    planner.set(changes)?;
    planner.plan_writes()?;
    let mut plan = planner.finish()?;
    let reason = format!("Before undoing: {title}");
    done.backup_id = keep_unsaved_work(store, config, reason, &newest.id, &plan, None, false)?;
    carry_out(store, &mut plan.journal)?;
    crash_point();
    Journal::remove(store)?;

    let first = newest.step.as_ref();
    let step = first.map(|first| Step {
        agent: first.agent.clone(),
        session: first.session.clone(),
        tool: "undo".into(),
        undoes: steps.iter().map(|step| step.id.clone()).collect(),
        ..Step::default()
    });
    let saved = save::create_for_step(
        store,
        config,
        details(format!("Undid: {title}")),
        |store, _| {
            Ok(step.map(|step| Step {
                before: store.put_files(&old_files),
                after: store.put_files(&new_files),
                ..step
            }))
        },
    );
    match saved {
        Ok(snapshot) => done.snapshot = snapshot,
        // The files are as they should be, so this can only warn.
        Err(err) => warn(format!(
            "Warning: the step was undone, but no snapshot was made after it: {err:#}"
        )),
    }
    Ok(done)
}
