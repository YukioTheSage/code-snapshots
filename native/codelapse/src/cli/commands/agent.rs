//! Steps of AI agents.

use super::requests::{NAMED, files_of, run_forget, run_requests};
use crate::cli::agents::setup::{install, uninstall};
use crate::cli::agents::{AGENTS, Agent, HOOK_COMMAND, find, hook, names};
use crate::cli::call::{Call, Reply, split_list};
use crate::cli::command::{Command, Opt};
use crate::cli::show;
use crate::engine::steps::{self, OnConflict, Undone};
use crate::engine::{Access, Snapshot, Store, requests};
use crate::json::Object;
use crate::path::is_under;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub static COMMANDS: &[Command] = &[
    Command::new(
        "agent setup",
        "<agents>",
        "Save every step of claude, codex, copilot or cursor in this project",
        run_setup,
    ),
    Command::new(
        "agent remove",
        "<agents>",
        "Stop saving the steps of these agents",
        run_remove,
    ),
    Command::new("agent steps", "", "List the steps of agents", run_steps)
        .alias("ls")
        .options(&[
            Opt::value("limit", "number", "Show at most this many, newest kept")
                .short("l")
                .default("20"),
            Opt::value("session", "id", "Only steps of this session"),
            Opt::value(
                "file",
                "file",
                "Only steps that changed this file or folder",
            ),
        ]),
    Command::new(
        "agent undo",
        "<step>",
        "Undo a step or a request by its ID, or the \"last\" step, and keep all other changes",
        run_undo,
    )
    .options(&[
        Opt::flag(
            "turn",
            "Also undo the other steps for the same message of the user",
        ),
        Opt::flag("dry-run", "Only show what would change"),
        Opt::flag(
            "skip-conflicts",
            "Leave files alone where the step cannot be told from later edits",
        ),
    ]),
    Command::new(
        "agent requests",
        "",
        "List what you asked agents for, their answers and what changed",
        run_requests,
    )
    .options(&[
        Opt::value("limit", "number", "Show at most this many, newest kept")
            .short("l")
            .default("20"),
        Opt::value(
            "file",
            "file",
            "Only requests for which this file or folder changed",
        ),
    ]),
    Command::new(
        "agent forget",
        "<request>",
        "Delete a saved request by its ID, or \"all\" of them, and keep the snapshots",
        run_forget,
    ),
    Command::new(
        "agent hook",
        "<agent>",
        "What the hooks run. It reads JSON, tells agents in copies what others change, and after a failed test what changed since they last passed",
        hook::run,
    ),
];

/// One agent, several with commas between them, or "all".
fn agents(call: &Call) -> Result<Vec<&'static Agent>> {
    if call.arg(0) == "all" {
        return Ok(AGENTS.iter().collect());
    }
    let typed = split_list(call.arg(0));
    let found: Result<Vec<_>> = typed
        .iter()
        .map(|name| {
            find(name).with_context(|| {
                format!(
                    "Unknown agent {name:?}. Use one or more of: {}, or all",
                    names()
                )
            })
        })
        .collect();
    found
}

/// With fewer snapshots than this, the steps of a morning do not fit.
const ENOUGH: usize = 200;

fn run_setup(call: &Call) -> Result<Reply> {
    let agents = agents(call)?;
    check_is_on_path()?;
    let mut results = Vec::new();
    for agent in agents {
        let action = install(call.workspace(), agent)?;
        results.push(json!({
            "agent": agent.name,
            "action": action,
            "file": agent.file,
            "note": agent.note,
        }));
    }
    let mut reply = Reply::new()
        .with("workspace", call.workspace())
        .with("results", results);
    let limit = call.config()?.max_snapshots;
    if limit < ENOUGH {
        reply.set(
            "warning",
            format!(
                "This project keeps {limit} snapshots, and every step can take two. Older steps are soon gone. To keep more: codelapse config set maxSnapshots 1000"
            ),
        );
    }
    Ok(reply)
}

/// The hooks name the program alone, so that they work on every computer and
/// after an update. An older version does not know them.
fn check_is_on_path() -> Result<()> {
    let mut command = if cfg!(windows) {
        // npm makes a .cmd, which only the shell finds.
        let mut shell = std::process::Command::new("cmd");
        shell.args(["/d", "/c", "codelapse"]);
        // It would look in the project first, and run what a stranger put there.
        shell.env("NoDefaultCurrentDirectoryInExePath", "1");
        shell
    } else {
        std::process::Command::new("codelapse")
    };
    let answer = command.args(["agent", "hook", "--help"]).output();
    let is_right = answer.is_ok_and(|answer| {
        String::from_utf8_lossy(&answer.stdout).contains(&format!("Usage: {HOOK_COMMAND}"))
    });
    if !is_right {
        bail!(
            "Nothing was changed. The agent has to find this version of codelapse on the PATH. Install it with: npm install -g codelapse-cli"
        );
    }
    Ok(())
}

fn run_remove(call: &Call) -> Result<Reply> {
    let mut results = Vec::new();
    for agent in agents(call)? {
        let action = uninstall(call.workspace(), agent)?;
        results.push(json!({ "agent": agent.name, "action": action, "file": agent.file }));
    }
    Ok(Reply::new().with("results", results))
}

fn run_steps(call: &Call) -> Result<Reply> {
    const SHOWN: usize = 20;
    let limit = call.number("limit", 1)?.unwrap_or(SHOWN);
    let file = call
        .text("file")
        .map(|typed| call.inside(typed))
        .transpose()?;
    let store = call.open(Access::Read)?;
    let undone = steps::undone(&store);
    let mut shown = Vec::new();
    for snapshot in store.snapshots().iter().rev() {
        let Some(step) = &snapshot.step else { continue };
        let is_other = |session| step.session != session;
        if shown.len() == limit || call.text("session").is_some_and(is_other) {
            continue;
        }
        let files = files_of(&store, snapshot)?;
        if let Some(file) = &file
            && !files.iter().any(|path| is_under(path, file))
        {
            continue;
        }
        let is_undone = undone.contains(&snapshot.id[..]);
        shown.push(describe(&store, snapshot, files, is_undone));
    }
    shown.reverse();
    Ok(Reply::new().with("total", shown.len()).with("steps", shown))
}

fn describe(store: &Store, snapshot: &Snapshot, files: BTreeSet<String>, is_undone: bool) -> Value {
    let step = snapshot.step.clone().unwrap_or_default();
    let request = requests::id_of(&step);
    let mut shown = Object::new();
    let mut add = |name: &str, value: Value| shown.insert(name.into(), value);
    add("id", snapshot.id.as_str().into());
    add("description", snapshot.description.as_str().into());
    add("timestamp", snapshot.timestamp.into());
    add("agent", step.agent.into());
    add("session", step.session.into());
    if !step.turn.is_empty() {
        add("turn", step.turn.into());
    }
    add("tool", step.tool.into());
    if let Some(id) = request {
        add("requestId", id.as_str().into());
        if let Some(request) = requests::load(store, &id) {
            add("request", request.request.into());
        }
    }
    add("fileCount", files.len().into());
    add("files", files.into_iter().take(NAMED).collect());
    if step.overlaps {
        add("overlaps", true.into());
    }
    if !step.undoes.is_empty() {
        add("undoes", step.undoes.into());
    }
    if is_undone {
        add("undone", true.into());
    }
    shown.into()
}

fn run_undo(call: &Call) -> Result<Reply> {
    let for_show = call.has("dry-run");
    let access = if for_show {
        Access::Read
    } else {
        Access::Write
    };
    let mut store = call.open(access)?;
    let found = steps::find(&store, call.arg(0), call.has("turn"))?;
    let on_conflict = if call.has("skip-conflicts") {
        OnConflict::LeaveThem
    } else {
        OnConflict::ChangeNothing
    };
    let done = steps::undo(&mut store, call.config()?, &found, on_conflict, for_show)?;
    let ids: Vec<_> = found.iter().map(|step| step.id.as_str()).collect();
    let mut reply = Reply::new().with("steps", ids);
    let Undone {
        added,
        modified,
        deleted,
        merged,
        conflicts,
        backup_id,
        snapshot,
    } = done;
    let count = added.len() + modified.len() + deleted.len();
    let is_refused = !conflicts.is_empty() && on_conflict == OnConflict::ChangeNothing;
    reply.set(
        "changes",
        json!({ "added": added, "modified": modified, "deleted": deleted }),
    );
    if !merged.is_empty() {
        reply.set("keptLaterEditsIn", merged);
    }
    if !conflicts.is_empty() {
        let show = |conflict: &steps::Conflict| json!({ "path": conflict.path, "reason": conflict.reason });
        reply.set("conflicts", conflicts.iter().map(show).collect::<Value>());
    }
    if let Some(id) = backup_id {
        reply.set("backupSnapshot", id);
    }
    if let Some(snapshot) = &snapshot {
        reply.set("snapshot", show::snapshot(snapshot));
    }
    if is_refused {
        reply.fail();
        reply.set(
            "error",
            "Nothing was changed, because of the files in conflicts. Undo the later steps on them first, or leave them as they are with --skip-conflicts",
        );
    } else if count == 0 {
        reply.set("message", "There is nothing left of this to undo");
    } else if !for_show {
        let files = if count == 1 { "file" } else { "files" };
        reply.set("message", format!("Undone in {count} {files}"));
    }
    Ok(reply.with_cleaned(&store))
}
