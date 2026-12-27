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

/// Who a step is from that is a merge or an update of a copy.
pub const COPY: &str = "copy";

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
    /// When the workspace went back to an older snapshot, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub jumps: Vec<Jump>,
    /// The merges and updates of copies that were taken back, oldest first. The
    /// snapshots that say so may be deleted long before the copy is.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub undos: Vec<Undo>,
}

/// A snapshot that took steps back.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Undo {
    pub id: String,
    pub sequence: i64,
    pub steps: Vec<String>,
}

impl Undo {
    pub fn of(snapshot: &Snapshot) -> Option<Undo> {
        let step = snapshot.step.as_ref()?;
        (!step.undoes.is_empty()).then(|| Undo {
            id: snapshot.id.clone(),
            sequence: snapshot.sequence,
            steps: step.undoes.clone(),
        })
    }
}

/// The workspace went back to a snapshot. What was saved after that one is not
/// part of what came later.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Jump {
    /// The first snapshot after it has this sequence, or a higher one.
    pub at: i64,
    /// The sequence of the snapshot it went to.
    pub to: i64,
    /// Only these files and folders went back. None means all.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Current {
    /// Moves on to a snapshot. What happened before stays known.
    pub fn moved_to(&self, snapshot: &Snapshot) -> Current {
        const MOST: usize = 100;
        let mut undos = self.undos.clone();
        let is_of_copy = snapshot
            .step
            .as_ref()
            .is_some_and(|step| step.agent == COPY);
        let undo = Undo::of(snapshot).filter(|_| is_of_copy);
        undos.extend(undo.filter(|undo| undos.iter().all(|known| known.id != undo.id)));
        let old = undos.len().saturating_sub(MOST);
        undos.drain(..old);
        Current {
            id: snapshot.id.clone(),
            sequence: snapshot.sequence,
            jumps: self.jumps.clone(),
            undos,
        }
    }

    /// Goes to a snapshot by changing the files. next is the sequence that the next
    /// snapshot gets.
    pub fn restored_to(&self, snapshot: &Snapshot, next: i64) -> Current {
        self.moved_to(snapshot).went_back(snapshot, next, &[])
    }

    /// Only these files went to the snapshot, or all if none are named. The workspace
    /// as a whole stays where it was.
    pub fn went_back(&self, snapshot: &Snapshot, next: i64, files: &[String]) -> Current {
        const MOST: usize = 100;
        let mut current = self.clone();
        // It can also go forward again to the newest one, right after it went back.
        let was_back = self.jumps.last().is_some_and(|last| last.at == next);
        if snapshot.sequence + 1 < next || was_back {
            current.jumps.push(Jump {
                at: next,
                to: snapshot.sequence,
                files: files.to_vec(),
            });
        }
        let old = current.jumps.len().saturating_sub(MOST);
        current.jumps.drain(..old);
        current
    }

    /// Whether the workspace, as it is now, came out of the snapshot with this
    /// sequence.
    pub fn builds_on(&self, sequence: i64) -> bool {
        self.came_from(sequence, |jump| jump.files.is_empty())
    }

    /// The same for one file, which can have gone back alone. That counts only if it
    /// was after the snapshot since.
    pub fn file_builds_on(&self, path: &str, sequence: i64, since: i64) -> bool {
        self.came_from(sequence, |jump| {
            let mut files = jump.files.iter();
            jump.files.is_empty() || jump.at > since && files.any(|file| is_under(path, file))
        })
    }

    /// Whether single files went back after the snapshot since.
    pub fn has_files_back(&self, since: i64) -> bool {
        let mut jumps = self.jumps.iter();
        jumps.any(|jump| !jump.files.is_empty() && jump.at > since)
    }

    /// Whether this file went back by itself after the snapshot since.
    pub fn went_back_alone(&self, path: &str, since: i64) -> bool {
        let mut jumps = self.jumps.iter().filter(|jump| jump.at > since);
        jumps.any(|jump| jump.files.iter().any(|file| is_under(path, file)))
    }

    fn came_from(&self, sequence: i64, counts: impl Fn(&Jump) -> bool) -> bool {
        let mut end = i64::MAX;
        for jump in self.jumps.iter().rev().filter(|jump| counts(jump)) {
            if jump.at > end {
                // It happened on a way that was left.
                continue;
            }
            if sequence >= jump.at && sequence <= end {
                return true;
            }
            end = jump.to;
        }
        sequence <= end
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_builds_on_what_it_did_not_leave() {
        let at = |sequence| Snapshot {
            sequence,
            ..Snapshot::default()
        };
        // 1 2 3, back to 1, 4 5, back to 3, 6
        let current = Current::default().moved_to(&at(3));
        assert!(current.builds_on(2));
        let current = current.restored_to(&at(1), 4).moved_to(&at(5));
        let known = |current: &Current| {
            let all = 1..=6;
            all.filter(|sequence| current.builds_on(*sequence))
                .collect::<Vec<_>>()
        };
        assert_eq!(known(&current), [1, 4, 5, 6]);
        let current = current.restored_to(&at(3), 6);
        assert_eq!(known(&current), [1, 2, 3, 6]);
        // Going to the newest one leaves nothing.
        let new = Current::default().moved_to(&at(3));
        assert!(new.restored_to(&at(3), 4).jumps.is_empty());
        // It goes to the newest one, right after it went back.
        let same = current.restored_to(&at(5), 6);
        assert_eq!(known(&same), [1, 4, 5, 6]);
        // One folder goes back alone.
        let current = same.went_back(&at(3), 7, &["src".into()]);
        assert_eq!(known(&current), known(&same));
        assert!(!current.file_builds_on("src/a", 6, 6));
        assert!(current.file_builds_on("src/a", 3, 6));
        assert!(current.file_builds_on("src/a", 6, 7));
        assert!(current.file_builds_on("b", 6, 6));
    }
}
