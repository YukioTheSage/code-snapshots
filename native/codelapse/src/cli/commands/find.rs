//! Search that this program does itself, without VS Code.

use crate::cli::call::{Call, Reply};
use crate::engine::search::{
    Found, Search, language, list_without_vector, prepare, save_vectors, search,
};
use crate::engine::{Access, Snapshot, Store};
use anyhow::{Context, Result, bail};
use base64::prelude::{BASE64_STANDARD, Engine};
use serde_json::{Value, json};
use std::cmp::Reverse;

const DEFAULT_LIMIT: usize = 20;

pub fn run_find(call: &Call) -> Result<Reply> {
    if call.arg(0).trim().is_empty() {
        bail!("Type what to search for.");
    }
    let least: f32 = match call.text("threshold") {
        None => 0.0,
        Some(text) => text
            .parse()
            .ok()
            .filter(|least| (0.0..=1.0).contains(least))
            .with_context(|| format!("Invalid threshold {text:?}. Use a number from 0 to 1."))?,
    };
    let vector = match (call.text("model"), call.text("vector")) {
        (Some(model), Some(vector)) => Some((model.to_owned(), read_vector(vector)?)),
        _ => None,
    };
    let store = call.open(Access::Read)?;
    let snapshots = asked_snapshots(&store, call)?;
    let asked = Search {
        text: call.arg(0),
        languages: call.list("languages"),
        limit: call.number("limit", 1)?.unwrap_or(DEFAULT_LIMIT),
        least,
        vector,
    };
    let answer = search(&store, &snapshots, &asked)?;
    let results: Vec<Value> = answer
        .found
        .into_iter()
        .map(|found| describe(snapshots[found.snapshot], found))
        .collect();
    Ok(Reply::new()
        .with("query", call.arg(0))
        .with("total", results.len())
        .with("results", results)
        .with(
            "metadata",
            json!({
                "snapshotsSearched": snapshots.len(),
                "piecesSearched": answer.pieces,
                "byMeaning": answer.by_meaning,
                "languages": answer.languages,
            }),
        ))
}

/// Newest first.
fn asked_snapshots<'a>(store: &'a Store, call: &Call) -> Result<Vec<&'a Snapshot>> {
    let ids = call.list("snapshots");
    if ids.is_empty() {
        return Ok(store.snapshots().iter().rev().collect());
    }
    let mut found = ids
        .iter()
        .map(|id| store.find_snapshot(id))
        .collect::<Result<Vec<_>>>()?;
    found.sort_by_key(|snapshot| Reverse(snapshot.sequence));
    found.dedup_by_key(|snapshot| snapshot.sequence);
    Ok(found)
}

fn describe(snapshot: &Snapshot, found: Found) -> Value {
    json!({
        "snapshotId": snapshot.id,
        "snapshotDescription": snapshot.description,
        "timestamp": snapshot.timestamp,
        "filePath": found.path,
        "language": language(&found.path),
        "startLine": found.start + 1,
        "endLine": found.end,
        "score": (f64::from(found.score) * 1000.0).round() / 1000.0,
        "matchedWords": found.words,
        "isGone": found.is_gone,
        "content": found.text,
    })
}

/// Makes the index now, so that the first search does not have to.
pub fn run_prepare(call: &Call) -> Result<Reply> {
    let store = call.open(Access::Read)?;
    let snapshots = asked_snapshots(&store, call)?;
    let added = prepare(&store, &snapshots)?;
    Ok(Reply::new()
        .with("snapshotsIndexed", snapshots.len())
        .with("filesAdded", added.contents)
        .with("piecesAdded", added.pieces))
}

/// The pieces that an AI model has not seen yet.
pub fn run_unread(call: &Call) -> Result<Reply> {
    const MOST: usize = 100;
    let store = call.open(Access::Read)?;
    let snapshots = asked_snapshots(&store, call)?;
    let limit = call.number("limit", 0)?.unwrap_or(MOST);
    let unread = list_without_vector(&store, &snapshots, call.arg(0), limit)?;
    let pieces: Vec<Value> = unread
        .first
        .into_iter()
        .map(|piece| json!({ "key": piece.key, "path": piece.path, "text": piece.text }))
        .collect();
    Ok(Reply::new()
        .with("total", unread.total)
        .with("known", unread.known)
        .with("pieces", pieces))
}

pub fn run_save_vectors(call: &Call) -> Result<Reply> {
    let keys = call.list("keys");
    let vectors = call.list("vectors");
    if keys.len() != vectors.len() {
        bail!("There must be one vector for each key");
    }
    let mut new = Vec::with_capacity(keys.len());
    for (key, vector) in keys.iter().zip(&vectors) {
        let number = u128::from_str_radix(key, 16)
            .ok()
            .filter(|_| key.len() == 32);
        let number = number.with_context(|| format!("{key:?} is no key of a piece"))?;
        new.push((number.to_be_bytes(), read_vector(vector)?));
    }
    let store = call.open(Access::Read)?;
    save_vectors(&store, call.arg(0), &new)?;
    Ok(Reply::new().with("saved", new.len()))
}

/// Numbers of 4 bytes, the lowest first, as base64.
fn read_vector(text: &str) -> Result<Vec<f32>> {
    let data = BASE64_STANDARD.decode(text).unwrap_or_default();
    let (numbers, rest) = data.as_chunks();
    if numbers.is_empty() || !rest.is_empty() {
        bail!("A vector must be numbers of 4 bytes, as base64");
    }
    Ok(numbers
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect())
}
