//! Commands that are one word.

use super::requests::run_why;
use crate::cli::api::{run_api, run_batch};
use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::cli::serve::run_serve;
use crate::cli::watch::run_watch;
use crate::engine::Access;
use crate::engine::copies::CopyOf;
use crate::path::{join, shown};
use crate::setup::{self, Note, Place};
use crate::worktree::{Repo, real_path};
use anyhow::{Result, bail};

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
        "Say which agent wrote a line, and what the user asked for. In a terminal it answers in words, and with --json or in a script as JSON",
        run_why,
    )
    .with_words(),
    Command::new(
        "check",
        "<command>",
        "Run the tests in this folder and show their output. If they fail, say what changed since they last passed. Ends with their exit code. --json answers with JSON; --silent prints nothing",
        super::check::run,
    )
    .rest(),
    Command::new(
        "setup",
        "[command]",
        "Save a command that runs in each new worktree and copy, such as \"npm install\"",
        run_setup,
    )
    .options(&[
        Opt::flag("off", "Run nothing from now on"),
        Opt::flag("run", "Run it now, in the folder you are in"),
    ]),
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

/// The command is saved for the user, never in the project: a cloned one could bring a
/// command along that nobody here has read.
fn run_setup(call: &Call) -> Result<Reply> {
    let typed = call.args.first().map(|text| text.trim());
    let (off, run) = (call.has("off"), call.has("run"));
    if [typed.is_some(), off, run].iter().filter(|is| **is).count() > 1 {
        bail!("Give a command, --off or --run, and not several of them");
    }
    if typed == Some("") {
        bail!("The command is empty. To run nothing, use --off");
    }
    let folder = call.workspace();
    let location = &call.config()?.location;
    let store = join(&join(folder, location), "store");
    let of = CopyOf::read(&store);
    let top = of.as_ref().map_or(folder, |of| &of.project);
    let project = setup::project_of(top)?;
    if off || typed.is_some() {
        setup::set_command(&project, typed)?;
    }
    let command = setup::command_of(&project)?;
    let mut reply = Reply::new()
        .with("project", shown(&project))
        .with("command", command.clone());
    if !run {
        return Ok(reply);
    }
    let Some(command) = command else {
        bail!(
            "No setup command is saved for {project}. Save one with: codelapse setup \"npm install\""
        );
    };
    let admin = Repo::find(folder).and_then(|repo| Ok((repo.admin(&repo.top)?, repo.top)));
    let (folder, notes) = match (&of, admin) {
        (Some(_), _) => (real_path(folder)?, store),
        (None, Ok((admin, top))) => (top, admin),
        (None, Err(_)) => bail!("Run this in a worktree or a copy. This is the project itself"),
    };
    let answer = setup::run(
        &Place {
            folder: &folder,
            notes: &notes,
            project: &project,
            port: Note::read(&notes).port,
        },
        &command,
        // Whoever asks for it again may want all of it.
        None,
    )?;
    if answer["ok"] != true {
        reply.fail();
        reply.set("error", setup::warning(&answer));
    }
    reply.set("setup", answer);
    Ok(reply)
}
