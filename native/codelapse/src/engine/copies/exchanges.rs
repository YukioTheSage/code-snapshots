//! Which folder got the files of which other one, and when. Two folders that both
//! hold what a third had at some time can be compared with that, also when they never
//! got anything from each other. A merge needs it when work went on from one copy to
//! another: without it, what one agent built on the lines of the other would look as
//! if both had written those lines.

use super::{List, NO_HASH, Point, adopt, as_hex, is_no_hash};
use crate::diff::{as_text, merge, merge_or_first};
use crate::engine::change::is_same;
use crate::engine::compare::differing_across;
use crate::engine::objects::sha256;
use crate::engine::snapshot::{Current, Undo};
use crate::engine::tree::Finder;
use crate::engine::{Hash, Store, TreeEntry, steps};
use crate::util::now_ms;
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
    pub from: String,
    pub to: String,
    /// The files as they were in the first folder, in the store of the project.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    pub files: Hash,
    /// The sequence of the newest snapshot in each folder.
    from_at: i64,
    pub to_at: i64,
    /// When it was, in ms. Older lists do not say it.
    pub time: i64,
    /// How much git had noted of its HEAD in the project by then, in bytes.
    pub git_log: u64,
    /// The snapshot after it, if it changed anything.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub step: String,
    /// The exchanges whose files were part of these.
    knows: Vec<u64>,
    /// Those of them that were new to the folder that got them, and this one.
    brought: Vec<u64>,
    /// Those that had been part of these files, until they were taken back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lacks: Vec<u64>,
    /// The exchanges with which those had come.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    undone: Vec<u64>,
    /// Exchanges that are part of these files too, but without what others had brought
    /// before. Those are named, as the first folder had undone them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    partly: BTreeMap<u64, BTreeSet<u64>>,
    /// Single files that the first folder did not have as in these exchanges, as git had
    /// taken them back.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    without: BTreeMap<u64, BTreeSet<String>>,
    /// The files of the second folder before and after the step, in the store of the
    /// project.
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    pub before: Hash,
    #[serde(with = "as_hex", skip_serializing_if = "is_no_hash")]
    pub after: Hash,
}

impl Exchange {
    /// All whose files are in these, wholly or partly, and this one.
    fn numbers(&self) -> impl Iterator<Item = u64> {
        let knows = self.knows.iter().chain(self.partly.keys());
        knows.chain([&self.number]).copied()
    }
}

/// What a folder lacked, and from when to when.
struct Gap<'a> {
    from: i64,
    to: i64,
    lacks: &'a [u64],
    /// The exchanges that were undone.
    undone: Vec<u64>,
}

/// A folder, with what it went through up to now or to an earlier time.
#[derive(Clone)]
pub(super) struct Past {
    id: String,
    current: Current,
    undos: Vec<Undo>,
    until: i64,
}

/// Sequences of snapshots in a folder.
type Places = BTreeSet<i64>;

/// What a folder has of all that was exchanged, by number.
#[derive(Default)]
pub(super) struct Known {
    /// The exchanges whose files are part of its own, and where in its history it had
    /// them. A single file can go back to before the last of these places.
    has: BTreeMap<u64, Places>,
    /// The same for those of which it has all but what these others had brought, which it
    /// has undone. Only the last place counts there.
    partly: BTreeMap<u64, (i64, BTreeSet<u64>)>,
    /// Those that it had until they were taken back, and the exchanges with which they
    /// had come.
    lacks: BTreeMap<u64, BTreeSet<u64>>,
    /// Single files that git took back, or that came here from a folder where it had.
    without: BTreeMap<u64, BTreeSet<String>>,
}

/// What exchanges did not bring of others that are in them, by number and place.
type Missing = HashMap<(u64, i64), BTreeSet<String>>;

impl Known {
    /// Notes which files this folder lacks of what it has otherwise.
    fn leave_out(&mut self, current: &Current, missing: &Missing) {
        let by_git = current.jumps.iter().filter(|jump| jump.by_git);
        let files = by_git.flat_map(|jump| &jump.files);
        let files: BTreeSet<&String> = files.chain(missing.values().flatten()).collect();
        if files.is_empty() {
            return;
        }
        let whole = self.has.iter().map(|(number, at)| (number, at.clone()));
        let partly = self.partly.iter();
        let partly = partly.map(|(number, (at, _))| (number, Places::from([*at])));
        for (number, places) in whole.chain(partly) {
            let has = |path: &str, at: i64| {
                current.file_builds_on(path, at, at)
                    && !missing
                        .get(&(*number, at))
                        .is_some_and(|files| files.contains(path))
            };
            let lost = files
                .iter()
                .filter(|path| !places.iter().any(|at| has(path, *at)));
            let lost: BTreeSet<String> = lost.map(|path| (*path).clone()).collect();
            if !lost.is_empty() {
                self.without.insert(*number, lost);
            }
        }
    }

    fn numbers(&self) -> impl Iterator<Item = &u64> {
        self.has.keys().chain(self.partly.keys())
    }

    fn knows(&self, number: &u64) -> bool {
        self.has.contains_key(number) || self.partly.contains_key(number)
    }

    /// Where it had the files of one, and what it lacks of them.
    fn part(&self, number: &u64) -> Option<(Places, BTreeSet<u64>)> {
        let whole = self.has.get(number).map(|at| (at.clone(), BTreeSet::new()));
        let partly = self.partly.get(number);
        whole.or_else(|| partly.map(|(at, lost)| (Places::from([*at]), lost.clone())))
    }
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
    pub fn undone(&self) -> HashMap<String, i64> {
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

        let mut gaps: Vec<Gap> = Vec::new();
        for one in into_this() {
            if let Some(since) = undone.get(&one.step) {
                gaps.push(Gap {
                    from: one.to_at,
                    to: *since,
                    lacks: &one.brought,
                    undone: vec![one.number],
                });
            }
        }
        for one in got.clone().filter(|one| !one.lacks.is_empty()) {
            gaps.push(Gap {
                from: i64::MIN,
                to: one.to_at,
                lacks: &one.lacks,
                undone: one.undone.clone(),
            });
        }
        let mut known = Known::default();
        let mut passed_on: Vec<(u64, i64)> = Vec::new();
        let mut missing = Missing::new();
        for (exchange, at) in of_this.chain(got.map(|one| (one, one.to_at))) {
            if !is_part(at) {
                continue;
            }
            let gaps = || gaps.iter().filter(|gap| gap.from <= at && at < gap.to);
            for number in exchange.numbers() {
                let Some(one) = find(all, number) else {
                    continue;
                };
                let mut without = exchange.partly.get(&number).cloned().unwrap_or_default();
                let mut is_gone = false;
                for gap in gaps() {
                    if gap.lacks.contains(&number) {
                        is_gone = true;
                    } else if one.numbers().any(|part| gap.lacks.contains(&part)) {
                        is_gone |= gap.undone.is_empty();
                        without.extend(&gap.undone);
                    }
                }
                if is_gone || !without.iter().all(|one| is_clear(all, *one)) {
                    continue;
                }
                let none = BTreeSet::new();
                let lost = exchange.without.get(&number).unwrap_or(&none);
                missing
                    .entry((number, at))
                    .and_modify(|known| known.retain(|path| lost.contains(path)))
                    .or_insert_with(|| lost.clone());
                if without.is_empty() && exchange.from == self.id && number != exchange.number {
                    passed_on.push((number, at));
                } else if without.is_empty() {
                    known.has.entry(number).or_default().insert(at);
                } else {
                    let last = known.partly.entry(number).or_insert((at, without.clone()));
                    if at >= last.0 {
                        *last = (at, without);
                    }
                }
            }
        }
        // It had these before it gave them to somebody, and a file can have gone back in
        // between. So that counts only if nothing else is known.
        passed_on.retain(|(number, _)| !known.has.contains_key(number));
        for (number, at) in passed_on {
            known.has.entry(number).or_default().insert(at);
        }
        let has = &known.has;
        known.partly.retain(|number, _| !has.contains_key(number));
        for gap in &gaps {
            for number in gap.lacks {
                if !known.has.contains_key(number) && !known.partly.contains_key(number) {
                    let undone = known.lacks.entry(*number).or_default();
                    undone.extend(&gap.undone);
                }
            }
        }
        known.leave_out(&self.current, &missing);
        known
    }
}

/// Whether a merge may take from one folder what another one has undone. It does not if
/// the files of that step are known. Else that is in doubt, if one gave it to the other.
fn may_go(all: &[Exchange], number: u64, folders: [&str; 2]) -> bool {
    let is_between = |one: &&Exchange| {
        let ends = [&one.from[..], &one.to[..]];
        ends == folders || ends == [folders[1], folders[0]]
    };
    let mut between = all.iter().filter(is_between);
    !is_clear(all, number)
        && (all.first().is_some_and(|one| one.number > 1)
            || between.any(|one| one.number == number || one.knows.contains(&number)))
}

/// Without its files from before and after, nobody can say what a step brought.
fn is_clear(all: &[Exchange], number: u64) -> bool {
    find(all, number).is_some_and(|one| (one.before, one.after) != (NO_HASH, NO_HASH))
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
    /// Whether the folder that gets it knows of all that went between copies as well.
    pub fn is_seen(&self, all: &[Exchange]) -> bool {
        let is_new = |number: &u64| {
            let is_of_copy = find(all, *number).is_some_and(|one| one.from != PROJECT);
            is_of_copy && !self.known.knows(number)
        };
        !self.knows.numbers().any(is_new)
    }

    /// The copies that took this work and brought it on, since the folder that gets it
    /// had it last from here.
    pub fn carriers(&self, all: &[Exchange]) -> BTreeSet<String> {
        let known = || self.known.numbers().filter_map(|number| find(all, *number));
        let of_this = || known().filter(|one| one.from == self.from);
        let direct = of_this().filter(|one| one.to == self.to);
        let last = direct.map(|one| one.from_at).max().unwrap_or(0);
        let carried = of_this().filter(|one| one.to != self.to && one.from_at > last);
        carried.map(|one| one.to.clone()).collect()
    }

    /// The other copies whose work is part of this and new to the folder that gets it.
    pub fn others(&self, all: &[Exchange]) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for number in self.knows.numbers() {
            let Some(one) = find(all, *number) else {
                continue;
            };
            let is_copy = one.from != PROJECT && one.from != self.from && one.from != self.to;
            let mut had = self.known.numbers().filter_map(|number| find(all, *number));
            // It can have got the same or more from that copy itself.
            if is_copy && !had.any(|had| had.from == one.from && had.from_at >= one.from_at) {
                found.insert(one.from.clone());
            }
        }
        found
    }
}

impl List {
    /// All exchanges, and the snapshots to which these folders went back, if the way they
    /// left was given to somebody. Whoever got a later state had these files too.
    pub(super) fn with_places_gone_back_to(
        &self,
        project: &Store,
        folders: [(&str, &Store); 2],
    ) -> Result<Vec<Exchange>> {
        let mut all = self.exchanges.clone();
        let mut next = all.iter().map(|one| one.number).max().unwrap_or(0) + 1;
        for (id, store) in folders {
            let past = Past::new(id, store);
            let gone_back_to: BTreeSet<i64> = store.current().jumps.iter().map(|j| j.to).collect();
            for place in gone_back_to {
                let mut snapshots = store.snapshots().iter();
                let snapshot = snapshots.find(|one| one.sequence == place);
                let Some(snapshot) = snapshot.filter(|one| one.is_whole() && !one.is_selective)
                else {
                    continue;
                };
                let of_this = |one: &&Exchange| one.from == id;
                if all.iter().filter(of_this).any(|one| one.from_at == place) {
                    continue;
                }
                let known = past.clone().at(place).known(&all);
                if !known.partly.is_empty() {
                    continue;
                }
                let knows: Vec<u64> = known.has.into_keys().collect();
                // What was taken back between the two is not in the later one.
                let has_all = |one: &Exchange| {
                    let has = |number: &u64| *number == one.number || one.knows.contains(number);
                    knows.iter().all(has)
                };
                let came_from = |one: &&Exchange| {
                    one.from_at > place && past.clone().at(one.from_at).current.builds_on(place)
                };
                let later = all.iter().filter(of_this).filter(came_from);
                let mut within: BTreeSet<u64> = later
                    .filter(|one| has_all(one))
                    .map(|one| one.number)
                    .collect();
                let first = all.iter().position(|one| within.contains(&one.number));
                let Some(first) = first else {
                    continue;
                };
                adopt(project, store, snapshot.root, all[first].files)?;
                for one in &mut all[first..] {
                    let is_later = |number: &u64| within.contains(number);
                    if is_later(&one.number) || one.knows.iter().any(is_later) && has_all(one) {
                        one.knows.push(next);
                        within.insert(one.number);
                    }
                }
                let place = Exchange {
                    number: next,
                    from: id.to_owned(),
                    // Nobody got it like this.
                    to: "-".into(),
                    files: snapshot.root,
                    from_at: place,
                    knows,
                    ..Exchange::default()
                };
                all.insert(first, place);
                next += 1;
            }
        }
        Ok(all)
    }

    pub(super) fn note(
        &mut self,
        start: Start,
        files: Hash,
        to_at: i64,
        step: String,
        [before, after]: [Hash; 2],
    ) {
        /// Each keeps content in the store that nothing else may need any more.
        const MOST: usize = 100;
        let all = &mut self.exchanges;
        let number = all.iter().map(|one| one.number).max().unwrap_or(0) + 1;
        let new = start.knows.numbers().copied().chain([number]);
        let new = new.filter(|one| !start.known.knows(one)).collect();
        let (mut lacks, mut undone) = (Vec::new(), BTreeSet::new());
        for (number, steps) in start.knows.lacks {
            let may_go = |step: &u64| may_go(all, *step, [&start.from, &start.to]);
            let steps: Vec<u64> = steps.into_iter().filter(may_go).collect();
            if !steps.is_empty() {
                lacks.push(number);
                undone.extend(steps);
            }
        }
        let partly = start.knows.partly.into_iter();
        all.push(Exchange {
            number,
            files,
            to_at,
            time: now_ms(),
            git_log: 0,
            step,
            before,
            after,
            brought: new,
            knows: start.knows.has.into_keys().collect(),
            partly: partly.map(|(one, (_, without))| (one, without)).collect(),
            lacks,
            undone: undone.into_iter().collect(),
            without: start.knows.without,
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
            self.note(start, base, copy_at, String::new(), [NO_HASH; 2]);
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

/// Exchanges that one of the folders has undone, each with the files before and after it.
type Undone = BTreeMap<u64, [Hash; 2]>;

/// An exchange whose files two folders both had.
struct Shared {
    exchange: Exchange,
    /// Where each folder had them.
    at: [Places; 2],
    /// Single files that one of them does not have like this.
    without: BTreeSet<String>,
    /// Both had its files only without what these had brought.
    undone: Undone,
    /// The same for others whose files are partly in it.
    partly: BTreeMap<u64, Undone>,
    /// This and the exchanges in it, but not those that came with what was undone. If both
    /// folders have one of these all the same, they have it from elsewhere.
    includes: BTreeSet<u64>,
}

impl Shared {
    /// What is undone in it if it is seen as a part of these, which can lack more of it.
    fn as_in(&self, undone: &Undone, heads: &[(&Shared, &Undone)]) -> Undone {
        let mut all = undone.clone();
        for (head, lost) in heads {
            let lost = lost
                .iter()
                .filter(|(one, _)| self.exchange.numbers().any(|part| part == **one));
            let partly = head.partly.get(&self.exchange.number);
            all.extend(lost.chain(partly.into_iter().flatten()));
        }
        all
    }
}

/// A file in an exchange. What was undone in it may have to be taken out first, and then
/// this has its content too.
type Part = Option<(TreeEntry, Option<Vec<u8>>)>;

/// The files that two folders both had, from those they had last to older ones.
pub struct Common<'a> {
    project: &'a Store,
    /// The store of the folder that is to be changed.
    to: &'a Store,
    folders: [Current; 2],
    /// The last ones first.
    all: Vec<Shared>,
    finder: Finder<'a>,
}

/// Puts together what two folders both had at two times, of which none was before the
/// other. base is what they had before both.
fn both_versions(first: Had, second: Had, base: impl FnOnce() -> Had) -> Had {
    match (first, second) {
        (Had::Deleted, Had::Deleted) => Had::Deleted,
        (Had::File(first, had), Had::File(second, _)) if first.hash == second.hash => {
            Had::File(first, had)
        }
        (Had::File(first, had), Had::File(second, data)) => {
            if !first.kind.is_regular() || !second.kind.is_regular() {
                return Had::Unclear;
            }
            let base = match base() {
                Had::File(_, data) => data,
                _ => Vec::new(),
            };
            let texts = (as_text(&base), as_text(&had), as_text(&data));
            let (Some(base), Some(had), Some(data)) = texts else {
                return Had::Unclear;
            };
            let data = merge_or_first(base, had, data).into_bytes();
            let (hash, size) = (sha256(&data), data.len() as i64);
            Had::File(
                TreeEntry {
                    hash,
                    size,
                    ..first
                },
                data,
            )
        }
        (Had::Deleted, Had::File(file, data)) | (Had::File(file, data), Had::Deleted) => {
            match base() {
                Had::File(before, _) if before.hash == file.hash => Had::Deleted,
                // It was made again.
                Had::Deleted => Had::File(file, data),
                _ => Had::Unclear,
            }
        }
        _ => Had::Unclear,
    }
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
        let both = exchanges.iter().rev().filter_map(|exchange| {
            let [mine, theirs] = known.map(|known| known.part(&exchange.number));
            let ((mine, lost), (theirs, lost_there)) = (mine?, theirs?);
            let lost: BTreeSet<_> = lost.union(&lost_there).copied().collect();
            let without = known.map(|known| known.without.get(&exchange.number));
            let mut includes: BTreeSet<u64> = exchange.numbers().collect();
            for one in lost.iter().filter_map(|number| find(exchanges, *number)) {
                includes.retain(|number| !one.brought.contains(number));
            }
            let around = |all: &BTreeSet<u64>| -> Option<Undone> {
                let find = |number: &u64| {
                    let one = find(exchanges, *number)?;
                    Some((*number, [one.before, one.after]))
                };
                all.iter().map(find).collect()
            };
            let partly = exchange.partly.iter();
            let partly = partly.filter_map(|(number, lost)| Some((*number, around(lost)?)));
            Some(Shared {
                at: [mine, theirs],
                without: without.into_iter().flatten().flatten().cloned().collect(),
                undone: around(&lost)?,
                partly: partly.collect(),
                includes,
                exchange: exchange.clone(),
            })
        });
        Common {
            project,
            to,
            folders,
            all: both.collect(),
            finder: Finder::new(project),
        }
    }

    /// What both had last, and still have all of.
    fn last_whole(&self) -> Option<&Shared> {
        self.all.iter().find(|one| one.undone.is_empty())
    }

    /// The listing of what both had last, in the store of the project.
    pub fn last(&self) -> Option<Hash> {
        self.last_whole().map(|one| one.exchange.files)
    }

    /// The file as it is in an exchange, without what was undone since. Nothing if that
    /// cannot be told.
    fn part(&self, one: &Shared, undone: &Undone, path: &str) -> Option<Part> {
        let find = |listing: &Hash| match *listing {
            NO_HASH => None,
            _ => self.finder.find_file(listing, path),
        };
        let mut file = find(&one.exchange.files).map(|file| (file, None));
        for [before, after] in undone.values().rev() {
            let (before, after) = (find(before), find(after));
            let now = file.as_ref().map(|(file, _)| file);
            if is_same(before.as_ref(), after.as_ref()) || is_same(now, before.as_ref()) {
                continue;
            }
            if is_same(now, after.as_ref()) {
                file = before.map(|file| (file, None));
                continue;
            }
            let (Some((mut now, data)), Some(before), Some(after)) = (file, before, after) else {
                return None;
            };
            let read = |entry: &TreeEntry| self.project.objects.get(&entry.hash).ok();
            if ![&now, &before, &after]
                .iter()
                .all(|file| file.kind.is_regular())
            {
                return None;
            }
            let mine = match data {
                Some(data) => data,
                None => read(&now)?,
            };
            let (before, after) = (read(&before)?, read(&after)?);
            let text = merge(as_text(&after)?, as_text(&mine)?, as_text(&before)?)?;
            let data = text.into_bytes();
            (now.hash, now.size) = (sha256(&data), data.len() as i64);
            file = Some((now, Some(data)));
        }
        Some(file)
    }

    /// Whether the file still builds on what it was then. It can have gone back alone, to
    /// before that or only to a snapshot since.
    fn holds(&self, path: &str, one: &Shared) -> bool {
        let mut sides = self.folders.iter().zip(&one.at);
        !one.without.contains(path)
            && sides.all(|(current, places)| {
                let mut places = places.iter().rev();
                places.any(|at| current.file_builds_on(path, *at, *at))
            })
    }

    /// A file with all that both had of it, and its content. When work goes back and
    /// forth, each exchange can hold some that the others lack. Both had what is in any
    /// of them, so it does not matter which one counts where they differ in the same
    /// lines. But one that is part of another is old: it can have what was taken back.
    pub fn version(&self, path: &str) -> Had {
        /// Work that went back and forth more often is put together less well.
        const DEEPEST: usize = 6;
        let held = self.all.iter().filter(|one| self.holds(path, one));
        let is_clear =
            |one: &&Shared| one.undone.is_empty() || self.part(one, &one.undone, path).is_some();
        let clear = held.filter(is_clear);
        let clear = clear.map(|one| (one, one.undone.clone()));
        self.version_in(path, &clear.collect::<Vec<_>>(), DEEPEST)
    }

    /// The files that are not in all exchanges as in this listing, which is in the
    /// store of the folder that is to be changed or in that of the project. These have
    /// to be looked at even if one folder has them as listed: it can have taken back
    /// what the other one got through a third.
    pub fn other_than(&self, listing: Hash) -> Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        let mut within: BTreeSet<u64> = BTreeSet::new();
        for Shared {
            exchange,
            undone,
            includes,
            ..
        } in &self.all
        {
            if within.contains(&exchange.number) {
                continue;
            }
            within.extend(includes);
            let undone = undone.values().map(|[before, after]| (*before, *after));
            for (old, new) in [(listing, exchange.files)].into_iter().chain(undone) {
                let paths = differing_across(self.project, Some(self.to), old, new)?;
                found.extend(paths.into_iter().map(|(path, ..)| path));
            }
        }
        Ok(found)
    }

    /// The same for some of the exchanges, the last ones first.
    fn version_in(&self, path: &str, all: &[(&Shared, Undone)], depth: usize) -> Had {
        let file_in = |one: &Shared, undone: &Undone| self.part(one, undone, path).flatten();
        // Those so far, with what was undone in them.
        let mut heads: Vec<(&Shared, &Undone)> = Vec::new();
        let mut within: BTreeSet<u64> = BTreeSet::new();
        let mut found = Had::Unclear;
        for (one, undone) in all {
            if within.contains(&one.exchange.number) {
                continue;
            }
            let others = &one.includes;
            let this = match file_in(one, undone) {
                Some((file, data)) => {
                    let data = data.or_else(|| self.project.objects.get(&file.hash).ok());
                    let Some(data) = data else {
                        return Had::Unclear;
                    };
                    Had::File(file, data)
                }
                None => {
                    let mut older = all
                        .iter()
                        .filter(|(older, _)| others.contains(&older.exchange.number));
                    let had_it = |(older, lost): &(&Shared, Undone)| {
                        file_in(older, &older.as_in(lost, &[(one, undone)])).is_some()
                    };
                    // One of them still has it from a step that the other one has undone.
                    let is_undone = !undone.is_empty()
                        && self.finder.find_file(&one.exchange.files, path).is_some();
                    if !is_undone && !older.any(had_it) {
                        // It was never there.
                        continue;
                    }
                    Had::Deleted
                }
            };
            let is_first = heads.is_empty();
            heads.push((one, undone));
            found = if is_first {
                this
            } else {
                let base = || {
                    let both = all.iter().filter(|(older, _)| {
                        let number = &older.exchange.number;
                        within.contains(number) && others.contains(number)
                    });
                    let both = both.map(|(older, lost)| (*older, older.as_in(lost, &heads)));
                    let is_clear = |(older, lost): &(&Shared, Undone)| {
                        lost.is_empty() || self.part(older, lost, path).is_some()
                    };
                    let both: Vec<_> = both.filter(is_clear).collect();
                    match depth {
                        0 => Had::Unclear,
                        _ => self.version_in(path, &both, depth - 1),
                    }
                };
                match both_versions(found, this, base) {
                    Had::Unclear => return Had::Unclear,
                    both => both,
                }
            };
            within.extend(others);
        }
        found
    }

    /// All files as both had them last, as a listing in the store of the folder that is
    /// to be changed, which holds the files in the listing now.
    pub fn files(&self, now: Hash) -> Result<Hash> {
        let Some(last_whole) = self.last_whole() else {
            // Nothing is known, so everything counts as new on both sides.
            return Ok(self.to.objects.put_listing(&[]));
        };
        let Shared {
            exchange,
            at,
            without,
            ..
        } = last_whole;
        let last = &exchange.files;
        adopt(self.to, self.project, *last, now)?;
        let mut sides = self.folders.iter().zip(at);
        let is_back = |(current, at): (&Current, &Places)| {
            at.last().is_some_and(|last| current.has_files_back(*last))
        };
        if !sides.any(is_back) && without.is_empty() {
            return Ok(*last);
        }
        let mut files = self.to.flatten(last)?;
        let paths: Vec<_> = files.keys().cloned().collect();
        for path in paths
            .into_iter()
            .filter(|path| !self.holds(path, last_whole))
        {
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
