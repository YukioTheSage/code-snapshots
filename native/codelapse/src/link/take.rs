//! Brings the work of another computer into the project here, and keeps what was done
//! here. It is the same as taking from another copy, only that the files of the other
//! side are put together here from what it sent.

use super::Link;
use super::log::Own;
use super::state::{LARGEST, Maybe, is_crlf, is_shared, with_ends};
use super::sync::{OPEN, differences, find_peer, load_peers, still_open};
use crate::engine::bring::{self, COMPUTER, Clash, Kept, Moved, Unsettled, Wish};
use crate::engine::change::{Writing, write};
use crate::engine::copies::exchanges::Common;
use crate::engine::save::{self, Details};
use crate::engine::snapshot::{COPY, Step};
use crate::engine::tree::FileMap;
use crate::engine::{Access, Config, Snapshot, Store, TreeEntry};
use crate::fs;
use crate::path::join;
use crate::util::{crash_point, now_ms};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::time::Duration;

#[derive(Default)]
pub struct Taken {
    pub from: String,
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    pub merged: Vec<String>,
    pub moved: Vec<Moved>,
    pub clashes: Vec<Clash>,
    /// Changed there, but their content did not get here.
    pub missing: Vec<String>,
    pub snapshot: Option<Snapshot>,
    /// Nothing was done, as these files still have two versions.
    pub unsettled: Vec<Unsettled>,
    /// Something is in the way, and nothing was changed.
    pub is_refused: bool,
}

fn details(description: String) -> Details {
    Details {
        description,
        tags: ["auto", "copy"].map(str::to_owned).to_vec(),
        ..Details::default()
    }
}

/// Puts a version of the other side in the store, with the ends of lines that the file
/// has here. Nothing if its content is not at hand.
fn adopt(
    link: &Link,
    store: &Store,
    item: &Maybe,
    crlf: Option<bool>,
) -> Option<Option<TreeEntry>> {
    let Some(item) = item else {
        return Some(None);
    };
    let data = link.blob(&item.hash)?;
    let data = match item.kind.is_regular() {
        true => with_ends(data, crlf.unwrap_or(item.crlf)),
        false => data,
    };
    Some(Some(TreeEntry {
        kind: item.kind,
        hash: store.objects.put(&data),
        size: data.len() as i64,
        ..TreeEntry::default()
    }))
}

pub fn take(link: &Link, config: &Config, name: &str, for_show: bool) -> Result<Taken> {
    let _held = link.hold(Duration::from_secs(20))?;
    let peer = find_peer(load_peers(link), name)?;
    let mut taken = Taken {
        from: peer.state.name.clone(),
        ..Taken::default()
    };
    taken.unsettled = still_open(link);
    if !taken.unsettled.is_empty() {
        return Ok(taken);
    }
    let from = format!("{COMPUTER}{}", taken.from);
    let title = format!("Took the work of {from}");
    let project = &link.settings.project;
    let mut store = Store::open(project, config, Access::Write)?;
    let before = format!("Before: {title}");
    let now = save::state(&mut store, config, details(before.clone()))?;
    let own = Own::load(link, &store)?;

    // Both sides as if they had been here, going by the files that are.
    let files = store.flatten(&now.root)?;
    let (mut base, mut theirs): (FileMap, FileMap) = (files.clone(), files.clone());
    let mut brought = Vec::new();
    let mut different = BTreeSet::new();
    for one in differences(link, &own, &peer)? {
        different.insert(one.path.clone());
        let path = &one.path;
        if !one.is_changed_there() {
            brought.push(one);
            continue;
        }
        let here = fs::read(&join(project, path))
            .ok()
            .filter(|_| one.mine.is_some());
        let crlf = here.map(|data| is_crlf(&data));
        let is_large = one.theirs.is_some_and(|item| item.size > LARGEST);
        let mut parted_at = one.parted_at.iter().filter_map(|last| last.item);
        let is_coming = parted_at.any(|item| {
            !link.has_blob(&item.hash) && peer.state.offers(&item.hash) && item.size <= LARGEST
        });
        let new = adopt(link, &store, &one.theirs, crlf);
        let Some(new) = new.filter(|_| !is_large && !is_coming) else {
            taken.missing.push(path.clone());
            continue;
        };
        // Without the older version, both are kept wherever they differ.
        let old = adopt(link, &store, &one.base.item(), crlf).unwrap_or_default();
        for (files, state) in [(&mut base, old), (&mut theirs, new)] {
            match state {
                Some(state) => files.insert(path.clone(), state),
                None => files.remove(path),
            };
        }
        brought.push(one);
    }
    let state = Snapshot {
        root: store.put_files(&theirs),
        rules: now.rules,
        ..Snapshot::default()
    };
    let base = store.put_files(&base);
    store.objects.check()?;

    let common = Common::none(&store);
    let plan = bring::plan(&Wish {
        to: &store,
        from: &store,
        state: &state,
        base,
        files: now.root,
        into_copy: true,
        other: &from,
        common: &common,
    })?;
    let changes = plan.files.changes();
    taken.added = changes.added.clone();
    taken.modified = changes.modified.clone();
    taken.deleted = changes.deleted.clone();
    taken.merged = changes.those_in(&plan.merged);
    let unsettled = plan.unsettled();
    let left_out: BTreeSet<String> = plan.left_out.iter().map(|(path, _)| path.clone()).collect();
    taken.is_refused = plan.is_blocked;
    let all = [&taken.added, &taken.modified, &taken.deleted];
    let changed: BTreeSet<String> = all.into_iter().flatten().cloned().collect();
    if !plan.is_blocked && !for_show {
        plan.files.store_contents(&changes)?;
    }
    (taken.moved, taken.clashes) = (plan.moved, plan.clashes);
    if taken.is_refused || for_show {
        store.objects.discard();
        return Ok(taken);
    }

    if !unsettled.is_empty() {
        // First, so that two versions never look like a finished file to the others.
        link.write(OPEN, &unsettled)?;
    }
    let mut step = String::new();
    if !changes.is_empty() {
        let wish = Writing {
            near: &now,
            before,
            after: details(title),
            step: Step {
                agent: COPY.into(),
                session: from.replace(' ', ":"),
                tool: "take".into(),
                ..Step::default()
            },
        };
        taken.snapshot = write(&mut store, config, changes, wish)?.snapshot;
        crash_point();
        step = taken.snapshot.as_ref().map_or(step, |made| made.id.clone());
    } else {
        store.objects.discard();
    }

    // If this is not reached, the same is offered again, and merging it twice changes
    // nothing where nobody went on.
    let mut own = Own::load(link, &store)?;
    let sequence = taken
        .snapshot
        .as_ref()
        .map_or(now.sequence, |made| made.sequence);
    let (at, ahead) = (now_ms(), link.ahead());
    for one in brought.iter().filter(|one| !left_out.contains(&one.path)) {
        let is_changed = changed.contains(&one.path);
        let step = if is_changed {
            step.clone()
        } else {
            String::new()
        };
        own.took(
            &one.path,
            &peer.versions(&one.path),
            &(step, sequence),
            at,
            ahead,
        );
    }
    // Who made or deleted the other files also counts: a third computer may still have
    // them as they were before.
    for (path, versions) in &peer.state.versions {
        if !different.contains(path) && is_shared(path) {
            own.took(path, versions, &(String::new(), sequence), at, ahead);
        }
    }
    own.save(link)
        .context("The files were taken, but the link could not note it")?;
    Ok(taken)
}

/// Whether the other version is in the file, beside it, or the only one.
pub fn how_to_settle(kept: &Kept) -> &'static str {
    match kept {
        Kept::InFile => {
            "Both versions are in the file. Edit it, and delete the lines with <<<<<<<, ======= and >>>>>>>"
        }
        Kept::Beside(_) => {
            "The other version is in otherVersion. Take over what you need, and delete that file"
        }
        Kept::Only => "The version that was changed is here. Delete it if the file is to go",
    }
}
