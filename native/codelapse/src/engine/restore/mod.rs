//! Brings the workspace back to a snapshot, in this order:
//!
//!   1. Compare the snapshot with the workspace, stepping over every folder
//!      that is the same in both, and list what has to change.
//!   2. Check that the store has all the content that is needed.
//!   3. If a file about to be replaced or deleted is in no snapshot yet, take
//!      a backup snapshot.
//!   4. Write the list of changes to restore.journal.
//!   5. Delete, create and overwrite files where they are, on several threads.
//!   6. Make sure it has all reached the drive, then remove restore.journal.
//!
//! Up to step 4 nothing in the workspace has been touched. If step 5 fails or
//! is cut short, the journal and the store are used to put everything back,
//! except files that were edited in the meantime.

mod apply;
mod journal;
mod plan;
mod undo;

pub use journal::Journal;
pub use plan::{Plan, Planner};
pub use undo::{recover, undo};

use super::save::{self, Details};
use super::snapshot::Current;
use super::{Config, Kind, Skipped, Snapshot, Store};
use crate::util::{crash_point, drop_later};
use anyhow::{Context, Error, Result, bail};

#[derive(Default)]
pub struct Restored {
    pub files: usize,
    pub deleted: usize,
    pub skipped: Vec<Skipped>,
    /// The snapshot that holds what was replaced, if one was needed.
    pub backup_id: Option<String>,
}

/// What a restore would do. Paths are in order.
pub struct Preview {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    pub skipped: Vec<Skipped>,
}

/// Restores the snapshot, or only the named files of it. always_back_up takes
/// a backup even when nothing would be lost.
pub fn restore(
    store: &mut Store,
    config: &Config,
    target: &Snapshot,
    files: &[String],
    always_back_up: bool,
) -> Result<Restored> {
    let Plan {
        mut journal,
        skipped,
    } = plan(store, config, target, files, false)?;
    let backup_id = keep_unsaved_work(store, config, target, &journal, always_back_up)?;
    // Only a restore of everything brings the workspace to the snapshot. After
    // one of a selective snapshot it is at none, and after one of some files
    // it is as much at the last one as before.
    let current = if !files.is_empty() {
        store.current().clone()
    } else if target.is_selective {
        Current::default()
    } else {
        Current::from(target)
    };
    let mut result = Restored {
        files: 0,
        deleted: journal.deletes.len(),
        skipped,
        backup_id,
    };
    if journal.is_empty() {
        store.set_current(current)?;
        return Ok(result);
    }
    result.files = carry_out(store, &mut journal)?;
    if let Err(err) = store.set_current(current) {
        return Err(undo_failed(store, &journal, err));
    }
    crash_point();
    Journal::remove(store)?;
    drop_later(journal);
    Ok(result)
}

/// Finds out what a restore would change, and changes nothing.
pub fn preview(
    store: &Store,
    config: &Config,
    target: &Snapshot,
    files: &[String],
) -> Result<Preview> {
    let Plan { journal, skipped } = plan(store, config, target, files, true)?;
    let (added, modified) = journal
        .writes
        .into_iter()
        .partition::<Vec<_>, _>(|change| change.before.kind == Kind::None);
    let paths =
        |changes: Vec<journal::Change>| changes.into_iter().map(|change| change.path).collect();
    Ok(Preview {
        added: paths(added),
        modified: paths(modified),
        deleted: paths(journal.deletes),
        skipped,
    })
}

fn plan(
    store: &Store,
    config: &Config,
    target: &Snapshot,
    files: &[String],
    by_file: bool,
) -> Result<Plan> {
    let mut planner = Planner::new(store, target, by_file);
    if !files.is_empty() || target.is_selective {
        planner.select(files)?;
    } else {
        planner.compare(config)?;
        planner.plan_deletes()?;
    }
    planner.plan_writes()?;
    planner.finish()
}

/// Makes the planned changes, or none of them. The journal stays, so that what
/// comes next can still undo them. Returns how many files were written.
pub fn carry_out(store: &mut Store, journal: &mut Journal) -> Result<usize> {
    journal.previous = store.current().clone();
    journal.write(store)?;
    crash_point();
    apply::apply(store, journal).map_err(|err| undo_failed(store, journal, err))
}

/// Undoes the changes, and tells how that went and why it was needed.
fn undo_failed(store: &mut Store, journal: &Journal, reason: Error) -> Error {
    match undo(store, journal) {
        Ok(()) => reason.context("The restore failed and was undone"),
        Err(err) => Error::msg(format!("The restore failed: {reason:#}. {err:#}")),
    }
}

/// Content that is about to disappear must be in some snapshot first.
fn keep_unsaved_work(
    store: &mut Store,
    config: &Config,
    target: &Snapshot,
    journal: &Journal,
    always: bool,
) -> Result<Option<String>> {
    let mut needed = always;
    if !needed && journal.replaced().any(|change| !change.saved) {
        // If a listing cannot be read, take the backup to be sure.
        needed = store.reachable().map_or(true, |live| {
            let mut unsure = journal.replaced().filter(|change| !change.saved);
            unsure.any(|change| !live.contains(&change.before.hash))
        });
    }
    let mut backup_id = None;
    if needed {
        let details = Details {
            description: format!("Before restoring \"{}\"", target.description),
            tags: vec!["backup".into()],
            ..Details::default()
        };
        let extra: Vec<_> = journal
            .replaced()
            .map(|change| change.path.clone())
            .collect();
        let id = save::back_up(store, config, details, &extra, &target.id)
            .context("Nothing was changed. The backup could not be saved")?;
        backup_id = Some(id);
    }
    let edited = journal
        .replaced()
        .find(|change| !store.objects.has(&change.before.hash));
    if let Some(change) = edited {
        bail!(
            "Nothing was changed. {} was edited while the restore was being prepared. Try again.",
            change.path
        );
    }
    Ok(backup_id)
}
