//! Save, restore, compare and manage snapshots.

use crate::cli::call::{Call, Reply, free_space};
use crate::cli::command::{Command, Opt};
use crate::cli::show;
use crate::diff::{as_text, unified};
use crate::engine::compare::{Comparison, changes, compare};
use crate::engine::find::{Filter, find};
use crate::engine::restore::{Preview, preview, restore};
use crate::engine::save::{self, Details};
use crate::engine::snapshot::Current;
use crate::engine::{Access, Snapshot, Store};
use crate::json::{Object, add_content};
use crate::path;
use crate::util::start_threads;
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde_json::json;

const YES: Opt = Opt::flag(
    "yes",
    "Accepted for older scripts; there is no question to skip",
)
.short("y");

pub static COMMANDS: &[Command] = &[
    Command::new(
        "snapshot create",
        "[description]",
        "Create a new snapshot",
        run_create,
    )
    .alias("new")
    .options(&[
        Opt::value("tags", "tags", "Comma-separated tags").short("t"),
        Opt::value("notes", "notes", "Snapshot notes").short("n"),
        Opt::value("task-ref", "ref", "Task reference").short("r"),
        Opt::flag("favorite", "Mark as favorite").short("f"),
        Opt::flag("selective", "Save only the files named with --files").short("s"),
        Opt::value("files", "files", "Comma-separated files or folders"),
        Opt::flag(
            "if-changed",
            "Do nothing when the last snapshot already has all of it",
        ),
    ]),
    Command::new("snapshot list", "", "List all snapshots", run_list)
        .alias("ls")
        .options(&[
            Opt::value("tags", "tags", "Only snapshots with all these tags").short("t"),
            Opt::flag("favorites", "Only favorites").short("f"),
            Opt::value("limit", "number", "Show at most this many, newest kept").short("l"),
            Opt::value(
                "since",
                "date",
                "Only since a date (2026-01-31, today, 1h, 2d, 1w)",
            ),
            Opt::value("until", "date", "Only up to a date"),
            Opt::value(
                "search",
                "text",
                "Only with this in the description, notes or tags",
            ),
            Opt::value(
                "file",
                "file",
                "Only snapshots that hold this file or folder",
            ),
        ]),
    Command::new(
        "snapshot show",
        "<id>",
        "Show a snapshot and its files",
        run_show,
    )
    .options(&[
        Opt::flag(
            "files",
            "Also list what changed since the snapshot before it",
        ),
        Opt::value("content", "file", "Also show one file"),
    ]),
    Command::new(
        "snapshot restore",
        "<id>",
        "Restore a snapshot",
        run_restore,
    )
    .options(&[
        Opt::flag("backup", "Always take a backup snapshot first"),
        Opt::value(
            "files",
            "files",
            "Only these comma-separated files or folders",
        ),
        Opt::flag("dry-run", "Only show what would change"),
        YES,
    ]),
    Command::new("snapshot delete", "<id>", "Delete a snapshot", run_delete)
        .alias("rm")
        .options(&[
            YES,
            Opt::flag(
                "force",
                "Accepted for older scripts; snapshots no longer depend on each other",
            ),
        ]),
    Command::new(
        "snapshot compare",
        "<id1> <id2>",
        "Compare two snapshots",
        run_compare,
    )
    .alias("diff")
    .options(&[Opt::flag("files", "Leave out the line-by-line differences")]),
    Command::new(
        "snapshot navigate",
        "<direction>",
        "Move to the previous or next snapshot, without changing files",
        run_navigate,
    )
    .alias("nav"),
    Command::new(
        "snapshot edit",
        "<id>",
        "Change a snapshot's description, tags or notes",
        run_edit,
    )
    .options(&[
        Opt::value("description", "text", "New description").short("d"),
        Opt::value(
            "tags",
            "tags",
            "Comma-separated tags, replacing the old ones",
        )
        .short("t"),
        Opt::value("notes", "notes", "New notes").short("n"),
        Opt::value("task-ref", "ref", "New task reference").short("r"),
        Opt::flag("favorite", "Mark as favorite").short("f"),
        Opt::flag("no-favorite", "Remove the favorite mark"),
    ]),
];

fn run_create(call: &Call) -> Result<Reply> {
    let text = |name| call.text(name).unwrap_or_default().to_owned();
    let description = Some(call.arg(0)).filter(|typed| !typed.is_empty());
    let details = Details {
        description: description.unwrap_or("CLI snapshot").to_owned(),
        tags: call.list("tags"),
        notes: text("notes"),
        task_reference: text("task-ref"),
        is_favorite: call.has("favorite"),
        is_selective: call.has("selective") || call.has("files"),
        selected_files: call.files()?,
    };
    let config = call.config()?;
    let mut store = call.open(Access::Write)?;
    let snapshot = if call.has("if-changed") {
        save::create_if_changed(&mut store, config, details)?
    } else {
        Some(save::create(&mut store, config, details)?)
    };
    Ok(match snapshot {
        None => Reply::new()
            .with("snapshot", ())
            .with("message", "Nothing changed since the last snapshot"),
        Some(snapshot) => Reply::new()
            .with("snapshot", show::snapshot(&snapshot))
            .with(
                "message",
                format!("Snapshot \"{}\" created successfully", snapshot.description),
            )
            .with_cleaned(&store)
            .with_skipped(&snapshot.skipped),
    })
}

fn run_list(call: &Call) -> Result<Reply> {
    let file = call
        .text("file")
        .map(|typed| call.inside(typed))
        .transpose()?;
    let filter = Filter {
        tags: call.list("tags"),
        favorites: call.has("favorites"),
        since: call.date("since", false)?.unwrap_or(0),
        until: call.date("until", true)?.unwrap_or(i64::MAX),
        search: call.text("search").unwrap_or_default().to_owned(),
        files: file.into_iter().collect(),
        ..Filter::default()
    };
    let limit = call.number("limit", 1)?.unwrap_or(usize::MAX);
    let store = call.open(Access::Read)?;
    let found = find(&store, &filter);
    let newest = &found[found.len().saturating_sub(limit)..];
    Ok(Reply::new()
        .with("snapshots", show::snapshots(newest.iter().copied()))
        .with("total", newest.len()))
}

fn run_show(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let mut reply = Reply::new().with("snapshot", show::whole_snapshot(&store, snapshot)?);
    if call.has("files") {
        reply.set("changes", show::changes(changes(&store, snapshot)?));
    }
    if let Some(typed) = call.text("content") {
        let mut file = Object::new();
        file.insert("filePath".into(), typed.into());
        add_content(
            &mut file,
            "content",
            read_file_in(call, &store, snapshot, typed)?,
        );
        reply.set("fileContent", file);
    }
    Ok(reply)
}

pub fn read_file_in(
    call: &Call,
    store: &Store,
    snapshot: &Snapshot,
    typed: &str,
) -> Result<Vec<u8>> {
    let entry = path::inside(call.workspace(), typed)
        .and_then(|path| store.find_file(&snapshot.root, &path))
        .with_context(|| format!("File {typed} not found in snapshot {}", snapshot.id))?;
    store.objects.get(&entry.hash)
}

fn run_restore(call: &Call) -> Result<Reply> {
    if call.has("dry-run") {
        return run_preview(call);
    }
    let files = files_to_restore(call)?;
    let mut store = call.open(Access::Write)?;
    let target = store.find_snapshot(call.arg(0))?.clone();
    let done = restore(
        &mut store,
        call.config()?,
        &target,
        &files,
        call.has("backup"),
    )?;
    let mut reply = Reply::new()
        .with(
            "message",
            format!("Snapshot {} restored successfully", call.arg(0)),
        )
        .with("restoredFiles", done.files)
        .with("deletedFiles", done.deleted);
    if let Some(id) = done.backup_id {
        reply.set("backupSnapshot", id);
    }
    Ok(reply.with_cleaned(&store).with_skipped(&done.skipped))
}

/// Shows what a restore would change.
pub fn run_preview(call: &Call) -> Result<Reply> {
    let files = files_to_restore(call)?;
    let store = call.open(Access::Read)?;
    let target = store.find_snapshot(call.arg(0))?;
    let Preview {
        added,
        modified,
        deleted,
        skipped,
    } = preview(&store, call.config()?, target, &files)?;
    let changes = Comparison {
        added,
        modified,
        deleted,
        ..Comparison::default()
    };
    Ok(Reply::new()
        .with("changes", show::changes(changes))
        .with_skipped(&skipped))
}

/// No files means all of them, so a list that turned out empty is refused.
fn files_to_restore(call: &Call) -> Result<Vec<String>> {
    let files = call.files()?;
    if files.is_empty() && call.has("files") {
        bail!("No files were named after --files");
    }
    Ok(files)
}

fn run_delete(call: &Call) -> Result<Reply> {
    let mut store = call.open(Access::Write)?;
    let id = store.find_snapshot(call.arg(0))?.id.clone();
    store.delete_record(&id)?;
    free_space(&mut store);
    Ok(Reply::new().with(
        "message",
        format!("Snapshot {} deleted successfully", call.arg(0)),
    ))
}

fn run_compare(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let (a, b) = (
        store.find_snapshot(call.arg(0))?,
        store.find_snapshot(call.arg(1))?,
    );
    let found = compare(&store, a, b)?;
    let mut diffs = Object::new();
    if !call.has("files") {
        start_threads();
        let diff = |path: &String| {
            let old = store.objects.get(&found.from[path].hash)?;
            let new = store.objects.get(&found.to[path].hash)?;
            let diff = match (as_text(&old), as_text(&new)) {
                (Some(old), Some(new)) => unified(path, old, new),
                _ => format!("Binary file {path} differs\n"),
            };
            Ok((path.clone(), diff.into()))
        };
        let made: Result<Vec<_>> = found.modified.par_iter().map(diff).collect();
        diffs.extend(made?);
    }
    let summary = json!({
        "addedFiles": found.added.len(),
        "removedFiles": found.deleted.len(),
        "modifiedFiles": found.modified.len(),
        "identicalFiles": found.identical,
    });
    let comparison = json!({
        "snapshot1": show::snapshot(a),
        "snapshot2": show::snapshot(b),
        "addedFiles": found.added,
        "deletedFiles": found.deleted,
        "modifiedFiles": found.modified,
        "diffs": diffs,
    });
    Ok(Reply::new()
        .with("comparison", comparison)
        .with("summary", summary))
}

fn run_navigate(call: &Call) -> Result<Reply> {
    let direction = call.arg(0);
    if !matches!(direction, "previous" | "next") {
        bail!("Direction must be \"previous\" or \"next\"");
    }
    let mut store = call.open(Access::Write)?;
    let newest = store.snapshots().last().context("No snapshots available")?;
    let at = match store.current().sequence {
        0 => newest.sequence,
        at => at,
    };
    let target = if direction == "previous" {
        store
            .snapshots()
            .iter()
            .rfind(|snapshot| snapshot.sequence < at)
    } else {
        store
            .snapshots()
            .iter()
            .find(|snapshot| snapshot.sequence > at)
    };
    let target = target.with_context(|| format!("No {direction} snapshot available"))?;
    let reply = Reply::new()
        .with("navigation", show::whole_snapshot(&store, target)?)
        .with("message", format!("Navigated to {direction} snapshot"));
    let target = Current::from(target);
    store.set_current(target)?;
    Ok(reply)
}

fn run_edit(call: &Call) -> Result<Reply> {
    let mut store = call.open(Access::Write)?;
    let mut snapshot = store.find_snapshot(call.arg(0))?.clone();
    let texts = [
        ("description", &mut snapshot.description),
        ("notes", &mut snapshot.notes),
        ("task-ref", &mut snapshot.task_reference),
    ];
    for (option, text) in texts {
        if let Some(new) = call.text(option) {
            *text = new.to_owned();
        }
    }
    if call.has("tags") {
        snapshot.tags = call.list("tags");
    }
    if call.has("favorite") || call.has("no-favorite") {
        snapshot.is_favorite = !call.has("no-favorite");
    }
    store.save_record(snapshot.clone())?;
    Ok(Reply::new()
        .with("snapshot", show::snapshot(&snapshot))
        .with(
            "message",
            format!("Snapshot {} updated successfully", snapshot.id),
        ))
}
