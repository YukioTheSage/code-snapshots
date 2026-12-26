//! Commands that are one word.

use super::requests::run_why;
use crate::cli::api::{run_api, run_batch};
use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::cli::serve::run_serve;
use crate::cli::watch::run_watch;
use crate::engine::Access;
use crate::path::shown;
use anyhow::Result;

pub static COMMANDS: &[Command] = &[
    Command::new(
        "status",
        "",
        "Show the workspace and its snapshots",
        run_status,
    ),
    Command::new(
        "why",
        "<file:line>",
        "Say which agent wrote a line, and what the user asked for",
        run_why,
    ),
    Command::new(
        "api",
        "[method]",
        "Call one method of the API with JSON",
        run_api,
    )
    .options(&[
        Opt::value("data", "json", "What to give the method").short("d"),
        Opt::flag("list", "Show all methods and the data they take"),
    ]),
    Command::new(
        "batch",
        "<file>",
        "Run a list of API calls from a JSON file",
        run_batch,
    ),
    Command::new(
        "serve",
        "",
        "Answer API calls on standard input, one JSON object a line",
        run_serve,
    )
    .options(&[
        Opt::value("workspace", "folder", "Use exactly this folder"),
        Opt::value("settings", "json", "Settings that win over all others"),
    ]),
    Command::new(
        "watch",
        "",
        "Print a line whenever snapshots are added or removed",
        run_watch,
    )
    .options(&[Opt::value(
        "events",
        "events",
        "Only \"snapshots\" at the moment",
    )]),
];

fn run_status(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let current = store
        .snapshot(&store.current().id)
        .map(|snapshot| snapshot.id.clone());
    Ok(Reply::new()
        .with("connected", true)
        .with("mode", "standalone")
        .with("workspace", shown(call.workspace()))
        .with("totalSnapshots", store.snapshots().len())
        .with("currentSnapshot", current))
}
