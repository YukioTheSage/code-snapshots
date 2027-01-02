//! What the user asked an agent for, and what the agent said at the end. Only kept if
//! the user turned it on, and only for messages after which files changed.
//!
//! `requests/<id>.json` in the store holds one message each. The ID follows from the
//! session and the message, so that every step leads to it. A step can be deleted by a
//! limit long before anybody asks why a line is there. Then its request notes which
//! lines the step wrote, as a hash of each.

use super::snapshot::{COPY, Step};
use super::why::Gone;
use super::{Snapshot, Store, steps};
use crate::diff::{LineDiff, as_text};
use crate::fs::{self, Mode};
use crate::util::{hex, warn};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use xxhash_rust::xxh3::xxh3_64;

const FOLDER: &str = "requests";
/// How the IDs begin, which tells them from those of snapshots.
pub const PREFIX: &str = "request-";
/// Only the user may read them, where the system can do that.
pub const MODE: Mode = Mode::Exact(0o600);

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub agent: String,
    pub session: String,
    pub turn: String,
    pub timestamp: i64,
    /// What the user wrote.
    pub request: String,
    /// The last thing the agent wrote, if its program tells.
    pub answer: String,
    /// Steps that are not in this store, oldest first: a limit deleted them, or they were
    /// done in another folder and a merge brought what they wrote.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<GoneStep>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct GoneStep {
    pub id: String,
    pub sequence: i64,
    pub timestamp: i64,
    pub files: Vec<GoneFile>,
    /// The merge that brought it, if it was done in another folder. Then the sequence is
    /// that of the merge.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub merge: String,
    /// Something else ran at the same time and may have written some of this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub overlaps: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct GoneFile {
    pub path: String,
    /// What it was called before, if the step gave it another name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub old_path: String,
    /// The lines that the step wrote, see line_hash.
    pub lines: Vec<u64>,
}

/// A line without the spaces and the line break at its end.
pub fn line_hash(line: &str) -> u64 {
    xxh3_64(line.trim_end().as_bytes())
}

/// The ID of the message that this step was for. Merges, undos and steps of agents that
/// do not number the messages have none.
pub fn id_of(step: &Step) -> Option<String> {
    let has_one = step.agent != COPY && step.undoes.is_empty() && !step.turn.is_empty();
    has_one.then(|| make_id(&step.session, &step.turn))
}

pub fn make_id(session: &str, turn: &str) -> String {
    let name = super::objects::sha256(format!("{session}\0{turn}").as_bytes());
    format!("{PREFIX}{}", hex(&name[..6]))
}

fn path(store: &Store, id: &str) -> String {
    store.path(&format!("{FOLDER}/{id}.json"))
}

pub fn load(store: &Store, id: &str) -> Option<Request> {
    let path = path(store, id);
    // The store can be from a stranger, and a link can lead anywhere.
    let is_file = fs::lstat(&path).is_ok_and(|stat| stat.is_file());
    let data = is_file.then(|| fs::read(&path).ok())??;
    let request: Request = serde_json::from_slice(&data).ok()?;
    (request.id == id).then_some(request)
}

fn ids(store: &Store) -> Vec<String> {
    let entries = fs::list(&store.path(FOLDER)).unwrap_or_default();
    let names = entries.into_iter().filter_map(|entry| entry.name.ok());
    names
        .filter_map(|name| Some(name.strip_suffix(".json")?.to_owned()))
        .collect()
}

pub fn has_some(store: &Store) -> bool {
    !ids(store).is_empty()
}

/// Oldest first.
pub fn all(store: &Store) -> Vec<Request> {
    let ids = ids(store).into_iter();
    let mut all: Vec<Request> = ids.filter_map(|id| load(store, &id)).collect();
    all.sort_by(|a, b| (a.timestamp, &a.id).cmp(&(b.timestamp, &b.id)));
    all
}

fn save(store: &Store, request: &Request) -> Result<()> {
    let folder = store.path(FOLDER);
    fs::make_dirs(&folder)
        .with_context(|| format!("Cannot create {folder}"))
        .and_then(|()| {
            let data = serde_json::to_vec(request)?;
            let path = path(store, &request.id);
            fs::write_safely(&path, &data, &store.tmp_dir(), MODE)
                .with_context(|| format!("Cannot write {path}"))
        })
        .context("The request was not saved")
}

/// Saves a request, unless it is there already.
pub fn add(store: &Store, request: &Request) -> Result<()> {
    if fs::exists(&path(store, &request.id)) {
        return Ok(());
    }
    save(store, request)
}

/// Saves a request from another folder, with the steps there that a merge brought here.
pub fn bring(store: &Store, theirs: Request, steps: Vec<GoneStep>) -> Result<()> {
    let mut request = load(store, &theirs.id).unwrap_or(Request {
        answer: String::new(),
        gone: Vec::new(),
        ..theirs.clone()
    });
    if request.answer.is_empty() {
        request.answer = theirs.answer;
    }
    request.gone.extend(steps);
    request.gone.sort_by_key(|gone| gone.sequence);
    save(store, &request)
}

/// Adds the answer of the agent to a request that was saved.
pub fn answer(store: &Store, id: &str, answer: &str) -> Result<()> {
    match load(store, id) {
        Some(mut request) if request.answer != answer => {
            request.answer = answer.to_owned();
            save(store, &request)
        }
        _ => Ok(()),
    }
}

/// Deletes what was asked and answered. The steps and their snapshots stay.
pub fn forget(store: &Store, id: &str) -> Result<()> {
    let path = path(store, id);
    fs::remove(&path).with_context(|| format!("Cannot delete {path}"))
}

/// Also what cannot be read. Returns how many there were.
pub fn forget_all(store: &Store) -> Result<usize> {
    let ids = ids(store);
    for id in &ids {
        forget(store, id)?;
    }
    Ok(ids.len())
}

/// Called before a snapshot is deleted: if it is a step with a request, that takes note
/// of what the step wrote. Not being able to must not keep a limit from working.
pub fn note_lines(store: &Store, snapshot: &Snapshot) {
    let Some(step) = &snapshot.step else { return };
    let Some(mut request) = id_of(step).and_then(|id| load(store, &id)) else {
        return;
    };
    let is_known = |gone: &GoneStep| gone.id == snapshot.id;
    if request.gone.iter().any(is_known) || steps::undone(store).contains(&snapshot.id) {
        return;
    }
    let noted = written(store, step).and_then(|files| {
        request.gone.push(GoneStep {
            id: snapshot.id.clone(),
            sequence: snapshot.sequence,
            timestamp: snapshot.timestamp,
            files,
            merge: String::new(),
            overlaps: step.overlaps,
        });
        request.gone.sort_by_key(|gone| gone.sequence);
        save(store, &request)
    });
    if let Err(err) = noted {
        warn(format!(
            "Warning: what {} wrote is no longer known: {err:#}",
            snapshot.id
        ));
    }
}

/// The lines that a step wrote in each file. A command can write thousands of files,
/// such as those of a build. Of what is above the limits only the names are kept.
fn written(store: &Store, step: &Step) -> Result<Vec<GoneFile>> {
    const MOST_FILES: usize = 1000;
    const MOST_BYTES: i64 = 1 << 20;
    const MOST_LINES: usize = 50_000;
    let (before, after) = (store.flatten(&step.before)?, store.flatten(&step.after)?);
    let paths: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let gone = Gone::between(store, step.before, step.after)?;
    let mut left = MOST_LINES;
    let mut files = Vec::new();
    for path in paths.into_iter().take(MOST_FILES) {
        let mut file = GoneFile {
            path: path.clone(),
            ..GoneFile::default()
        };
        let content = |entry: Option<&super::TreeEntry>| match entry {
            Some(entry) if entry.size > MOST_BYTES || !entry.kind.is_regular() => Ok(None),
            Some(entry) => store.objects.get(&entry.hash).map(Some),
            None => Ok(Some(Vec::new())),
        };
        if left > 0
            && let (Some(old), Some(new)) = (content(before.get(path))?, content(after.get(path))?)
            && let (Some(mut old), Some(new)) = (as_text(&old), as_text(&new))
        {
            let renamed = match after.get(path) {
                Some(entry) => {
                    let is_new = !before.contains_key(path);
                    gone.old_name(store, path, &entry.hash, new, is_new)?
                }
                None => None,
            };
            if let Some((name, text)) = &renamed {
                (*name).clone_into(&mut file.old_path);
                old = text;
            }
            let origins = LineDiff::new(old, new, false).origins();
            let lines = new.lines().zip(origins);
            let new_lines = lines.filter(|(_, origin)| origin.is_none());
            file.lines = new_lines.map(|(line, _)| line_hash(line)).collect();
            file.lines.sort_unstable();
            file.lines.dedup();
            file.lines.truncate(left);
            left -= file.lines.len();
        }
        files.push(file);
    }
    Ok(files)
}
