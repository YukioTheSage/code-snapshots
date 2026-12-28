//! When tests fail, what changed since they last passed, who changed it, and
//! what each of them was asked. The agent that sees the failure can then repair
//! the code so that every request still holds.
//!
//! A pass is remembered as the snapshot that held the files. A later failure
//! lists every file that differs from that snapshot. The failing line does not
//! matter, so an edit elsewhere is found too, and so are two edits that only
//! fail together.

use super::alerts::show_changes;
use super::compare::differing;
use super::requests;
use super::save::{self, Details};
use super::snapshot::COPY;
use super::steps::{self, of_agents};
use super::why::{self, Origin};
use super::{Config, Snapshot, Store, TreeEntry};
use crate::dates;
use crate::diff::as_text;
use crate::fs::{self, Mode, Prepared, Sync};
use crate::secrets::hide;
use crate::util::{hex, now_ms};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const FILE: &str = "last-check";
/// Claude Code, Codex and Copilot cut a hook's text above this.
const MOST: usize = 6000;
/// How much of a request another agent hears, as copies do today.
const REQUEST: usize = 300;
/// Bytes of the leftover difference in one file.
const DIFF: usize = 800;

/// What a run of the tests came to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Pass,
    Fail,
    /// Nothing is noted: a pipe hid the result, or the output does not say.
    Unclear,
}

/// The last time a check passed, and which tests did.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct LastPass {
    pub snapshot: String,
    pub at: i64,
    /// A fingerprint of the command. The command itself is not kept.
    pub command: String,
    /// Names of tests that passed. Empty if the output named none.
    pub passed: Vec<String>,
    /// Names of tests that failed then. Empty if the output named none.
    pub failed: Vec<String>,
    /// Whether the whole run passed. A suite that always has one failure still
    /// leaves a baseline of the tests that passed.
    #[serde(default = "yes")]
    pub full: bool,
}

fn yes() -> bool {
    true
}

/// What the note is built from.
pub struct Seen<'a> {
    pub output: &'a str,
    pub session: &'a str,
    pub during: &'a [String],
}

/// Whether this command is a test run, as far as its words tell.
pub fn is_test(command: &str) -> bool {
    let words = words_of(command);
    let mut i = 0;
    while i < words.len() {
        let word = words[i].as_str();
        if word == "cd" {
            i += 2;
            continue;
        }
        if word.contains('=') && !word.starts_with('-') {
            i += 1;
            continue;
        }
        let name = crate::path::base_name(word);
        let next = words.get(i + 1).map(String::as_str).unwrap_or("");
        let after = words.get(i + 2).map(String::as_str).unwrap_or("");
        let hit = match name {
            "npm" | "pnpm" | "yarn" | "bun" => {
                next == "test" || next == "t" || (next == "run" && after.starts_with("test"))
            }
            "npx" | "bunx" => matches!(next, "jest" | "vitest" | "mocha" | "ava" | "tap"),
            "cargo" => next == "test" || next == "t",
            "go" => next == "test",
            "pytest" | "py.test" | "jest" | "vitest" | "mocha" | "ava" => true,
            "python" | "python3" | "py" => next == "-m" && matches!(after, "pytest" | "unittest"),
            "node" => words[i + 1..].iter().any(|word| word == "--test"),
            "mvn" | "mvnw" => words[i + 1..].iter().any(|word| word == "test"),
            "gradle" | "gradlew" => words[i + 1..].iter().any(|word| word.contains("test")),
            "dotnet" => next == "test",
            "make" => next == "test" || next == "check",
            "phpunit" | "rspec" | "ctest" => true,
            "mix" => next == "test",
            "composer" => next == "test",
            "deno" => next == "test",
            _ => false,
        };
        if hit {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether something follows the test command, such as `| tail -3` or `; true`.
/// Then the exit code of the whole line is not the result of the tests.
pub fn follows(command: &str) -> bool {
    let mut quote = None;
    let chars: Vec<char> = command.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '|') => return true,
            (None, ';') => return true,
            (None, '&') => return true,
            _ => {}
        }
        i += 1;
    }
    false
}

/// A fingerprint of the command. The command itself can hold a password.
pub fn fingerprint(command: &str) -> String {
    hex(&super::objects::sha256(command.as_bytes())[..8])
}

/// Whether Claude Code sent this instead of the user: a background command that
/// ended, a helper that reported back, or a message from another session.
pub fn is_host_message(prompt: &str) -> bool {
    let text = prompt.trim_start();
    const TAGS: [&str; 7] = [
        "<task-notification",
        "<agent-message",
        "<cross-session-message",
        "<system-reminder",
        "<system-note",
        "<relay",
        "<wake",
    ];
    TAGS.iter().any(|tag| text.starts_with(tag))
}

/// What a background notice says, and the output of the command if it can be read.
pub struct Notice {
    pub command: String,
    pub output: String,
    pub failed: Option<bool>,
}

/// Reads a Claude Code background notice. The quoted text is often the tool
/// description, not the command. The output is usually in a file outside the
/// project.
pub fn read_notice(prompt: &str) -> Option<Notice> {
    if !is_host_message(prompt) {
        return None;
    }
    let text = prompt.trim();
    let command = tag(text, "summary")
        .and_then(|summary| quoted_after(&summary, "Background command \""))
        .or_else(|| quoted_after(text, "Background command \""))
        .unwrap_or_default();
    let status = tag(text, "status").unwrap_or_default().to_lowercase();
    let summary = tag(text, "summary").unwrap_or_default().to_lowercase();
    let exit = exit_in(&summary).or_else(|| exit_in(&text.to_lowercase()));
    let failed = if status.contains("fail") || summary.contains("failed") {
        Some(true)
    } else if let Some(code) = exit {
        Some(code != 0)
    } else if status.contains("complete") || summary.contains("completed") {
        Some(false)
    } else {
        None
    };
    let mut output = String::new();
    if let Some(path) = tag(text, "output-file")
        && let Some(file) = read_output_file(path.trim())
    {
        output = file;
    }
    if output.is_empty()
        && let Some(at) = text.find("Last output:")
    {
        output = text[at + "Last output:".len()..].trim().to_owned();
    }
    Some(Notice {
        command,
        output,
        failed,
    })
}

fn tag(text: &str, name: &str) -> Option<String> {
    let start = format!("<{name}>");
    let end = format!("</{name}>");
    let from = text.find(&start)? + start.len();
    let to = text[from..].find(&end)? + from;
    Some(text[from..to].trim().to_owned())
}

fn quoted_after(text: &str, start: &str) -> Option<String> {
    let at = text.find(start)? + start.len();
    let rest = &text[at..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn exit_in(text: &str) -> Option<i32> {
    for marker in ["exit code ", "exit code:"] {
        if let Some(at) = text.find(marker) {
            let rest = text[at + marker.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(code) = digits.parse() {
                return Some(code);
            }
        }
    }
    None
}

/// Reads a background output file. It is often outside the project. A link is
/// not followed, and only a regular file of modest size is read.
fn read_output_file(path: &str) -> Option<String> {
    const MOST: i64 = 1 << 20;
    let path = crate::path::from_system(path);
    if !crate::path::is_full(&path) {
        return None;
    }
    let stat = fs::lstat(&path).ok()?;
    if !stat.is_file() || stat.size > MOST {
        return None;
    }
    let data = fs::read(&path).ok()?;
    String::from_utf8(data).ok()
}

/// Whether a background command is still running, so its result is not in yet.
pub fn is_background_start(said_background: bool, output: &str) -> bool {
    if said_background {
        return true;
    }
    let lower = output.to_lowercase();
    lower.contains("running in background")
        || lower.contains("moved to the background")
        || lower.contains("command is running in the background")
}

/// Pass, fail, or unclear. `failed_event` is true when the agent's program said
/// the tool failed. `exit` is the code if we ran the command ourselves.
pub fn judge(command: &str, output: &str, failed_event: bool, exit: Option<i32>) -> Outcome {
    if is_background_start(false, output) {
        return Outcome::Unclear;
    }
    // The output wins over a zero exit: `npm test; true` exits 0 after a failure.
    if result_line(output) == Some(false) || named_tests(output).iter().any(|(_, failed)| *failed) {
        return Outcome::Fail;
    }
    if let Some(code) = exit_in(&output.to_lowercase())
        && code != 0
    {
        return Outcome::Fail;
    }
    let hidden = follows(command);
    if !hidden {
        if failed_event {
            return Outcome::Fail;
        }
        if let Some(code) = exit {
            return if code == 0 {
                Outcome::Pass
            } else {
                Outcome::Fail
            };
        }
    }
    match result_line(output) {
        Some(true) => Outcome::Pass,
        Some(false) => Outcome::Fail,
        None if hidden || exit.is_none() && !failed_event => Outcome::Unclear,
        None if failed_event => Outcome::Fail,
        None => Outcome::Unclear,
    }
}

/// Whether the output shows that tests failed, so a pass must not be recorded.
pub fn output_failed(output: &str) -> bool {
    result_line(output) == Some(false) || named_tests(output).iter().any(|(_, failed)| *failed)
}

/// True if the result line says the tests passed, false if it says they failed.
fn result_line(output: &str) -> Option<bool> {
    let mut failed = None;
    let mut passed = None;
    for line in output.lines() {
        let line = line.trim();
        let lower = line.to_lowercase();
        if let Some(n) = count_before(&lower, " failed")
            .or_else(|| count_before(&lower, " failing"))
            .or_else(|| count_after(&lower, "failures:"))
            .or_else(|| count_after(&lower, "fail "))
        {
            failed = Some(n);
        }
        if let Some(n) = count_before(&lower, " passed")
            .or_else(|| count_before(&lower, " passing"))
            .or_else(|| count_after(&lower, "pass "))
        {
            passed = Some(n);
        }
        if lower.contains("test result: ok") || lower == "ok" || lower.starts_with("ok ") {
            passed = Some(passed.unwrap_or(1).max(1));
            failed = Some(failed.unwrap_or(0));
        }
        if lower.contains("test result: failed") {
            failed = Some(failed.unwrap_or(1).max(1));
        }
    }
    match (failed, passed) {
        (Some(0), _) => Some(true),
        (Some(_), _) => Some(false),
        (None, Some(n)) if n > 0 => Some(true),
        _ => None,
    }
}

fn count_before(line: &str, suffix: &str) -> Option<usize> {
    let at = line.find(suffix)?;
    let head = line[..at].trim_end();
    let digits: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    digits.parse().ok()
}

fn count_after(line: &str, prefix: &str) -> Option<usize> {
    let at = line.find(prefix)?;
    let rest = line[at + prefix.len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Names of tests in the output, and whether each failed.
pub fn named_tests(output: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("FAIL ") {
            found.push((name.trim().to_owned(), true));
        } else if let Some(name) = line.strip_prefix("PASS ") {
            found.push((name.trim().to_owned(), false));
        } else if let Some(rest) = line.strip_prefix("test ") {
            if let Some((name, tail)) = rest.split_once(" ... ") {
                found.push((name.trim().to_owned(), tail.to_lowercase().contains("fail")));
            }
        } else if let Some(name) = line.strip_prefix("FAILED ") {
            found.push((name.trim().to_owned(), true));
        } else if let Some(rest) = line.strip_prefix("not ok ") {
            let name = rest.split_once(" - ").map(|(_, name)| name).unwrap_or(rest);
            found.push((name.trim().to_owned(), true));
        } else if let Some(rest) = line.strip_prefix("ok ") {
            let name = rest.split_once(" - ").map(|(_, name)| name).unwrap_or(rest);
            found.push((name.trim().to_owned(), false));
        }
    }
    found
}

fn words_of(command: &str) -> Vec<String> {
    command
        .split(['&', ';', '\n', '|'])
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_matches(|c| c == '"' || c == '\'').to_owned())
        .filter(|word| !word.is_empty())
        .collect()
}

fn path(store: &Store) -> String {
    store.path(FILE)
}

pub fn load(store: &Store) -> Option<LastPass> {
    let path = path(store);
    let is_file = fs::lstat(&path).is_ok_and(|stat| stat.is_file());
    let data = is_file.then(|| fs::read(&path).ok())??;
    serde_json::from_slice(&data).ok()
}

fn save_pass(store: &Store, pass: &LastPass) -> Result<()> {
    let data = serde_json::to_vec(pass)?;
    // A power cut also ends the agent, so this does not wait for the drive.
    let path = path(store);
    Prepared::write(&path, &data, &store.tmp_dir(), Mode::File, Sync::None)
        .and_then(Prepared::put_in_place)
        .with_context(|| format!("Cannot write {path}"))
}

/// Saves the workspace if it changed, and notes that this state passed.
pub fn remember(
    store: &mut Store,
    config: &Config,
    command: &str,
    output: &str,
) -> Result<LastPass> {
    let saved = save::create_if_changed(
        store,
        config,
        Details {
            description: "Tests passed".into(),
            tags: vec!["auto".into()],
            ..Details::default()
        },
    )?;
    let snapshot = match saved {
        Some(snapshot) => snapshot.id,
        None => match store.last_full_snapshot() {
            Some(last) => last.id.clone(),
            None => {
                save::state(
                    store,
                    config,
                    Details {
                        description: "Tests passed".into(),
                        tags: vec!["auto".into()],
                        ..Details::default()
                    },
                )?
                .id
            }
        },
    };
    remember_saved(store, command, output, snapshot)
}

/// Notes a pass of the snapshot that is already saved. A step has just done that.
pub fn remember_saved(
    store: &Store,
    command: &str,
    output: &str,
    snapshot: String,
) -> Result<LastPass> {
    let named = named_tests(output);
    let passed = named
        .iter()
        .filter(|(_, failed)| !failed)
        .map(|(name, _)| name.clone())
        .collect();
    let failed: Vec<String> = named
        .into_iter()
        .filter(|(_, failed)| *failed)
        .map(|(name, _)| name)
        .collect();
    let snapshot = if snapshot.is_empty() {
        store
            .last_full_snapshot()
            .map(|last| last.id.clone())
            .unwrap_or_default()
    } else {
        snapshot
    };
    if snapshot.is_empty() {
        bail!("The workspace was not saved, so the pass was not noted");
    }
    let full = failed.is_empty() && !output_failed(output);
    let pass = LastPass {
        snapshot,
        at: now_ms(),
        command: fingerprint(command),
        passed,
        failed,
        full,
    };
    save_pass(store, &pass)?;
    Ok(pass)
}

/// The snapshot of the last check, which a limit must not delete.
pub fn kept(store: &Store) -> Option<String> {
    load(store)
        .map(|pass| pass.snapshot)
        .filter(|id| !id.is_empty())
}

/// Files that differ between two snapshots, oldest path first.
pub fn changed_between(store: &Store, from: &Snapshot, to: &Snapshot) -> Result<Vec<String>> {
    let files = differing(store, from.root, to.root)?;
    Ok(files.into_iter().map(|(path, _, _)| path).collect())
}

/// The note after a failure, or nothing if there is nothing to say.
pub fn note(store: &mut Store, config: &Config, seen: &Seen) -> Result<Option<String>> {
    let _ = config;
    let now = save::state(
        store,
        config,
        Details {
            description: "After the tests failed".into(),
            tags: vec!["auto".into()],
            ..Details::default()
        },
    )?;
    let last = load(store);
    let failing = named_tests(seen.output);
    let failed_now: BTreeSet<String> = failing
        .iter()
        .filter(|(_, failed)| *failed)
        .map(|(name, _)| name.clone())
        .collect();
    if let Some(pass) = &last
        && !pass.passed.is_empty()
        && !failed_now.is_empty()
    {
        let newly = failed_now
            .iter()
            .any(|name| pass.passed.iter().any(|old| old == name));
        let only_old = failed_now
            .iter()
            .all(|name| pass.failed.iter().any(|old| old == name));
        if !newly && only_old {
            return Ok(None);
        }
    }

    let named = files_in(seen.output);
    let Some(pass) = last else {
        return Ok(Some(never_passed(store, &now, seen, &named)?));
    };
    let Some(before) = store.snapshot(&pass.snapshot).cloned() else {
        return Ok(Some(pass_gone(&pass, &named)));
    };
    let mut changed = changed_between(store, &before, &now)?;
    for path in seen.during {
        if !changed.iter().any(|had| had == path) {
            changed.push(path.clone());
        }
    }
    if changed.is_empty() {
        return Ok(Some(outside(&pass)));
    }
    Ok(Some(build(
        store, config, &before, &now, &pass, seen, &changed, &named,
    )?))
}

fn never_passed(store: &Store, now: &Snapshot, seen: &Seen, named: &[String]) -> Result<String> {
    let mut text =
        String::from("[CodeLapse] These tests fail, and none passed before in this folder.\n");
    let files = store.flatten(&now.root)?;
    let listed: Vec<String> = named
        .iter()
        .filter(|path| files.contains_key(*path))
        .cloned()
        .collect();
    if listed.is_empty() {
        text.push_str("The output names no file of this project.\n");
    } else {
        text.push_str("Edits to files named in the output:\n");
        for path in listed {
            text.push_str(&format!("  {path}\n"));
        }
    }
    if !seen.during.is_empty() {
        text.push_str("Files changed while the tests ran:\n");
        for path in seen.during {
            text.push_str(&format!("  {path}\n"));
        }
    }
    Ok(cut(text))
}

fn pass_gone(pass: &LastPass, named: &[String]) -> String {
    let mut text = format!(
        "[CodeLapse] These tests passed at {}, and fail now.\n\
         The snapshot of that pass is no longer in the store, so the changes since then cannot be listed in full.\n",
        dates::clock(pass.at)
    );
    if named.is_empty() {
        text.push_str("The output names no file of this project.\n");
    } else {
        text.push_str("Files named in the output:\n");
        for path in named {
            text.push_str(&format!("  {path}\n"));
        }
    }
    text
}

fn outside(pass: &LastPass) -> String {
    format!(
        "[CodeLapse] These tests passed at {} and fail now.\n\
         The files are as they were then. The cause is outside them: a flaky test, a package, .env or a service.\n\
         Do not change good code for this.",
        dates::clock(pass.at)
    )
}

fn build(
    store: &Store,
    config: &Config,
    before: &Snapshot,
    now: &Snapshot,
    pass: &LastPass,
    seen: &Seen,
    changed: &[String],
    named: &[String],
) -> Result<String> {
    let groups = group(store, config, before, now, changed, seen.session)?;
    let sessions_n = {
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for group in &groups {
            if !group.session.is_empty() {
                names.insert(&group.session);
            }
        }
        names.len()
    };
    let sessions = if sessions_n <= 1 && groups.iter().filter(|g| !g.session.is_empty()).count() > 1
    {
        let n = groups.iter().filter(|g| !g.session.is_empty()).count();
        format!("{n} requests")
    } else if sessions_n <= 1 {
        "one agent session".to_owned()
    } else {
        format!("{sessions_n} agent sessions")
    };
    let mut text = format!(
        "[CodeLapse] These tests passed at {} and fail now.\n\
         In between, {sessions} changed files in this folder.\n",
        dates::clock(pass.at)
    );
    if !seen.during.is_empty() {
        text.push_str("Files also changed while the tests ran.\n");
    }
    let used = uses_of(store, now, named)?;
    let order = ranked(changed, named, &used, store, now)?;
    let mut shown: BTreeSet<String> = BTreeSet::new();
    for (i, group) in groups.iter().enumerate() {
        text.push('\n');
        text.push_str(&format!("{}. {}\n", i + 1, group.title));
        if !group.request.is_empty() {
            text.push_str(&format!(
                "   The user asked it: \"{}\"\n",
                short_request(&group.request)
            ));
        }
        if group.at_work {
            text.push_str("   This agent is still at work. Leave its edits alone.\n");
        }
        for path in &order {
            if !group.files.iter().any(|file| file == path) {
                continue;
            }
            shown.insert(path.clone());
            text.push_str(&file_part(store, before, now, path)?);
        }
        let rest: Vec<_> = group
            .files
            .iter()
            .filter(|path| !shown.contains(*path) && !order.iter().any(|had| had == *path))
            .cloned()
            .collect();
        if !rest.is_empty() {
            text.push_str(&format!("   {}\n", rest.join(", ")));
        }
    }
    let leftover: Vec<_> = order
        .iter()
        .filter(|path| !shown.contains(*path))
        .cloned()
        .collect();
    if !leftover.is_empty() {
        text.push_str("\nAlso changed, not by an agent:\n");
        for path in leftover {
            text.push_str(&file_part(store, before, now, &path)?);
        }
    }
    text.push_str(
        "\nThe user wanted both. A repair that fits keeps what each request\n\
         asked for; a test from before a request can be what is out of date.\n\
         If two requests contradict each other, that is for the user to decide.\n\
         Once the author has finished, repair it so that both requests hold.\n\
         \"codelapse agent undo <id>\" takes one edit back.\n",
    );
    Ok(cut(text))
}

struct Group {
    title: String,
    request: String,
    session: String,
    at_work: bool,
    files: Vec<String>,
    newest: i64,
}

fn group(
    store: &Store,
    config: &Config,
    before: &Snapshot,
    now: &Snapshot,
    changed: &[String],
    mine: &str,
) -> Result<Vec<Group>> {
    let mut by_key: BTreeMap<String, Group> = BTreeMap::new();
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    for path in changed {
        let text = file_text(store, now, path)?
            .or(file_text(store, before, path)?)
            .unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let asked = 0..text.lines().count();
        let parts = why::explain(store, path, &text, asked).unwrap_or_default();
        for part in parts {
            let Some(who) = writer(store, config, path, &part.origin) else {
                continue;
            };
            claimed.insert(path.clone());
            let key = if who.request_id.is_empty() {
                format!("{}:{}", who.session, who.agent)
            } else {
                who.request_id.clone()
            };
            let entry = by_key.entry(key).or_insert_with(|| {
                let at_work = !who.session.is_empty() && steps::author_at_work(store, &who.session);
                let name = if !mine.is_empty() && who.session == mine {
                    "You".to_owned()
                } else {
                    format!("Another {} session", title_of(&who.agent))
                };
                let when = if at_work {
                    "still at work".to_owned()
                } else {
                    format!("finished at {}", dates::clock(who.at))
                };
                Group {
                    title: format!("{name}, {when}."),
                    request: who.request,
                    session: who.session,
                    at_work,
                    files: Vec::new(),
                    newest: who.at,
                }
            });
            entry.newest = entry.newest.max(who.at);
            if !entry.files.contains(path) {
                entry.files.push(path.clone());
            }
        }
    }
    let mut groups: Vec<Group> = by_key.into_values().collect();
    groups.sort_by_key(|group| group.newest);
    let others: Vec<String> = changed
        .iter()
        .filter(|path| !claimed.contains(*path))
        .cloned()
        .collect();
    if !others.is_empty() {
        groups.push(Group {
            title: "Not by an agent.".into(),
            request: String::new(),
            session: String::new(),
            at_work: false,
            files: others,
            newest: now.timestamp,
        });
    }
    Ok(groups)
}

struct Writer {
    agent: String,
    session: String,
    request: String,
    request_id: String,
    at: i64,
}

fn writer(store: &Store, config: &Config, path: &str, origin: &Origin) -> Option<Writer> {
    match origin {
        Origin::Gone(request, _) => {
            let request = requests::load(store, request)?;
            Some(Writer {
                agent: request.agent,
                session: request.session,
                request: request.request,
                request_id: request.id,
                at: request.timestamp,
            })
        }
        Origin::Step(id) => {
            let snapshot = store.snapshot(id)?;
            let step = snapshot.step.as_ref()?;
            if step.agent == COPY {
                if let Some(found) = requests::all(store).into_iter().find_map(|request| {
                    request
                        .gone
                        .iter()
                        .any(|gone| gone.merge == *id)
                        .then_some(Writer {
                            agent: request.agent,
                            session: request.session,
                            request: request.request,
                            request_id: request.id,
                            at: request.timestamp,
                        })
                }) {
                    return Some(found);
                }
                // With the default settings the whole request is not saved. The
                // short form of the last request of each session still is, in the copy.
                return from_copy(store, config, path);
            }
            let request_id = requests::id_of(step).unwrap_or_default();
            let request = requests::load(store, &request_id)
                .map(|had| had.request)
                .or_else(|| {
                    steps::session_turns(store)
                        .into_iter()
                        .find(|turn| turn.session == step.session)
                        .map(|turn| turn.request)
                })
                .unwrap_or_default();
            Some(Writer {
                agent: step.agent.clone(),
                session: step.session.clone(),
                request,
                request_id,
                at: snapshot.timestamp,
            })
        }
        _ => None,
    }
}

/// The last request of a copy, in short, for a file that a merge brought.
fn from_copy(store: &Store, config: &Config, path: &str) -> Option<Writer> {
    let data = fs::read(&store.path("copies")).ok()?;
    let list: serde_json::Value = serde_json::from_slice(&data).ok()?;
    let copies = list.get("copies")?.as_array()?;
    for copy in copies {
        let folder = copy.get("path")?.as_str()?;
        let Ok(copy_store) = Store::open(folder, config, super::Access::Read) else {
            continue;
        };
        for (snapshot, step) in of_agents(&copy_store) {
            let after = copy_store.flatten(&step.after).ok()?;
            let before = copy_store.flatten(&step.before).ok()?;
            if !after.contains_key(path) && !before.contains_key(path) {
                continue;
            }
            let turn = steps::session_turns(&copy_store)
                .into_iter()
                .find(|turn| turn.session == step.session);
            let request = requests::id_of(step)
                .and_then(|id| requests::load(&copy_store, &id))
                .map(|had| had.request)
                .or_else(|| turn.map(|turn| turn.request))
                .unwrap_or_default();
            return Some(Writer {
                agent: step.agent.clone(),
                session: step.session.clone(),
                request,
                request_id: String::new(),
                at: snapshot.timestamp,
            });
        }
    }
    None
}

/// A background test that has started and not yet reported.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
struct Background {
    session: String,
    fingerprint: String,
    follows: bool,
    snapshot: String,
    task: String,
}

fn background_path(store: &Store) -> String {
    store.path("background")
}

/// Remembers a background test: a fingerprint of the command, whether something
/// followed it, and the snapshot at the start. The command itself is not kept.
pub fn note_background(
    store: &mut Store,
    config: &Config,
    session: &str,
    command: &str,
    output: &str,
) -> Result<()> {
    let snapshot = state_id(store, config, "Before the background tests")?;
    let task = output
        .split("ID:")
        .nth(1)
        .map(|rest| {
            rest.trim()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("")
                .to_owned()
        })
        .unwrap_or_default();
    let noted = Background {
        session: session.to_owned(),
        fingerprint: fingerprint(command),
        follows: follows(command),
        snapshot,
        task,
    };
    let data = serde_json::to_vec(&noted)?;
    let path = background_path(store);
    Prepared::write(&path, &data, &store.tmp_dir(), Mode::File, Sync::None)
        .and_then(Prepared::put_in_place)
        .with_context(|| format!("Cannot write {path}"))
}

fn load_background(store: &Store) -> Option<Background> {
    let path = background_path(store);
    let is_file = fs::lstat(&path).is_ok_and(|stat| stat.is_file());
    let data = is_file.then(|| fs::read(&path).ok())??;
    serde_json::from_slice(&data).ok()
}

/// The background test this notice belongs to, if it is the one that started.
pub fn background_of(store: &Store, session: &str, notice: &str) -> Option<(bool, String)> {
    let noted = load_background(store)?;
    if noted.session != session {
        return None;
    }
    if !noted.task.is_empty() && !notice.contains(&noted.task) {
        return None;
    }
    Some((noted.follows, noted.snapshot))
}

fn title_of(agent: &str) -> &'static str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "copilot" => "GitHub Copilot CLI",
        "cursor" => "Cursor",
        _ => "agent",
    }
}

fn short_request(request: &str) -> String {
    let (text, _) = hide(request);
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = words.join(" ");
    if line.chars().count() <= REQUEST {
        return line;
    }
    let start: String = line.chars().take(REQUEST).collect();
    format!("{start} [the rest is left out]")
}

fn file_part(store: &Store, before: &Snapshot, now: &Snapshot, path: &str) -> Result<String> {
    let old = file_text(store, before, path)?;
    let new = file_text(store, now, path)?;
    let mut text = format!("   {path}\n");
    match (old, new) {
        (Some(old), Some(new)) if old != new => {
            let diff = show_changes(&old, &new, DIFF);
            for line in diff.lines() {
                text.push_str("   ");
                text.push_str(line);
                text.push('\n');
            }
        }
        (None, Some(_)) => text.push_str("   (created)\n"),
        (Some(_), None) => text.push_str("   (deleted)\n"),
        _ => {}
    }
    if let Some(step) = last_step_of(store, path) {
        text.push_str(&format!("   ({step})\n"));
    }
    Ok(text)
}

fn last_step_of(store: &Store, path: &str) -> Option<String> {
    for (snapshot, step) in of_agents(store) {
        let after = store.flatten(&step.after).ok()?;
        let before = store.flatten(&step.before).ok()?;
        if after.contains_key(path) || before.contains_key(path) {
            return Some(snapshot.id.clone());
        }
    }
    None
}

fn file_text(store: &Store, snapshot: &Snapshot, path: &str) -> Result<Option<String>> {
    let files = store.flatten(&snapshot.root)?;
    let Some(entry) = files.get(path) else {
        return Ok(None);
    };
    text_of(store, entry)
}

fn text_of(store: &Store, entry: &TreeEntry) -> Result<Option<String>> {
    if !entry.kind.is_regular() || entry.size > 1 << 20 {
        return Ok(None);
    }
    let data = store.objects.get(&entry.hash)?;
    Ok(as_text(&data).map(str::to_owned))
}

fn files_in(output: &str) -> Vec<String> {
    let mut found = Vec::new();
    for word in output.split(|c: char| c.is_whitespace() || "()[]{}<>\"'`,".contains(c)) {
        let word = word.trim_matches(|c: char| ":.".contains(c));
        let path = word.split(':').next().unwrap_or(word);
        let path = path.replace('\\', "/");
        // Absolute paths and names such as Node.js are not files of this project.
        if crate::path::is_full(&path) || !path.contains('/') {
            continue;
        }
        if !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

fn uses_of(store: &Store, now: &Snapshot, named: &[String]) -> Result<BTreeSet<String>> {
    let mut used = BTreeSet::new();
    let files = store.flatten(&now.root)?;
    for path in named {
        let Some(entry) = files.get(path) else {
            continue;
        };
        let Some(text) = text_of(store, entry)? else {
            continue;
        };
        for line in text.lines() {
            for word in line.split(|c: char| !(c.is_ascii_alphanumeric() || "/._-".contains(c))) {
                if word.contains('/') || word.ends_with(".js") || word.ends_with(".ts") {
                    let cleaned = word.trim_start_matches("./");
                    if files.contains_key(cleaned) {
                        used.insert(cleaned.to_owned());
                    }
                }
            }
        }
    }
    Ok(used)
}

fn ranked(
    changed: &[String],
    named: &[String],
    used: &BTreeSet<String>,
    store: &Store,
    now: &Snapshot,
) -> Result<Vec<String>> {
    let mut rest: Vec<(i64, String)> = Vec::new();
    for path in changed {
        let rank = if named
            .iter()
            .any(|name| path == name || path.ends_with(name))
        {
            0
        } else if used.contains(path) {
            1
        } else {
            2
        };
        let newest = last_time(store, now, path);
        rest.push((rank as i64 * 1_000_000_000_000 - newest, path.clone()));
    }
    rest.sort();
    Ok(rest.into_iter().map(|(_, path)| path).collect())
}

fn last_time(store: &Store, now: &Snapshot, path: &str) -> i64 {
    for (snapshot, step) in of_agents(store) {
        if snapshot.sequence > now.sequence {
            continue;
        }
        if let (Ok(after), Ok(before)) = (store.flatten(&step.after), store.flatten(&step.before))
            && (after.contains_key(path) || before.contains_key(path))
        {
            return snapshot.timestamp;
        }
    }
    0
}

fn cut(mut text: String) -> String {
    if text.len() <= MOST {
        return text;
    }
    let mut end = MOST;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n[the rest is left out]\n");
    text
}

/// After `codelapse check`: the command is a test run, whatever its name.
pub fn after_named(
    store: &mut Store,
    config: &Config,
    command: &str,
    output: &str,
    outcome: Outcome,
    seen: &Seen,
) -> Result<Option<String>> {
    match outcome {
        Outcome::Unclear => Ok(None),
        Outcome::Pass => {
            if seen.during.is_empty() && !output_failed(output) {
                remember(store, config, command, output)?;
            }
            Ok(None)
        }
        Outcome::Fail => {
            let text = note(store, config, seen)?;
            // Keep a full pass as the baseline. A suite that never fully passes
            // still leaves the names of the tests that passed last time.
            let keep_pass = load(store).is_some_and(|pass| pass.full);
            if !keep_pass && !named_tests(output).is_empty() {
                remember(store, config, command, output)?;
            }
            Ok(text)
        }
    }
}

/// After a tool: remember a pass, or build the note after a failure. Nothing if
/// this was not a test, or the result is unclear.
pub fn after_run(
    store: &mut Store,
    config: &Config,
    command: &str,
    output: &str,
    outcome: Outcome,
    seen: &Seen,
) -> Result<Option<String>> {
    if !is_test(command) && result_line(output).is_none() && named_tests(output).is_empty() {
        return Ok(None);
    }
    match outcome {
        Outcome::Unclear => Ok(None),
        Outcome::Pass => {
            if seen.during.is_empty() && !output_failed(output) {
                note_pass(store, config, command, output)?;
            }
            Ok(None)
        }
        Outcome::Fail => {
            let text = note(store, config, seen)?;
            let keep_pass = load(store).is_some_and(|pass| pass.full);
            if !keep_pass && !named_tests(output).is_empty() {
                note_pass(store, config, command, output)?;
            }
            Ok(text)
        }
    }
}

/// A step has usually just saved. Only when nothing is saved yet is the workspace read again.
fn note_pass(store: &mut Store, config: &Config, command: &str, output: &str) -> Result<()> {
    if store.last_full_snapshot().is_some() {
        remember_saved(store, command, output, String::new())?;
    } else {
        remember(store, config, command, output)?;
    }
    Ok(())
}

/// Saves the workspace as it is now, so a later compare can see edits during a run.
pub fn state_id(store: &mut Store, config: &Config, description: &str) -> Result<String> {
    let now = save::state(
        store,
        config,
        Details {
            description: description.into(),
            tags: vec!["auto".into()],
            ..Details::default()
        },
    )?;
    Ok(now.id)
}

/// Files that changed between the snapshot with this ID and now.
pub fn changed_since(store: &mut Store, config: &Config, before: &str) -> Result<Vec<String>> {
    let now = save::state(
        store,
        config,
        Details {
            description: "After the tests".into(),
            tags: vec!["auto".into()],
            ..Details::default()
        },
    )?;
    let Some(from) = store.snapshot(before).cloned() else {
        return Ok(Vec::new());
    };
    changed_between(store, &from, &now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_command_is_known() {
        assert!(is_test("npm test"));
        assert!(is_test("cd app && npm test"));
        assert!(is_test("npm test | tail -3"));
        assert!(is_test("cargo test"));
        assert!(is_test("pytest -q"));
        assert!(!is_test("npm install"));
        assert!(!is_test("echo test"));
    }

    #[test]
    fn a_pipe_is_seen() {
        assert!(follows("npm test | tail -3"));
        assert!(!follows("npm test"));
        assert!(!follows("echo 'a|b'"));
        assert!(follows("npm test; true"));
        assert!(follows("npm test && echo ok"));
        assert!(!follows("npm test"));
    }

    #[test]
    fn a_host_message_is_not_a_request() {
        assert!(is_host_message(
            "<task-notification>\n<status>completed</status>\n</task-notification>"
        ));
        assert!(is_host_message(
            "<agent-message from=\"a\">done</agent-message>"
        ));
        assert!(!is_host_message(
            "Please look at <task-notification> in the docs"
        ));
        assert!(!is_host_message("Free shipping should start at $75"));
    }

    #[test]
    fn a_pipe_needs_the_result_line() {
        assert_eq!(
            judge(
                "npm test | tail -3",
                "Tests: 1 failed, 2 passed",
                false,
                Some(0)
            ),
            Outcome::Fail
        );
        assert_eq!(
            judge("npm test | tail -3", "all good", false, Some(0)),
            Outcome::Unclear
        );
        assert_eq!(judge("npm test", "", false, Some(0)), Outcome::Pass);
        assert_eq!(judge("npm test", "1 failed", true, None), Outcome::Fail);
        assert_eq!(
            judge(
                "npm test; true",
                "Tests: 0 passed, 1 failed",
                false,
                Some(0)
            ),
            Outcome::Fail
        );
        assert_eq!(
            judge("npm test", "Tests: 0 passed, 1 failed", false, Some(0)),
            Outcome::Fail
        );
    }

    #[test]
    fn a_real_background_notice_is_read() {
        let notice = "<task-notification>\n<task-id>abc</task-id>\n<output-file>/tmp/out</output-file>\n<status>failed</status>\n<summary>Background command \"Run test suite\" failed with exit code 1</summary>\n</task-notification>";
        let read = read_notice(notice).unwrap();
        assert_eq!(read.command, "Run test suite");
        assert_eq!(read.failed, Some(true));
    }

    #[test]
    fn named_tests_are_read() {
        let output =
            "PASS test/a.test.js\nFAIL test/b.test.js\ntest foo ... ok\ntest bar ... FAILED\n";
        let named = named_tests(output);
        assert!(
            named
                .iter()
                .any(|(name, failed)| name.contains("b.test") && *failed)
        );
        assert!(named.iter().any(|(name, failed)| name == "foo" && !*failed));
        assert!(named.iter().any(|(name, failed)| name == "bar" && *failed));
    }
}
