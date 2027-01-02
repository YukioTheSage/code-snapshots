//! Look at, compare, restore and export single files.

use super::snapshots::read_file_in;
use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::cli::output::Output;
use crate::dates;
use crate::diff::{Edit, LineDiff, as_text};
use crate::engine::compare::changes;
use crate::engine::history::{LineCounts, Status, count_lines, version_in, versions};
use crate::engine::{Access, Kind, NO_HASH, TreeEntry};
use crate::fs::{self, Mode, Sync};
use crate::json::{self, Object, add_content};
use crate::path::shown;
use crate::util::now_ms;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;

const OLD_OPTION: &str = "Accepted for older scripts";

pub static COMMANDS: &[Command] = &[
    Command::new(
        "files list",
        "<snapshotId>",
        "List the files in a snapshot",
        run_list,
    )
    .options(&[
        Opt::flag(
            "changed-only",
            "Only files that changed since the snapshot before it",
        ),
        Opt::flag("content", "Also show what is in them"),
        Opt::value("pattern", "text", "Only files with this in their path"),
        Opt::value("sort-by", "field", "path, size or modified"),
        Opt::value("sort-order", "order", "asc or desc"),
    ]),
    Command::new(
        "files show",
        "<snapshotId> <filePath>",
        "Show one file from a snapshot",
        run_show,
    )
    .options(&[
        Opt::flag("no-content", "Leave out what is in it"),
        Opt::flag("no-metadata", OLD_OPTION),
        Opt::flag("no-syntax", OLD_OPTION),
        Opt::flag("no-line-numbers", OLD_OPTION),
        Opt::value("context", "lines", OLD_OPTION),
    ]),
    Command::new(
        "files compare",
        "<id1> <id2> <filePath>",
        "Compare one file in two snapshots",
        run_compare,
    )
    .options(&[
        Opt::value(
            "context",
            "lines",
            "Unchanged lines to show around a change (default 3)",
        )
        .short("c"),
        Opt::flag(
            "ignore-whitespace",
            "Lines that differ only in spaces are the same",
        ),
        Opt::flag("side-by-side", OLD_OPTION),
    ]),
    Command::new(
        "files restore",
        "<snapshotId> <filePath>",
        "Restore one file",
        run_restore,
    )
    .options(&[
        Opt::value("to", "path", "Write it here instead"),
        Opt::flag(
            "no-backup",
            "Do not keep a copy of the file that is replaced",
        ),
        Opt::flag(
            "force",
            "Accepted for older scripts; there is no question to skip",
        )
        .short("f"),
    ]),
    Command::new(
        "files history",
        "<filePath>",
        "Show what happened to a file in each snapshot",
        run_history,
    )
    .options(&[
        Opt::value("limit", "number", "Show at most this many (default 50)").short("l"),
        Opt::value(
            "since",
            "date",
            "Only since a date (2026-01-31, today, 1h, 2d, 1w)",
        ),
        Opt::flag("content", "Also show what was in it"),
        Opt::value("sort-order", "order", "asc or desc (default)"),
    ]),
    Command::new(
        "files export",
        "<snapshotId> <filePath> <outputPath>",
        "Write one file from a snapshot somewhere in the workspace",
        run_export,
    )
    .options(&[
        Opt::value("format", "format", "original or json"),
        Opt::flag("metadata", "With json: also its size, date and state"),
    ]),
];

/// Whether --sort-order asks for the last one first.
fn sorts_down(call: &Call, default: &str) -> Result<bool> {
    match call.text("sort-order").unwrap_or(default) {
        "asc" => Ok(false),
        "desc" => Ok(true),
        other => bail!("Unknown sort order {other:?}. Use asc or desc."),
    }
}

fn describe(path: &str, size: i64, modified: i64, status: Status) -> Object {
    let mut file = Object::new();
    file.insert("path".into(), path.into());
    file.insert("size".into(), size.into());
    file.insert("modified".into(), modified.into());
    file.insert("status".into(), status.text().into());
    file
}

fn add_counts(file: &mut Object, counts: Option<LineCounts>) {
    if let Some(counts) = counts {
        file.insert("linesAdded".into(), counts.added.into());
        file.insert("linesRemoved".into(), counts.removed.into());
    }
}

fn run_list(call: &Call) -> Result<Reply> {
    let sort_by = call.text("sort-by").unwrap_or("path");
    if !matches!(sort_by, "path" | "size" | "modified") {
        bail!("Cannot sort by {sort_by:?}. Use path, size or modified.");
    }
    let down = sorts_down(call, "asc")?;
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let changes = changes(&store, snapshot)?;

    let added = changes.added.iter().map(|path| (path, Status::Added));
    let modified = changes.modified.iter().map(|path| (path, Status::Modified));
    let states: HashMap<_, _> = added.chain(modified).collect();
    let state = |path| states.get(path).copied().unwrap_or(Status::Unchanged);
    let gone = TreeEntry::default();
    let here = changes
        .to
        .iter()
        .map(|(path, entry)| (path, state(path), entry));
    let deleted = changes
        .deleted
        .iter()
        .map(|path| (path, Status::Deleted, &gone));

    let pattern = call.text("pattern").unwrap_or_default();
    let mut listed: Vec<_> = here
        .chain(deleted)
        .filter(|(path, status, _)| {
            path.contains(pattern) && (*status != Status::Unchanged || !call.has("changed-only"))
        })
        .collect();
    listed.sort_unstable_by_key(|(path, ..)| *path);
    if sort_by == "size" {
        listed.sort_by_key(|(.., entry)| entry.size);
    }
    if down {
        listed.reverse();
    }

    let modified = listed.iter().map(|(path, status, entry)| {
        (*status == Status::Modified).then(|| (changes.from[*path].hash, entry.hash))
    });
    let counts = count_lines(&store, modified.collect());
    let mut files = Vec::with_capacity(listed.len());
    for ((path, status, entry), counts) in listed.into_iter().zip(counts) {
        let mut file = describe(path, entry.size, snapshot.timestamp, status);
        add_counts(&mut file, counts);
        if call.has("content") && entry.hash != NO_HASH {
            add_content(&mut file, "content", store.objects.get(&entry.hash)?);
        }
        files.push(Value::Object(file));
    }
    Ok(Reply::new()
        .with("snapshotId", call.arg(0))
        .with("files", files)
        .with("totalFiles", changes.to.len())
        .with("changedFiles", states.len() + changes.deleted.len()))
}

fn run_show(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let data = read_file_in(call, &store, snapshot, call.arg(1))?;
    let path = call.inside(call.arg(1))?;
    let status =
        version_in(&store, snapshot, &path).map_or(Status::Unchanged, |version| version.status);
    let mut reply = Reply::new()
        .with("snapshotId", call.arg(0))
        .with("filePath", call.named(call.arg(1)))
        .with(
            "file",
            describe(&path, data.len() as i64, snapshot.timestamp, status),
        );
    if call.has("no-content") {
        reply.set("content", "");
    } else {
        add_content(&mut reply.fields, "content", data);
    }
    Ok(reply)
}

fn run_compare(call: &Call) -> Result<Reply> {
    let around = call.number("context", 0)?.unwrap_or(3);
    let path = call.inside(call.arg(2))?;
    let store = call.open(Access::Read)?;
    let read = |typed: &str| {
        let snapshot = store.find_snapshot(typed)?;
        let Some(entry) = store.find_file(&snapshot.root, &path) else {
            return Ok((NO_HASH, Vec::new()));
        };
        store
            .objects
            .get(&entry.hash)
            .map(|data| (entry.hash, data))
    };
    let (old_hash, old) = read(call.arg(0))?;
    let (new_hash, new) = read(call.arg(1))?;
    if old_hash == NO_HASH && new_hash == NO_HASH {
        bail!("File {path} is in neither snapshot");
    }

    let reply = Reply::new()
        .with("snapshotId1", call.arg(0))
        .with("snapshotId2", call.arg(1))
        .with("filePath", call.named(call.arg(2)))
        .with("identical", old_hash == new_hash);
    let (Some(old), Some(new)) = (as_text(&old), as_text(&new)) else {
        return Ok(reply
            .with("binary", true)
            .with("differences", json!([]))
            .with("summary", json!({})));
    };
    let diff = LineDiff::new(old, new, call.has("ignore-whitespace"));
    let summary = json!({
        "linesAdded": diff.count(Edit::Insert),
        "linesRemoved": diff.count(Edit::Delete),
        "linesUnchanged": diff.count(Edit::Same),
    });
    Ok(reply
        .with("differences", differences(&diff, around))
        .with("summary", summary))
}

fn differences(diff: &LineDiff, around: usize) -> Vec<Value> {
    let mut shown = Vec::new();
    for hunk in diff.hunks(around) {
        let (old_start, new_start) = hunk.starts();
        shown.push(json!({
            "type": "header",
            "content": hunk.header(),
            "oldStart": old_start,
            "oldLength": hunk.old.len(),
            "newStart": new_start,
            "newLength": hunk.new.len(),
        }));
        diff.lines(&hunk, |edit, text, _| {
            let kind = match edit {
                Edit::Same => "context",
                Edit::Delete => "delete",
                Edit::Insert => "insert",
            };
            shown.push(json!({ "type": kind, "content": text }));
        });
    }
    shown
}

fn run_restore(call: &Call) -> Result<Reply> {
    let target = call.text("to").unwrap_or(call.arg(1));
    let output = Output::new(call, call.config()?, target)?;
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let path = call.inside(call.arg(1))?;
    let entry = store
        .find_file(&snapshot.root, &path)
        .with_context(|| format!("File {path} not found in snapshot {}", snapshot.id))?;
    if entry.kind == Kind::Link {
        bail!(
            "{path} is a link. Use \"snapshot restore {} --files {}\".",
            snapshot.id,
            call.arg(1)
        );
    }
    let data = store.objects.get(&entry.hash)?;

    let mut reply = Reply::new()
        .with("snapshotId", call.arg(0))
        .with("filePath", call.named(call.arg(1)))
        .with("targetPath", call.named(target));
    if let Some(stat) = output.replaces {
        let old = fs::read(&output.path);
        if old.as_ref() == Ok(&data) {
            return Ok(reply.with("message", "The file is already like this"));
        }
        if !call.has("no-backup") {
            let old = old.with_context(|| format!("Cannot keep a copy of {}", output.path))?;
            let date = dates::iso(now_ms()).replace([':', '.'], "-");
            let backup = format!("{}.backup-{date}", output.path);
            fs::create(&backup, &old, Mode::Exact(stat.mode), Sync::Full)
                .with_context(|| format!("Cannot keep a copy in {backup}"))?;
            reply.set("backupPath", shown(&backup));
        }
    }
    let mode = if entry.kind == Kind::Exec {
        Mode::Program
    } else {
        Mode::File
    };
    output.write(&data, mode)?;
    Ok(reply.with("message", "File restored successfully"))
}

fn run_history(call: &Call) -> Result<Reply> {
    let path = call.inside(call.arg(0))?;
    let since = call.date("since", false)?.unwrap_or(0);
    let limit = call.number("limit", 1)?.unwrap_or(50);
    let down = sorts_down(call, "desc")?;
    let store = call.open(Access::Read)?;
    let mut found = versions(&store, &path);
    found.retain(|(snapshot, _)| snapshot.timestamp >= since);
    if down {
        found.reverse();
    }
    let total = found.len();
    found.truncate(limit);
    let counts = count_lines(
        &store,
        found.iter().map(|(_, version)| version.change()).collect(),
    );

    let mut history = Vec::with_capacity(found.len());
    for ((snapshot, version), counts) in found.into_iter().zip(counts) {
        let is_deleted = version.status == Status::Deleted;
        let mut file = Object::new();
        file.insert("status".into(), version.status.text().into());
        file.insert("deleted".into(), is_deleted.into());
        file.insert(
            "modified".into(),
            (version.status == Status::Modified).into(),
        );
        file.insert("hasContent".into(), (!is_deleted).into());
        file.insert(
            "size".into(),
            version.file.as_ref().map_or(0, |file| file.size).into(),
        );
        add_counts(&mut file, counts);
        let snapshot = json!({
            "id": snapshot.id,
            "timestamp": snapshot.timestamp,
            "description": snapshot.description,
            "tags": snapshot.tags,
        });
        let mut shown = Object::new();
        shown.insert("snapshot".into(), snapshot);
        shown.insert("file".into(), file.into());
        if let Some(file) = version.file.filter(|_| call.has("content")) {
            add_content(&mut shown, "content", store.objects.get(&file.hash)?);
        }
        history.push(Value::Object(shown));
    }
    Ok(Reply::new()
        .with("filePath", path.as_str())
        .with("history", history)
        .with("totalVersions", total))
}

fn run_export(call: &Call) -> Result<Reply> {
    let format = call.format(["original", "json"])?;
    let output = Output::new(call, call.config()?, call.arg(2))?;
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let mut data = read_file_in(call, &store, snapshot, call.arg(1))?;
    if format == "json" {
        let path = call.inside(call.arg(1))?;
        let size = data.len();
        let mut file = Object::new();
        file.insert("snapshotId".into(), snapshot.id.as_str().into());
        file.insert("filePath".into(), path.as_str().into());
        add_content(&mut file, "content", data);
        if call.has("metadata") {
            let status = version_in(&store, snapshot, &path)
                .map_or(Status::Unchanged, |version| version.status);
            let metadata = json!({
                "size": size,
                "timestamp": snapshot.timestamp,
                "status": status.text(),
            });
            file.insert("metadata".into(), metadata);
        }
        data = json::pretty(&file.into());
    }
    output.write(&data, Mode::File)?;
    Ok(Reply::new()
        .with("snapshotId", call.arg(0))
        .with("filePath", call.named(call.arg(1)))
        .with("outputPath", shown(&output.path))
        .with("format", format)
        .with("message", "File exported successfully"))
}
