//! When tests fail, what changed since they last passed, who changed it, and
//! what each of them was asked. The agent that sees the failure can then repair
//! the code so that every request still holds.
//!
//! A pass is remembered as the snapshot from before the run. After a failure, every
//! file that is not as it was then is a suspect, and so is each file that changed while
//! the tests ran. The failing line does not matter, so an edit elsewhere is found too, and
//! so are two edits that only fail together.
//!
//! `command` reads which tests a command runs, `output` what they printed, `runs` keeps
//! the earlier runs, `blame` finds out who changed what, and `note` puts it into words.

mod blame;
pub mod command;
mod note;
mod output;
mod runs;

use self::command::Tests;
pub use self::note::Reader;
use self::output::Names;
use self::runs::{Last, Runs, Waiting};
use super::compare::differing;
use super::save::{self, Details};
use super::{Config, Snapshot, Store, steps};
use crate::dates;
use crate::fs;
use crate::util::now_ms;
use anyhow::Result;
use std::io::{Read, Seek, SeekFrom};

/// What a run of the tests came to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Pass,
    Fail,
    /// It was stopped, or a pipe hid the result and the output does not say. Nothing is
    /// noted, as a wrong pass would hide what broke the tests.
    Unclear,
}

/// How a command ended, as far as the agent's program tells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exit {
    Code(i32),
    /// It did not end well.
    Bad,
    Unknown,
    /// Somebody or a time limit has stopped it.
    Stopped,
}

/// A run of tests that has ended.
pub struct Ended {
    pub outcome: Outcome,
    names: Names,
    is_cut_off: bool,
}

/// Works out whether the tests passed. The exit code counts if it is that of the tests,
/// and otherwise the lines in which they sum up.
pub fn judge(tests: &Tests, printed: &str, exit: Exit) -> Ended {
    // These come from a signal or from "timeout", not from tests.
    let is_stopped = matches!(exit, Exit::Stopped | Exit::Code(124 | 130 | 137 | 143));
    let printed = output::read(printed);
    let is_cut_off = is_stopped || printed.is_cut_off;
    let outcome = match (exit, printed.passed) {
        _ if is_stopped && printed.passed != Some(false) => Outcome::Unclear,
        // A script can end well although its tests failed.
        (Exit::Code(0), Some(false)) if tests.zero_is_pass => Outcome::Unclear,
        (Exit::Code(0), _) if tests.zero_is_pass => Outcome::Pass,
        (Exit::Code(1..) | Exit::Bad, _) if tests.other_is_fail => Outcome::Fail,
        (_, Some(false)) => Outcome::Fail,
        (_, Some(true)) if !is_cut_off => Outcome::Pass,
        _ => Outcome::Unclear,
    };
    Ended {
        outcome,
        names: printed.names,
        is_cut_off,
    }
}

/// The snapshots that later runs are compared with, which a limit must not delete.
pub fn kept(store: &Store) -> Vec<String> {
    let runs = Runs::load(store);
    runs.snapshots().cloned().collect()
}

/// Changes what is remembered. Snapshots that nothing needs any more may go at once, or
/// the limit would not be reached again.
fn update<T>(store: &mut Store, config: &Config, change: impl FnOnce(&mut Runs) -> T) -> Result<T> {
    let used = steps::in_use(store).len();
    let mut runs = Runs::load(store);
    let answer = change(&mut runs);
    runs.save(store)?;
    steps::let_go(store, config, used)?;
    Ok(answer)
}

/// Notes a pass. This is the snapshot from before the run: what others changed while the
/// tests ran, the tests may not have seen.
pub fn note_pass(
    store: &mut Store,
    config: &Config,
    tests: &Tests,
    ended: Ended,
    before: &str,
) -> Result<()> {
    let names = Names {
        failed: Default::default(),
        ..ended.names
    };
    update(store, config, |runs| runs.add(tests, before, names))
}

/// Notes what changed while the tests ran that were noted last.
pub fn note_during(store: &Store, before: &str, now: &Snapshot) -> Result<()> {
    let files = changed_since(store, before, now)?;
    if files.is_empty() {
        return Ok(());
    }
    let mut runs = Runs::load(store);
    runs.changed_during(files);
    runs.save(store)
}

fn changed_since(store: &Store, before: &str, now: &Snapshot) -> Result<Vec<String>> {
    let Some(before) = store.snapshot(before) else {
        return Ok(Vec::new());
    };
    let files = differing(store, before.root, now.root)?;
    Ok(files.into_iter().map(|(path, ..)| path).collect())
}

/// Where and when tests failed.
pub struct Failed<'a> {
    pub tests: &'a Tests,
    pub output: &'a str,
    /// The snapshot from before the run, if there is one.
    pub before: &'a str,
    /// The files after it.
    pub now: &'a Snapshot,
    /// The snapshot of the step that ran the tests, if it changed files.
    pub own: Option<&'a str>,
    pub reader: Reader<'a>,
}

/// The note after a failure, or nothing if there is nothing to say. A run of which all
/// failures are named is also remembered: in a project where one test always fails, the
/// next failure is compared with it.
pub fn note_failure(
    store: &mut Store,
    config: &Config,
    ended: Ended,
    failed: &Failed,
) -> Result<Option<String>> {
    let runs = Runs::load(store);
    let named = || note::files_in(store, failed.now, failed.output, failed.reader.folder);
    let without_pass = |named: Vec<String>| {
        note::without_pass(store, &blame::last_steps(store, &named), &failed.reader)
    };
    let (run, is_sure) = match runs.last(failed.tests, &ended.names) {
        Last::Passed(run) => (Some(run), true),
        Last::Unsure(run) => (Some(run), false),
        Last::AlwaysFailed => (None, true),
        Last::Never => (None, false),
    };
    let text = match run {
        None if is_sure => note::as_before(&failed.reader),
        None => without_pass(named()?),
        Some(run) => match store.snapshot(&run.snapshot) {
            None => {
                let start = format!(
                    "[CodeLapse] These tests passed at {}, but the snapshot from then was deleted. So it is not known what changed since.\n",
                    dates::moment(run.at)
                );
                let more = without_pass(named()?);
                Some(more.map_or(start.clone(), |more| format!("{start}\n{more}")))
            }
            Some(before) => {
                let changed = blame::changes(store, before, failed.now, failed.own)?;
                let during = changed_since(store, failed.before, failed.now)?;
                Some(note::since(
                    store,
                    (run, &failed.now.id),
                    is_sure,
                    &changed,
                    &during,
                    &named()?,
                    &failed.reader,
                ))
            }
        },
    };
    if ended.names.is_complete && !ended.is_cut_off && store.snapshot(failed.before).is_some() {
        update(store, config, |runs| {
            runs.add(failed.tests, failed.before, ended.names);
        })?;
        note_during(store, failed.before, failed.now)?;
    }
    Ok(text)
}

/// The workspace as it is now, in a snapshot.
pub fn save_state(store: &mut Store, config: &Config, description: &str) -> Result<Snapshot> {
    let details = Details {
        description: description.into(),
        tags: vec!["auto".into()],
        ..Details::default()
    };
    save::state(store, config, details)
}

// ---- Tests that nobody waits for ----

/// Remembers tests that go on in the background. The snapshot from before them stays until
/// their result is there, or for a day.
pub fn wait_for(
    store: &mut Store,
    config: &Config,
    (session, task): (&str, &str),
    output: &str,
    tests: Tests,
    before: &str,
) -> Result<()> {
    let waiting = Waiting {
        session: session.into(),
        task: task.into(),
        output: output.into(),
        tests,
        snapshot: before.into(),
        at: now_ms(),
    };
    update(store, config, |runs| runs.wait_for(waiting))
}

/// What is known about tests in the background that have ended now.
pub struct Started {
    pub tests: Tests,
    pub before: String,
    /// The file with their output, if the agent's program named it.
    pub output: String,
}

/// Takes out the tests that this is about. Nothing if it was no test.
pub fn ended(store: &Store, session: &str, task: &str) -> Result<Option<Started>> {
    let mut runs = Runs::load(store);
    let Some(waiting) = runs.ended(session, task) else {
        return Ok(None);
    };
    runs.save(store)?;
    Ok(Some(Started {
        tests: waiting.tests,
        before: waiting.snapshot,
        output: waiting.output,
    }))
}

/// Whether the agent's program sent this instead of the user: a background command that
/// ended, a helper that reported back, or a message from another session.
pub fn is_host_message(prompt: &str) -> bool {
    const TAGS: [&str; 7] = [
        "<task-notification",
        "<agent-message",
        "<cross-session-message",
        "<system-reminder",
        "<system-note",
        "<relay",
        "<wake",
    ];
    let text = prompt.trim_start();
    TAGS.iter().any(|tag| {
        let rest = text.strip_prefix(tag);
        rest.is_some_and(|rest| rest.starts_with(['>', ' ', '\n', '\r']))
    })
}

/// What Claude Code says when a background command has ended.
#[derive(PartialEq, Eq, Debug)]
pub struct Notice {
    pub task: String,
    pub output: String,
    pub exit: Exit,
}

/// All notices in a message.
pub fn notices(message: &str) -> Vec<Notice> {
    let parts = message.split("<task-notification>").skip(1);
    let parts = parts.map(|part| part.split("</task-notification>").next().unwrap_or(part));
    parts.filter_map(read_notice).collect()
}

fn read_notice(text: &str) -> Option<Notice> {
    let field = |name: &str| {
        let start = text.find(&format!("<{name}>"))? + name.len() + 2;
        let end = text[start..].find(&format!("</{name}>"))?;
        Some(text[start..start + end].trim())
    };
    let summary = field("summary").unwrap_or_default();
    // The command is quoted in front of it, or what it was for.
    let end = summary.rsplit_once('"').map_or(summary, |(_, end)| end);
    let code = end.rsplit_once("exit code ").and_then(|(_, code)| {
        let digits = code.trim_end_matches(|c: char| !c.is_ascii_digit());
        digits.parse().ok()
    });
    let exit = match (field("status").unwrap_or_default(), code) {
        ("completed" | "failed", Some(code)) => Exit::Code(code),
        ("completed", None) => Exit::Unknown,
        ("failed", None) => Exit::Bad,
        _ => Exit::Stopped,
    };
    Some(Notice {
        task: field("task-id")?.to_owned(),
        output: field("output-file").unwrap_or_default().to_owned(),
        exit,
    })
}

/// The end of a file with the output of a command. It is outside the project. A link is
/// not followed. Nothing if it cannot be read.
pub fn read_end(path: &str) -> Option<String> {
    const MOST: u64 = 1 << 20;
    let path = crate::path::from_system(path);
    if !crate::path::is_full(&path) || !fs::lstat(&path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(&path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(MOST);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut data = Vec::new();
    file.take(MOST).read_to_end(&mut data).ok()?;
    Some(String::from_utf8_lossy(&data).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(line: &str, printed: &str, exit: Exit) -> Outcome {
        let tests = command::tests_in(line, "/p").expect("it is a test");
        judge(&tests, printed, exit).outcome
    }

    #[test]
    fn a_failed_or_stopped_run_is_never_a_pass() {
        use Outcome::{Fail, Pass, Unclear};
        for (line, printed, exit, wanted) in [
            ("npm test", "", Exit::Code(0), Pass),
            ("npm test", "", Exit::Code(1), Fail),
            ("npm test", "", Exit::Code(-1073741510), Unclear),
            ("npm test", "", Exit::Bad, Fail),
            ("npm test", "", Exit::Unknown, Unclear),
            ("npm test", "3 passed", Exit::Unknown, Pass),
            ("npm test", "1 failed", Exit::Unknown, Fail),
            // The script ends with "|| true".
            ("npm test", "1 failed", Exit::Code(0), Unclear),
            (
                "npm test",
                "FAIL is what a test prints\n1 passed",
                Exit::Code(0),
                Pass,
            ),
            ("npm test", "1 passed", Exit::Code(1), Fail),
            ("npm test", "1 passed", Exit::Stopped, Unclear),
            ("npm test", "1 passed", Exit::Code(143), Unclear),
            ("npm test", "1 failed", Exit::Stopped, Fail),
            ("npm test", "1 passed\nTerminated", Exit::Unknown, Unclear),
            ("npm test | tail", "all good", Exit::Code(0), Unclear),
            ("npm test | tail", "1 failed", Exit::Code(0), Fail),
            ("npm test | tail", "1 passed", Exit::Code(0), Pass),
            ("npm test; true", "1 failed", Exit::Code(0), Fail),
            (
                "npm run build && npm test",
                "error in a.ts",
                Exit::Code(2),
                Unclear,
            ),
            ("npm run build && npm test", "1 failed", Exit::Code(1), Fail),
            (
                "npm test && npm run lint",
                "3 passed\n9 problems",
                Exit::Code(1),
                Pass,
            ),
        ] {
            assert_eq!(
                outcome(line, printed, exit),
                wanted,
                "{line}: {printed} {exit:?}"
            );
        }
    }

    #[test]
    fn a_message_of_the_program_is_not_from_the_user() {
        for text in [
            "<task-notification>\n<status>completed</status>\n</task-notification>",
            "<agent-message from=\"a\">done</agent-message>",
        ] {
            assert!(is_host_message(text), "{text}");
        }
        for text in [
            "Please look at <task-notification> in the docs",
            "<wakeup> is a tag of ours. Rename it",
            "Free shipping should start at $75",
        ] {
            assert!(!is_host_message(text), "{text}");
        }
    }

    #[test]
    fn notices_of_claude_code_are_read() {
        // As Claude Code 2.1 sends them.
        let notice = |status: &str, end: &str| {
            format!(
                "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>t</tool-use-id>\n<output-file>/tmp/b1.output</output-file>\n<status>{status}</status>\n<summary>Background command \"Wait for exit code 0\" {end}</summary>\n</task-notification>"
            )
        };
        for (status, end, exit) in [
            ("completed", "completed (exit code 0)", Exit::Code(0)),
            ("failed", "failed with exit code 1", Exit::Code(1)),
            ("failed", "failed", Exit::Bad),
            ("killed", "was stopped", Exit::Stopped),
            ("completed", "completed", Exit::Unknown),
        ] {
            let read = notices(&notice(status, end));
            let wanted = Notice {
                task: "b1".into(),
                output: "/tmp/b1.output".into(),
                exit,
            };
            assert_eq!(read, [wanted], "{end}");
        }
        let two = [notice("killed", ""), notice("failed", "failed")].join("\n");
        assert_eq!(notices(&two).len(), 2);
        assert_eq!(notices("<agent-message>x</agent-message>"), []);
    }
}
