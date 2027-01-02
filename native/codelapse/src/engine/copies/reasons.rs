//! Lines that a merge brings keep the request they were written for. The steps stay in the
//! store of the folder where they were done, and that can be deleted. So each request goes
//! along with the lines, noted in the same way as those of steps that a limit deleted.

use crate::diff::{LineDiff, as_text};
use crate::engine::bring::Moved;
use crate::engine::requests::{self, GoneFile, GoneStep, Request, line_hash};
use crate::engine::why::{Origin, explain, is_plain};
use crate::engine::{Hash, Snapshot, Store, TreeEntry};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};

/// A merge waits for this. Of what is above the limits only the merge is known.
const MOST_FILES: usize = 200;
const MOST_BYTES: i64 = 1 << 20;

/// Notes what each request wrote of the lines that this merge brought. `root` has the files
/// as they were in the folder that they are from.
pub fn bring_requests(
    from: &Store,
    root: &Hash,
    to: &Store,
    merge: &Snapshot,
    moved: &[Moved],
) -> Result<()> {
    let Some(step) = &merge.step else {
        return Ok(());
    };
    if !requests::has_some(from) {
        return Ok(());
    }
    let (before, after) = (to.flatten(&step.before)?, to.flatten(&step.after)?);
    let mut found: BTreeMap<(String, String), Vec<GoneFile>> = BTreeMap::new();
    for (path, entry) in after.iter().take(MOST_FILES) {
        let Some(new) = text(to, Some(entry))? else {
            continue;
        };
        let old_name = moved.iter().find(|moved| moved.to == *path);
        let old_name = old_name.map(|moved| &moved.from);
        let old = before
            .get(path)
            .or_else(|| old_name.and_then(|name| before.get(name)));
        let old = text(to, old)?.unwrap_or_default();
        let lines = new.lines().zip(LineDiff::new(&old, &new, false).origins());
        let lines = lines.filter(|(line, origin)| origin.is_none() && !is_plain(line));
        let brought: BTreeSet<u64> = lines.map(|(line, _)| line_hash(line)).collect();
        // It can still have its old name there.
        let mut names = [Some(path), old_name].into_iter().flatten();
        let Some(theirs) = names.find_map(|name| Some((name, from.find_file(root, name)?))) else {
            continue;
        };
        let (name, Some(theirs)) = (theirs.0, text(from, Some(&theirs.1))?) else {
            continue;
        };
        if brought.is_empty() {
            continue;
        }
        let all: Vec<&str> = theirs.lines().collect();
        for part in explain(from, name, &theirs, 0..all.len())? {
            let (request, step) = match part.origin {
                Origin::Gone(request, step) => (request, step),
                Origin::Step(id) => {
                    let step = from.snapshot(&id).and_then(|one| one.step.as_ref());
                    let Some(request) = step.and_then(requests::id_of) else {
                        continue;
                    };
                    (request, id)
                }
                _ => continue,
            };
            let lines = all[part.lines].iter().map(|line| line_hash(line));
            let lines: Vec<u64> = lines.filter(|line| brought.contains(line)).collect();
            if lines.is_empty() {
                continue;
            }
            let files = found.entry((request, step)).or_default();
            match files.last_mut().filter(|file| file.path == *path) {
                Some(file) => file.lines.extend(lines),
                None => files.push(GoneFile {
                    path: path.clone(),
                    lines,
                    ..GoneFile::default()
                }),
            }
        }
    }

    let mut all: BTreeMap<String, (Request, Vec<GoneStep>)> = BTreeMap::new();
    for ((id, step), mut files) in found {
        if !all.contains_key(&id) {
            // Without its text it would lead nowhere.
            let Some(request) = requests::load(from, &id) else {
                continue;
            };
            all.insert(id.clone(), (request, Vec::new()));
        }
        for file in &mut files {
            file.lines.sort_unstable();
            file.lines.dedup();
        }
        let (request, steps) = all.get_mut(&id).expect("it was just put there");
        let old = request.gone.iter().find(|gone| gone.id == step);
        let timestamp = old.map(|gone| gone.timestamp);
        let timestamp = timestamp.or_else(|| Some(from.snapshot(&step)?.timestamp));
        let there = from.snapshot(&step).and_then(|one| one.step.as_ref());
        let overlaps =
            old.is_some_and(|gone| gone.overlaps) || there.is_some_and(|one| one.overlaps);
        steps.push(GoneStep {
            sequence: merge.sequence,
            timestamp: timestamp.unwrap_or(merge.timestamp),
            files,
            merge: merge.id.clone(),
            overlaps,
            id: step,
        });
    }
    for (request, steps) in all.into_values() {
        requests::bring(to, request, steps)?;
    }
    Ok(())
}

/// Nothing if it is not text, or too much of it.
fn text(store: &Store, entry: Option<&TreeEntry>) -> Result<Option<String>> {
    let Some(entry) = entry.filter(|one| one.kind.is_regular() && one.size <= MOST_BYTES) else {
        return Ok(None);
    };
    let data = store.objects.get(&entry.hash)?;
    Ok(as_text(&data).map(str::to_owned))
}
