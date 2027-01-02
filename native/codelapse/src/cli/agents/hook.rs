//! What runs before and after every step of an agent. It reads what the agent's
//! program tells, one JSON object, and mostly prints nothing: whatever it prints can
//! end up in the conversation, or be taken for an answer to whether the step may
//! go on. Only if others work in copies of the same project it says something, see
//! alert. If a snapshot fails, it says so, and the agent goes on.

use super::alert::{Done, Listener, wrote};
use super::edits::{Edited, edited};
use super::here::{Ended, Folder};
use super::{Agent, GROK_IN_TERMINAL, find, names, project_of};
use crate::cli::call::{Call, Reply, Session, is_top_of_drive};
use crate::engine::copies::others::{Content, copies_of, project_of as project_of_copy};
use crate::engine::peers::{self, Here, Me};
use crate::engine::repair::command::{Tests, tests_in};
use crate::engine::repair::{self, Exit, Outcome, Reader};
use crate::engine::steps::{self, Asked, NO_ID, Work};
use crate::engine::{Access, Config, Snapshot, Store, requests};
use crate::fs;
use crate::json;
use crate::link::Link;
use crate::path::{base_name, from_system, inside, is_full, join, parent};
use crate::secrets::hide;
use crate::util::{hex, now_ms, random_hex};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::io::Read;
use std::time::{Duration, Instant};

pub fn run(call: &Call) -> Result<Reply> {
    let agent = find(call.arg(0))
        .with_context(|| format!("Unknown agent {:?}. Use one of: {}", call.arg(0), names()))?;
    let answer = follow(call, agent);
    if let Ok(Some(answer)) = &answer {
        println!("{answer}");
    }
    if let Err(err) = answer {
        let text = format!("CodeLapse could not save this step: {err:#}");
        // These two show this to the user and not to the model.
        if matches!(agent.name, "claude" | "codex") {
            println!("{}", json!({ "systemMessage": text }));
        } else {
            eprintln!("{text}");
        }
    }
    Ok(Reply::printed())
}

fn follow(call: &Call, agent: &'static Agent) -> Result<Option<Value>> {
    let mut data = Vec::new();
    std::io::stdin()
        .read_to_end(&mut data)
        .context("Cannot read what the agent said")?;
    let said = json::parse(&String::from_utf8_lossy(&data)).context("What the agent said is")?;
    let agent = really(agent, &said);
    let session = first_text(&said, &["session_id", "conversation_id", "sessionId"]);
    let worker = first_text(&said, &["agent_id"]);
    let turn = first_text(&said, &["prompt_id", "turn_id", "generation_id"]);

    let named_event = json::text(&said, "hook_event_name");
    let event = named_event.to_lowercase();
    let tool = plain(json::text(&said, "tool_name"));
    let is_read = event == "posttooluse" && is_read(&tool) && agent.hears;
    let mut work = None;
    if event.contains("tooluse") {
        if !can_change_files(&tool) && !is_read {
            return Ok(None);
        }
    } else if !matches!(
        &event[..],
        "userpromptsubmit" | "beforesubmitprompt" | "stop" | "subagentstop" | "interrupt"
    ) {
        return Ok(None);
    }

    let mut folders = folders_of(&said, &call.session.folder);
    // Where the agent was started, if it is now at work in another project.
    let mut home = None;
    if event.contains("tooluse")
        && let Some((folder, project)) = elsewhere(&said["tool_input"], &folders)
    {
        home = folders.iter().find_map(|folder| project_of(folder));
        home = home.filter(|home| *home != project);
        folders.insert(0, folder);
    }
    // An agent can go anywhere on the computer. Only projects that somebody set
    // up get a store.
    let Some(workspace) = folders.iter().find_map(|folder| project_of(folder)) else {
        return Ok(None);
    };
    let folder = folders[0].clone();
    let here = Session {
        folder: folder.clone(),
        workspace: workspace.clone(),
        ..call.session.clone()
    };
    let config = here.config()?;
    let input = &said["tool_input"];
    let config_of = |folder: &str| {
        let session = Session {
            folder: folder.to_owned(),
            workspace: folder.to_owned(),
            ..call.session.clone()
        };
        session.config()
    };
    let link = Link::of(&workspace);
    if let Some(link) = &link {
        link.keep_running();
    }
    let listener = Listener {
        agent,
        event: named_event,
        session,
        worker,
        folder: &folder,
        workspace: &workspace,
        config: &config,
        config_of: &config_of,
        link: link.as_ref(),
    };
    let is_told = config.agent_alerts && agent.hears;
    if is_read {
        let read = named_files(input);
        let read = read
            .iter()
            .filter_map(|path| place(path, &workspace, &folder));
        let done = Done {
            read: read.collect(),
            ..Done::default()
        };
        if !is_told || done.read.is_empty() {
            return Ok(None);
        }
        // Whoever does not hear the news is not worse off than without them.
        let copy = listener.note(&done).ok().flatten();
        let here = Folder::load(&listener).after_read(&done.read);
        return Ok(merge_notes(copy, here.ok().flatten(), &listener));
    }
    let me = Me {
        agent: agent.name,
        session,
        worker,
    };
    // What the edit would make of the files as they are now.
    let edits = || -> Vec<Edited> {
        let full = |path: &str| place(path, &workspace, &folder);
        let read = |path: &str| {
            full(path).map_or(Content::Unread, |path| Content::read(&workspace, &path))
        };
        let found = edited(&tool, input, &read).into_iter();
        let found = found.filter_map(|edit| {
            Some(Edited {
                path: full(&edit.path)?,
                ..edit
            })
        });
        found.collect()
    };
    if event.contains("tooluse") {
        let named = Work {
            session: session.to_owned(),
            worker: worker.to_owned(),
            turn: turn.to_owned(),
            ..describe(agent, &said, &workspace, &folder)
        };
        // An edit of something outside the project.
        if named.files.as_ref().is_some_and(Vec::is_empty) {
            return Ok(None);
        }
        if event == "pretooluse" && is_told && named.files.is_some() {
            // Held before it is a step, as nobody tells how it ended.
            if let Ok(Some(answer)) = listener.hold(&edits()) {
                return Ok(Some(answer));
            }
        }
        if event == "pretooluse"
            && is_told
            && let Some(command) = command_in(input).filter(|_| named.files.is_none())
            && let Ok(Some(text)) = Folder::load(&listener).hold_command(command, &folder)
        {
            return Ok(Some(listener.answer_held(&text)));
        }
        work = Some(named);
    }
    let mut store = Store::open(&workspace, &config, Access::Write)?;
    if event == "pretooluse"
        && is_told
        && let Some(files) = work.as_ref().and_then(|work| work.files.as_deref())
    {
        store = after_others(store, &config, files, me)?;
        // While nobody else can begin a step, so that two edits cannot both go first. Others
        // can have written the file until now.
        if let Ok(Some(text)) = Folder::load(&listener).hold(&mut store, &edits()) {
            return Ok(Some(listener.answer_held(&text)));
        }
    }
    match (&event[..], work) {
        ("pretooluse", Some(work)) => {
            if let Some(home) = home {
                let dir = join(&join(&home, &config_of(&home)?.location), "store");
                steps::come_from(&store, &dir, session, worker)?;
            }
            steps::begin(&mut store, &config, work)?;
        }
        (_, Some(work)) => {
            let command = command_in(input).unwrap_or_default().to_owned();
            let began = steps::began_at(&store, &work);
            // Only whoever hears the note needs to have the results kept.
            let tests = is_told.then(|| tests_in(&command, &folder)).flatten();
            let mut run = tests.and_then(|tests| Run::of(agent, &event, &said, tests));
            let before = run
                .as_ref()
                .and_then(|_| steps::began_with(&store, &work))
                .unwrap_or_default();
            if let Some(run) = &mut run {
                run.begin(&mut store, &config, session, &before);
            }
            let makes = |path: &str, text: Option<&str>| {
                let full = |typed: &str| place(typed, &workspace, &folder);
                let read = |typed: &str| match (full(typed), text) {
                    (Some(typed), Some(text)) if typed == path => Content::Text(text.to_owned()),
                    (Some(typed), None) if typed == path => Content::None,
                    _ => Content::Unread,
                };
                let mut edits = edited(&tool, input, &read).into_iter();
                let edit = edits.find(|edit| full(&edit.path).as_deref() == Some(path))?;
                edit.after?.text().map(str::to_owned)
            };
            let saved = steps::end(&mut store, &config, &work, &makes)?;
            note_did(&store, &config, me, saved.as_slice());
            let own = saved.as_ref().map(|saved| &saved.id[..]);
            let name = run.as_ref().map(|run| run.tests.name.clone());
            // The step is safe, whatever comes of this.
            let repair = run.and_then(|run| {
                let reader = Reader {
                    session,
                    folder: &folder,
                };
                run.end(&mut store, &config, &before, own, reader).ok()?
            });
            let name = name.unwrap_or_default();
            let news = |text: &String| listener.is_changed(&name, text);
            let repair = repair.map(|text| if news(&text) { text } else { SAME.to_owned() });
            let is_edit = work.files.is_some();
            let named = named_files(input).into_iter().filter(|_| is_edit);
            let named =
                named.filter_map(|typed| Some((place(&typed, &workspace, &folder)?, typed)));
            let ended = Ended {
                saved: saved.as_ref(),
                tool: &tool,
                input,
                named: named.collect(),
                command: if is_edit { "" } else { &command },
                folder: &folder,
                began,
            };
            let here = is_told.then(|| Folder::load(&listener).after_step(&store, &ended));
            let here = here.and_then(|text| text.ok().flatten());
            let repair = join_notes(here, repair);
            if event != "posttooluse" || !is_told {
                drop(store);
                return Ok(repair.map(|text| listener.answer_text(&text)));
            }
            let step = saved.and_then(|saved| saved.step);
            let done = Done {
                wrote: step.map_or(Vec::new(), |step| wrote(&store, &step.before, &step.after)),
                command,
                ..Done::default()
            };
            // The others may be waiting for it.
            drop(store);
            let copy = listener.note(&done).ok().flatten();
            return Ok(merge_notes(copy, repair, &listener));
        }
        ("stop" | "subagentstop" | "interrupt", None) => {
            let ended = steps::end_all(&mut store, &config, session, worker)?;
            note_did(&store, &config, me, &ended);
            if config.agent_alerts {
                let _ = peers::stopped(&store, me);
            }
            let answer = json::text(&said, "last_assistant_message");
            let store_of =
                |folder: &str, config: &Config| join(&join(folder, &config.location), "store");
            let copies = copies_of(&workspace, &config, &config_of).into_iter();
            let copies = copies.filter(|(folder, config)| {
                steps::knows_session(&store_of(folder, config), session)
            });
            for (folder, config) in copies {
                let mut copy = Store::open(&folder, &config, Access::Write)?;
                let ended = steps::end_all(&mut copy, &config, session, worker)?;
                note_did(&copy, &config, me, &ended);
                if config.agent_alerts {
                    let _ = peers::stopped(&copy, me);
                }
                if config.save_requests && event == "stop" && !answer.trim().is_empty() {
                    steps::answered(&copy, session, turn, &to_keep(answer))?;
                }
            }
            if config.save_requests && event == "stop" && !answer.trim().is_empty() {
                let answer = to_keep(answer);
                steps::answered(&store, session, turn, &answer)?;
                // An agent in a copy mostly merges its work before it answers.
                let id = steps::request_id(&store, session, turn);
                drop(store);
                if let Some(id) = id
                    && let Some((project, config)) =
                        project_of_copy(&workspace, &config, &config_of)
                {
                    let project = Store::open(&project, &config, Access::Write)?;
                    requests::answer(&project, &id, &answer)?;
                }
            }
        }
        (_, None) => {
            let request = json::text(&said, "prompt");
            // Claude Code sends the end of a background command as a message, too. That is
            // not what the user asked for, and the agent goes on with what that was.
            if repair::is_host_message(request) {
                steps::go_on(&store, session, turn)?;
                let mut notes = Vec::new();
                let notices = repair::notices(request).into_iter();
                for notice in notices.filter(|_| is_told) {
                    let reader = Reader {
                        session,
                        folder: &folder,
                    };
                    let note = after_notice(&mut store, &config, &notice, reader);
                    notes.extend(note.ok().flatten());
                }
                drop(store);
                let text = notes.join("\n");
                return Ok((!text.is_empty()).then(|| listener.answer_text(&text)));
            }
            let id = match turn {
                "" => random_hex::<8>(),
                id => id.to_owned(),
            };
            let mut asked = Asked {
                id,
                ..Asked::default()
            };
            if config.agent_alerts {
                asked.request = in_short(&hide(start_of(request)).0);
            }
            if config.save_requests && !request.trim().is_empty() {
                asked.whole = Some((agent.name.into(), to_keep(request)));
            }
            let (id, short) = (asked.id.clone(), asked.request.clone());
            steps::begin_turn(&mut store, &config, session, asked)?;
            if config.agent_alerts {
                let _ = peers::asked(&store, me, &id, &short);
            }
            drop(store);
            // Copilot does not show its agent what this hook says, and the guide of Grok Build
            // does not say that it does.
            if is_told && !matches!(agent.name, "copilot" | "cursor") {
                let text = Folder::load(&listener).after_request();
                return Ok(text.ok().flatten().map(|text| listener.answer_text(&text)));
            }
        }
    }
    Ok(None)
}

/// Another agent may be about to write one of these files. That takes a moment, and then it
/// is known what it did. Whoever does not end soon waits for its user, or is gone, so it is
/// not waited for.
fn after_others(store: Store, config: &Config, files: &[String], me: Me) -> Result<Store> {
    const LONGEST: Duration = Duration::from_millis(600);
    const RECENT: i64 = 2000;
    const PAUSE: Duration = Duration::from_millis(10);
    let dir = store.path("");
    let dir = dir.trim_end_matches('/');
    let is_busy = || Here::others_edit(dir, files, me, now_ms() - RECENT);
    if !is_busy() {
        return Ok(store);
    }
    let workspace = store.workspace.clone();
    drop(store);
    let started = Instant::now();
    while is_busy() && started.elapsed() < LONGEST {
        std::thread::sleep(PAUSE);
    }
    Store::open(&workspace, config, Access::Write)
}

/// For other agents in this folder. The step is saved, whatever comes of this.
fn note_did(store: &Store, config: &Config, me: Me, steps: &[Snapshot]) {
    for step in steps.iter().filter(|_| config.agent_alerts) {
        let _ = peers::did(store, me, step);
    }
}

fn join_notes(first: Option<String>, second: Option<String>) -> Option<String> {
    let notes: Vec<String> = first.into_iter().chain(second).collect();
    (!notes.is_empty()).then(|| notes.join("\n\n"))
}

/// Told again and again, a long note would only fill the conversation.
const SAME: &str = "[CodeLapse] These tests still fail, and nothing changed since the last note about them. What it says still holds.";

/// A run of tests, as the agent's program tells of it.
struct Run {
    tests: Tests,
    result: Told,
    /// Nothing once it is noted.
    ended: Option<repair::Ended>,
}

/// How it came out.
enum Told {
    /// It goes on in the background, with this name and this file for its output.
    Waits {
        task: String,
        output: String,
    },
    Ended {
        output: String,
        exit: Exit,
    },
}

impl Run {
    fn of(agent: &Agent, event: &str, said: &Value, mut tests: Tests) -> Option<Run> {
        let response = &said["tool_response"];
        // Behind a pipe, only Claude Code itself knows.
        if json::text(response, "hiddenRunFailure") == "tests" {
            tests.other_is_fail = true;
        }
        Some(Run {
            tests,
            result: told(agent, event, said)?,
            ended: None,
        })
    }

    /// Before the step ends, as the limits can delete the snapshot from before it then.
    fn begin(&mut self, store: &mut Store, config: &Config, session: &str, before: &str) {
        let tests = &self.tests;
        // If it cannot be noted, a later note only knows less.
        let _ = match &self.result {
            Told::Waits { .. } if before.is_empty() => Ok(()),
            Told::Waits { task, output } => repair::wait_for(
                store,
                config,
                (session, task),
                output,
                tests.clone(),
                before,
            ),
            Told::Ended { output, exit } => {
                let ended = repair::judge(tests, output, *exit);
                if ended.outcome == Outcome::Pass && !before.is_empty() {
                    repair::note_pass(store, config, tests, ended, before)
                } else {
                    self.ended = Some(ended);
                    Ok(())
                }
            }
        };
    }

    /// After the step, whose snapshot is own if it changed files. Returns the note.
    fn end(
        self,
        store: &mut Store,
        config: &Config,
        before: &str,
        own: Option<&str>,
        reader: Reader,
    ) -> Result<Option<String>> {
        let Told::Ended { output, .. } = &self.result else {
            return Ok(None);
        };
        // The step has just saved the files, if its beginning is known.
        let saved = store.last_full_snapshot().filter(|_| !before.is_empty());
        match self.ended {
            None => {
                let now = saved.cloned();
                now.map_or(Ok(()), |now| repair::note_during(store, before, &now))?;
                Ok(None)
            }
            Some(ended) if ended.outcome == Outcome::Fail => {
                let now = match saved {
                    Some(now) => now.clone(),
                    None => repair::save_state(store, config, "After the tests")?,
                };
                let failed = repair::Failed {
                    tests: &self.tests,
                    output,
                    before,
                    now: &now,
                    own,
                    reader,
                };
                repair::note_failure(store, config, ended, &failed)
            }
            Some(_) => Ok(None),
        }
    }
}

/// Tests that ran in the background have ended.
fn after_notice(
    store: &mut Store,
    config: &Config,
    notice: &repair::Notice,
    reader: Reader,
) -> Result<Option<String>> {
    let Some(started) = repair::ended(store, reader.session, &notice.task)? else {
        return Ok(None);
    };
    let path = match &started.output[..] {
        "" => &notice.output,
        path => path,
    };
    let output = repair::read_end(path).unwrap_or_default();
    let ended = repair::judge(&started.tests, &output, notice.exit);
    let before = &started.before[..];
    match ended.outcome {
        Outcome::Unclear => Ok(None),
        Outcome::Pass => {
            repair::note_pass(store, config, &started.tests, ended, before)?;
            let now = repair::save_state(store, config, "After the tests")?;
            repair::note_during(store, before, &now)?;
            Ok(None)
        }
        Outcome::Fail => {
            let now = repair::save_state(store, config, "After the tests")?;
            let failed = repair::Failed {
                tests: &started.tests,
                output: &output,
                before,
                now: &now,
                own: None,
                reader,
            };
            repair::note_failure(store, config, ended, &failed)
        }
    }
}

/// What the agent's program says about how a command ended. Each has its own way.
/// Nothing if it goes on and there is no telling where.
fn told(agent: &Agent, event: &str, said: &Value) -> Option<Told> {
    let response = &said["tool_response"];
    let output = output_of(said);
    let task = json::text(response, "backgroundTaskId");
    if !task.is_empty() {
        // Also a command that took too long, and was put there by Claude Code.
        return Some(Told::Waits {
            task: task.to_owned(),
            output: json::text(response, "backgroundOutputPath").to_owned(),
        });
    }
    if json::is_true(&said["tool_input"], "run_in_background") {
        // "Command running in background with ID: b1. Output is ..."
        let (_, rest) = output.split_once("with ID: ")?;
        let end = rest.find(|c: char| !(c.is_alphanumeric() || "-_".contains(c)));
        return Some(Told::Waits {
            task: rest[..end.unwrap_or(rest.len())].to_owned(),
            output: String::new(),
        });
    }
    let has_failed = event == "posttoolusefailure";
    let is_stopped = json::is_true(said, "is_interrupt")
        || json::is_true(response, "interrupted")
        || response
            .get("timedOutAfterMs")
            .is_some_and(|time| !time.is_null());
    let code = |text: &str| -> Option<i32> { text.trim().parse().ok() };
    let first = || {
        output
            .lines()
            .next()?
            .strip_prefix("Exit code ")
            .and_then(code)
    };
    // Copilot: "<exited with exit code 1>"
    let last = || {
        let line = output.trim_end().lines().last()?;
        let (_, end) = line.strip_prefix('<')?.rsplit_once("exit code ")?;
        code(end.strip_suffix('>')?)
    };
    let exit = match agent.name {
        _ if is_stopped => Exit::Stopped,
        "claude" if json::text(response, "hiddenRunFailure") == "tests" => Exit::Bad,
        "claude" if !has_failed => Exit::Code(0),
        // Without a code, it was stopped or never began.
        "claude" => first().map_or(Exit::Stopped, Exit::Code),
        _ => match first().or_else(last) {
            Some(code) => Exit::Code(code),
            None if has_failed => Exit::Bad,
            // Codex does not say it, and Copilot calls every command a success that ran.
            None => Exit::Unknown,
        },
    };
    Some(Told::Ended { output, exit })
}

/// What a command printed, by all the names that the programs have for it.
fn output_of(said: &Value) -> String {
    fn add(value: &Value, parts: &mut Vec<String>) {
        match value {
            Value::String(text) if !text.is_empty() => parts.push(text.clone()),
            Value::Array(items) => items.iter().for_each(|item| add(item, parts)),
            Value::Object(fields) => {
                let names = ["stdout", "stderr", "output", "text", "content"];
                let texts = ["text_result_for_llm", "textResultForLlm"];
                let found = names
                    .iter()
                    .chain(&texts)
                    .filter_map(|name| fields.get(*name));
                found.for_each(|item| add(item, parts));
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    for name in ["error", "tool_response", "tool_result", "toolResult"] {
        add(&said[name], &mut parts);
    }
    parts.join("\n")
}

fn merge_notes(copy: Option<Value>, repair: Option<String>, listener: &Listener) -> Option<Value> {
    match (copy, repair) {
        (None, None) => None,
        (Some(copy), None) => Some(copy),
        (None, Some(repair)) => Some(listener.answer_text(&repair)),
        (Some(mut copy), Some(repair)) => {
            let old = copy["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .or_else(|| copy["additionalContext"].as_str())
                .unwrap_or("")
                .to_owned();
            let text = if old.is_empty() {
                repair
            } else {
                format!("{old}\n\n{repair}")
            };
            if copy.get("additionalContext").is_some() {
                copy["additionalContext"] = text.clone().into();
            }
            copy["hookSpecificOutput"]["additionalContext"] = text.into();
            Some(copy)
        }
    }
}

/// Enough of a message for all that is kept of it. A log that was pasted can have
/// megabytes, and the agent waits.
fn start_of(message: &str) -> &str {
    const ENOUGH: usize = 20_000;
    let end = message.char_indices().nth(ENOUGH);
    end.map_or(message, |(end, _)| &message[..end])
}

/// A message without passwords and keys, as far as they are found, and not all of a very
/// long one: that is mostly a log or a file that was pasted.
fn to_keep(message: &str) -> String {
    const MOST: usize = 4000;
    let (text, _) = hide(start_of(message.trim()));
    match text.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// A request in one line, cut short, for others who want to know what it is about.
fn in_short(request: &str) -> String {
    const MOST: usize = 300;
    let words: Vec<&str> = request.split_whitespace().collect();
    let line = words.join(" ");
    if line.chars().count() <= MOST {
        return line;
    }
    // Two agents once took "must go on working", cut after "must go", for its opposite.
    let start: String = line.chars().take(MOST).collect();
    let sentence = start.rfind(". ").map(|end| &start[..=end]);
    let sentence = sentence.filter(|sentence| sentence.len() * 2 >= start.len());
    let word = || {
        start
            .rsplit_once(' ')
            .map_or(&start[..], |(words, _)| words)
    };
    format!("{} [the rest is left out]", sentence.unwrap_or_else(word))
}

/// Grok Build and Copilot also run the hooks of Claude Code. The desktop app of Grok Build,
/// which was Cursor, names its version. Its terminal app and Copilot add the time, and only
/// the terminal app says everything in names with capitals, too.
fn really(agent: &'static Agent, said: &Value) -> &'static Agent {
    let has = |name: &str| said.get(name).is_some();
    let name = match agent.name {
        "claude" if has("cursor_version") => "cursor",
        "claude" if has("workspaceRoot") && has("hookEventName") => return &GROK_IN_TERMINAL,
        "claude" if has("timestamp") => "copilot",
        name => name,
    };
    find(name).unwrap_or(agent)
}

fn first_text<'a>(value: &'a Value, names: &[&str]) -> &'a str {
    let mut texts = names.iter().map(|name| json::text(value, name));
    texts.find(|text| !text.is_empty()).unwrap_or_default()
}

/// Where the agent is at work, and then where it was started, as a command can
/// have taken it out of the project.
fn folders_of(said: &Value, own: &str) -> Vec<String> {
    let started = std::env::var("CLAUDE_PROJECT_DIR").unwrap_or_default();
    let roots = json::list(said, "workspace_roots").iter();
    let named = [json::text(said, "cwd")]
        .into_iter()
        .chain(roots.filter_map(Value::as_str))
        .chain([&started[..], own])
        .map(from_system)
        // Grok Build writes "/c:/project" on Windows.
        .map(|path| match path.strip_prefix('/') {
            Some(rest) if cfg!(windows) && is_full(rest) => rest.to_owned(),
            _ => path,
        });
    let mut folders: Vec<_> = named
        .map(|path| path.trim_end_matches('/').to_owned())
        .filter(|path| is_full(path) && !is_top_of_drive(path) && fs::exists(path))
        .collect();
    if folders.is_empty() {
        folders.push(own.to_owned());
    }
    folders
}

/// An agent that gives out work stays in the project, while its helpers work in copies.
/// The folder of what a tool is about, and its project, if that is not the one where
/// the agent is.
fn elsewhere(input: &Value, folders: &[String]) -> Option<(String, String)> {
    let folder = match named_files(input).first() {
        Some(file) => parent(&from_system(file)).to_owned(),
        None => {
            // Helpers go there anew with each command.
            let command = command_in(input)?.trim_start().strip_prefix("cd ")?;
            let end = command.find(['&', ';', '\n', '|']).unwrap_or(command.len());
            let place = command[..end].trim();
            let mut quotes = ['"', '\''].iter();
            let quoted = quotes.find_map(|c| place.strip_prefix(*c)?.strip_suffix(*c));
            from_system(quoted.unwrap_or(place))
        }
    };
    let folder = folder.trim_end_matches('/').to_owned();
    if !is_full(&folder) || is_top_of_drive(&folder) {
        return None;
    }
    let project = project_of(&folder)?;
    let is_here = |here: &String| project_of(here).is_some_and(|here| here == project);
    // A folder that is made only by this tool cannot be worked in yet.
    let folder = if fs::exists(&folder) {
        folder
    } else {
        project.clone()
    };
    (!folders.iter().any(is_here)).then_some((folder, project))
}

/// "str_replace_editor" and "StrReplaceEditor" are the same tool.
fn plain(tool: &str) -> String {
    tool.replace(['_', '-'], "").to_lowercase()
}

/// Tools that only look, or that start helpers, which tell of their own steps.
/// One that is not known may change files.
fn can_change_files(tool: &str) -> bool {
    !matches!(
        tool,
        "" | "agent"
            | "askuser"
            | "askuserquestion"
            | "enterplanmode"
            | "exitplanmode"
            | "fetch"
            | "glob"
            | "grep"
            | "list"
            | "listdir"
            | "ls"
            | "read"
            | "readfile"
            | "readlints"
            | "reportintent"
            | "rg"
            | "search"
            | "semanticsearch"
            | "skill"
            | "task"
            | "todowrite"
            | "toolsearch"
            | "updateplan"
            | "updatetodo"
            | "view"
            | "viewimage"
            | "webfetch"
            | "websearch"
    )
}

/// Tools that show a file they name.
fn is_read(tool: &str) -> bool {
    matches!(tool, "read" | "readfile" | "view")
}

/// Tools that change the files they name and no others.
fn is_edit(tool: &str) -> bool {
    matches!(
        tool,
        "applypatch"
            | "create"
            | "createfile"
            | "delete"
            | "deletefile"
            | "edit"
            | "editfile"
            | "editnotebook"
            | "multiedit"
            | "notebookedit"
            | "searchreplace"
            | "strreplace"
            | "strreplacebasededittool"
            | "strreplaceeditor"
            | "write"
            | "writefile"
    )
}

fn describe(agent: &Agent, said: &Value, workspace: &str, folder: &str) -> Work {
    let tool = json::text(said, "tool_name");
    let input = &said["tool_input"];
    let named = if is_edit(&plain(tool)) {
        named_files(input)
    } else {
        Vec::new()
    };
    let files: Vec<_> = named
        .iter()
        .filter_map(|path| place(path, workspace, folder))
        .collect();
    let what = match (&files[..], what_ran(input)) {
        ([first], _) => format!("{tool} {first}"),
        ([first, rest @ ..], _) => format!("{tool} {first} and {} more", rest.len()),
        ([], Some(what)) => what,
        ([], None) => tool.to_owned(),
    };
    let key = match first_text(said, &["tool_use_id"]) {
        "" => {
            let input = crate::engine::objects::sha256(input.to_string().as_bytes());
            format!("{NO_ID}{}", hex(&input[..16]))
        }
        id => id.to_owned(),
    };
    Work {
        key,
        agent: agent.name.into(),
        tool: tool.into(),
        title: format!("{}: {what}", agent.title),
        files: (!named.is_empty()).then_some(files),
        ..Work::default()
    }
}

fn command_in(input: &Value) -> Option<&str> {
    match &input["command"] {
        Value::String(command) => Some(command),
        // ["bash", "-lc", "npm test"]
        Value::Array(parts) => parts.last()?.as_str(),
        _ => None,
    }
}

/// What a command was for, if the agent says so, and else which program it was.
/// The command itself is not kept, because it can hold a password.
fn what_ran(input: &Value) -> Option<String> {
    const MOST: usize = 80;
    let said = json::text(input, "description").trim();
    if !said.is_empty() {
        let line = said.lines().next().unwrap_or_default();
        return Some(line.chars().take(MOST).collect());
    }
    let command = command_in(input)?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_./\\:,+@%".contains(c);
    // "cd app && npm test" is about npm.
    let mut parts = command.split(['&', ';', '\n']).map(str::trim);
    let is_left_out = |part: &str| part.is_empty() || part.starts_with("cd ");
    let part = parts.find(|part| !is_left_out(part) || part.contains(['\'', '"']))?;
    if is_left_out(part) {
        return None;
    }
    for word in part.split_whitespace() {
        // A setting in front, such as TOKEN=... If it is more than one word,
        // there is no telling where it ends.
        if let Some((_, value)) = word.split_once('=') {
            if value.chars().all(is_plain) {
                continue;
            }
            return None;
        }
        let name = base_name(word);
        let is_name = !name.is_empty() && !name.starts_with('-') && word.chars().all(is_plain);
        return is_name.then(|| format!("Run {name}"));
    }
    None
}

/// The files that an edit names, as they are written there.
fn named_files(input: &Value) -> Vec<String> {
    const NAMES: [&str; 6] = [
        "file_path",
        "filePath",
        "path",
        "notebook_path",
        "target_file",
        "target_notebook",
    ];
    const IN_PATCH: [&str; 4] = [
        "*** Add File: ",
        "*** Update File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    let mut found: Vec<String> = Vec::new();
    let named = NAMES.iter().map(|name| json::text(input, name));
    found.extend(named.filter(|path| !path.is_empty()).map(str::to_owned));
    let texts: Vec<&str> = match input {
        Value::String(text) => vec![text],
        Value::Object(fields) => fields.values().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for line in texts.iter().flat_map(|text| text.lines()) {
        let mut starts = IN_PATCH.iter();
        if let Some(path) = starts.find_map(|start| line.trim_start().strip_prefix(start)) {
            found.push(path.trim().to_owned());
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// A path that an agent wrote, as snapshots name it. Nothing if it is not in the
/// project.
fn place(typed: &str, workspace: &str, folder: &str) -> Option<String> {
    let typed = from_system(typed);
    let full = if is_full(&typed) {
        typed
    } else {
        join(folder, &typed)
    };
    inside(workspace, &full).or_else(|| {
        // One of them can go through a link, such as /tmp on macOS, or have
        // other capitals. The file may not be there yet, or a folder above it.
        let real = |path: &str| {
            let path = std::fs::canonicalize(path).ok()?;
            let path = from_system(path.to_str()?);
            Some(path.trim_start_matches("//?/").to_owned())
        };
        let (mut above, mut rest) = (parent(&full), base_name(&full).to_owned());
        let real_above = loop {
            match real(above) {
                Some(path) => break path,
                None if above.is_empty() => return None,
                None => {
                    rest = join(base_name(above), &rest);
                    above = parent(above);
                }
            }
        };
        inside(&real(workspace)?, &join(&real_above, &rest))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_known_how_a_command_ended() {
        let ended = |agent: &str, event: &str, said: Value| {
            let agent = find(agent).unwrap();
            match told(agent, event, &said) {
                Some(Told::Ended { output, exit }) => (output, Some(exit)),
                Some(Told::Waits { task, output }) => (format!("{task} {output}"), None),
                None => ("nothing".into(), None),
            }
        };
        let after = "posttooluse";
        let failed = "posttoolusefailure";
        // As Claude Code 2.1 and Codex 0.180 send it.
        let response = |more: Value| {
            let mut response = json!({ "stdout": "a\nb", "stderr": "", "interrupted": false });
            crate::json::merge(&mut response, &more);
            json!({ "tool_response": response })
        };
        let is = |text: &str, exit| (text.to_owned(), Some(exit));
        assert_eq!(
            ended("claude", after, response(json!({}))),
            is("a\nb", Exit::Code(0))
        );
        assert_eq!(
            ended(
                "claude",
                after,
                response(json!({ "hiddenRunFailure": "tests" }))
            ),
            is("a\nb", Exit::Bad)
        );
        let waits = json!({ "backgroundTaskId": "b1", "backgroundOutputPath": "/t/b1" });
        assert_eq!(
            ended("claude", after, response(waits)),
            ("b1 /t/b1".into(), None)
        );
        assert_eq!(
            ended("claude", after, response(json!({ "interrupted": true }))),
            is("a\nb", Exit::Stopped)
        );
        let error = |text: &str| json!({ "error": text, "is_interrupt": false });
        assert_eq!(
            ended("claude", failed, error("Exit code 2\nx")),
            is("Exit code 2\nx", Exit::Code(2))
        );
        assert_eq!(
            ended("claude", failed, error("Command timed out after 2m")).1,
            Some(Exit::Stopped)
        );
        let text = json!({ "tool_response": "exit code 3\nx\n" });
        assert_eq!(
            ended("codex", after, text),
            is("exit code 3\nx\n", Exit::Unknown)
        );
        let copilot = |text: &str| json!({ "tool_result": { "result_type": "success", "text_result_for_llm": text } });
        for (text, exit) in [
            ("x\n<exited with exit code 1>", Exit::Code(1)),
            ("x\n<exited with exit code 0>\n", Exit::Code(0)),
            ("it exited with exit code 1", Exit::Unknown),
        ] {
            assert_eq!(ended("copilot", after, copilot(text)), is(text, exit));
        }
        assert_eq!(ended("copilot", failed, error("x")), is("x", Exit::Bad));
    }

    #[test]
    fn the_title_never_holds_the_command() {
        let title = |input: Value| what_ran(&input);
        let ran = |command: &str| title(json!({ "command": command }));
        assert_eq!(ran("TOKEN=abc npm test").as_deref(), Some("Run npm"));
        assert_eq!(ran("/usr/bin/mysql -psecret").as_deref(), Some("Run mysql"));
        assert_eq!(ran("\"$SECRET\" x"), None);
        assert_eq!(ran("echo${KEY}"), None);
        assert_eq!(ran("TOKEN='a hunter2 b' npm test"), None);
        assert_eq!(ran("TOKEN=$(cat secret file) npm test"), None);
        assert_eq!(ran("cd 'a; hunter2 b' && x"), None);
        assert_eq!(ran("cd app && npm test").as_deref(), Some("Run npm"));
        assert_eq!(ran(""), None);
        let input = json!({ "command": "x -p secret", "description": "Run the tests\nmore" });
        assert_eq!(title(input).as_deref(), Some("Run the tests"));
        let input = json!({ "command": ["bash", "-lc", "cargo test"] });
        assert_eq!(title(input).as_deref(), Some("Run cargo"));
    }

    #[test]
    fn the_files_of_an_edit_are_found() {
        let patch = "*** Begin Patch\n*** Update File: a.ts\n*** Move to: b c.ts\n@@\n-x\n+y\n*** Add File: d/e.ts\n+z\n*** End Patch";
        for input in [
            json!({ "command": patch }),
            json!({ "input": patch }),
            patch.into(),
        ] {
            assert_eq!(named_files(&input), ["a.ts", "b c.ts", "d/e.ts"]);
        }
        assert_eq!(
            named_files(&json!({ "file_path": "/w/a", "content": "x" })),
            ["/w/a"]
        );
        assert_eq!(place("/w/a/b", "/w", "/w").as_deref(), Some("a/b"));
        assert_eq!(place("b", "/w", "/w/a").as_deref(), Some("a/b"));
        assert_eq!(place("/etc/passwd", "/w", "/w"), None);
    }
}
