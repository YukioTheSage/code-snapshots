//! Snapshots, without anything about how they are asked for or shown.
//!
//! From the bottom up: `objects` keeps content by its hash, `tree` describes
//! folders with it, and `store` adds the records of snapshots and the lock.
//! `scan` reads the workspace, `save` makes a snapshot of that, and `restore`
//! goes the other way.

pub mod absent;
pub mod alerts;
pub mod bring;
pub mod change;
pub mod check;
pub mod cleanup;
pub mod commit;
pub mod compare;
pub mod compare_commit;
pub mod copies;
pub mod find;
pub mod history;
pub mod ignore;
pub mod left_out;
pub mod legacy;
pub mod manifest;
pub mod names;
pub mod objects;
pub mod peers;
pub mod records;
pub mod repair;
pub mod requests;
pub mod restore;
pub mod rule_files;
pub mod save;
pub mod scan;
pub mod search;
pub mod snapshot;
pub mod steps;
pub mod store;
pub mod told;
pub mod tree;
pub mod why;
pub mod zip;

pub use objects::{Hash, NO_HASH};
pub use snapshot::{Skipped, Snapshot};
pub use store::{Access, Store};
pub use tree::{Kind, TreeEntry};

use std::time::Duration;

/// The settings the engine needs.
#[derive(Clone, Debug)]
pub struct Config {
    /// The snapshot folder, inside the workspace.
    pub location: String,
    pub max_snapshots: usize,
    /// 0 for no limit, like the next one.
    pub max_store_bytes: u64,
    pub max_file_bytes: i64,
    pub add_commit_info: bool,
    /// Whether agents hear what others change in copies of the same project.
    pub agent_alerts: bool,
    /// Whether to keep what the user asked an agent for, and its answer.
    pub save_requests: bool,
    /// How long to wait for another command that uses the store.
    pub timeout: Duration,
}

/// How the command line reaches a running VS Code. It holds a key, and is only
/// good for as long as that VS Code runs, so it is never saved.
pub const CONNECTION_FILE: &str = ".vscode/codelapse-connection.json";
