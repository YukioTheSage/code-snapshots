//! What runs before and after every step of an agent. It reads what the agent's
//! program tells, one JSON object, and mostly prints nothing: whatever it prints can
//! end up in the conversation, or be taken for an answer to whether the step may
//! go on. Only if others work in copies of the same project it says something, see
//! alert. If a snapshot fails, it says so, and the agent goes on.

use super::alert::{Done, Listener, hears, wrote};
use super::edits::edited;
use super::{Agent, find, names, project_of};
use crate::cli::call::{Call, Reply, Session, is_top_of_drive};
use crate::engine::copies::others::{Content, copies_of, project_of as project_of_copy};
use crate::engine::repair::{self, Seen};
use crate::engine::steps::{self, Asked, NO_ID, Work};
use crate::engine::{Access, Config, Store, requests};
use crate::fs;
use crate::json;
use crate::link::Link;
use crate::path::{base_name, from_system, inside, is_full, join, parent};
use crate::secrets::hide;
use crate::util::{hex, random_hex};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::io::Read;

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
    let is_read = event == "posttooluse" && is_read(&tool) && hears(agent);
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
        workspace: &workspace,
        config: &config,
        config_of: &config_of,
        link: link.as_ref(),
    };
    let is_told = config.agent_alerts && hears(agent);
    if is_read {
        let read = named_files(input);
        let read = read
            .iter()
            .filter_map(|path| place(path, &workspace, &folder));
        let done = Done {
            read: read.collect(),
            ..Done::default()
        };
        // Whoever does not hear the news is not worse off than without them.
        let has_file = is_told && !done.read.is_empty();
        return Ok(has_file
            .then(|| listener.note(&done).ok().flatten())
            .flatten());
    }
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
            let full = |path: &str| place(path, &workspace, &folder);
            let read = |path: &str| {
                full(path).map_or(Content::Unread, |path| Content::read(&workspace, &path))
            };
            let edits = edited(&tool, input, &read).into_iter();
            let edits = edits.filter_map(|(path, content)| Some((full(&path)?, content)));
            let edits: Vec<_> = edits.collect();
            // Held before it is a step, as nobody tells how it ended.
            if let Ok(Some(answer)) = listener.hold(&edits) {
                return Ok(Some(answer));
            }
        }
        work = Some(named);
    }
    let mut store = Store::open(&workspace, &config, Access::Write)?;
    match (&event[..], work) {
        ("pretooluse", Some(work)) => {
            if let Some(home) = home {
                let dir = join(&join(&home, &config_of(&home)?.location), "store");
                steps::come_from(&store, &dir, session, worker)?;
            }
            steps::begin(&mut store, &config, work)?;
        }
        (_, Some(work)) => {
            let saved = steps::end(&mut store, &config, &work)?;
            let command = command_in(input).unwrap_or_default().to_owned();
            let during: Vec<String> = if repair::is_test(&command) {
                saved
                    .as_ref()
                    .and_then(|saved| saved.step.as_ref())
                    .map(|step| wrote(&store, &step.before, &step.after))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(path, ..)| path)
                    .collect()
            } else {
                Vec::new()
            };
            let repair = if is_told {
                repair_after_tool(
                    &mut store, &config, agent, &event, &said, &command, session, &during,
                )
                .ok()
                .flatten()
            } else {
                None
            };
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
            steps::end_all(&mut store, &config, session, worker)?;
            let answer = json::text(&said, "last_assistant_message");
            let store_of =
                |folder: &str, config: &Config| join(&join(folder, &config.location), "store");
            let copies = copies_of(&workspace, &config, &config_of).into_iter();
            let copies = copies.filter(|(folder, config)| {
                steps::knows_session(&store_of(folder, config), session)
            });
            for (folder, config) in copies {
                let mut copy = Store::open(&folder, &config, Access::Write)?;
                steps::end_all(&mut copy, &config, session, worker)?;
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
            // Claude Code sends the end of a background command as a prompt of its
            // own. That is not what the user asked, and saving it would make why
            // and the notes of other agents name the wrong task.
            if repair::is_host_message(request) {
                let notice = repair::read_notice(request);
                let repair = if is_told {
                    notice.and_then(|notice| {
                        let started = repair::background_of(&store, session, request);
                        let looks_like_test = started.is_some()
                            || repair::is_test(&notice.command)
                            || notice.command.to_lowercase().contains("test")
                            || repair::output_failed(&notice.output)
                            || !repair::named_tests(&notice.output).is_empty();
                        if !looks_like_test {
                            return None;
                        }
                        // The notice quotes the description, not the command. The
                        // start of the background run knows whether something followed it.
                        let follows = started.as_ref().is_some_and(|(follows, _)| *follows);
                        let command = if follows {
                            "npm test | cat"
                        } else if repair::is_test(&notice.command) {
                            notice.command.as_str()
                        } else {
                            "npm test"
                        };
                        let output_missing = notice.output.trim().is_empty()
                            || notice.output.contains("<task-notification");
                        let failed = notice.failed.unwrap_or(false);
                        let outcome = if output_missing && !failed {
                            // Exit code 0 with no output is not a pass.
                            repair::Outcome::Unclear
                        } else if output_missing && failed {
                            repair::Outcome::Fail
                        } else {
                            repair::judge(command, &notice.output, failed, None)
                        };
                        let during = started
                            .as_ref()
                            .and_then(|(_, snapshot)| {
                                repair::changed_since(&mut store, &config, snapshot).ok()
                            })
                            .unwrap_or_default();
                        let seen = Seen {
                            output: &notice.output,
                            session,
                            during: &during,
                        };
                        repair::after_run(
                            &mut store,
                            &config,
                            command,
                            &notice.output,
                            outcome,
                            &seen,
                        )
                        .ok()
                        .flatten()
                    })
                } else {
                    None
                };
                drop(store);
                return Ok(repair.map(|text| listener.answer_text(&text)));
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
            steps::begin_turn(&mut store, &config, session, asked)?;
        }
    }
    Ok(None)
}

/// After a test command: remember a pass, or say what changed since the last one.
fn repair_after_tool(
    store: &mut Store,
    config: &Config,
    agent: &Agent,
    event: &str,
    said: &Value,
    command: &str,
    session: &str,
    during: &[String],
) -> Result<Option<String>> {
    if !hears(agent) || !repair::is_test(command) {
        return Ok(None);
    }
    let output = tool_output(said);
    let background = said["tool_input"]["run_in_background"] == true
        || said["tool_input"]["runInBackground"] == true;
    if repair::is_background_start(background, &output) {
        repair::note_background(store, config, session, command, &output)?;
        return Ok(None);
    }
    let failed = event == "posttoolusefailure";
    // Copilot can report PostToolUse with resultType success after a nonzero
    // exit. Codex does not say whether the command failed. Claude Code's
    // PostToolUse is a success: a direct test command with no failure in the
    // output is a pass, even without a result line.
    let outcome = if failed && !repair::follows(command) {
        repair::Outcome::Fail
    } else {
        repair::judge(command, &output, failed, None)
    };
    let outcome = if agent.name == "claude"
        && event == "posttooluse"
        && !repair::follows(command)
        && !repair::output_failed(&output)
        && outcome == repair::Outcome::Unclear
    {
        repair::Outcome::Pass
    } else {
        outcome
    };
    let seen = Seen {
        output: &output,
        session,
        during,
    };
    repair::after_run(store, config, command, &output, outcome, &seen)
}

fn tool_output(said: &Value) -> String {
    let mut parts = Vec::new();
    for name in ["error", "tool_response", "stderr", "stdout"] {
        let text = json::text(said, name);
        if !text.is_empty() {
            parts.push(text.to_owned());
        }
    }
    match &said["tool_response"] {
        Value::String(text) if !text.is_empty() && !parts.iter().any(|had| had == text) => {
            parts.push(text.clone());
        }
        Value::Object(_) | Value::Array(_) => parts.push(said["tool_response"].to_string()),
        _ => {}
    }
    if let Some(text) = said["tool_result"]["text_result_for_llm"].as_str() {
        parts.push(text.to_owned());
    }
    if let Some(text) = said["toolResult"]["textResultForLlm"].as_str() {
        parts.push(text.to_owned());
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

/// Cursor and Copilot also run the hooks of Claude Code. Only Cursor names its
/// version, and only Copilot adds the time.
fn really(agent: &'static Agent, said: &Value) -> &'static Agent {
    let name = match agent.name {
        "claude" if said.get("cursor_version").is_some() => "cursor",
        "claude" if said.get("timestamp").is_some() => "copilot",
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
        // Cursor writes "/c:/project" on Windows.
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
