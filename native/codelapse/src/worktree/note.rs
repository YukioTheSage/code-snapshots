//! Ports for worktrees. Each has its own, which is noted with what git keeps about it.

use super::Repo;
use crate::aside::names;
use crate::fs;
use crate::path::join;
use crate::setup::{Note, is_free, pick_port};
use serde_json::Value;
use std::collections::HashSet;

/// The ports of all worktrees of this repository, and of the copies of this project.
pub fn ports(repo: &Repo) -> HashSet<u16> {
    let all = join(&repo.common, "worktrees");
    let worktrees = names(&all).into_iter().map(|name| join(&all, &name));
    let list = join(&repo.top, ".snapshots/store/copies");
    let list = fs::read(&list).unwrap_or_default();
    let list: Value = serde_json::from_slice(&list).unwrap_or_default();
    let copies = list["copies"].as_array().into_iter().flatten();
    let copies = copies.filter_map(|copy| copy["path"].as_str());
    let copies = copies.map(|path| join(path, ".snapshots/store"));
    let notes = worktrees.chain(copies);
    notes.filter_map(|dir| Note::read(&dir).port).collect()
}

/// Gives the worktree a port, or the one it had. The caller has the lock of the worktrees.
pub fn give_port(repo: &Repo, path: &str, admin: &str, had: Option<u16>) -> Option<u16> {
    let taken = ports(repo);
    let port = had
        .filter(|port| !taken.contains(port) && is_free(*port))
        .or_else(|| pick_port(path, &taken));
    let note = Note::read(admin);
    Note { port, ..note }.write(admin);
    port
}
