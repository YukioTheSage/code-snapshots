//! Who changed what between two snapshots, line by line.
//!
//! `why` tells who wrote a line that is there now, however long ago. Here only what
//! changed since the tests passed counts, and a line that somebody deleted counts, too.
//! So each file is followed from one snapshot to the next, and every line that comes or
//! goes is noted with the step that did it. In the end only the difference that is left
//! is looked at: what was put right again is nobody's fault.

use crate::diff::{Edit, LineDiff, as_text, likeness};
use crate::engine::change::is_same;
use crate::engine::compare::{Differing, differing};
use crate::engine::requests::{self, Request, line_hash};
use crate::engine::snapshot::{COPY, Snapshot, Step};
use crate::engine::tree::FileMap;
use crate::engine::why::is_plain;
use crate::engine::{Store, TreeEntry, steps};
use crate::path::base_name;
use anyhow::Result;
use hashbrown::{HashMap, HashSet};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// The lines of so many files are followed, and only of those that are not very large.
/// For others it is only known who changed them.
const MOST_FILES: usize = 400;
const MOST_BYTES: i64 = 1 << 20;
/// With more files than this that are gone, only one with the same content is looked for.
const MOST_GONE: usize = 30;

/// Who changed something.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Who {
    /// A session of an agent, and the request, which is empty if it is not known.
    Agent { session: String, request: String },
    /// A merge of a copy or from another computer, by its snapshot, where it is not known
    /// for which request.
    Merge(String),
    /// Somebody took a step back. This is the snapshot after it.
    Undo(String),
    /// The tests themselves, while they ran.
    Tests,
    /// The user, or a program that is no agent.
    Others,
    /// The limits have deleted the steps that would tell.
    Unknown,
}

/// What one of them did to a file, as far as it is still there.
#[derive(Default, Debug)]
pub struct Share {
    /// The lines that came and went, as in a diff. Empty if the file is not text.
    pub lines: String,
    /// The newest step of it, for "agent undo".
    pub step: String,
    pub at: i64,
    /// Something else ran at the same time and may have done it.
    pub overlaps: bool,
}

#[derive(Debug)]
pub struct Changed {
    pub path: String,
    /// What it was called before, if it has a new name.
    pub old_path: Option<String>,
    pub is_new: bool,
    pub is_gone: bool,
    pub by: BTreeMap<Who, Share>,
}

/// Every file that is not as it was, with who did that. `own` is the snapshot of the
/// step that ran the tests, if there is one.
pub fn changes(
    store: &Store,
    before: &Snapshot,
    now: &Snapshot,
    own: Option<&str>,
) -> Result<Vec<Changed>> {
    let net = differing(store, before.root, now.root)?;
    let mut trace = Trace {
        store,
        before,
        net: net.iter().map(|(path, ..)| path.clone()).collect(),
        files: HashMap::new(),
        read: 0,
    };
    let snapshots = store.snapshots().iter();
    let since = snapshots.filter(|one| {
        !one.is_selective && one.sequence > before.sequence && one.sequence <= now.sequence
    });
    let mut last = before;
    for snapshot in since {
        trace.follow(last, snapshot)?;
        last = snapshot;
    }
    // The files as they are now can be in no snapshot.
    let rest = differing(store, last.root, now.root)?;
    trace.pass(rest, &Mark::Others)?;

    let names = Names::new(store, own);
    let mut found = Vec::new();
    let mut renamed = HashSet::new();
    let is_there = |path: &str| store.find_file(&now.root, path).is_some();
    for (path, old, new) in &net {
        let mut changed = Changed {
            path: path.clone(),
            old_path: None,
            is_new: old.is_none(),
            is_gone: new.is_none(),
            by: BTreeMap::new(),
        };
        if let Some(file) = trace.files.get(path) {
            if file.old_path != *path && new.is_some() && !is_there(&file.old_path) {
                renamed.insert(file.old_path.clone());
                changed.old_path = Some(file.old_path.clone());
                changed.is_new = false;
            }
            changed.by = file.shares(path, &names);
        }
        if changed.by.is_empty() {
            changed.by.insert(Who::Others, Share::default());
        }
        found.push(changed);
    }
    found.retain(|changed| !(changed.is_gone && renamed.contains(&changed.path)));
    Ok(found)
}

/// What brought a new version of a file.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Mark {
    /// The snapshot of a step.
    Step(String),
    Others,
    /// Between the snapshots with these sequences, others were deleted.
    Unknown(i64, i64),
}

/// A line as it is now: which one it was before, or which mark it is from.
#[derive(Clone, Copy)]
enum Line {
    Old(usize),
    New(usize),
}

/// A file on its way from the snapshot before until now.
struct File {
    old_path: String,
    /// Its text then. Nothing if it is not followed line by line.
    old: Option<String>,
    text: String,
    lines: Vec<Line>,
    /// For each old line that is gone, by which mark.
    deleted: Vec<Option<usize>>,
    /// All that changed the file, oldest first.
    marks: Vec<Mark>,
}

struct Trace<'a> {
    store: &'a Store,
    before: &'a Snapshot,
    /// Files that are not as they were. Others were put right again.
    net: HashSet<String>,
    files: HashMap<String, File>,
    /// How many are followed line by line.
    read: usize,
}

impl Trace<'_> {
    fn follow(&mut self, last: &Snapshot, snapshot: &Snapshot) -> Result<()> {
        let between = if snapshot.sequence == last.sequence + 1 {
            Mark::Others
        } else {
            Mark::Unknown(last.sequence, snapshot.sequence)
        };
        let all = differing(self.store, last.root, snapshot.root)?;
        let Some(step) = &snapshot.step else {
            return self.pass(all, &between);
        };
        let (old, new) = (
            self.store.flatten(&step.before)?,
            self.store.flatten(&step.after)?,
        );
        let of_step = |path: &String| old.contains_key(path) || new.contains_key(path);
        // Others can have changed a file before the step did.
        let mut earlier = Vec::new();
        let mut later: Vec<Differing> = Vec::new();
        let mut was: HashMap<&String, &Option<TreeEntry>> = HashMap::new();
        for (path, before, after) in &all {
            if of_step(path) {
                was.insert(path, before);
            } else {
                earlier.push((path.clone(), before.clone(), after.clone()));
            }
        }
        let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
        paths.sort_unstable();
        paths.dedup();
        let mut own = Vec::new();
        for path in paths {
            let (first, then) = (old.get(path).cloned(), new.get(path).cloned());
            let before = match was.get(path) {
                Some(before) => (*before).clone(),
                None => self.store.find_file(&last.root, path),
            };
            if !is_same(before.as_ref(), first.as_ref()) {
                earlier.push((path.clone(), before, first.clone()));
            }
            let after = self.store.find_file(&snapshot.root, path);
            if !is_same(then.as_ref(), after.as_ref()) {
                later.push((path.clone(), then.clone(), after));
            }
            own.push((path.clone(), first, then));
        }
        self.pass(earlier, &between)?;
        self.pass(own, &Mark::Step(snapshot.id.clone()))?;
        self.pass(later, &Mark::Others)
    }

    /// Notes changes that were made together.
    fn pass(&mut self, changes: Vec<Differing>, mark: &Mark) -> Result<()> {
        let gone: Vec<(&String, &TreeEntry)> = changes
            .iter()
            .filter(|(_, _, new)| new.is_none())
            .filter_map(|(path, old, _)| Some((path, old.as_ref()?)))
            .collect();
        let mut moved: HashMap<String, String> = HashMap::new();
        for (path, old, new) in &changes {
            if let (None, Some(new)) = (old, new)
                && !gone.is_empty()
                && let Some(from) = self.old_name(path, new, &gone, &moved)?
            {
                moved.insert(path.clone(), from);
            }
        }
        for (path, from) in &moved {
            let file = match self.files.remove(from) {
                Some(file) => file,
                None => self.start(from)?,
            };
            self.files.insert(path.clone(), file);
        }
        for (path, old, new) in changes {
            if new.is_none() && moved.values().any(|from| *from == path)
                || is_same(old.as_ref(), new.as_ref())
            {
                continue;
            }
            let is_wanted = self.net.contains(&path) || self.files.contains_key(&path);
            if !is_wanted {
                continue;
            }
            if !self.files.contains_key(&path) {
                let file = self.start(&path)?;
                self.files.insert(path.clone(), file);
            }
            let text = match &new {
                None => Some(String::new()),
                Some(new) => text_of(self.store, new)?,
            };
            let file = self.files.get_mut(&path).expect("it was just put there");
            file.change(text, mark);
        }
        Ok(())
    }

    /// The name that a new file had before, if one of those that are gone is much like it.
    fn old_name(
        &self,
        path: &str,
        new: &TreeEntry,
        gone: &[(&String, &TreeEntry)],
        moved: &HashMap<String, String>,
    ) -> Result<Option<String>> {
        const LEAST: f64 = 0.5;
        let is_free = |from: &String| !moved.values().any(|taken| taken == from);
        let gone = || gone.iter().filter(|(from, _)| is_free(from));
        if let Some((from, _)) = gone().find(|(_, old)| old.hash == new.hash) {
            return Ok(Some((*from).clone()));
        }
        if gone().count() > MOST_GONE {
            return Ok(None);
        }
        let Some(text) = text_of(self.store, new)? else {
            return Ok(None);
        };
        let mut best: Option<(f64, &String)> = None;
        for (from, old) in gone() {
            let Some(old) = text_of(self.store, old)? else {
                continue;
            };
            let same_name = if base_name(from) == base_name(path) {
                0.1
            } else {
                0.0
            };
            let score = likeness(&old, &text) + same_name;
            if score >= LEAST && best.is_none_or(|(most, _)| score > most) {
                best = Some((score, from));
            }
        }
        Ok(best.map(|(_, from)| from.clone()))
    }

    /// A file as it was in the snapshot before.
    fn start(&mut self, path: &str) -> Result<File> {
        let entry = self.store.find_file(&self.before.root, path);
        let is_read = self.read < MOST_FILES;
        self.read += 1;
        let old = match &entry {
            None => Some(String::new()),
            Some(entry) if is_read => text_of(self.store, entry)?,
            Some(_) => None,
        };
        let old = old.filter(|_| is_read);
        let text = old.clone().unwrap_or_default();
        let count = text.lines().count();
        Ok(File {
            old_path: path.to_owned(),
            old,
            text,
            lines: (0..count).map(Line::Old).collect(),
            deleted: vec![None; count],
            marks: Vec::new(),
        })
    }
}

impl File {
    fn change(&mut self, text: Option<String>, mark: &Mark) {
        if self.marks.last() != Some(mark) {
            self.marks.push(mark.clone());
        }
        let mark = self.marks.len() - 1;
        let Some(text) = text.filter(|_| self.old.is_some()) else {
            self.old = None;
            return;
        };
        let origins = LineDiff::new(&self.text, &text, false).origins();
        let mut is_kept = vec![false; self.lines.len()];
        let lines = origins.into_iter().map(|origin| match origin {
            Some(old) => {
                is_kept[old] = true;
                self.lines[old]
            }
            None => Line::New(mark),
        });
        let lines: Vec<Line> = lines.collect();
        for (line, is_kept) in self.lines.iter().zip(is_kept) {
            if let (Line::Old(old), false) = (line, is_kept) {
                self.deleted[*old] = Some(mark);
            }
        }
        (self.lines, self.text) = (lines, text);
    }

    /// Who the difference that is left is from.
    fn shares(&self, path: &str, names: &Names) -> BTreeMap<Who, Share> {
        let mut shares: BTreeMap<Who, Share> = BTreeMap::new();
        let Some(newest) = self.marks.last() else {
            return shares;
        };
        let Some(old) = &self.old else {
            for mark in &self.marks {
                names.find(mark, path, None).add_to(&mut shares);
            }
            return shares;
        };
        let diff = LineDiff::new(old, &self.text, false);
        for hunk in diff.hunks(0) {
            let (mut before, mut after) = (hunk.old.start, hunk.new.start);
            let mut rows: Vec<(char, String, &Mark, Found)> = Vec::new();
            diff.lines(&hunk, |edit, line, _| {
                let (sign, mark) = if edit == Edit::Delete {
                    before += 1;
                    ('-', self.deleted.get(before - 1).copied().flatten())
                } else {
                    after += 1;
                    // An old line here means that there is more than one way to compare.
                    (
                        '+',
                        match self.lines.get(after - 1) {
                            Some(Line::New(mark)) => Some(*mark),
                            _ => None,
                        },
                    )
                };
                let mark = mark.map_or(newest, |mark| &self.marks[mark]);
                let written = Some(line).filter(|line| sign == '+' && !is_plain(line));
                let found = names.find(mark, path, written);
                rows.push((sign, line.trim_end_matches('\r').to_owned(), mark, found));
            });
            let mut seen: BTreeSet<Who> = BTreeSet::new();
            for i in 0..rows.len() {
                let (sign, line, mark, found) = &rows[i];
                // What a merge deleted, or an empty line in it, is from whoever wrote the
                // lines beside it.
                let mut beside = rows[..i].iter().rev().chain(&rows[i..]);
                let beside = beside.find(|(_, _, other, found)| other == mark && found.is_sure);
                let found = match beside {
                    Some((.., beside)) if !found.is_sure => beside,
                    _ => found,
                };
                let share = found.add_to(&mut shares);
                if seen.insert(found.who.clone()) {
                    share.lines.push_str(&hunk.header());
                    share.lines.push('\n');
                }
                share.lines.push(*sign);
                share.lines.push_str(line);
                share.lines.push('\n');
            }
        }
        // Only whether it can be run was changed, or how its last line ends.
        if shares.is_empty() {
            names.find(newest, path, None).add_to(&mut shares);
        }
        shares
    }
}

/// Who a mark stands for.
struct Found {
    who: Who,
    step: String,
    at: i64,
    overlaps: bool,
    /// A line of a merge, or from a step that is gone, can lead to nobody.
    is_sure: bool,
}

impl Found {
    fn new(who: Who) -> Found {
        Found {
            who,
            step: String::new(),
            at: 0,
            overlaps: false,
            is_sure: true,
        }
    }

    fn add_to<'a>(&self, shares: &'a mut BTreeMap<Who, Share>) -> &'a mut Share {
        let share = shares.entry(self.who.clone()).or_default();
        if self.at >= share.at {
            (share.at, share.step) = (self.at, self.step.clone());
        }
        share.overlaps |= self.overlaps;
        share
    }
}

/// Nothing if it is not text, or too much of it.
fn text_of(store: &Store, entry: &TreeEntry) -> Result<Option<String>> {
    if !entry.kind.is_regular() || entry.size > MOST_BYTES {
        return Ok(None);
    }
    let data = store.objects.get(&entry.hash)?;
    Ok(as_text(&data).map(str::to_owned))
}

/// From steps to those who did them.
struct Names<'a> {
    store: &'a Store,
    own: Option<&'a str>,
    /// Lines that are noted with a request: the place, the file and the line.
    noted: OnceCell<Vec<Noted>>,
}

struct Noted {
    request: String,
    session: String,
    /// The merge that brought it, or empty.
    merge: String,
    sequence: i64,
    at: i64,
    path: String,
    lines: HashSet<u64>,
    overlaps: bool,
}

impl<'a> Names<'a> {
    fn new(store: &'a Store, own: Option<&'a str>) -> Names<'a> {
        Names {
            store,
            own,
            noted: OnceCell::new(),
        }
    }

    /// Finds out who that was. The line is one that was written, if there is any.
    fn find(&self, mark: &Mark, path: &str, line: Option<&str>) -> Found {
        let id = match mark {
            Mark::Others => return Found::new(Who::Others),
            Mark::Unknown(since, until) => {
                let is_it = |noted: &Noted| {
                    noted.merge.is_empty() && noted.sequence > *since && noted.sequence < *until
                };
                return self.noted(is_it, path, line).unwrap_or(Found {
                    is_sure: false,
                    ..Found::new(Who::Unknown)
                });
            }
            Mark::Step(id) if self.own == Some(id) => return Found::new(Who::Tests),
            Mark::Step(id) => id,
        };
        let snapshot = self.store.snapshot(id);
        let Some((snapshot, step)) = snapshot.and_then(|one| Some((one, one.step.as_ref()?)))
        else {
            return Found::new(Who::Unknown);
        };
        let of = |who, is_sure| Found {
            who,
            step: id.clone(),
            at: snapshot.timestamp,
            overlaps: step.overlaps,
            is_sure,
        };
        if !step.undoes.is_empty() {
            of(Who::Undo(id.clone()), true)
        } else if step.agent == COPY {
            let found = self.noted(|noted| noted.merge == *id, path, line);
            found.unwrap_or_else(|| of(Who::Merge(id.clone()), false))
        } else {
            of(agent_of(step), true)
        }
    }

    /// The request that is noted for a line.
    fn noted(
        &self,
        is_it: impl Fn(&Noted) -> bool,
        path: &str,
        line: Option<&str>,
    ) -> Option<Found> {
        let hash = line_hash(line?);
        let all = self.noted.get_or_init(|| noted(self.store));
        let mut all = all.iter().rev();
        let found = all.find(|one| one.path == path && is_it(one) && one.lines.contains(&hash))?;
        // The step is gone, or in a copy, so it cannot be undone here.
        Some(Found {
            at: found.at,
            overlaps: found.overlaps,
            ..Found::new(found.who())
        })
    }
}

impl Noted {
    fn who(&self) -> Who {
        Who::Agent {
            session: self.session.clone(),
            request: self.request.clone(),
        }
    }
}

fn noted(store: &Store) -> Vec<Noted> {
    let mut found = Vec::new();
    for request in requests::all(store) {
        for step in &request.gone {
            for file in &step.files {
                found.push(Noted {
                    request: request.id.clone(),
                    session: request.session.clone(),
                    merge: step.merge.clone(),
                    sequence: step.sequence,
                    at: step.timestamp,
                    path: file.path.clone(),
                    lines: file.lines.iter().copied().collect(),
                    overlaps: step.overlaps,
                });
            }
        }
    }
    found.sort_by_key(|noted| noted.at);
    found
}

fn agent_of(step: &Step) -> Who {
    Who::Agent {
        session: step.session.clone(),
        request: requests::id_of(step).unwrap_or_default(),
    }
}

/// What the user asked for, as far as it was kept: the whole message, or the short form of
/// the last one of a session. Also says which agent it was, if that is known.
pub fn request_of(store: &Store, session: &str, id: &str) -> (String, Option<String>) {
    if let Some(Request { request, agent, .. }) = requests::load(store, id) {
        return (request, Some(agent));
    }
    let mut turns = steps::session_turns(store).into_iter();
    let turn = turns.find(|turn| {
        turn.session == session && (id.is_empty() || requests::make_id(session, &turn.id) == id)
    });
    (turn.map(|turn| turn.request).unwrap_or_default(), None)
}

/// The newest step of an agent that changed each of these files.
pub fn last_steps<'a>(store: &'a Store, paths: &[String]) -> Vec<(String, &'a Snapshot)> {
    let mut left: Vec<&String> = paths.iter().collect();
    let mut found = Vec::new();
    for (snapshot, step) in steps::of_agents(store) {
        if left.is_empty() {
            break;
        }
        let files = |hash| store.flatten(hash).unwrap_or_else(|_| FileMap::new());
        let (old, new) = (files(&step.before), files(&step.after));
        left.retain(|path| {
            let is_it = old.contains_key(*path) || new.contains_key(*path);
            if is_it {
                found.push(((*path).clone(), snapshot));
            }
            !is_it
        });
    }
    found
}
