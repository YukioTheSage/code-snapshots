//! The workspace and what is open in the editor.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::cli::extension;
use crate::path::shown;
use crate::settings::{self, redact};
use anyhow::Result;
use serde_json::{Value, json};

pub static COMMANDS: &[Command] = &[
    Command::new(
        "workspace info",
        "",
        "Show the workspace folder and its settings",
        run_info,
    ),
    Command::new(
        "workspace state",
        "",
        "Show what is open in the editor (needs VS Code)",
        run_state,
    ),
    Command::new(
        "workspace files",
        "",
        "List open and unsaved files (needs VS Code)",
        run_files,
    )
    .options(&[Opt::flag("changed", "Only unsaved files")]),
];

fn run_info(call: &Call) -> Result<Reply> {
    let settings = settings::load(call.workspace(), &call.session.settings)?;
    let workspace = json!({ "root": shown(call.workspace()), "config": redact(&settings) });
    Ok(Reply::new().with("workspace", workspace))
}

fn ask_state(call: &Call) -> Result<Value> {
    Ok(extension::ask(call.session, "getCurrentState", json!({}))?)
}

fn run_state(call: &Call) -> Result<Reply> {
    Ok(Reply::new().with("state", ask_state(call)?))
}

fn run_files(call: &Call) -> Result<Reply> {
    let state = ask_state(call)?;
    let list = |name| state.get(name).cloned().unwrap_or_else(|| json!([]));
    let shown = if call.has("changed") {
        "changedFiles"
    } else {
        "openFiles"
    };
    let mut files = json!({ "openFiles": list(shown), "changedFiles": list("changedFiles") });
    if let Some(active) = state.get("activeFile") {
        files["activeFile"] = active.clone();
    }
    Ok(Reply::new().with("files", files))
}
