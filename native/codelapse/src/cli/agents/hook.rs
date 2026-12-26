//! What runs before and after every step of an agent. It reads what the agent's
//! program tells, one JSON object, and prints nothing: whatever it printed could
//! end up in the conversation, or be taken for an answer to whether the step may
//! go on. It never stops the agent either. If a snapshot fails, it says so.

use super::{Agent, find, names, project_of};
use crate::cli::call::{Call, Reply, Session, is_top_of_drive};
use crate::engine::steps::{self, NO_ID, Work};
use crate::engine::{Access, Store};
use crate::fs;
use crate::json;
use crate::path::{base_name, from_system, inside, is_full, join, parent};
use crate::util::{hex, random_hex};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::io::Read;

pub fn run(call: &Call) -> Result<Reply> {
    let agent = find(call.arg(0))
        .with_context(|| format!("Unknown agent {:?}. Use one of: {}", call.arg(0), names()))?;
    if let Err(err) = follow(call, agent) {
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

fn follow(call: &Call, agent: &'static Agent) -> Result<()> {
    let mut data = Vec::new();
    std::io::stdin()
        .read_to_end(&mut data)
        .context("Cannot read what the agent said")?;
    let said = json::parse(&String::from_utf8_lossy(&data)).context("What the agent said is")?;
    let agent = really(agent, &said);
    let session = first_text(&said, &["session_id", "conversation_id", "sessionId"]);
    let worker = first_text(&said, &["agent_id"]);
    let turn = first_text(&said, &["prompt_id", "turn_id", "generation_id"]);

    let event = json::text(&said, "hook_event_name").to_lowercase();
    let mut work = None;
    if event.contains("tooluse") {
        if !can_change_files(&plain(json::text(&said, "tool_name"))) {
            return Ok(());
        }
    } else if !matches!(
        &event[..],
        "userpromptsubmit" | "beforesubmitprompt" | "stop" | "subagentstop" | "interrupt"
    ) {
        return Ok(());
    }

    let folders = folders_of(&said, &call.session.folder);
    // An agent can go anywhere on the computer. Only projects that somebody set
    // up get a store.
    let Some(workspace) = folders.iter().find_map(|folder| project_of(folder)) else {
        return Ok(());
    };
    let folder = folders[0].clone();
    let here = Session {
        folder: folder.clone(),
        workspace: workspace.clone(),
        ..call.session.clone()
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
            return Ok(());
        }
        work = Some(named);
    }
    let config = here.config()?;
    let mut store = Store::open(&workspace, &config, Access::Write)?;
    match (&event[..], work) {
        ("pretooluse", Some(work)) => steps::begin(&mut store, &config, work),
        (_, Some(work)) => steps::end(&mut store, &config, &work).map(drop),
        ("stop" | "subagentstop" | "interrupt", None) => {
            steps::end_all(&mut store, &config, session, worker)
        }
        (_, None) => {
            let id = match turn {
                "" => random_hex::<8>(),
                id => id.to_owned(),
            };
            steps::begin_turn(&mut store, &config, session, &id)
        }
    }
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

/// What a command was for, if the agent says so, and else which program it was.
/// The command itself is not kept, because it can hold a password.
fn what_ran(input: &Value) -> Option<String> {
    const MOST: usize = 80;
    let said = json::text(input, "description").trim();
    if !said.is_empty() {
        let line = said.lines().next().unwrap_or_default();
        return Some(line.chars().take(MOST).collect());
    }
    let command = match &input["command"] {
        Value::String(command) => command.as_str(),
        // ["bash", "-lc", "npm test"]
        Value::Array(parts) => parts.last()?.as_str()?,
        _ => return None,
    };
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
