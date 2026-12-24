//! Saving a snapshot of the whole workspace.

use crate::fs::{self, join, parent_path, read_text};
use crate::store::{Snapshot, Store, hex};
use crate::scan::{self, Scan};
use crate::{Config, Res, warn};
use std::time::SystemTime;

/// Saves the workspace and completes the record in `snapshot`, which holds
/// what the user said about it.
pub fn create(store: &mut Store, config: &Config, snapshot: Snapshot) -> Res<Snapshot> {
    let scan = scan::scan(store, config, true, &[])?;
    finish(store, config, snapshot, scan, "")
}

/// Saves the workspace and the ignored files in extra, unless the last
/// snapshot already has all of it. Returns the id of the snapshot that does.
/// protect is not removed by the cleanup.
pub fn back_up(store: &mut Store, config: &Config, snapshot: Snapshot, extra: &[String], protect: &str) -> Res<String> {
    let scan = scan::scan(store, config, true, extra)?;
    // The workspace is at the current snapshot, or else follows the newest one.
    let current = &store.current.id;
    let mut full = store.snapshots.iter().rev().filter(|other| !other.is_selective);
    let newest = full.next();
    let last = newest.filter(|other| other.id != *current).and_then(|_| full.find(|other| other.id == *current)).or(newest);
    if let Some(last) = last.filter(|last| last.root == scan.root.hash) {
        let id = last.id.clone();
        store.discard_writer();
        scan.save_manifest(store);
        std::mem::forget(scan);
        return Ok(id);
    }
    Ok(finish(store, config, snapshot, scan, protect)?.id)
}

fn finish(store: &mut Store, config: &Config, mut snapshot: Snapshot, scan: Scan, protect: &str) -> Res<Snapshot> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64);
    snapshot.id = format!("snapshot-{now}-{}", fs::random_hex::<4>());
    snapshot.timestamp = now;
    let last = store.snapshots.iter().map(|other| other.sequence).max().unwrap_or(0);
    snapshot.sequence = last.max(store.current.sequence) + 1;
    if config.add_commit_info {
        (snapshot.git_branch, snapshot.git_commit_hash) = git_head(&store.workspace);
    }
    snapshot.root = scan.root.hash;
    snapshot.root_hex = hex(&snapshot.root);
    snapshot.file_count = scan.file_count;
    snapshot.total_bytes = scan.total_bytes;
    snapshot.skipped = scan.skipped.clone();
    store.finish_writer()?;
    store.save_record(&snapshot)?;
    store.snapshots.push(snapshot.clone());

    // The snapshot is safe from here on, so what follows can only warn.
    if let Err(err) = store.set_current(&snapshot.id, snapshot.sequence) {
        warn(&format!("Warning: {err}"));
    }
    scan.save_manifest(store);
    if let Err(err) = store.prune(config.max_snapshots, &snapshot.id, protect) {
        warn(&format!("Warning: old snapshots were not cleaned up: {err}"));
    }
    // The program ends soon, so taking the tree apart would be wasted time.
    std::mem::forget(scan);
    Ok(snapshot)
}

/// Reads the branch and commit straight from the .git folder, so git does not
/// have to be installed or started.
fn git_head(workspace: &str) -> (String, String) {
    let Some(git_dir) = find_git_dir(workspace) else {
        return Default::default();
    };
    let head = read_text(&join(&git_dir, "HEAD"));
    let Some(name) = head.strip_prefix("ref: ") else {
        return if is_commit(&head) { ("HEAD".into(), head) } else { Default::default() };
    };
    let branch = name.strip_prefix("refs/heads/").unwrap_or(name).to_owned();
    let common = match read_text(&join(&git_dir, "commondir")) {
        text if text.is_empty() => git_dir,
        text => absolute(&git_dir, text),
    };
    let mut commit = read_text(&join(&common, name));
    if !is_commit(&commit) {
        let packed = read_text(&join(&common, "packed-refs"));
        let found = packed.lines().filter_map(|line| line.split_once(' '));
        commit = found
            .filter(|(commit, of)| *of == name && is_commit(commit))
            .map(|(commit, _)| commit.to_owned())
            .next()
            .unwrap_or_default();
    }
    (branch, commit)
}

fn find_git_dir(workspace: &str) -> Option<String> {
    let mut dir = workspace;
    loop {
        let path = join(dir, ".git");
        match fs::stat(&path).map(|stat| stat.kind) {
            Ok(fs::StatKind::Dir) => return Some(path),
            Ok(fs::StatKind::File) => {
                // A linked worktree or submodule names the real folder.
                let text = read_text(&path);
                return Some(absolute(dir, text.strip_prefix("gitdir: ")?.to_owned()));
            }
            _ => {}
        }
        if dir.is_empty() {
            return None;
        }
        dir = parent_path(dir);
    }
}

fn absolute(base: &str, path: String) -> String {
    if path.starts_with('/') { path } else { join(base, &path) }
}

fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}
