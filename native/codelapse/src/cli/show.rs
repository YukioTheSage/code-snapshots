//! How snapshots and what is in them look as JSON. Scripts rely on these names
//! and their order.

use crate::engine::compare::Comparison;
use crate::engine::{Kind, Skipped, Snapshot, Store, TreeEntry};
use crate::json::{Object, add_content};
use crate::util::start_threads;
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};

pub fn snapshot(snapshot: &Snapshot) -> Object {
    let mut object = Object::new();
    let mut add = |name: &str, value: Value| object.insert(name.into(), value);
    add("id", snapshot.id.as_str().into());
    add("description", snapshot.description.as_str().into());
    add("timestamp", snapshot.timestamp.into());
    for (name, text) in [
        ("gitBranch", &snapshot.git_branch),
        ("gitCommitHash", &snapshot.git_commit_hash),
    ] {
        if !text.is_empty() {
            add(name, text.as_str().into());
        }
    }
    add("tags", snapshot.tags.clone().into());
    for (name, text) in [
        ("notes", &snapshot.notes),
        ("taskReference", &snapshot.task_reference),
    ] {
        if !text.is_empty() {
            add(name, text.as_str().into());
        }
    }
    add("isFavorite", snapshot.is_favorite.into());
    add("isSelective", snapshot.is_selective.into());
    add("selectedFiles", snapshot.selected_files.clone().into());
    object
}

pub fn snapshots<'a>(list: impl IntoIterator<Item = &'a Snapshot>) -> Value {
    list.into_iter()
        .map(|item| Value::Object(snapshot(item)))
        .collect()
}

/// A snapshot with the content of all its files.
pub fn whole_snapshot(store: &Store, shown: &Snapshot) -> Result<Object> {
    start_threads();
    let show = |(path, entry): (String, TreeEntry)| {
        let mut file = Object::new();
        add_content(&mut file, "content", store.objects.get(&entry.hash)?);
        if entry.kind == Kind::Link {
            file.insert("link".into(), true.into());
        }
        Ok((path, file.into()))
    };
    let files = store.flatten(&shown.root)?.into_par_iter().map(show);
    let files: Vec<(String, Value)> = files.collect::<Result<_>>()?;
    let mut object = snapshot(shown);
    object.insert("files".into(), Object::from_iter(files).into());
    add_skipped(&mut object, &shown.skipped);
    Ok(object)
}

pub fn add_skipped(object: &mut Object, skipped: &[Skipped]) {
    if skipped.is_empty() {
        return;
    }
    let show = |item: &Skipped| {
        let mut shown = json!({ "path": item.path, "reason": item.reason });
        if item.kept {
            shown["keptLastVersion"] = true.into();
        }
        shown
    };
    object.insert("skipped".into(), skipped.iter().map(show).collect());
}

pub fn changes(changes: Comparison) -> Value {
    json!({
        "added": changes.added,
        "modified": changes.modified,
        "deleted": changes.deleted,
    })
}
