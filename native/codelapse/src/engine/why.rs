//! Why a line is there: which step of an agent wrote it, and so for which request.
//!
//! A line is followed back from snapshot to snapshot, for as long as it was already in
//! the one before. After an undo or a restore, the one before is not where the files
//! came from, so the line is looked for there instead. Where steps were deleted by a
//! limit, what their requests noted about them has to do.
//!
//! Steps of several agents can overlap. Then a snapshot after the step of one holds what
//! another has already written, whose own step ends later. So what a step says it wrote
//! counts more than in which snapshot it was first.

use super::compare::differing;
use super::requests::{self, line_hash};
use super::snapshot::{COPY, Step};
use super::{Hash, NO_HASH, Snapshot, Store, steps};
use crate::diff::{LineDiff, as_text, likeness};
use crate::path::{base_name, is_under};
use anyhow::Result;
use hashbrown::{HashMap, HashSet};
use std::collections::BTreeMap;
use std::ops::Range;

/// Where a line is from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Origin {
    /// This snapshot is a step of an agent, or a merge of a copy, that wrote it.
    Step(String),
    /// The step is gone, or was done in another folder and merged. These are the IDs of the
    /// request and of the step.
    Gone(String, String),
    /// Somebody or something else wrote it, and this snapshot is the first with it. If
    /// others before it were deleted, or an agent ran a command then, that is not certain.
    Other { snapshot: String, is_certain: bool },
    /// It is in the oldest snapshot there is.
    Oldest(String),
    /// It is in no snapshot yet.
    Unsaved,
}

pub struct Part {
    /// Lines from 0.
    pub lines: Range<usize>,
    pub origin: Origin,
}

/// What is there now, line by line, for the lines that are asked for.
pub fn explain(store: &Store, path: &str, text: &str, asked: Range<usize>) -> Result<Vec<Part>> {
    let snapshots = store.snapshots().iter();
    let mut trace = Trace {
        store,
        line: snapshots.filter(|one| !one.is_selective).collect(),
        texts: HashMap::new(),
        hashes: HashMap::new(),
        noted: None,
        waiting: BTreeMap::new(),
        found: vec![Origin::Unsaved; asked.len()],
    };
    trace.run(path, text, asked.clone())?;
    trace.settle_plain_lines(text, asked.clone());
    trace.doubt_edits_under_way(path);

    let mut parts: Vec<Part> = Vec::new();
    for (at, origin) in asked.zip(trace.found) {
        match parts.last_mut() {
            Some(last) if last.origin == origin => last.lines.end = at + 1,
            _ => parts.push(Part {
                lines: at..at + 1,
                origin,
            }),
        }
    }
    Ok(parts)
}

/// A line in some version, and which of the lines that were asked for it is.
type Followed = Vec<(usize, usize)>;

/// What the request of a deleted step noted about a file.
struct Noted {
    sequence: i64,
    origin: Origin,
    path: String,
    /// What the file was called before the step, if that was something else.
    old_path: String,
    lines: HashSet<u64>,
    /// It came with a merge that was taken back.
    is_undone: bool,
}

struct Trace<'a> {
    store: &'a Store,
    /// All snapshots of the whole project, oldest first.
    line: Vec<&'a Snapshot>,
    texts: HashMap<Hash, Option<String>>,
    /// What each snapshot has under a path.
    hashes: HashMap<String, Vec<Hash>>,
    /// Newest first.
    noted: Option<Vec<Noted>>,
    /// By the place of the snapshot and the path there. The newest comes first, and
    /// lines only ever go to older ones, so this ends.
    waiting: BTreeMap<(usize, String), Followed>,
    found: Vec<Origin>,
}

impl<'a> Trace<'a> {
    fn run(&mut self, path: &str, text: &str, asked: Range<usize>) -> Result<()> {
        let lines: Followed = asked.enumerate().map(|(i, line)| (line, i)).collect();
        let before = self.place_before(self.store.next_sequence(), self.line.len(), path);
        if let Some((before, _)) = before
            && let Some(old) = self.text_in(before, path)?
        {
            // What is left over stays as it is, which is unsaved.
            self.follow(&old, text, lines, before, path);
        }
        while let Some(((at, path), lines)) = self.waiting.pop_last() {
            self.look_at(at, &path, lines)?;
        }
        Ok(())
    }

    /// Lets the lines that are in both go on to the older version. Returns the others.
    fn follow(&mut self, old: &str, new: &str, lines: Followed, to: usize, path: &str) -> Followed {
        let (known, rest) = split(old, new, lines);
        if !known.is_empty() {
            let waiting = self.waiting.entry((to, path.to_owned())).or_default();
            waiting.extend(known);
        }
        rest
    }

    fn look_at(&mut self, at: usize, path: &str, lines: Followed) -> Result<()> {
        let snapshot = self.line[at];
        let hash = self.hash_in(at, path);
        let place = self.place_before(snapshot.sequence, at, path);
        let before = place.map(|(before, _)| before);
        let is_unchanged = before.is_some_and(|before| self.hash_in(before, path) == hash);
        let step = snapshot.step.as_ref();
        let is_of_agent = step.is_some_and(|step| step.undoes.is_empty());
        // How the step that made this snapshot found the file.
        let own = match step.filter(|_| is_of_agent) {
            Some(step) => self.before_step(step, path, &hash)?,
            None => None,
        };
        let mut rest = lines;
        if let Some((_, old)) = &own {
            let text = self.text_of(&hash)?.unwrap_or_default();
            rest = self.take_own(snapshot, path, old, &text, rest);
        }
        if let Some(before) = before.filter(|_| is_unchanged) {
            let waiting = self.waiting.entry((before, path.to_owned()));
            waiting.or_default().extend(rest);
            return Ok(());
        }
        if !is_of_agent && let Some(same) = self.last_with(hash, at, path) {
            // It went back to what it was, in whatever way.
            let waiting = self.waiting.entry((same, path.to_owned()));
            waiting.or_default().extend(rest);
            return Ok(());
        }
        let text = self.text_of(&hash)?.unwrap_or_default();
        let old_path = own.as_ref().map_or(path, |(path, _)| path).to_owned();
        let since = before.map_or(0, |before| self.line[before].sequence);
        let until = snapshot.sequence;
        if let Some(before) = before {
            let names = self.noted_names(&old_path, since, until);
            let mut names = names.iter().rev().map(String::as_str).chain([path]);
            if let Some(name) = names.find(|name| self.hash_in(before, name) != NO_HASH) {
                if let Some(old) = self.text_in(before, name)? {
                    rest = self.follow(&old, &text, rest, before, name);
                }
            } else {
                let gone = Gone::between(self.store, self.line[before].root, snapshot.root)?;
                if let Some((name, old)) = gone.old_name(self.store, path, &hash, &text, true)? {
                    rest = self.follow(&old, &text, rest, before, name);
                }
            }
        }
        if let Some(undo) = step.filter(|_| !is_of_agent) {
            rest = self.look_before_undone(at, undo, path, &text, rest)?;
        }
        let origin = match place {
            Some((_, is_exact)) => Origin::Other {
                snapshot: snapshot.id.clone(),
                is_certain: is_exact && !snapshot.during_command,
            },
            None => Origin::Oldest(snapshot.id.clone()),
        };
        let all: Vec<&str> = text.lines().collect();
        for (line, asked) in rest {
            let text = all.get(line).copied().unwrap_or_default();
            let noted = self.noted_step(text, &old_path, since, until);
            self.found[asked] = match noted {
                Some(noted) => noted,
                None => self
                    .command_then(at, path, text)?
                    .unwrap_or_else(|| origin.clone()),
            };
        }
        Ok(())
    }

    /// The command that was at work when this snapshot was made, if its step, which ended
    /// later, says that it wrote this line.
    fn command_then(&mut self, at: usize, path: &str, line: &str) -> Result<Option<Origin>> {
        if !self.line[at].during_command {
            return Ok(None);
        }
        let mut later = self.line[at + 1..].iter();
        let end = later.position(|one| !one.during_command);
        let end = end.map_or(self.line.len(), |end| at + end + 2);
        for place in at + 1..end {
            let snapshot = self.line[place];
            let step = snapshot.step.as_ref();
            let Some(step) = step.filter(|step| step.undoes.is_empty() && !is_of_copy(step)) else {
                continue;
            };
            let Some(new) = self.store.find_file(&step.after, path) else {
                continue;
            };
            let Some((_, old)) = self.before_step(step, path, &new.hash)? else {
                continue;
            };
            let new = self.text_of(&new.hash)?.unwrap_or_default();
            let origins = LineDiff::new(&old, &new, false).origins();
            let mut lines = new.lines().zip(origins);
            if lines.any(|(one, origin)| origin.is_none() && one == line) {
                return Ok(Some(Origin::Step(snapshot.id.clone())));
            }
        }
        // That step can have been deleted.
        let since = self.line[at].sequence;
        let until = self.line.get(end - 1).map(|one| one.sequence + 1);
        let until = until.unwrap_or(i64::MAX).max(since + 2);
        Ok(self.noted_step(line, path, since, until))
    }

    /// An edit that has not ended can have written what a snapshot has since it began.
    fn doubt_edits_under_way(&mut self, path: &str) {
        let Some(since) = steps::edited_since(self.store, path) else {
            return;
        };
        for origin in &mut self.found {
            if let Origin::Other {
                snapshot,
                is_certain,
            } = origin
            {
                let snapshot = self.store.snapshot(snapshot);
                *is_certain &= snapshot.is_some_and(|one| one.sequence < since);
            }
        }
    }

    /// The lines that the step of this snapshot wrote are from there. Returns the others,
    /// which were in the file when it began, or which somebody else wrote meanwhile.
    fn take_own(
        &mut self,
        snapshot: &Snapshot,
        path: &str,
        old: &str,
        text: &str,
        lines: Followed,
    ) -> Followed {
        let (rest, own) = {
            let origins = LineDiff::new(old, text, false).origins();
            let is_old = |line: usize| !matches!(origins.get(line), Some(None));
            lines
                .into_iter()
                .partition::<Followed, _>(|(line, _)| is_old(*line))
        };
        let all: Vec<&str> = text.lines().collect();
        let is_merge = snapshot.step.as_ref().is_some_and(is_of_copy);
        for (line, asked) in own {
            let text = all.get(line).copied().unwrap_or_default();
            let brought = is_merge.then(|| self.brought_by(snapshot, text, path));
            let origin = brought.flatten();
            self.found[asked] = origin.unwrap_or_else(|| Origin::Step(snapshot.id.clone()));
        }
        rest
    }

    /// The name and the text that a file had when a step began which changed it. The
    /// text is empty if the step made it.
    fn before_step(
        &mut self,
        step: &Step,
        path: &str,
        hash: &Hash,
    ) -> Result<Option<(String, String)>> {
        if self.store.find_file(&step.after, path).is_none() {
            return Ok(None);
        }
        let text = &self.text_of(hash)?.unwrap_or_default();
        let old = self.store.find_file(&step.before, path);
        let gone = Gone::between(self.store, step.before, step.after)?;
        if let Some((name, old)) = gone.old_name(self.store, path, hash, text, old.is_none())? {
            return Ok(Some((name.to_owned(), old)));
        }
        let old = match old {
            Some(old) => self.text_of(&old.hash)?,
            None => None,
        };
        Ok(Some((path.to_owned(), old.unwrap_or_default())))
    }

    /// The snapshot that the files came from which are in the one at this place. That is
    /// the one before it, unless an older one was restored in between. Also says whether
    /// that one is still there, and not only one from before it.
    fn place_before(&self, sequence: i64, at: usize, path: &str) -> Option<(usize, bool)> {
        let before = at.checked_sub(1)?;
        let jumps = self.store.current().jumps.iter().rev();
        let mut jumps = jumps.filter(|jump| {
            let mut files = jump.files.iter();
            jump.at <= sequence
                && jump.at > self.line[before].sequence
                && (jump.files.is_empty() || files.any(|file| is_under(path, file)))
        });
        let Some(jump) = jumps.next() else {
            return Some((before, self.line[before].sequence + 1 == sequence));
        };
        let mut older = self.line[..at].iter();
        let place = older.rposition(|other| other.sequence <= jump.to);
        let place = place.unwrap_or(before);
        let is_exact = self.line[place].sequence == jump.to && jump.at == sequence;
        Some((place, is_exact))
    }

    /// An undo brings back lines from before the steps that it took back.
    fn look_before_undone(
        &mut self,
        at: usize,
        undo: &Step,
        path: &str,
        text: &str,
        mut rest: Followed,
    ) -> Result<Followed> {
        let is_undone = |one: &&&Snapshot| undo.undoes.contains(&one.id);
        let undone: Vec<&Snapshot> = self.line[..at].iter().filter(is_undone).copied().collect();
        for one in undone {
            if rest.is_empty() {
                break;
            }
            let step = one.step.as_ref().expect("only steps are undone");
            let place = self.line[..at].iter();
            let Some(place) = place.clone().position(|other| other.id == one.id) else {
                continue;
            };
            let Some(old) = self.store.find_file(&step.before, path) else {
                continue;
            };
            let made_at = place;
            let Some((place, is_certain)) = self.place_before(one.sequence, place, path) else {
                continue;
            };
            let (Some(old), Some(older)) = (self.text_of(&old.hash)?, self.text_in(place, path)?)
            else {
                continue;
            };
            let (known, left) = split(&old, text, rest);
            rest = left;
            // The file was already so in the snapshot before, or others changed it since.
            let back = LineDiff::new(&older, &old, false).origins();
            let old_lines: Vec<&str> = old.lines().collect();
            let since = self.line[place].sequence;
            for (line, asked) in known {
                match back.get(line).copied().flatten() {
                    Some(line) => {
                        let waiting = self.waiting.entry((place, path.to_owned()));
                        waiting.or_default().push((line, asked));
                    }
                    None => {
                        let text = old_lines.get(line).copied().unwrap_or_default();
                        let noted = match self.noted_step(text, path, since, one.sequence) {
                            None => self.command_then(made_at, path, text)?,
                            noted => noted,
                        };
                        self.found[asked] = noted.unwrap_or_else(|| Origin::Other {
                            snapshot: one.id.clone(),
                            is_certain: is_certain && !one.during_command,
                        });
                    }
                }
            }
        }
        Ok(rest)
    }

    /// The newest snapshot before this place where the file was the same.
    fn last_with(&mut self, hash: Hash, at: usize, path: &str) -> Option<usize> {
        self.hash_in(at, path);
        let hashes = &self.hashes[path][..at];
        hashes.iter().rposition(|other| *other == hash)
    }

    fn hash_in(&mut self, at: usize, path: &str) -> Hash {
        if !self.hashes.contains_key(path) {
            let find = |one: &&Snapshot| self.store.find_file(&one.root, path);
            let files = self.line.iter().map(find);
            let hashes = files.map(|file| file.map_or(NO_HASH, |file| file.hash));
            self.hashes.insert(path.to_owned(), hashes.collect());
        }
        self.hashes[path][at]
    }

    fn text_in(&mut self, at: usize, path: &str) -> Result<Option<String>> {
        let hash = self.hash_in(at, path);
        self.text_of(&hash)
    }

    /// Nothing if there is no such content, or if it is not text.
    fn text_of(&mut self, hash: &Hash) -> Result<Option<String>> {
        if *hash == NO_HASH {
            return Ok(None);
        }
        if let Some(text) = self.texts.get(hash) {
            return Ok(text.clone());
        }
        let text = text_of(self.store, hash)?;
        self.texts.insert(*hash, text.clone());
        Ok(text)
    }

    /// What requests noted about a file between two snapshots, newest first. The file can
    /// have had other names before.
    fn noted_between(&mut self, path: &str, since: i64, until: i64) -> Vec<&Noted> {
        if until - since < 2 {
            return Vec::new();
        }
        let store = self.store;
        let jumps = &store.current().jumps;
        // After a restore, what was done since then no longer counts.
        let is_left = |noted: &Noted| {
            let mut jumps = jumps.iter().filter(|jump| jump.at <= until);
            jumps.any(|jump| {
                let mut files = jump.files.iter();
                noted.sequence > jump.to
                    && noted.sequence < jump.at
                    && (jump.files.is_empty() || files.any(|file| is_under(&noted.path, file)))
            })
        };
        let noted = self.noted.get_or_insert_with(|| noted(store));
        let mut path = path;
        let mut found = Vec::new();
        for one in noted.iter() {
            let is_between = one.sequence > since && one.sequence < until;
            if is_between && one.path == path && !one.is_undone && !is_left(one) {
                if !one.old_path.is_empty() {
                    path = &one.old_path;
                }
                found.push(one);
            }
        }
        found
    }

    /// The names of a file, the oldest last.
    fn noted_names(&mut self, path: &str, since: i64, until: i64) -> Vec<String> {
        let noted = self.noted_between(path, since, until).into_iter();
        let older = noted.map(|noted| noted.old_path.clone());
        let mut names = vec![path.to_owned()];
        names.extend(older.filter(|name| !name.is_empty()));
        names
    }

    /// A deleted step between two snapshots that wrote such a line.
    fn noted_step(&mut self, line: &str, path: &str, since: i64, until: i64) -> Option<Origin> {
        if is_plain(line) {
            return None;
        }
        let hash = line_hash(line);
        let steps = self.noted_between(path, since, until);
        let step = steps.iter().find(|noted| noted.lines.contains(&hash))?;
        Some(step.origin.clone())
    }

    /// The step in another folder that wrote such a line, which this merge brought.
    fn brought_by(&mut self, merge: &Snapshot, line: &str, path: &str) -> Option<Origin> {
        if is_plain(line) {
            return None;
        }
        let hash = line_hash(line);
        let store = self.store;
        let noted = self.noted.get_or_insert_with(|| noted(store));
        let mut steps = noted.iter().filter(|one| one.sequence == merge.sequence);
        let step = steps.find(|one| one.path == path && one.lines.contains(&hash))?;
        Some(step.origin.clone())
    }

    /// A lone bracket or an empty line can be from anywhere. If the lines around it are
    /// from one deleted step, so is it.
    fn settle_plain_lines(&mut self, text: &str, asked: Range<usize>) {
        let lines: Vec<&str> = text.lines().skip(asked.start).take(asked.len()).collect();
        let is_merge = |id: &str| {
            let step = self.store.snapshot(id).and_then(|one| one.step.as_ref());
            step.is_some_and(is_of_copy)
        };
        let is_open = |at: usize, found: &[Origin]| {
            is_plain(lines[at])
                && match &found[at] {
                    Origin::Other { .. } | Origin::Oldest(_) => true,
                    Origin::Step(id) => is_merge(id),
                    _ => false,
                }
        };
        let mut at = 0;
        while at < lines.len() {
            if !is_open(at, &self.found) {
                at += 1;
                continue;
            }
            let end = (at..lines.len()).find(|i| !is_open(*i, &self.found));
            let end = end.unwrap_or(lines.len());
            let before = at.checked_sub(1).map(|at| self.found[at].clone());
            let after = self.found.get(end).cloned();
            let around = match (&before, &after) {
                (Some(before), Some(after)) if before == after => Some(before),
                // The merge brought the lines next to it for a request, and so this one.
                (Some(one @ Origin::Gone(..)), other) | (other, Some(one @ Origin::Gone(..)))
                    if matches!(self.found[at], Origin::Step(_))
                        && !matches!(other, Some(Origin::Gone(..))) =>
                {
                    Some(one)
                }
                (Some(_), Some(_)) => None,
                (one, other) => one.as_ref().or(other.as_ref()),
            };
            if let Some(origin @ Origin::Gone(..)) = around {
                self.found[at..end].fill(origin.clone());
            }
            at = end;
        }
    }
}

/// Lines of the new text that are in the old one, by where they are there, and the rest.
fn split(old: &str, new: &str, lines: Followed) -> (Followed, Followed) {
    let origins = LineDiff::new(old, new, false).origins();
    let (mut known, mut rest) = (Vec::new(), Vec::new());
    for (line, asked) in lines {
        match origins.get(line).copied().flatten() {
            Some(old) => known.push((old, asked)),
            None => rest.push((line, asked)),
        }
    }
    (known, rest)
}

/// The files that a change took away, which may be there under another name.
pub struct Gone {
    files: Vec<(String, Hash, Option<String>)>,
}

impl Gone {
    /// With more files than this, only one with the same name or content is looked for.
    const MOST: usize = 30;

    pub fn between(store: &Store, old: Hash, new: Hash) -> Result<Gone> {
        let mut files = Vec::new();
        for (path, old, new) in differing(store, old, new)? {
            if let (Some(old), None) = (old, new)
                && old.kind.is_regular()
            {
                files.push((path, old.hash, None));
            }
        }
        if files.len() <= Self::MOST {
            for (_, hash, text) in &mut files {
                *text = text_of(store, hash)?;
            }
        }
        Ok(Gone { files })
    }

    /// The name and the text that a file had before, if one of these is much like it. For
    /// one that was not new, it has to be the same.
    pub fn old_name(
        &self,
        store: &Store,
        path: &str,
        hash: &Hash,
        text: &str,
        is_new: bool,
    ) -> Result<Option<(&str, String)>> {
        const LEAST: f64 = 0.5;
        let mut best: Option<(f64, &str, String)> = None;
        for (name, old_hash, old_text) in &self.files {
            if !is_new && old_hash != hash {
                continue;
            }
            let has_same_name = base_name(name) == base_name(path);
            let old_text = match old_text {
                Some(text) => text.clone(),
                None if self.files.len() > Self::MOST && (has_same_name || old_hash == hash) => {
                    match text_of(store, old_hash)? {
                        Some(text) => text,
                        None => continue,
                    }
                }
                None => continue,
            };
            let score = likeness(&old_text, text) + if has_same_name { 0.1 } else { 0.0 };
            if score >= LEAST && best.as_ref().is_none_or(|(most, ..)| score > *most) {
                best = Some((score, name, old_text));
            }
        }
        Ok(best.map(|(_, name, text)| (name, text)))
    }
}

fn text_of(store: &Store, hash: &Hash) -> Result<Option<String>> {
    let data = store.objects.get(hash)?;
    Ok(as_text(&data).map(str::to_owned))
}

/// Whether a line says so little that it is in many places.
pub fn is_plain(line: &str) -> bool {
    line.chars().filter(|c| c.is_alphanumeric()).count() < 3
}

fn noted(store: &Store) -> Vec<Noted> {
    let undone = steps::still_undone(steps::undos_for_copies(store).into_iter());
    let mut noted = Vec::new();
    for request in requests::all(store) {
        for step in request.gone {
            for file in step.files {
                noted.push(Noted {
                    sequence: step.sequence,
                    origin: Origin::Gone(request.id.clone(), step.id.clone()),
                    path: file.path,
                    old_path: file.old_path,
                    lines: file.lines.into_iter().collect(),
                    is_undone: undone.contains(&step.merge),
                });
            }
        }
    }
    noted.sort_by_key(|noted| std::cmp::Reverse(noted.sequence));
    noted
}

/// Whether a snapshot is a merge or an update of a copy.
pub fn is_of_copy(step: &Step) -> bool {
    step.agent == COPY
}
