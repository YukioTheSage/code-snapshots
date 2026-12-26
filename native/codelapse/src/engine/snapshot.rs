//! What is recorded about a snapshot, one small file each.

use super::objects::{Hash, NO_HASH, hash_from_hex};
use crate::path::is_under;
use crate::util::hex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub id: String,
    /// Order of creation. Clocks can go backwards; this cannot.
    pub sequence: i64,
    pub timestamp: i64,
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub git_branch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub git_commit_hash: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task_reference: String,
    pub is_favorite: bool,
    pub is_selective: bool,
    pub selected_files: Vec<String>,
    #[serde(with = "as_hex")]
    pub root: Hash,
    /// The ignore rules that are not in the snapshot itself. See RuleFiles.
    /// NO_HASH if there were none, or if an earlier version made the snapshot.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    pub rules: Hash,
    pub file_count: usize,
    pub total_bytes: i64,
    pub skipped: Vec<Skipped>,
    /// Made by an older version, which left files out without saying so and
    /// did not record which files are programs.
    #[serde(skip_serializing_if = "is_false")]
    pub imported: bool,
    /// Older snapshots may build on something else than what is in this one.
    /// See legacy::OldFiles.
    #[serde(skip_serializing_if = "is_false")]
    pub misread: bool,
    /// Set when it was made right after a step of an AI agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
}

/// One thing an agent did, such as an edit or a command, and what that changed.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Step {
    pub agent: String,
    pub session: String,
    /// The message of the user that the agent was working on, if it says.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub turn: String,
    pub tool: String,
    /// Two listings with only the files that the step changed: as they were, and
    /// as it left them. The content stays for as long as this snapshot, whatever
    /// happens to the one before it.
    #[serde(with = "as_hex")]
    pub before: Hash,
    #[serde(with = "as_hex")]
    pub after: Hash,
    /// Something else ran at the same time and may have made some of this.
    #[serde(skip_serializing_if = "is_false")]
    pub overlaps: bool,
    /// The steps that this one took back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub undoes: Vec<String>,
}

/// Something that is in the workspace but could not be saved. A restore never
/// deletes these.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
    /// The snapshot holds the last version that could be read.
    #[serde(skip_serializing_if = "is_false")]
    pub kept: bool,
}

impl Skipped {
    pub fn new(path: impl Into<String>, reason: impl Into<String>) -> Skipped {
        Skipped {
            path: path.into(),
            reason: reason.into(),
            kept: false,
        }
    }
}

/// The snapshot the workspace was last moved to. The sequence keeps next and
/// previous working after that snapshot is deleted.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Current {
    pub id: String,
    pub sequence: i64,
}

impl Snapshot {
    /// Whether the snapshot says anything about path.
    pub fn covers(&self, path: &str) -> bool {
        !self.is_selective
            || self
                .selected_files
                .iter()
                .any(|selected| is_under(path, selected))
    }

    pub fn rules(&self) -> Option<Hash> {
        (self.rules != NO_HASH).then_some(self.rules)
    }

    /// All listings that it needs.
    pub fn roots(&self) -> impl Iterator<Item = Hash> {
        let step = self.step.iter();
        std::iter::once(self.root).chain(step.flat_map(|step| [step.before, step.after]))
    }

    pub fn is_whole(&self) -> bool {
        self.root != NO_HASH
    }
}

impl From<&Snapshot> for Current {
    fn from(snapshot: &Snapshot) -> Current {
        Current {
            id: snapshot.id.clone(),
            sequence: snapshot.sequence,
        }
    }
}

fn is_no_hash(hash: &Hash) -> bool {
    *hash == NO_HASH
}

fn is_false(value: &bool) -> bool {
    !value
}

/// For hashes in JSON.
pub mod as_hex {
    use super::*;

    pub fn serialize<S: Serializer>(hash: &Hash, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_str(&hex(hash))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Hash, D::Error> {
        let text = String::deserialize(from)?;
        hash_from_hex(&text).ok_or_else(|| serde::de::Error::custom("not a hash"))
    }
}
