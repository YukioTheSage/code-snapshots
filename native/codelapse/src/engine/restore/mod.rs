//! Brings the workspace back to a snapshot, in this order:
//!
//!   1. Compare the snapshot with the workspace, stepping over every folder
//!      that is the same in both, and list what has to change. What is read for
//!      this goes to the store, so that a backup need not read it again.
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

use journal::Change;
pub use journal::Journal;
pub use plan::{Found, Plan, Planner, look_at};
pub use undo::{recover, undo};

use super::save::{self, Details, Source};
use super::scan::Scan;
use super::snapshot::Current;
use super::{Config, Hash, Kind, Skipped, Snapshot, Store};
use crate::util::{crash_point, drop_later};
use anyhow::{Context, Error, Result, bail};
use hashbrown::HashSet;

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
    let planned = plan(store, config, target, files, false);
    if planned.is_err() {
        store.objects.discard();
    }
    let (plan, scan) = planned?;
    let reason = format!("Before restoring \"{}\"", target.description);
    let backup_id = keep_unsaved_work(
        store,
        config,
        reason,
        &target.id,
        &plan,
        scan,
        always_back_up,
    )?;
    let Plan {
        mut journal,
        skipped,
        ..
    } = plan;
    // Only a restore of everything brings the workspace to the snapshot. After
    // one of a selective snapshot it is at none, and after one of some files
    // it is as much at the last one as before.
    let current = if !files.is_empty() {
        store
            .current()
            .went_back(target, store.next_sequence(), files)
    } else if target.is_selective {
        let files = &target.selected_files;
        let current = store
            .current()
            .went_back(target, store.next_sequence(), files);
        Current {
            jumps: current.jumps,
            undos: current.undos,
            ..Current::default()
        }
    } else {
        store.current().restored_to(target, store.next_sequence())
    };
    let mut result = Restored {
        files: 0,
        deleted: journal.deletes.len(),
        skipped,
        backup_id,
    };
    if journal.is_empty() {
        if current != *store.current() {
            store.set_current(current)?;
        }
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
    let (plan, _) = plan(store, config, target, files, true)?;
    let Plan {
        journal, skipped, ..
    } = plan;
    let (added, modified) = journal
        .writes
        .into_iter()
        .partition::<Vec<_>, _>(|change| change.before.kind == Kind::None);
    let paths = |changes: Vec<Change>| changes.into_iter().map(|change| change.path).collect();
    Ok(Preview {
        added: paths(added),
        modified: paths(modified),
        deleted: paths(journal.deletes),
        skipped,
    })
}

/// Also gives the scan, if all of the workspace was looked at. Unless this is
/// for show, everything in that is in the store, but not permanent yet.
fn plan(
    store: &Store,
    config: &Config,
    target: &Snapshot,
    files: &[String],
    for_show: bool,
) -> Result<(Plan, Option<Scan>)> {
    let mut planner = Planner::new(store, target, for_show);
    let mut scan = None;
    if !files.is_empty() || target.is_selective {
        planner.select(files)?;
    } else {
        scan = Some(planner.compare(config, !for_show)?);
        planner.plan_deletes()?;
    }
    planner.plan_writes()?;
    Ok((planner.finish()?, scan))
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

/// Content that is about to disappear must be in some snapshot first. If it is
/// not, this makes one with this description. The cleanup does not remove the
/// one named protect.
pub fn keep_unsaved_work(
    store: &mut Store,
    config: &Config,
    description: String,
    protect: &str,
    plan: &Plan,
    scan: Option<Scan>,
    always: bool,
) -> Result<Option<String>> {
    let journal = &plan.journal;
    let mut needed = always;
    if !needed && journal.replaced().any(|change| !change.saved) {
        let is_any_missing = |files: Result<HashSet<Hash>>| {
            // If a listing cannot be read, take the backup to be sure.
            files.map_or(true, |files| {
                let mut unsure = journal.replaced().filter(|change| !change.saved);
                unsure.any(|change| !files.contains(&change.before.hash))
            })
        };
        // Mostly the last snapshot has them all. Looking through a long history takes
        // many times as long.
        let last = store.last_full_snapshot().map(|last| last.root);
        needed = is_any_missing(store.files_under(last.into_iter()))
            && is_any_missing(store.restorable());
    }
    let mut backup_id = None;
    if needed {
        let details = Details {
            description,
            tags: vec!["backup".into()],
            ..Details::default()
        };
        let extra: Vec<_>;
        let source = match scan {
            Some(scan) if !plan.has_unscanned => Source::Scan(Box::new(scan)),
            other => {
                drop_later(other);
                let replaced = journal.replaced();
                extra = replaced.map(|change| change.path.clone()).collect();
                Source::Workspace(&extra)
            }
        };
        let saved = save::back_up(store, config, details, source, protect);
        if saved.is_err() {
            store.objects.discard();
        }
        backup_id = Some(saved.context("Nothing was changed. The backup could not be saved")?);
    } else {
        store.objects.discard();
        drop_later(scan);
    }
    let edited = journal.replaced().find(|change| {
        !store.objects.is_stored(&change.before.hash)
            || !change.settled && !is_unchanged(store, change)
    });
    if let Some(change) = edited {
        bail!(
            "Nothing was changed. {} was edited while the restore was being prepared. Try again.",
            change.path
        );
    }
    Ok(backup_id)
}

/// Reads the file again, for when its state cannot tell.
fn is_unchanged(store: &Store, change: &Change) -> bool {
    matches!(
        look_at(store, &change.path),
        Ok(Some(file)) if file.kind == change.before.kind && file.hash == change.before.hash
    )
}
