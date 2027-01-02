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
use super::change::{Files, InTheWay, State, Writing, is_same, write};
use super::cleanup::InUse;
use super::compare::differing;
use super::requests::{self, Request, id_of};
use super::save::{self, Details};
use super::snapshot::{COPY, Step, Undo};
use super::tree::FileMap;
use super::{Config, Snapshot, Store, TreeEntry};
use crate::diff::{as_text, merge};
use crate::fs::{self, Prepared, Sync};
use crate::path::{is_under, join};
use crate::util::{now_ms, warn};
use anyhow::{Context, Result, bail};
use hashbrown::HashSet;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The file with what is under way.
const RUNNING: &str = "agents";
/// A step that never ended, because the agent was closed, is forgotten.
const LONGEST: i64 = 24 * 60 * 60 * 1000;
/// Both let the limits delete these before what somebody saved on purpose.
pub const TAGS: [&str; 2] = ["auto", "agent"];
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
    /// Snapshots from this one on were saved since it began. After a restore, there can
    /// be others that are newer than the one before.
    since: i64,
    at: i64,
    /// A command that has ended left out what it changed, as an edit of the same file went
    /// on. That can be in the files of this step now.
    #[serde(skip_serializing_if = "is_false")]
    is_shared: bool,
}

/// What an edit makes of a file with this text, or of no file. Nothing if that is not known.
pub type Makes<'a> = &'a dyn Fn(&str, Option<&str>) -> Option<String>;

impl Started {
    /// Nobody tells which files it changes.
    fn is_command(&self) -> bool {
        self.work.files.is_none()
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Turn {
    session: String,
    id: String,
    at: i64,
    /// What the user asked for, cut short. Only the last request of a session is kept.
    #[serde(skip_serializing_if = "String::is_empty")]
    request: String,
    /// The whole message, until it is known whether files change after it. See requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    asked: Option<Request>,
    /// The agent has given its answer.
    #[serde(skip_serializing_if = "is_false")]
    is_over: bool,
    /// When it began or ended its last step.
    #[serde(skip_serializing_if = "is_zero")]
    seen: i64,
    /// Other IDs for the same message. The agent's program sends messages of its own, such
    /// as that a command in the background has ended, and the agent goes on with its task.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<String>,
    /// The helper that works in this folder, if the agent itself is in another one.
    #[serde(skip_serializing_if = "String::is_empty")]
    helper: String,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

impl Turn {
    fn is(&self, session: &str, id: &str) -> bool {
        self.session == session && (self.id == id || self.also.iter().any(|also| also == id))
    }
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
        Running::load_from(&store.path(""))
    }

    fn load_from(store_dir: &str) -> Running {
        let data = fs::read(&join(store_dir, RUNNING)).unwrap_or_default();
        let mut running: Running = serde_json::from_slice(&data).unwrap_or_default();
        let oldest = now_ms() - LONGEST;
        running.steps.retain(|step| step.at > oldest);
        running.turns.retain(|turn| turn.at > oldest);
        running
    }

    fn save(&self, store: &Store) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        // A power cut also ends the agent, so this does not wait for the drive.
        let path = store.path(RUNNING);
        Prepared::write(&path, &data, &store.tmp_dir(), requests::MODE, Sync::None)
            .and_then(Prepared::put_in_place)
            .context("Cannot save what the agent is doing")
    }

    fn turn_of(&self, work: &Work) -> String {
        self.message(&work.session, &work.turn)
    }

    /// Where a step is that ends now.
    fn place_of(&self, work: &Work) -> Option<usize> {
        let is_it = |step: &Started| step.work.session == work.session && step.work.key == work.key;
        // A program that gives no ID may also show its input in another way now.
        let is_like_it = |step: &Started| {
            work.key.starts_with(NO_ID)
                && step.work.session == work.session
                && step.work.agent == work.agent
                && step.work.tool == work.tool
        };
        let steps = || self.steps.iter();
        steps()
            .position(is_it)
            .or_else(|| steps().position(is_like_it))
    }

    /// The message of the user that this ID is for, or the last one if there is no ID.
    fn message(&self, session: &str, id: &str) -> String {
        let mut turns = self.turns.iter();
        let found = turns.find(|turn| match id {
            "" => turn.session == session,
            id => turn.is(session, id),
        });
        found.map_or(id, |turn| &turn.id[..]).to_owned()
    }

    /// An agent does something, so it has not finished, whatever it said before.
    fn sees(&mut self, session: &str) {
        for turn in self.turns.iter_mut().filter(|turn| turn.session == session) {
            (turn.seen, turn.is_over) = (now_ms(), false);
        }
    }
}

/// The snapshots that a limit must not delete now, however many others are saved
/// meanwhile: what steps under way began with, and the steps since then, which
/// would else count as theirs.
pub fn in_use(store: &Store) -> HashSet<String> {
    held(store, &Running::load(store).steps)
}

/// The same, with the states of the files that tests are compared with, see repair.
fn held(store: &Store, steps: &[Started]) -> HashSet<String> {
    let mut ids = needed(store, steps);
    ids.extend(super::repair::kept(store));
    ids
}

/// Deletes above the limits what was in use until now. So many were in use before.
pub fn let_go(store: &mut Store, config: &Config, before: usize) -> Result<()> {
    release(store, before, &Running::load(store));
    tidy(store, config)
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
    let ids = held(store, &running.steps);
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

/// A message of the user.
#[derive(Default)]
pub struct Asked {
    pub id: String,
    /// In short, for agents in other copies.
    pub request: String,
    /// Who was asked, and the whole message, if the user wants that kept.
    pub whole: Option<(String, String)>,
}

/// The user has sent a message. Steps that did not end were stopped, and what
/// changed since then can be the user's. Helpers go on in the background.
pub fn begin_turn(store: &mut Store, config: &Config, session: &str, asked: Asked) -> Result<()> {
    let mut running = Running::load(store);
    let used = held(store, &running.steps).len();
    let is_over = |work: &Work| work.session == session && work.worker.is_empty();
    running.steps.retain(|step| !is_over(&step.work));
    running.turns.retain(|turn| turn.session != session);
    let whole = asked.whole.map(|(agent, request)| Request {
        id: requests::make_id(session, &asked.id),
        agent,
        session: session.to_owned(),
        turn: asked.id.clone(),
        timestamp: now_ms(),
        request,
        ..Request::default()
    });
    running.turns.push(Turn {
        session: session.to_owned(),
        id: asked.id,
        at: now_ms(),
        asked: whole,
        request: asked.request,
        ..Turn::default()
    });
    running.save(store)?;
    release(store, used, &running);
    tidy(store, config)
}

/// An agent that was started in another folder is about to do something in this one, by
/// itself or through a helper. What it was asked is known only there.
pub fn come_from(store: &Store, their_store: &str, session: &str, helper: &str) -> Result<()> {
    let mut theirs = Running::load_from(their_store).turns.into_iter();
    let Some(turn) = theirs.rfind(|turn| turn.session == session) else {
        return Ok(());
    };
    let mut running = Running::load(store);
    let is_it = |here: &Turn| {
        let is_same = here.session == session && here.id == turn.id && here.also == turn.also;
        is_same && here.helper == helper && !here.is_over
    };
    if running.turns.iter().any(is_it) {
        return Ok(());
    }
    running.turns.retain(|here| here.session != session);
    running.turns.push(Turn {
        helper: helper.to_owned(),
        is_over: false,
        at: now_ms(),
        ..turn
    });
    running.save(store)
}

/// The agent's program has told the agent something in a message with this ID. That is not
/// from the user, whose last message still says what the agent works on.
pub fn go_on(store: &Store, session: &str, id: &str) -> Result<()> {
    const MOST: usize = 100;
    let mut running = Running::load(store);
    let mut turns = running.turns.iter_mut();
    let Some(turn) = turns.find(|turn| turn.session == session) else {
        return Ok(());
    };
    (turn.seen, turn.is_over) = (now_ms(), false);
    if !id.is_empty() && !turn.is(session, id) {
        turn.also.push(id.to_owned());
        let old = turn.also.len().saturating_sub(MOST);
        turn.also.drain(..old);
    }
    running.save(store)
}

/// Whether an agent of this session did something in the folder with this store.
pub fn knows_session(store_dir: &str, session: &str) -> bool {
    let running = Running::load_from(store_dir);
    running.turns.iter().any(|turn| turn.session == session)
        || running
            .steps
            .iter()
            .any(|step| step.work.session == session)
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
    running.sees(&work.session);
    running.steps.push(Started {
        work,
        before,
        since: store.next_sequence(),
        at: now_ms(),
        is_shared: false,
    });
    running.save(store)
}

/// The newest snapshot when a step began that has not ended yet.
pub fn began_with(store: &Store, work: &Work) -> Option<String> {
    let running = Running::load(store);
    let at = running.place_of(work)?;
    Some(running.steps[at].before.clone())
}

/// After a step: saves the workspace with what the step changed. Nothing if it
/// changed no files.
pub fn end(
    store: &mut Store,
    config: &Config,
    work: &Work,
    makes: Makes,
) -> Result<Option<Snapshot>> {
    let mut running = Running::load(store);
    // Without a beginning there is no telling what the step did.
    let Some(at) = running.place_of(work) else {
        return Ok(None);
    };
    let started = running.steps.remove(at);
    running.sees(&work.session);
    let saved = finish(store, config, started, &mut running, makes)?;
    running.save(store)?;
    Ok(saved)
}

/// The agent, or one of its helpers, has stopped. What it did not end was cut off,
/// and counts as done. Returns the steps that changed something.
pub fn end_all(
    store: &mut Store,
    config: &Config,
    session: &str,
    worker: &str,
) -> Result<Vec<Snapshot>> {
    let mut running = Running::load(store);
    let mut ended = Vec::new();
    let is_its = |step: &Started| step.work.session == session && step.work.worker == worker;
    while let Some(at) = running.steps.iter().position(is_its) {
        let started = running.steps.remove(at);
        ended.extend(finish(store, config, started, &mut running, &|_, _| None)?);
        running.save(store)?;
    }
    let mut turns = running.turns.iter_mut();
    let turn = turns.find(|turn| turn.session == session && !turn.is_over);
    if let Some(turn) = turn.filter(|turn| worker.is_empty() || turn.helper == worker) {
        turn.is_over = true;
        running.save(store)?;
    }
    Ok(ended)
}

/// What the agent said at the end. It is only kept if the request was.
pub fn answered(store: &Store, session: &str, turn: &str, answer: &str) -> Result<()> {
    request_id(store, session, turn).map_or(Ok(()), |id| requests::answer(store, &id, answer))
}

/// The ID of a message. Some programs do not number them, so it is the last one then.
pub fn request_id(store: &Store, session: &str, turn: &str) -> Option<String> {
    let id = Running::load(store).message(session, turn);
    (!id.is_empty()).then(|| requests::make_id(session, &id))
}

/// Forgets the message with this ID, or all, where the agent may still be at work on it.
pub fn forget_asked(store: &Store, id: Option<&str>) -> Result<()> {
    let mut running = Running::load(store);
    let mut found = false;
    for turn in &mut running.turns {
        if id.is_none_or(|id| id == requests::make_id(&turn.session, &turn.id)) {
            found |= turn.asked.take().is_some() || !turn.request.is_empty();
            turn.request.clear();
        }
    }
    if found {
        running.save(store)?;
    }
    super::peers::forget_asked(store, |session, turn| {
        id.is_none_or(|id| id == requests::make_id(session, turn))
    })
}

fn finish(
    store: &mut Store,
    config: &Config,
    started: Started,
    others: &mut Running,
    makes: Makes,
) -> Result<Option<Snapshot>> {
    let turn = others.turn_of(&started.work);
    let title = started.work.title.clone();
    let used = in_use(store).len();
    release(store, used, others);
    let others_run = started.is_shared || others.steps.iter().any(Started::is_command);
    let mut shared = Vec::new();
    let saved = save::create_for_step(store, config, details(title), |store, now| {
        // It can only be gone if somebody deleted it.
        let Some(before) = store.snapshot(&started.before) else {
            return Ok((None, others_run || started.is_command()));
        };
        let Changed {
            old,
            new,
            overlaps,
            left,
        } = changed_by(store, before, now, &started, others, makes)?;
        shared = left;
        // What is left out of the step can still be from it.
        let during_command = others_run || !shared.is_empty();
        if old.is_empty() && new.is_empty() {
            return Ok((None, during_command));
        }
        let work = started.work;
        let step = Step {
            before: store.put_files(&old),
            after: store.put_files(&new),
            agent: work.agent,
            session: work.session,
            turn,
            tool: work.tool,
            overlaps,
            undoes: Vec::new(),
        };
        Ok((Some(step), during_command))
    })?;
    if saved.is_none() {
        tidy(store, config)?;
    }
    for other in &mut others.steps {
        other.is_shared |= match &other.work.files {
            Some(files) => shared.iter().any(|path| is_named(store, files, path)),
            None => !shared.is_empty(),
        };
    }
    let saved = saved.filter(|snapshot| snapshot.step.is_some());
    if let Some(id) = saved.as_ref().and_then(|saved| id_of(saved.step.as_ref()?)) {
        let mut asked = others.turns.iter().filter_map(|turn| turn.asked.as_ref());
        // The step itself is safe, whatever comes of this.
        if let Some(asked) = asked.find(|asked| asked.id == id)
            && let Err(err) = requests::add(store, asked)
        {
            warn(format!("Warning: {err:#}"));
        }
    }
    Ok(saved)
}

/// A file as it was when a step began, with only the change that another step made to it
/// since. What else had changed by then stays out, as it is from the step itself. Nothing
/// if the two cannot be told apart.
fn with_change_of(
    store: &Store,
    old: Option<&TreeEntry>,
    first: Option<&TreeEntry>,
    after: Option<&TreeEntry>,
) -> Result<Option<Option<TreeEntry>>> {
    if is_same(old, first) || is_same(first, after) {
        let result = if is_same(old, first) { after } else { old };
        return Ok(Some(result.cloned()));
    }
    let (Some(old), Some(first), Some(after)) = (old, first, after) else {
        return Ok(None);
    };
    if [old, first, after].iter().any(|one| !one.kind.is_regular()) {
        return Ok(None);
    }
    let read = |one: &TreeEntry| store.objects.get(&one.hash);
    let (old, first, then) = (read(old)?, read(first)?, read(after)?);
    let texts = (as_text(&first), as_text(&old), as_text(&then));
    let (Some(first), Some(old), Some(then)) = texts else {
        return Ok(None);
    };
    Ok(merge(first, old, then).map(|text| {
        Some(TreeEntry {
            hash: store.objects.put(text.as_bytes()),
            size: text.len() as i64,
            ..after.clone()
        })
    }))
}

fn is_named(store: &Store, files: &[String], path: &str) -> bool {
    files.iter().any(|file| {
        is_under(path, file)
            || store.case_insensitive && is_under(&path.to_lowercase(), &file.to_lowercase())
    })
}

/// A file as it would be without an edit, if it holds more than the edit makes of it. That
/// is then from somebody else. Nothing if the two cannot be told apart.
fn without_edit(
    store: &Store,
    old: Option<&TreeEntry>,
    new: Option<&TreeEntry>,
    makes: &dyn Fn(Option<&str>) -> Option<String>,
) -> Result<Option<Option<TreeEntry>>> {
    let Some(new) = new.filter(|new| new.kind.is_regular()) else {
        return Ok(None);
    };
    let new = store.objects.get(&new.hash)?;
    let data = match old {
        Some(old) if old.kind.is_regular() => Some(store.objects.get(&old.hash)?),
        Some(_) => return Ok(None),
        None => None,
    };
    let text = match &data {
        Some(data) => match as_text(data) {
            Some(text) => Some(text),
            None => return Ok(None),
        },
        None => None,
    };
    let (Some(new), Some(made)) = (as_text(&new), makes(text)) else {
        return Ok(None);
    };
    if made == new {
        return Ok(Some(old.cloned()));
    }
    let (Some(old), Some(text)) = (old, text) else {
        return Ok(None);
    };
    Ok(merge(&made, new, text).map(|text| {
        Some(TreeEntry {
            hash: store.objects.put(text.as_bytes()),
            size: text.len() as i64,
            ..old.clone()
        })
    }))
}

struct Changed {
    /// The files as they were, and as they are.
    old: FileMap,
    new: FileMap,
    /// Another step could have changed them, too.
    overlaps: bool,
    /// Files that changed as well, but that somebody else edits at this moment.
    left: Vec<String>,
}

/// The files a step changed.
fn changed_by(
    store: &Store,
    before: &Snapshot,
    now: &Snapshot,
    started: &Started,
    others: &Running,
    makes: Makes,
) -> Result<Changed> {
    let mut changed: BTreeMap<String, (Option<TreeEntry>, Option<TreeEntry>)> =
        differing(store, before.root, now.root)?
            .into_iter()
            .map(|(path, old, new)| (path, (old, new)))
            .collect();

    // What other steps did in the meantime is theirs. This one starts from there.
    let mut overlaps = started.is_shared;
    let since = started.since.max(before.sequence + 1);
    let others_since = store.snapshots().iter();
    for other in others_since.filter(|other| other.sequence >= since) {
        let Some(step) = &other.step else { continue };
        let (first, after) = (store.flatten(&step.before)?, store.flatten(&step.after)?);
        let paths: BTreeSet<&String> = after.keys().chain(first.keys()).collect();
        for path in paths {
            if let Some((old, _)) = changed.get_mut(path) {
                let (first, after) = (first.get(path), after.get(path));
                // This one can have changed the file before the other one did.
                let both = with_change_of(store, old.as_ref(), first, after)?;
                overlaps |= both.is_none();
                *old = both.unwrap_or_else(|| after.cloned());
            }
        }
        overlaps |= step.overlaps;
    }
    changed.retain(|_, (old, new)| !is_same(old.as_ref(), new.as_ref()));

    let mut left = Vec::new();
    if let Some(files) = &started.work.files {
        overlaps = false;
        changed.retain(|path, _| is_named(store, files, path));
        for (path, (old, new)) in &mut changed {
            // Whatever a command or another edit wrote to the file is there, too.
            let is_alone = !started.is_shared
                && others.steps.iter().all(|other| {
                    let files = other.work.files.as_deref();
                    files.is_some_and(|files| !is_named(store, files, path))
                });
            if is_alone {
                continue;
            }
            let makes = |text: Option<&str>| makes(path, text);
            match without_edit(store, old.as_ref(), new.as_ref(), &makes)? {
                Some(rest) => *old = rest,
                None => overlaps = true,
            }
        }
        changed.retain(|_, (old, new)| !is_same(old.as_ref(), new.as_ref()));
    } else {
        for other in &others.steps {
            let Some(files) = &other.work.files else {
                overlaps = true;
                continue;
            };
            changed.retain(|path, _| {
                let is_other = is_named(store, files, path);
                if is_other {
                    left.push(path.clone());
                }
                !is_other
            });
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
    Ok(Changed {
        old: old_files,
        new: new_files,
        overlaps,
        left,
    })
}

// ---- Looking back ----

/// What an agent in a folder was asked last.
#[derive(Clone, Default, Debug)]
pub struct Task {
    pub request: String,
    /// It has not given its answer yet.
    pub is_at_work: bool,
}

/// The last request of one session.
#[derive(Clone, Default, Debug)]
pub struct SessionTurn {
    pub session: String,
    pub id: String,
    /// In short.
    pub request: String,
    pub at: i64,
}

/// The last request of each session that is still remembered.
pub fn session_turns(store: &Store) -> Vec<SessionTurn> {
    turns_in(&store.path(""))
}

/// The same by the folder of a store. The file is replaced as a whole, so this needs no
/// lock.
pub fn turns_in(store_dir: &str) -> Vec<SessionTurn> {
    let turns = Running::load_from(store_dir).turns.into_iter();
    turns
        .map(|turn| SessionTurn {
            session: turn.session,
            id: turn.id,
            request: turn.request,
            at: turn.at,
        })
        .collect()
}

/// Whether an agent will go on with what it did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Activity {
    AtWork,
    /// It gave its answer.
    Finished,
    /// It gave no answer, but did nothing for a while either.
    Quiet,
}

/// What the sessions of agents in a folder are doing now.
pub struct Sessions(Running);

impl Sessions {
    /// The file is replaced as a whole, so this needs no lock.
    pub fn load(store_dir: &str) -> Sessions {
        Sessions(Running::load_from(store_dir))
    }

    /// What a session does now that did its last known step then. A command can take long,
    /// but an edit that did not end for minutes was cut off. No hook tells that an agent
    /// was closed or crashed, so a command counts only for a while too: Claude Code stops
    /// one after 10 minutes, unless the user allows more.
    pub fn state(&self, session: &str, last_step: i64) -> Activity {
        const IDLE: i64 = 10 * 60 * 1000;
        const LONGEST_COMMAND: i64 = 30 * 60 * 1000;
        let is_new = |at: i64| now_ms() - at < IDLE;
        let steps = self.0.steps.iter();
        let mut steps = steps.filter(|step| step.work.session == session);
        let is_command = |step: &Started| step.work.files.is_none();
        if steps
            .any(|step| is_new(step.at) || is_command(step) && now_ms() - step.at < LONGEST_COMMAND)
        {
            return Activity::AtWork;
        }
        let turn = self.0.turns.iter().find(|turn| turn.session == session);
        match turn {
            Some(turn) if turn.is_over => Activity::Finished,
            Some(turn) if is_new(turn.at.max(turn.seen).max(last_step)) => Activity::AtWork,
            None if is_new(last_step) => Activity::AtWork,
            _ => Activity::Quiet,
        }
    }

    /// When a session began or ended its last step.
    pub fn last_seen(&self, session: &str) -> i64 {
        let turn = self.0.turns.iter().find(|turn| turn.session == session);
        turn.map_or(0, |turn| turn.seen.max(turn.at))
    }

    /// The message that a session works on, and what the user asked in it, in short.
    pub fn task(&self, session: &str) -> Option<(&str, &str)> {
        let turn = self.0.turns.iter().find(|turn| turn.session == session)?;
        Some((&turn.id, &turn.request))
    }

    /// Whether somebody else has begun to edit one of these files since then.
    pub fn others_edit(&self, files: &[String], me: (&str, &str), since: i64) -> bool {
        self.0.steps.iter().any(|step| {
            let named = step.work.files.iter().flatten();
            (&step.work.session[..], &step.work.worker[..]) != me
                && step.at >= since
                && named.into_iter().any(|file| files.contains(file))
        })
    }
}

/// See Sessions.
pub fn state_of(store: &Store, session: &str, last_step: i64) -> Activity {
    Sessions::load(&store.path("")).state(session, last_step)
}

/// When a step began that has not ended yet.
pub fn began_at(store: &Store, work: &Work) -> Option<i64> {
    let running = Running::load(store);
    running.place_of(work).map(|at| running.steps[at].at)
}

/// What the agents in a folder do or did last, by its store. The file is replaced as a
/// whole, so this needs no lock.
pub fn last_task(store_dir: &str) -> Option<Task> {
    let running = Running::load_from(store_dir);
    let turns = running.turns.into_iter();
    let last = turns.max_by_key(|turn| (!turn.is_over, turn.at))?;
    Some(Task {
        request: last.request,
        is_at_work: !last.is_over,
    })
}

/// Whether an agent runs a command that can change any file.
pub fn is_command_under_way(store: &Store) -> bool {
    Running::load(store).steps.iter().any(Started::is_command)
}

/// Whether an agent is about to write this file, or just did. Says which snapshots were
/// saved since the first of them began: those from this number on.
pub fn edited_since(store: &Store, path: &str) -> Option<i64> {
    let steps = Running::load(store).steps.into_iter();
    let edits = steps.filter(|step| {
        let files = step.work.files.as_deref().unwrap_or_default();
        is_named(store, files, path)
    });
    edits.map(|step| step.since).min()
}

/// What agents are doing at this moment, for people.
pub fn under_way(store: &Store) -> Vec<String> {
    let steps = Running::load(store).steps.into_iter();
    steps.map(|step| step.work.title).collect()
}

/// The steps of agents that still count, newest first. Merges and undos are not theirs.
pub fn of_agents(store: &Store) -> impl Iterator<Item = (&Snapshot, &Step)> {
    let undone = undone(store);
    let newest_first = store.snapshots().iter().rev();
    newest_first.filter_map(move |snapshot| {
        let step = snapshot.step.as_ref()?;
        let counts = step.agent != COPY && step.undoes.is_empty() && !undone.contains(&snapshot.id);
        counts.then_some((snapshot, step))
    })
}

/// The steps that were taken back, and not brought back since. An undo that a restore
/// has left behind does not count.
pub fn undone(store: &Store) -> HashSet<String> {
    let undos = store.snapshots().iter().filter_map(Undo::of);
    still_undone(undos.filter(|undo| store.current().builds_on(undo.sequence)))
}

/// Every undo of a merge or an update of a copy, oldest first, also when the limits
/// have deleted its snapshot.
pub fn undos_for_copies(store: &Store) -> Vec<Undo> {
    let there = store.snapshots().iter().filter_map(Undo::of);
    let all = there.chain(store.current().undos.iter().cloned());
    let in_order: BTreeMap<_, _> = all
        .map(|undo| ((undo.sequence, undo.id.clone()), undo))
        .collect();
    in_order.into_values().collect()
}

/// Takes them oldest first. One that was itself taken back does not count.
pub fn still_undone(undos: impl DoubleEndedIterator<Item = Undo>) -> HashSet<String> {
    let mut undone = HashSet::new();
    for undo in undos.rev() {
        if !undone.contains(&undo.id) {
            undone.extend(undo.steps);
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
    if typed.starts_with(requests::PREFIX) {
        return find_request(store, typed, &undone);
    }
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
    if step.agent == COPY {
        check_is_there(store, found, step, &undone)?;
    }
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

/// The steps for one request that still count, newest first. Only a part of the ID may
/// be typed.
fn find_request(store: &Store, typed: &str, undone: &HashSet<String>) -> Result<Vec<Snapshot>> {
    let newest_first = store.snapshots().iter().rev();
    let steps = newest_first.filter_map(|snapshot| {
        let id = id_of(snapshot.step.as_ref()?)?;
        id.starts_with(typed).then_some((id, snapshot))
    });
    let steps: Vec<(String, &Snapshot)> = steps.collect();
    let count = steps.iter().map(|(id, _)| id).collect::<HashSet<_>>().len();
    if count > 1 {
        bail!("{typed:?} matches {count} requests. Type more of the ID");
    }
    if steps.is_empty() {
        let mut merges = Vec::new();
        for request in requests::all(store) {
            if request.id.starts_with(typed) {
                merges.extend(request.gone.into_iter().map(|gone| gone.merge));
            }
        }
        let is_open = |id: &String| store.snapshot(id).is_some() && !undone.contains(id);
        if let Some(merge) = merges.into_iter().rfind(is_open) {
            bail!(
                "Nothing was changed. This was done in a copy and came with a merge. To take back all that this merge brought, also what was for other requests: codelapse agent undo {merge}"
            );
        }
        bail!(
            "There are no steps for {typed}. Those of an old request may have been deleted by the limit of snapshots. \"codelapse agent steps\" lists what is left"
        );
    }
    let open = steps.into_iter().map(|(_, snapshot)| snapshot);
    let open = open.filter(|snapshot| !undone.contains(&snapshot.id));
    let open: Vec<Snapshot> = open.cloned().collect();
    if open.is_empty() {
        bail!("Everything for {typed} was undone already");
    }
    Ok(open)
}

/// What a copy and the project both have is worked out from which merges and updates
/// are still there. So one that is gone, or that a later one has brought again, cannot
/// be undone, even if the files look as it left them.
fn check_is_there(
    store: &Store,
    found: &Snapshot,
    step: &Step,
    undone: &HashSet<String>,
) -> Result<()> {
    if undone.contains(&found.id) || !store.current().builds_on(found.sequence) {
        bail!(
            "{} was undone already, or an older snapshot was restored since. \"codelapse agent steps\" lists what came after it",
            found.id
        );
    }
    let left = store.flatten(&step.after)?;
    let since = store.snapshots().iter().rev();
    for later in since.take_while(|later| later.sequence > found.sequence) {
        let Some(other) = later.step.as_ref().filter(|step| step.agent == COPY) else {
            continue;
        };
        if undone.contains(&later.id) || !store.current().builds_on(later.sequence) {
            continue;
        }
        let brought = store.flatten(&other.after)?;
        let again = brought
            .iter()
            .find(|(path, file)| is_same(left.get(*path), Some(file)));
        if let Some((path, _)) = again {
            bail!(
                "{path} was brought again since. Undo that step instead: {}",
                later.id
            );
        }
    }
    Ok(())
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

/// Steps being taken out of the files as they are now.
struct TakeBack<'a> {
    files: Files<'a>,
    merged: BTreeSet<String>,
    conflicts: BTreeMap<String, &'static str>,
}

impl TakeBack<'_> {
    fn take_back(&mut self, step: &Step) -> Result<()> {
        let old = self.files.store.flatten(&step.before)?;
        let new = self.files.store.flatten(&step.after)?;
        let paths: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        self.files
            .look_ahead(&paths.iter().copied().collect::<Vec<_>>());
        for path in paths {
            let now = match self.files.now(path, &new) {
                Ok(now) => now,
                Err(reason) => {
                    let reason = match reason {
                        InTheWay::Above => "a folder above it was replaced since",
                        InTheWay::Folder => "there is a folder in its place",
                        InTheWay::Unreadable => "it cannot be read",
                    };
                    self.conflicts.insert(path.clone(), reason);
                    continue;
                }
            };
            match self.without(path, old.get(path), new.get(path), now)? {
                Ok(state) => {
                    self.files.wanted.insert(path.clone(), state);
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
                self.files.content(path, &old.hash)?,
                self.files.content(path, &new.hash)?,
                self.files.content(path, &now.hash)?,
            );
            let (Some(old), Some(new), Some(now)) = (as_text(&old), as_text(&new), as_text(&now))
            else {
                return Ok(Err("it was changed after the step and is not text"));
            };
            let Some(text) = merge(new, now, old) else {
                return Ok(Err("the same lines were changed after the step"));
            };
            (state.hash, state.size) = self.files.make(text.into_bytes());
            self.merged.insert(path.to_owned());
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
        files: Files::new(store, None),
        merged: BTreeSet::new(),
        conflicts: BTreeMap::new(),
    };
    for step in steps.iter().filter_map(|snapshot| snapshot.step.as_ref()) {
        work.take_back(step)
            .context("Nothing was changed. The step cannot be undone")?;
    }
    let TakeBack {
        files,
        merged,
        conflicts,
    } = work;
    let changes = files.changes();
    let mut done = Undone {
        merged: changes.those_in(&merged),
        added: changes.added.clone(),
        modified: changes.modified.clone(),
        deleted: changes.deleted.clone(),
        ..Undone::default()
    };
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
    files.store_contents(&changes)?;
    let first = newest.step.clone().unwrap_or_default();
    let wish = Writing {
        near: newest,
        before: format!("Before undoing: {title}"),
        after: details(format!("Undid: {title}")),
        step: Step {
            agent: first.agent,
            session: first.session,
            tool: "undo".into(),
            undoes: steps.iter().map(|step| step.id.clone()).collect(),
            ..Step::default()
        },
    };
    let written = write(store, config, changes, wish)?;
    done.backup_id = written.backup_id;
    done.snapshot = written.snapshot;
    Ok(done)
}
