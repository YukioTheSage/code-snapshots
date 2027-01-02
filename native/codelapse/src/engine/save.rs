//! Saves the workspace as a snapshot.

use super::scan::{Options, Scan, scan};
use super::snapshot::Step;
use super::{Config, Hash, Snapshot, Store, steps};
use crate::git;
use crate::util::{drop_later, now_ms, random_hex, warn};
use anyhow::{Result, bail};

/// What the user, or the command, says about a new snapshot.
#[derive(Default, Clone)]
pub struct Details {
    pub description: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub task_reference: String,
    pub is_favorite: bool,
    /// Save only selected_files.
    pub is_selective: bool,
    pub selected_files: Vec<String>,
}

pub fn create(store: &mut Store, config: &Config, details: Details) -> Result<Snapshot> {
    let (snapshot, scan) = prepare(store, config, details, &[])?;
    finish(store, config, snapshot, scan, "")
}

/// Makes no snapshot when the newest ones already hold all of this.
pub fn create_if_changed(
    store: &mut Store,
    config: &Config,
    details: Details,
) -> Result<Option<Snapshot>> {
    let (snapshot, scan) = prepare(store, config, details, &[])?;
    if is_saved_already(store, &snapshot) {
        make_none(store, scan);
        return Ok(None);
    }
    finish(store, config, snapshot, scan, "").map(Some)
}

/// Saves the workspace after a step. look_at gets the snapshot as it would be and
/// tells what the step did. If that is nothing, a snapshot is only made when the
/// newest ones do not hold all of this. It also tells whether what is new and in no
/// step can be from a command, as this step is still noted as one that goes on.
pub fn create_for_step(
    store: &mut Store,
    config: &Config,
    details: Details,
    look_at: impl FnOnce(&Store, &Snapshot) -> Result<(Option<Step>, bool)>,
) -> Result<Option<Snapshot>> {
    let (mut snapshot, scan) = prepare(store, config, details, &[])?;
    let looked = look_at(store, &snapshot);
    if looked.is_err() {
        store.objects.discard();
    }
    (snapshot.step, snapshot.during_command) = looked?;
    if snapshot.step.is_none() && is_saved_already(store, &snapshot) {
        make_none(store, scan);
        return Ok(None);
    }
    finish(store, config, snapshot, scan, "").map(Some)
}

/// What a backup is made of.
pub enum Source<'a> {
    /// A scan that has put everything in the store.
    Scan(Box<Scan>),
    /// The workspace, and these files even if they are ignored.
    Workspace(&'a [String]),
}

/// Saves everything before a restore. Returns the ID of the snapshot that has
/// it all, which can be an earlier one. The cleanup does not remove the one
/// named protect.
pub fn back_up(
    store: &mut Store,
    config: &Config,
    details: Details,
    source: Source,
    protect: &str,
) -> Result<String> {
    let (snapshot, scan) = match source {
        Source::Scan(scan) => {
            store.objects.check()?;
            (describe(store, config, details, &scan), *scan)
        }
        Source::Workspace(extra) => prepare(store, config, details, extra)?,
    };
    let last = store.last_full_snapshot();
    if let Some(last) = last.filter(|last| last.root == snapshot.root) {
        let id = last.id.clone();
        make_none(store, scan);
        return Ok(id);
    }
    Ok(finish(store, config, snapshot, scan, protect)?.id)
}

/// The workspace as it is now. A snapshot is made only when the newest ones do not
/// hold all of this. What could not be saved is always as of now.
pub fn state(store: &mut Store, config: &Config, details: Details) -> Result<Snapshot> {
    let (now, scan) = prepare(store, config, details, &[])?;
    state_of(store, config, now, scan)
}

/// The same right after the whole workspace was written from a listing.
pub fn state_as_written(
    store: &mut Store,
    config: &Config,
    details: Details,
    listing: Hash,
) -> Result<Snapshot> {
    let options = Options {
        save: true,
        written: Some(listing),
        ..Options::default()
    };
    let scan = scan(store, config, options)?;
    store.objects.check()?;
    let now = describe(store, config, details, &scan);
    state_of(store, config, now, scan)
}

fn state_of(store: &mut Store, config: &Config, now: Snapshot, scan: Scan) -> Result<Snapshot> {
    let last = store.last_full_snapshot();
    if let Some(last) = last.filter(|last| last.root == now.root) {
        let now = Snapshot {
            id: last.id.clone(),
            sequence: last.sequence,
            ..now
        };
        make_none(store, scan);
        return Ok(now);
    }
    finish(store, config, now, scan, "")
}

/// The workspace as a snapshot would have it. What it holds is in the store until
/// the store is told to discard it, and no snapshot is made.
pub fn look(store: &Store, config: &Config) -> Result<Snapshot> {
    let (snapshot, scan) = prepare(store, config, Details::default(), &[])?;
    drop_later(scan);
    Ok(snapshot)
}

fn make_none(store: &mut Store, scan: Scan) {
    store.objects.discard();
    scan.save_manifest(store);
    drop_later(scan);
}

/// Puts the content in the store and fills in the record.
fn prepare(
    store: &Store,
    config: &Config,
    details: Details,
    extra: &[String],
) -> Result<(Snapshot, Scan)> {
    if details.is_selective && details.selected_files.is_empty() {
        bail!("A selective snapshot needs at least one file. Name them with --files a.txt,b.txt");
    }
    let only = details.is_selective.then_some(&details.selected_files[..]);
    let options = Options {
        save: true,
        only,
        extra,
        ..Options::default()
    };
    let scan = scan(store, config, options)?;
    if details.is_selective && scan.file_count == 0 {
        let first = scan
            .skipped
            .first()
            .map_or("nothing there", |skipped| &skipped.path);
        bail!("None of the selected files could be saved: {first}");
    }
    store.objects.check()?;
    Ok((describe(store, config, details, &scan), scan))
}

/// The record of a snapshot of what was scanned.
fn describe(store: &Store, config: &Config, details: Details, scan: &Scan) -> Snapshot {
    let now = now_ms();
    let (git_branch, git_commit_hash) = if config.add_commit_info {
        git::read_head(&store.workspace)
    } else {
        Default::default()
    };
    Snapshot {
        id: format!("snapshot-{now}-{}", random_hex::<4>()),
        sequence: store.next_sequence(),
        timestamp: now,
        description: details.description,
        git_branch,
        git_commit_hash,
        tags: details.tags,
        notes: details.notes,
        task_reference: details.task_reference,
        is_favorite: details.is_favorite,
        is_selective: details.is_selective,
        selected_files: details.selected_files,
        root: scan.root.hash,
        rules: scan.rules,
        file_count: scan.file_count,
        total_bytes: scan.total_bytes,
        skipped: scan.skipped.clone(),
        during_command: steps::is_command_under_way(store),
        ..Snapshot::default()
    }
}

/// Makes the snapshot permanent.
fn finish(
    store: &mut Store,
    config: &Config,
    snapshot: Snapshot,
    scan: Scan,
    protect: &str,
) -> Result<Snapshot> {
    // Each of these waits for the drive or takes a while, so they are written side by
    // side. They are put in place in order, once the snapshot is safe.
    let next = store.current().moved_to(&snapshot);
    let (path, tmp_dir) = (store.path("manifest"), store.tmp_dir());
    let (mut current, mut manifest) = (None, None);
    let prepare_current = store.preparing_current(next);
    rayon::in_place_scope(|scope| {
        scope.spawn(|_| manifest = scan.prepare_manifest(&path, &tmp_dir));
        scope.spawn(|_| current = Some(prepare_current()));
        store.objects.finish()?;
        store.save_record(snapshot.clone())
    })?;

    // From here on, what follows can only warn.
    let current = current.expect("it has run");
    if let Err(err) = current.and_then(|current| store.put_current(current)) {
        warn(format!("Warning: {err:#}"));
    }
    if let Some(manifest) = manifest {
        let _ = manifest.put_in_place();
    }
    drop_later(scan);
    if let Err(err) = store.prune(config, &snapshot.id, protect) {
        warn(format!(
            "Warning: old snapshots were not cleaned up: {err:#}"
        ));
    }
    Ok(snapshot)
}

/// A selection is compared with the newest snapshot that covers each file.
fn is_saved_already(store: &Store, snapshot: &Snapshot) -> bool {
    if !snapshot.is_selective {
        let last = store.last_full_snapshot();
        return last.is_some_and(|last| last.root == snapshot.root);
    }
    snapshot.selected_files.iter().all(|path| {
        let mut newest_first = store.snapshots().iter().rev();
        let Some(other) = newest_first.find(|other| other.covers(path)) else {
            return false;
        };
        let old = store.find_entry(&other.root, path);
        let new = store.find_entry(&snapshot.root, path);
        old == new
    })
}
