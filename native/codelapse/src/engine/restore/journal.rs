//! The list of changes a restore makes, as it is in restore.journal while the
//! restore is under way. With it and the store everything can be put back.

use crate::engine::snapshot::{Current, as_hex};
use crate::engine::store::JOURNAL;
use crate::engine::{Hash, Kind, NO_HASH, Store};
use crate::fs::{self, Mode, Stat};
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Journal {
    pub target: String,
    pub previous: Current,
    pub deletes: Vec<Change>,
    pub writes: Vec<Change>,
    pub created: Vec<NewFolder>,
    /// Other folders that did not exist before, deepest last.
    pub folders: Vec<String>,
    /// Set when the changes are to become a git commit: the commit before it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Change {
    pub path: String,
    pub before: FileState,
    pub after: FileState,
    /// The file as it was when the change was planned.
    #[serde(skip)]
    pub stat: Stat,
    /// The old content is known to be in a snapshot.
    #[serde(skip)]
    pub saved: bool,
    /// An edit after the file was read is sure to show in its state.
    #[serde(skip)]
    pub settled: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
#[serde(default)]
pub struct FileState {
    pub kind: Kind,
    #[serde(with = "optional_hex", skip_serializing_if = "is_no_hash")]
    pub hash: Hash,
    #[serde(skip_serializing_if = "is_zero")]
    pub mode: u32,
}

/// A folder that is missing as a whole is one entry, however much is in it.
#[derive(Serialize, Deserialize)]
pub struct NewFolder {
    pub path: String,
    #[serde(with = "as_hex")]
    pub hash: Hash,
}

fn is_zero(mode: &u32) -> bool {
    *mode == 0
}

fn is_no_hash(hash: &Hash) -> bool {
    *hash == NO_HASH
}

mod optional_hex {
    use super::*;

    pub fn serialize<S: Serializer>(hash: &Hash, out: S) -> Result<S::Ok, S::Error> {
        as_hex::serialize(hash, out)
    }

    /// Older journals may hold an empty text for "none".
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Hash, D::Error> {
        let text = String::deserialize(from)?;
        if text.is_empty() {
            return Ok(NO_HASH);
        }
        crate::engine::objects::hash_from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom("not a hash"))
    }
}

impl FileState {
    /// The permissions a file with this state gets.
    pub fn write_mode(&self) -> Mode {
        match self {
            FileState {
                mode: 0,
                kind: Kind::Exec,
                ..
            } => Mode::Program,
            FileState { mode: 0, .. } => Mode::File,
            FileState { mode, .. } => Mode::Exact(*mode),
        }
    }
}

impl Journal {
    pub fn is_empty(&self) -> bool {
        self.deletes.is_empty() && self.writes.is_empty() && self.created.is_empty()
    }

    /// Files that will be gone or have other content.
    pub fn replaced(&self) -> impl Iterator<Item = &Change> {
        let all = self.deletes.iter().chain(&self.writes);
        all.filter(|change| change.before.kind != Kind::None)
    }

    pub fn write(&self, store: &Store) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        store
            .write_safely(JOURNAL, &data)
            .context("Nothing was changed. The restore could not be prepared")
    }

    pub fn read(store: &Store) -> Result<Journal> {
        let path = store.path(JOURNAL);
        let data = fs::read(&path).ok();
        data.and_then(|data| serde_json::from_slice(&data).ok())
            .with_context(|| format!("An earlier restore was cut short and {path} cannot be read"))
    }

    /// The restore is complete, or undone, once this has returned.
    pub fn remove(store: &Store) -> Result<()> {
        fs::remove(&store.path(JOURNAL)).context("The restore could not be completed")?;
        let _ = fs::sync_dir(&store.path(""));
        Ok(())
    }
}
