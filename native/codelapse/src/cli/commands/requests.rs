//! What the user asked agents for, and which request a line is there for.

use super::who::in_words;
use crate::cli::call::{Call, Reply};
use crate::engine::copies::has_link_above;
use crate::engine::requests::{self, Request};
use crate::engine::why::{self, Origin};
use crate::engine::{Access, Snapshot, Store, steps};
use crate::fs;
use crate::json::Object;
use crate::path::{is_under, join};
use crate::settings::SAVE_REQUESTS;
use anyhow::{Context, Result, bail};
use hashbrown::HashMap;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// A list names no more files than this for each entry.
pub const NAMED: usize = 20;

pub fn run_why(call: &Call) -> Result<Reply> {
    let (file, asked) = split_place(call.arg(0), |file| {
        let path = call.inside(file);
        path.is_ok_and(|path| fs::exists(&join(call.workspace(), &path)))
    });
    let file = call.inside(file)?;
    let text = read_text(call.workspace(), &file)?;
    let count = text.lines().count();
    let asked_for_some = asked.is_some();
    let asked = asked.unwrap_or(0..count);
    if asked.end > count {
        let lines = if count == 1 { "line" } else { "lines" };
        bail!("{file} has {count} {lines}");
    }
    let store = call.open(Access::Read)?;
    let mut parts = Vec::new();
    let mut found: BTreeMap<String, Request> = BTreeMap::new();
    let mut is_missing = false;
    for part in why::explain(&store, &file, &text, asked.clone())? {
        let mut shown = Object::new();
        shown.insert("startLine".into(), (part.lines.start + 1).into());
        shown.insert("endLine".into(), part.lines.end.into());
        let request = describe(&store, &part.origin, &mut shown);
        if let Some(id) = request {
            if !found.contains_key(&id)
                && let Some(request) = requests::load(&store, &id)
            {
                found.insert(id.clone(), request);
            }
            is_missing |= !found.contains_key(&id);
        }
        parts.push(Value::from(shown));
    }
    let mut found: Vec<Request> = found.into_values().collect();
    found.sort_by_key(|request| std::cmp::Reverse(request.timestamp));
    let mut reply = Reply::new().with("file", file);
    if asked.len() < count {
        let lines: Vec<&str> = text.lines().skip(asked.start).take(asked.len()).collect();
        reply.set("text", lines.join("\n"));
    }
    reply.set("parts", parts);
    reply.set("requests", found.iter().map(show).collect::<Value>());
    if is_missing && !call.config()?.save_requests {
        reply.set(
            "note",
            format!(
                "What the user asked for was not saved. To save it from now on: codelapse config set {SAVE_REQUESTS} true"
            ),
        );
    }
    if !call.has("json") {
        let asked = text.lines().skip(asked.start).take(asked.len());
        let asked: Vec<&str> = asked.filter(|_| asked_for_some).collect();
        reply.words = Some(in_words(&reply.fields, &asked));
    }
    Ok(reply)
}

/// Takes "src/a.rs:12" and "src/a.rs:12-20" apart, and also "src/a.rs:12:5", as many
/// programs write a line and a column.
fn split_place(typed: &str, exists: impl Fn(&str) -> bool) -> (&str, Option<Range<usize>>) {
    let (mut file, mut lines) = (typed, None);
    while !exists(file)
        && let Some((name, place)) = file.rsplit_once(':')
        && let Some(place) = parse_lines(place)
    {
        (file, lines) = (name, Some(place));
    }
    (file, lines)
}

fn parse_lines(typed: &str) -> Option<Range<usize>> {
    let (first, last) = typed.split_once('-').unwrap_or((typed, typed));
    let (first, last): (usize, usize) = (first.parse().ok()?, last.parse().ok()?);
    (first >= 1 && last >= first).then(|| first - 1..last)
}

fn read_text(workspace: &str, file: &str) -> Result<String> {
    let path = join(workspace, file);
    match fs::lstat(&path) {
        Err(fs::Error::NotFound) => bail!("There is no file {file}"),
        Ok(stat) if stat.is_file() && !has_link_above(workspace, file) => {}
        _ => bail!("{file} is not a normal file"),
    }
    let data = fs::read(&path).with_context(|| format!("Cannot read {file}"))?;
    let text = crate::diff::as_text(&data).with_context(|| format!("{file} is not text"))?;
    Ok(text.to_owned())
}

/// Says where lines are from. Returns the ID of the request, if there is one.
fn describe(store: &Store, origin: &Origin, shown: &mut Object) -> Option<String> {
    let mut add = |name: &str, value: Value| shown.insert(name.into(), value);
    let (by, id) = match origin {
        Origin::Unsaved => {
            add("by", "unsaved".into());
            return None;
        }
        Origin::Gone(request, step) => {
            add("by", "agent".into());
            let request = requests::load(store, request)?;
            add("agent", request.agent.into());
            add("requestId", request.id.as_str().into());
            let gone = request.gone.iter().find(|gone| gone.id == *step)?;
            if gone.merge.is_empty() {
                // Not "snapshot", because it cannot be shown or restored any more.
                add("deletedStep", step.as_str().into());
            } else {
                add("stepInCopy", step.as_str().into());
                if let Some(merge) = store.snapshot(&gone.merge) {
                    add("snapshot", merge.id.as_str().into());
                    add("description", merge.description.as_str().into());
                }
            }
            add("timestamp", gone.timestamp.into());
            add("session", request.session.as_str().into());
            if gone.overlaps {
                add("isCertain", false.into());
            }
            return Some(request.id);
        }
        Origin::Step(id) => ("agent", id),
        Origin::Other { snapshot, .. } => ("other", snapshot),
        Origin::Oldest(id) => ("older", id),
    };
    let snapshot = store.snapshot(id)?;
    let step = snapshot.step.as_ref().filter(|_| by == "agent");
    let is_copy = step.is_some_and(why::is_of_copy);
    add("by", if is_copy { "copy" } else { by }.into());
    let request = step.and_then(requests::id_of);
    if let Some(step) = step.filter(|_| !is_copy) {
        add("agent", step.agent.as_str().into());
    }
    if let Some(request) = &request {
        add("requestId", request.as_str().into());
    }
    add("snapshot", id.as_str().into());
    add("description", snapshot.description.as_str().into());
    add("timestamp", snapshot.timestamp.into());
    if let Some(step) = step.filter(|_| !is_copy) {
        add("session", step.session.as_str().into());
        if step.overlaps {
            add("isCertain", false.into());
        }
    }
    if let Origin::Other { is_certain, .. } = origin {
        add("isCertain", (*is_certain).into());
    }
    request
}

fn show(request: &Request) -> Value {
    let mut shown = json!({
        "id": request.id,
        "agent": request.agent,
        "session": request.session,
        "timestamp": request.timestamp,
        "request": request.request,
    });
    if !request.answer.is_empty() {
        shown["answer"] = request.answer.as_str().into();
    }
    shown
}

pub fn run_requests(call: &Call) -> Result<Reply> {
    const SHOWN: usize = 20;
    let limit = call.number("limit", 1)?.unwrap_or(SHOWN);
    let file = call.text("file").map(|typed| call.inside(typed));
    let file = file.transpose()?;
    let store = call.open(Access::Read)?;
    let undone = steps::undone(&store);
    let mut steps: HashMap<String, Vec<&Snapshot>> = HashMap::new();
    for snapshot in store.snapshots() {
        if let Some(id) = snapshot.step.as_ref().and_then(requests::id_of) {
            steps.entry(id).or_default().push(snapshot);
        }
    }
    let mut shown = Vec::new();
    for request in requests::all(&store).iter().rev() {
        if shown.len() == limit {
            break;
        }
        let steps = steps.remove(&request.id).unwrap_or_default();
        let gone = request.gone.iter().flat_map(|step| &step.files);
        let mut files: BTreeSet<String> = gone.map(|file| file.path.clone()).collect();
        for step in &steps {
            files.extend(files_of(&store, step)?);
        }
        if let Some(file) = &file
            && !files.iter().any(|path| is_under(path, file))
        {
            continue;
        }
        let mut one = show(request);
        one["fileCount"] = files.len().into();
        one["files"] = files.into_iter().take(NAMED).collect();
        one["steps"] = steps.iter().map(|step| step.id.as_str()).collect();
        let (merged, deleted): (Vec<_>, Vec<_>) =
            request.gone.iter().partition(|gone| !gone.merge.is_empty());
        let merges: BTreeSet<&str> = merged.iter().map(|gone| &gone.merge[..]).collect();
        if !merges.is_empty() {
            let is_undone = !merges.iter().any(|merge| !undone.contains(*merge));
            one["merges"] = merges.into_iter().collect();
            if is_undone && steps.is_empty() {
                one["undone"] = true.into();
            }
        }
        if !deleted.is_empty() {
            one["deletedSteps"] = deleted.len().into();
        } else if steps.iter().all(|step| undone.contains(&step.id)) && !steps.is_empty() {
            one["undone"] = true.into();
        }
        shown.push(one);
    }
    shown.reverse();
    let is_empty = shown.is_empty();
    let mut reply = Reply::new()
        .with("total", shown.len())
        .with("requests", shown);
    if is_empty && !call.config()?.save_requests {
        reply.set(
            "note",
            format!(
                "Requests are not saved. To save them from now on: codelapse config set {SAVE_REQUESTS} true"
            ),
        );
    }
    Ok(reply)
}

pub fn files_of(store: &Store, snapshot: &Snapshot) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    if let Some(step) = &snapshot.step {
        files.extend(store.flatten(&step.before)?.into_keys());
        files.extend(store.flatten(&step.after)?.into_keys());
    }
    Ok(files)
}

pub fn run_forget(call: &Call) -> Result<Reply> {
    let typed = call.arg(0);
    let store = call.open(Access::Write)?;
    let count = if typed == "all" {
        steps::forget_asked(&store, None)?;
        requests::forget_all(&store)?
    } else {
        let all = requests::all(&store).into_iter();
        let ids: Vec<String> = all
            .map(|request| request.id)
            .filter(|id| id.starts_with(typed) && !typed.is_empty())
            .collect();
        match &ids[..] {
            [] => bail!("There is no request {typed:?}. \"codelapse agent requests\" lists them"),
            [id] => {
                steps::forget_asked(&store, Some(id))?;
                requests::forget(&store, id)?;
                1
            }
            _ => bail!(
                "{typed:?} matches {} requests. Type more of the ID",
                ids.len()
            ),
        }
    };
    let requests = if count == 1 { "request" } else { "requests" };
    Ok(Reply::new().with("forgotten", count).with(
        "message",
        format!("Deleted {count} {requests}. The snapshots stay"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_a_file_with_or_without_lines() {
        let split = |typed| split_place(typed, |_| false);
        assert_eq!(split("a.rs"), ("a.rs", None));
        assert_eq!(split("a.rs:3"), ("a.rs", Some(2..3)));
        assert_eq!(split("a.rs:3-5"), ("a.rs", Some(2..5)));
        assert_eq!(split("a.rs:3:17"), ("a.rs", Some(2..3)));
        assert_eq!(split("a.rs:0"), ("a.rs:0", None));
        assert_eq!(split("a.rs:5-3"), ("a.rs:5-3", None));
    }
}
