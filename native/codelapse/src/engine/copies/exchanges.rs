//! Which folder got the files of which other one, and when. Two folders that both
//! hold what a third had at some time can be compared with that, also when they never
//! got anything from each other. A merge needs it when work went on from one copy to
//! another: without it, what one agent built on the lines of the other would look as
//! if both had written those lines.

use super::{List, NO_HASH, Point, adopt, as_hex, is_no_hash};
use crate::diff::{as_text, merge_or_first};
use crate::engine::compare::differing_across;
use crate::engine::objects::sha256;
use crate::engine::snapshot::{Current, Undo};
use crate::engine::tree::Finder;
use crate::engine::{Hash, Store, TreeEntry, steps};
use anyhow::Result;
use hashbrown::HashMap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What the project is called here, where copies go by their IDs.
pub(super) const PROJECT: &str = "";

/// The files of one folder, brought into another one.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Exchange {
    number: u64,
    from: String,
    to: String,
    /// The files as they were in the first folder, in the store of the project.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    pub files: Hash,
    /// The sequence of the newest snapshot in each folder.
    from_at: i64,
    to_at: i64,
    /// The snapshot after it, if it changed anything.
    #[serde(skip_serializing_if = "String::is_empty")]
    step: String,
    /// The exchanges whose files were part of these.
    knows: Vec<u64>,
    /// Those of them that were new to the folder that got them, and this one.
    brought: Vec<u64>,
    /// Those that had been part of these files, until they were taken back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lacks: Vec<u64>,
}

/// A folder, with what it went through up to now or to an earlier time.
pub(super) struct Past {
    id: String,
    current: Current,
    undos: Vec<Undo>,
    until: i64,
}

/// What a folder has of all that was exchanged, by number.
#[derive(Default)]
pub(super) struct Known {
    /// The exchanges whose files are part of its own, and where in its history it got
    /// them last.
    has: BTreeMap<u64, i64>,
    /// Those that it had, until they were taken back.
    lacks: BTreeSet<u64>,
}

impl Past {
    pub fn new(id: &str, store: &Store) -> Past {
        Past {
            id: id.to_owned(),
            current: store.current().clone(),
            undos: steps::undos_for_copies(store),
            until: i64::MAX,
        }
    }

    /// Going only by the current position, which also knows the last undos.
    pub fn of(id: &str, current: Current) -> Past {
        Past {
            id: id.to_owned(),
            undos: current.undos.clone(),
            current,
            until: i64::MAX,
        }
    }

    /// How it was when it had this snapshot.
    pub fn at(mut self, sequence: i64) -> Past {
        self.until = sequence;
        self.current.jumps.retain(|jump| jump.at <= sequence);
        self.undos.retain(|undo| undo.sequence <= sequence);
        self
    }

    /// Which steps are undone, and since when. A step can have been back in between.
    fn undone(&self) -> HashMap<String, i64> {
        let undos = self.undos.iter().rev();
        let undos: Vec<_> = undos
            .filter(|undo| self.current.builds_on(undo.sequence))
            .collect();
        // When a step was last taken back, or brought back.
        let mut touched: HashMap<&str, i64> = HashMap::new();
        for undo in &undos {
            let last = touched.get(&undo.id[..]).copied();
            let last = last.unwrap_or(0).max(undo.sequence);
            for step in &undo.steps {
                let at = touched.entry(step).or_insert(last);
                *at = last.max(*at);
            }
        }
        let undone = steps::still_undone(undos.into_iter().rev().cloned());
        let since = |step: String| {
            let at = touched[&step[..]];
            (step, at)
        };
        undone.into_iter().map(since).collect()
    }

    /// The exchanges whose files are part of what is in this folder. In doubt one is
    /// left out: then less can be put together, but nothing is taken for old.
    pub fn known(&self, all: &[Exchange]) -> Known {
        let undone = self.undone();
        let is_part = |at: i64| at <= self.until && self.current.builds_on(at);
        let of_this = all.iter().filter(|one| one.from == self.id);
        let of_this = of_this.map(|one| (one, one.from_at));
        let into_this = || all.iter().filter(|one| one.to == self.id);
        let got = into_this().filter(|one| !undone.contains_key(&one.step) && is_part(one.to_at));

        // From when to when this folder lacked something, and what.
        let mut gaps: Vec<(i64, i64, &[u64])> = Vec::new();
        for one in into_this() {
            if let Some(since) = undone.get(&one.step) {
                gaps.push((one.to_at, *since, &one.brought));
            }
        }
        for one in got.clone().filter(|one| !one.lacks.is_empty()) {
            gaps.push((i64::MIN, one.to_at, &one.lacks));
        }

        let mut known = Known::default();
        for (exchange, at) in of_this.chain(got.map(|one| (one, one.to_at))) {
            if !is_part(at) {
                continue;
            }
            for number in exchange.knows.iter().chain([&exchange.number]) {
                let Some(one) = find(all, *number) else {
                    continue;
                };
                let holds = |number: &u64| *number == one.number || one.knows.contains(number);
                let is_gone = |(from, to, lacks): &(i64, i64, &[u64])| {
                    *from <= at && at < *to && lacks.iter().any(holds)
                };
                if !gaps.iter().any(is_gone) {
                    let last = known.has.entry(*number).or_insert(at);
                    *last = at.max(*last);
                }
            }
        }
        let lacks = gaps.iter().flat_map(|(_, _, lacks)| lacks.iter());
        let lacks = lacks.filter(|number| !known.has.contains_key(number));
        known.lacks = lacks.copied().collect();
        known
    }
}

fn find(all: &[Exchange], number: u64) -> Option<&Exchange> {
    all.iter().find(|one| one.number == number)
}

/// What one folder is about to get from another.
pub(super) struct Start {
    pub from: String,
    pub to: String,
    pub from_at: i64,
    /// What each of them knew before.
    pub knows: Known,
    pub known: Known,
}

impl Start {
    /// The copies that took this work and brought it on, since the folder that gets it
    /// had it last from here.
    pub fn carriers(&self, all: &[Exchange]) -> BTreeSet<String> {
        let known = || {
            self.known
                .has
                .keys()
                .filter_map(|number| find(all, *number))
        };
        let of_this = || known().filter(|one| one.from == self.from);
        let direct = of_this().filter(|one| one.to == self.to);
        let last = direct.map(|one| one.from_at).max().unwrap_or(0);
        let carried = of_this().filter(|one| one.to != self.to && one.from_at > last);
        carried.map(|one| one.to.clone()).collect()
    }

    /// The other copies whose work is part of this and new to the folder that gets it.
    pub fn others(&self, all: &[Exchange]) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for number in self.knows.has.keys() {
            let Some(one) = find(all, *number) else {
                continue;
            };
            let is_copy = one.from != PROJECT && one.from != self.from && one.from != self.to;
            let mut had = self
                .known
                .has
                .keys()
                .filter_map(|number| find(all, *number));
            // It can have got the same or more from that copy itself.
            if is_copy && !had.any(|had| had.from == one.from && had.from_at >= one.from_at) {
                found.insert(one.from.clone());
            }
        }
        found
    }
}

impl List {
    pub(super) fn note(&mut self, start: Start, files: Hash, to_at: i64, step: String) {
        /// Each keeps content in the store that nothing else may need any more.
        const MOST: usize = 100;
        let all = &mut self.exchanges;
        let number = all.iter().map(|one| one.number).max().unwrap_or(0) + 1;
        let knows: Vec<_> = start.knows.has.into_keys().collect();
        let new = knows.iter().copied().chain([number]);
        // What went back in one folder goes back in the other only if they had it
        // together. If that came through a third one, it stays.
        let is_whole = all.first().is_none_or(|one| one.number == 1);
        let between = || {
            all.iter().filter(|one| {
                let ends = [&one.from, &one.to];
                ends.contains(&&start.from) && ends.contains(&&start.to)
            })
        };
        let had_both = |lost: &u64| {
            !is_whole || between().any(|one| one.number == *lost || one.knows.contains(lost))
        };
        let lacks = start.knows.lacks.into_iter();
        let lacks = lacks.filter(|lost| had_both(lost)).collect();
        all.push(Exchange {
            number,
            files,
            to_at,
            step,
            brought: new
                .filter(|one| !start.known.has.contains_key(one))
                .collect(),
            knows,
            lacks,
            from: start.from,
            to: start.to,
            from_at: start.from_at,
        });
        let old = all.len().saturating_sub(MOST);
        all.drain(..old);
    }

    /// Where a copy began has to be known, also if that was forgotten since.
    pub(super) fn complete(&mut self) {
        let mut missing = Vec::new();
        for copy in &self.copies {
            let is_known = self.exchanges.iter().any(|one| one.to == copy.id);
            let last = copy.points.iter().rfind(|point| point.base != NO_HASH);
            if let (false, Some(point)) = (is_known, last) {
                missing.push((copy.id.clone(), point.clone()));
            }
        }
        for (id, point) in missing {
            let Point {
                base,
                project_at,
                copy_at,
                ..
            } = point;
            let start = Start {
                from: PROJECT.into(),
                to: id,
                from_at: project_at,
                knows: Known::default(),
                known: Known::default(),
            };
            self.note(start, base, copy_at, String::new());
        }
        // A removed copy can come back.
        if self.copies.is_empty() && self.removed.is_empty() {
            self.exchanges.clear();
        }
    }
}

/// What two folders both had of a file.
pub enum Had {
    File(TreeEntry, Vec<u8>),
    /// Both had it at some time, and then both lacked it.
    Deleted,
    /// Neither is known.
    Unclear,
}

/// The files that two folders both had, from those they had last to older ones.
pub struct Common<'a> {
    project: &'a Store,
    /// The store of the folder that is to be changed.
    to: &'a Store,
    folders: [Current; 2],
    /// The exchanges, and where each folder had their files last.
    all: Vec<(Exchange, [i64; 2])>,
    finder: Finder<'a>,
}

impl<'a> Common<'a> {
    /// For folders of which only the files that both had last are known.
    pub fn none(store: &'a Store) -> Common<'a> {
        Common {
            project: store,
            to: store,
            folders: Default::default(),
            all: Vec::new(),
            finder: Finder::new(store),
        }
    }

    pub(super) fn new(
        project: &'a Store,
        to: &'a Store,
        folders: [Current; 2],
        exchanges: &[Exchange],
        known: [&Known; 2],
    ) -> Common<'a> {
        let both = known[0].has.iter().rev();
        let both = both.filter_map(|(number, at)| {
            let exchange = find(exchanges, *number)?;
            Some((exchange.clone(), [*at, *known[1].has.get(number)?]))
        });
        Common {
            project,
            to,
            folders,
            all: both.collect(),
            finder: Finder::new(project),
        }
    }

    /// The listing of what both had last, in the store of the project.
    pub fn last(&self) -> Option<Hash> {
        self.all.first().map(|(exchange, _)| exchange.files)
    }

    /// Whether the file is still what it became after that. It can have gone back alone.
    fn holds(&self, path: &str, at: &[i64; 2]) -> bool {
        let mut sides = self.folders.iter().zip(at);
        sides.all(|(current, at)| !current.went_back_alone(path, *at))
    }

    /// A file with all that both had of it, and its content. When work goes back and
    /// forth, each exchange can hold some that the others lack. Both had what is in any
    /// of them, so it does not matter which one counts where they differ in the same
    /// lines. But one that is part of another is old: it can have what was taken back.
    pub fn version(&self, path: &str) -> Had {
        /// Work that went back and forth more often is put together less well.
        const DEEPEST: usize = 6;
        let held = self.all.iter().filter(|(_, at)| self.holds(path, at));
        self.version_in(path, &held.map(|(one, _)| one).collect::<Vec<_>>(), DEEPEST)
    }

    /// The files that are not in all exchanges as in this listing, which is in the
    /// store of the folder that is to be changed or in that of the project. These have
    /// to be looked at even if one folder has them as listed: it can have taken back
    /// what the other one got through a third.
    pub fn other_than(&self, listing: Hash) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        let mut within: BTreeSet<u64> = BTreeSet::new();
        for (exchange, _) in &self.all {
            if within.contains(&exchange.number) {
                continue;
            }
            within.extend(&exchange.knows);
            let paths = differing_across(self.project, Some(self.to), listing, exchange.files)?;
            found.extend(paths.into_iter().map(|(path, ..)| path));
        }
        Ok(found)
    }

    /// The same for some of the exchanges, the last ones first.
    fn version_in(&self, path: &str, all: &[&Exchange], depth: usize) -> Had {
        let file_in = |exchange: &Exchange| self.finder.find_file(&exchange.files, path);
        let mut within: BTreeSet<u64> = BTreeSet::new();
        let mut found: Option<(TreeEntry, Vec<u8>)> = None;
        let mut is_deleted = false;
        for exchange in all {
            if within.contains(&exchange.number) {
                continue;
            }
            let numbers = exchange.knows.iter().chain([&exchange.number]);
            let others: BTreeSet<u64> = numbers.copied().collect();
            let Some(file) = file_in(exchange) else {
                let mut older = all.iter().filter(|one| others.contains(&one.number));
                if older.any(|one| file_in(one).is_some()) {
                    is_deleted = true;
                    within.extend(others);
                }
                continue;
            };
            let Ok(data) = self.project.objects.get(&file.hash) else {
                return Had::Unclear;
            };
            found = Some(match found {
                None => (file, data),
                Some((first, had)) if first.hash == file.hash => (first, had),
                Some((first, had)) => {
                    if !first.kind.is_regular() || !file.kind.is_regular() {
                        return Had::Unclear;
                    }
                    let both = all
                        .iter()
                        .copied()
                        .filter(|one| within.contains(&one.number) && others.contains(&one.number));
                    let both: Vec<_> = both.collect();
                    let base = if depth > 0 {
                        self.version_in(path, &both, depth - 1)
                    } else {
                        Had::Unclear
                    };
                    let base = match base {
                        Had::File(_, data) => data,
                        _ => Vec::new(),
                    };
                    let texts = (as_text(&base), as_text(&had), as_text(&data));
                    let (Some(base), Some(had), Some(data)) = texts else {
                        return Had::Unclear;
                    };
                    let data = merge_or_first(base, had, data).into_bytes();
                    let (hash, size) = (sha256(&data), data.len() as i64);
                    (
                        TreeEntry {
                            hash,
                            size,
                            ..first
                        },
                        data,
                    )
                }
            });
            within.extend(others);
        }
        match found {
            Some((file, data)) if !is_deleted => Had::File(file, data),
            None if is_deleted => Had::Deleted,
            _ => Had::Unclear,
        }
    }

    /// All files as both had them last, as a listing in the store of the folder that is
    /// to be changed, which holds the files in the listing now.
    pub fn files(&self, now: Hash) -> Result<Hash> {
        let Some((exchange, at)) = self.all.first() else {
            // Nothing is known, so everything counts as new on both sides.
            return Ok(self.to.objects.put_listing(&[]));
        };
        let last = &exchange.files;
        adopt(self.to, self.project, *last, now)?;
        let mut sides = self.folders.iter().zip(at);
        if !sides.any(|(current, at)| current.has_files_back(*at)) {
            return Ok(*last);
        }
        let mut files = self.to.flatten(last)?;
        let paths: Vec<_> = files.keys().cloned().collect();
        for path in paths.into_iter().filter(|path| !self.holds(path, at)) {
            let older = match self.version(&path) {
                Had::File(file, data) => {
                    self.to.objects.put(&data);
                    Some(file)
                }
                _ => None,
            };
            super::set(&mut files, &path, older);
        }
        Ok(self.to.put_files(&files))
    }
}
