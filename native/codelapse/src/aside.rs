//! Where removed worktrees and copies wait until nobody can want them back. A folder
//! is moved there whole, which is one step on the same drive, needs no room, and
//! keeps everything as it was.

use crate::fs::{self, Mode, Sync};
use crate::path::{join, parent};
use crate::util::random_hex;
use anyhow::{Context, Result};

/// As long as git keeps commits that nothing refers to any more.
const DAYS: i64 = 30;
/// The folder for what cannot go into .git.
pub const OUTSIDE: &str = ".codelapse-removed";

/// What a folder is called that is being deleted.
const DELETED: &str = "deleted-";

/// When something that was removed then is deleted for good, in ms.
pub fn until(removed_at: i64) -> i64 {
    removed_at + DAYS * 24 * 60 * 60 * 1000
}

pub fn names(dir: &str) -> Vec<String> {
    let entries = fs::list(dir).unwrap_or_default();
    let names = entries.into_iter().filter_map(|entry| entry.name.ok());
    names.map(String::from).collect()
}

/// Creates a folder that only the user can look into: it can hold secrets.
pub fn make_private(path: &str) -> Result<()> {
    fs::make_dirs(path)
        .and_then(|()| fs::set_mode(path, 0o700))
        .with_context(|| format!("Cannot create {path}"))
}

/// Makes a folder for removed ones next to where they were. It can be inside a
/// repository, and git must not see what is in it.
pub fn make_outside(near: &str, id: &str) -> Result<String> {
    let folder = join(near, OUTSIDE);
    make_private(&folder)?;
    let rules = join(&folder, ".gitignore");
    fs::write(&rules, b"*\n", Mode::File, Sync::None)
        .with_context(|| format!("Cannot write {rules}"))?;
    let place = join(&folder, id);
    make_private(&place)?;
    Ok(place)
}

/// Takes a folder out of a kept one in one step, and deletes it then. Stopped in the
/// middle, half of it would look like all of it.
pub fn delete_folder(place: &str, folder: &str) -> fs::Result<()> {
    let gone = join(place, &format!("{DELETED}{}", random_hex::<8>()));
    fs::rename_folder(folder, &gone)?;
    crate::util::crash_point();
    fs::remove_tree(&gone)
}

/// Deletes what was left when that was stopped.
pub fn delete_rest(place: &str) -> fs::Result<()> {
    for name in names(place) {
        if name.starts_with(DELETED) {
            fs::remove_tree(&join(place, &name))?;
        }
    }
    Ok(())
}

/// Deletes one of these folders, and the one around it if it was the last.
pub fn remove_outside(place: &str) -> fs::Result<()> {
    fs::remove_tree(place)?;
    let folder = parent(place);
    let left = names(folder);
    if left.iter().all(|name| name == ".gitignore") {
        let _ = fs::remove(&join(folder, ".gitignore"));
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}
