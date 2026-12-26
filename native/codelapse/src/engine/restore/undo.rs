//! Puts back what a restore changed, right after it failed or when the next
//! command finds that it was cut short.

use super::apply::{remove_folder_tree, sync};
use super::journal::{Change, FileState, Journal};
use super::plan::look_at;
use crate::engine::snapshot::Current;
use crate::engine::{Hash, Kind, NO_HASH, Store};
use crate::fs::{self, StatKind, Sync};
use crate::git::{git, read_head};
use crate::path::{is_safe, join, parent};
use crate::util::{crash_point, warn};
use anyhow::{Result, bail};

/// Called when a command finds the journal of an earlier restore.
pub fn recover(store: &mut Store) -> Result<()> {
    let journal = Journal::read(store)?;
    let is_commit = !journal.head.is_empty();
    if is_commit {
        let (_, commit) = read_head(&store.workspace);
        if !commit.is_empty() && commit != journal.head {
            // The commit was made, so the files are as they should be.
            return Journal::remove(store);
        }
    }
    undo(store, &journal)?;
    if is_commit {
        let _ = git(&store.workspace, &["reset", "-q"]).run();
    }
    warn(format!(
        "An earlier restore of {} was cut short, so its changes were undone.",
        journal.target
    ));
    Ok(())
}

/// Puts back what the journal lists. A file that is neither as it was before
/// nor as the restore left it has been edited since, and stays as it is.
pub fn undo(store: &mut Store, journal: &Journal) -> Result<()> {
    let mut undo = Undo {
        store,
        failed: Vec::new(),
    };
    for folder in &journal.created {
        if !is_safe(&folder.path) {
            undo.fail(&folder.path);
        } else if undo.link_above(&folder.path).is_none() {
            undo.remove_created(&folder.path, &folder.hash);
        }
    }
    for change in journal.writes.iter().rev() {
        undo.put_back(change);
    }
    for folder in journal
        .folders
        .iter()
        .rev()
        .filter(|folder| is_safe(folder))
    {
        if undo.link_above(folder).is_some() {
            continue;
        }
        let _ = fs::remove_dir(&undo.full(folder));
    }
    for change in journal.deletes.iter().rev() {
        undo.put_back(change);
    }
    if let Some(first) = undo.failed.first() {
        bail!(
            "{} files could not be put back yet, starting with {first}. Close programs that use them and run any CodeLapse command to try again.",
            undo.failed.len()
        );
    }
    sync(store, journal)?;
    if *store.current() != journal.previous {
        if journal.previous == Current::default() {
            store.clear_current();
        } else {
            store.set_current(journal.previous.clone())?;
        }
    }
    Journal::remove(store)
}

struct Undo<'a> {
    store: &'a Store,
    /// Paths that could not be put back. The journal then stays.
    failed: Vec<String>,
}

impl Undo<'_> {
    fn full(&self, path: &str) -> String {
        join(&self.store.workspace, path)
    }

    fn fail(&mut self, path: &str) {
        self.failed.push(path.to_owned());
    }

    /// The first folder above path that is a link. What is behind one may be
    /// outside the workspace, and a restore never writes there, so neither does
    /// this. The journal can come from somebody else, with a cloned repository.
    fn link_above<'p>(&self, path: &'p str) -> Option<&'p str> {
        let mut folders = path.match_indices('/').map(|(end, _)| &path[..end]);
        folders.find(|folder| {
            fs::lstat(&self.full(folder))
                .is_ok_and(|stat| matches!(stat.kind, StatKind::Link | StatKind::Other))
        })
    }

    /// Removes what the restore created in a folder that was not there before.
    /// Anything else that has appeared in it stays.
    fn remove_created(&mut self, path: &str, tree: &Hash) {
        let full = self.full(path);
        match fs::lstat(&full) {
            Err(fs::Error::NotFound) => return,
            Ok(stat) if !stat.is_dir() => return,
            _ => {}
        }
        let Ok(entries) = self.store.read_tree(tree) else {
            return self.fail(path);
        };
        for entry in entries {
            let here = join(path, &entry.name);
            if entry.kind == Kind::Dir {
                self.remove_created(&here, &entry.hash);
                continue;
            }
            let file = match look_at(self.store, &here) {
                Ok(Some(file)) => file,
                Ok(None) => continue,
                Err(_) => {
                    self.fail(&here);
                    continue;
                }
            };
            let is_ours = file.hash == entry.hash
                || (file.kind.is_regular() && self.is_unfinished(&here, &NO_HASH, &entry.hash));
            if !is_ours {
                warn_edited(&here);
            } else if fs::remove(&self.full(&here)).is_err() {
                self.fail(&here);
            }
            crash_point();
        }
        let _ = fs::remove_dir(&full);
    }

    fn put_back(&mut self, change: &Change) {
        if !is_safe(&change.path) || self.try_to_put_back(change).is_err() {
            self.fail(&change.path);
        }
        crash_point();
    }

    fn try_to_put_back(&self, change: &Change) -> Result<()> {
        let (path, before, after) = (&change.path, &change.before, &change.after);
        if let Some(link) = self.link_above(path) {
            // The restore had not got here, or the link was made after it.
            warn(format!(
                "Warning: {path} was left as it is, because {link} is a link"
            ));
            return Ok(());
        }
        let full = self.full(path);
        if after.kind != Kind::None {
            let _ = fs::remove(&near(&full));
        }
        let file = look_at(self.store, path)?;
        let mut kind = file.map_or(Kind::None, |file| file.kind);
        if kind == Kind::Dir {
            // Only empty folders can be left from the restore itself.
            if before.kind == Kind::None {
                return Ok(());
            }
            remove_folder_tree(&full);
            if fs::lstat(&full).err() != Some(fs::Error::NotFound) {
                warn(format!(
                    "Warning: {path} is now a folder with files in it and was left as it is"
                ));
                return Ok(());
            }
            kind = Kind::None;
        }
        let hash = file.map_or(NO_HASH, |file| file.hash);
        let is = |state: &FileState| state.kind == kind && state.hash == hash;
        if is(before) {
            return Ok(());
        }
        if !is(after) && !self.was_cut_short(change, kind) {
            warn_edited(path);
            return Ok(());
        }
        if before.kind == Kind::None {
            fs::remove(&full)?;
            return Ok(());
        }
        let data = self.store.objects.get(&before.hash)?;
        fs::make_dirs(parent(&full))?;
        self.place(&full, &data, before)?;
        Ok(())
    }

    /// Speed does not matter here, so the file appears complete or not at all.
    fn place(&self, full: &str, data: &[u8], state: &FileState) -> fs::Result<()> {
        let near = near(full);
        if state.kind == Kind::Link {
            fs::make_link(&near, data)?;
        } else {
            let staged = fs::temporary_name(&self.store.tmp_dir());
            fs::write(&staged, data, state.write_mode(), Sync::Full)?;
            match fs::rename(&staged, full, Sync::Full) {
                Err(fs::Error::CrossDevice) => {
                    let _ = fs::remove(&staged);
                    fs::write(&near, data, state.write_mode(), Sync::Full)?;
                }
                other => return other,
            }
        }
        fs::rename(&near, full, Sync::Full).inspect_err(|_| {
            let _ = fs::remove(&near);
        })
    }

    /// Whether the restore was stopped in the middle of this change: between
    /// deleting the old file and creating the new one, or while writing.
    fn was_cut_short(&self, change: &Change, kind: Kind) -> bool {
        match (change.after.kind, kind) {
            (Kind::None, _) => false,
            (_, Kind::None) => change.before.kind != Kind::None,
            (Kind::Link, _) | (_, Kind::Link) => false,
            _ => self.is_unfinished(&change.path, &change.before.hash, &change.after.hash),
        }
    }

    /// Compares block by block, since a power cut can leave any mix of blocks
    /// that were written and blocks that were not. A file somebody edited does
    /// not look like that.
    fn is_unfinished(&self, path: &str, before: &Hash, after: &Hash) -> bool {
        let get = |hash: &Hash| {
            if *hash == NO_HASH {
                Ok(Vec::new())
            } else {
                self.store.objects.get(hash)
            }
        };
        let (Ok(disk), Ok(old), Ok(new)) = (fs::read(&self.full(path)), get(before), get(after))
        else {
            return false;
        };
        is_mixture(&disk, &old, &new)
    }
}

/// A place next to a file from which it can be moved in one step.
fn near(full: &str) -> String {
    format!("{full}.codelapse-tmp")
}

fn warn_edited(path: &str) {
    warn(format!(
        "Warning: {path} was edited after the restore stopped and was left as it is"
    ));
}

fn is_mixture(disk: &[u8], old: &[u8], new: &[u8]) -> bool {
    const BLOCK: usize = 512;
    if disk.len() > old.len().max(new.len()) {
        return false;
    }
    disk.chunks(BLOCK).enumerate().all(|(i, block)| {
        let start = i * BLOCK;
        let rest_of_new = new.get(start..).unwrap_or_default();
        let same = block
            .iter()
            .zip(rest_of_new)
            .take_while(|(a, b)| a == b)
            .count();
        let rest = &block[same..];
        old.get(start + same..start + block.len()) == Some(rest) || rest.iter().all(|&b| b == 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_written_file_is_told_from_an_edited_one() {
        let old = vec![b'o'; 1500];
        let new = vec![b'n'; 1200];
        let mut disk = old.clone();
        disk[..700].copy_from_slice(&new[..700]);
        assert!(is_mixture(&disk, &old, &new));
        disk[1100..].fill(0);
        disk[1024..1100].fill(b'n');
        assert!(is_mixture(&disk, &old, &new));
        assert!(is_mixture(&new[..700], &[], &new));
        assert!(is_mixture(&[], &old, &new));
        disk[600] = b'!';
        assert!(!is_mixture(&disk, &old, &new));
        assert!(!is_mixture(&[0; 1501], &old, &new));
    }
}
