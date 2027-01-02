//! Find snapshots and edit their details.

use crate::cli::call::{Call, Reply, split_list};
use crate::cli::command::{Command, Opt};
use crate::cli::show;
use crate::dates;
use crate::engine::find::{Filter, find};
use crate::engine::{Access, Snapshot};
use crate::json::Object;
use anyhow::Result;

const PAGE: &[Opt] = &[
    Opt::value("limit", "number", "Show at most this many").short("l"),
    Opt::value("offset", "number", "Leave out this many first"),
];

pub static COMMANDS: &[Command] = &[
    Command::new("filter favorites", "", "Show the favorites", run_favorites)
        .alias("fav")
        .options(PAGE),
    Command::new(
        "filter tags",
        "<tags>",
        "Show snapshots with all these comma-separated tags",
        run_tags,
    )
    .options(PAGE),
    Command::new(
        "filter date",
        "<range>",
        "Show snapshots since a date, or in a range such as 2026-01-01..2026-02-01",
        run_date,
    )
    .options(PAGE),
    Command::new(
        "filter file",
        "<file-path>",
        "Show snapshots that hold a file or folder",
        run_file,
    )
    .options(PAGE),
    Command::new(
        "filter favorite",
        "<snapshot-id>",
        "Mark a snapshot as favorite, or remove the mark",
        run_favorite,
    ),
    Command::new(
        "filter edit-tags",
        "<snapshot-id> <tags>",
        "Replace a snapshot's tags",
        run_edit_tags,
    ),
    Command::new(
        "filter edit-notes",
        "<snapshot-id> <notes>",
        "Replace a snapshot's notes",
        run_edit_notes,
    ),
    Command::new(
        "filter edit-task",
        "<snapshot-id> <task-ref>",
        "Replace a snapshot's task reference",
        run_edit_task,
    ),
];

// ---- Finding ----

/// Adds one page of what matches, oldest first as in "snapshot list".
fn add_matching(call: &Call, reply: Reply, filter: &Filter) -> Result<Reply> {
    let limit = call.number("limit", 1)?.unwrap_or(usize::MAX);
    let offset = call.number("offset", 0)?.unwrap_or(0);
    let store = call.open(Access::Read)?;
    let found = find(&store, filter);
    let page: Vec<_> = found.iter().copied().skip(offset).take(limit).collect();
    // The API counts what matches, the command what it shows.
    let count = if call.from_api {
        found.len()
    } else {
        page.len()
    };
    Ok(reply
        .with("snapshots", show::snapshots(page))
        .with("totalCount", store.snapshots().len())
        .with("filteredCount", count))
}

fn run_favorites(call: &Call) -> Result<Reply> {
    let filter = Filter {
        favorites: true,
        ..Filter::default()
    };
    add_matching(call, Reply::new(), &filter)
}

fn run_tags(call: &Call) -> Result<Reply> {
    let tags = split_list(call.arg(0));
    let reply = Reply::new().with("filterTags", tags.clone());
    let filter = Filter {
        tags,
        ..Filter::default()
    };
    add_matching(call, reply, &filter)
}

fn run_date(call: &Call) -> Result<Reply> {
    let (from, to) = call.arg(0).split_once("..").unwrap_or((call.arg(0), ""));
    let mut filter = Filter::default();
    let mut range = Object::new();
    if !from.is_empty() {
        filter.since = dates::parse(from, false)?;
        range.insert("from".into(), dates::iso(filter.since).into());
    }
    if !to.is_empty() {
        filter.until = dates::parse(to, true)?;
        range.insert("to".into(), dates::iso(filter.until).into());
    }
    add_matching(call, Reply::new().with("dateRange", range), &filter)
}

fn run_file(call: &Call) -> Result<Reply> {
    let filter = Filter {
        files: vec![call.inside(call.arg(0))?],
        ..Filter::default()
    };
    add_matching(
        call,
        Reply::new().with("filePath", call.named(call.arg(0))),
        &filter,
    )
}

/// Any mix of conditions, given through the API.
pub fn run_filter(call: &Call) -> Result<Reply> {
    let text = |name| call.text(name).unwrap_or_default().to_owned();
    let filter = Filter {
        tags: call.list("tags"),
        favorites: call.has("favorites"),
        since: call.date("since", false)?.unwrap_or(0),
        until: call.date("until", true)?.unwrap_or(i64::MAX),
        search: text("search"),
        files: call.files()?,
        branch: text("branch"),
    };
    add_matching(call, Reply::new(), &filter)
}

// ---- Editing ----

/// Changes one detail. change adds it to the answer and returns the message.
fn edit(
    call: &Call,
    change: impl FnOnce(&mut Snapshot, &mut Reply) -> &'static str,
) -> Result<Reply> {
    let mut store = call.open(Access::Write)?;
    let mut snapshot = store.find_snapshot(call.arg(0))?.clone();
    let mut reply = Reply::new().with("snapshotId", call.arg(0));
    let message = change(&mut snapshot, &mut reply);
    store.save_record(snapshot)?;
    Ok(reply.with("message", message))
}

fn run_favorite(call: &Call) -> Result<Reply> {
    edit(call, |snapshot, reply| {
        snapshot.is_favorite = if call.has("favorite") || call.has("no-favorite") {
            call.has("favorite")
        } else {
            !snapshot.is_favorite
        };
        reply.set("isFavorite", snapshot.is_favorite);
        if snapshot.is_favorite {
            "Snapshot added to favorites"
        } else {
            "Snapshot removed from favorites"
        }
    })
}

fn run_edit_tags(call: &Call) -> Result<Reply> {
    edit(call, |snapshot, reply| {
        // The API gives them as an option, because they are a list there.
        snapshot.tags = if call.has("tags") {
            call.list("tags")
        } else {
            split_list(call.arg(1))
        };
        reply.set("tags", snapshot.tags.clone());
        "Snapshot tags updated successfully"
    })
}

fn run_edit_notes(call: &Call) -> Result<Reply> {
    edit(call, |snapshot, reply| {
        snapshot.notes = call.arg(1).to_owned();
        reply.set("notes", call.arg(1));
        "Snapshot notes updated successfully"
    })
}

fn run_edit_task(call: &Call) -> Result<Reply> {
    edit(call, |snapshot, reply| {
        snapshot.task_reference = call.arg(1).to_owned();
        reply.set("taskReference", call.arg(1));
        "Snapshot task reference updated successfully"
    })
}
