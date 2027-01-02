//! Notices that git took merged work out of the project again, such as with
//! `git reset --hard` or by going to an older commit. Without this the files would look
//! as if somebody had deleted that work on purpose, and an update would delete it in the
//! copy as well, which can be the only place that still has it.
//!
//! The log of HEAD says which commits the project was at since a merge. If the last one
//! with the work was left by going back, git took it out. If it was left by a commit, a
//! person or an agent did. Work that was in no commit is gone by git if there was a reset
//! since, which `git stash` does as well.

use super::exchanges::PROJECT;
use super::{Exchange, NO_HASH, Past, Project};
use crate::diff::{as_text, merge};
use crate::engine::snapshot::{Current, Jump, Undo};
use crate::engine::tree::FileMap;
use crate::engine::{Hash, Snapshot, Store, TreeEntry};
use crate::fs;
use crate::git::{Move, MovesOfHead, git, prefix};
use crate::path::join;
use anyhow::{Context, Result};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Whether content has what a merge did to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Has {
    Yes,
    No,
    Unclear,
}

/// A file that a merge changed, and that does not clearly have this change now.
struct Missing<'a> {
    path: String,
    /// Its place among the merges.
    merge: usize,
    /// What was done with git since.
    moves: &'a [Move],
    /// Whether files were reset since.
    is_reset: bool,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    now: Has,
    /// The content it has now.
    content: Option<Vec<u8>>,
}

/// A file in a commit.
#[derive(Clone)]
enum Blob {
    /// The commit is not there any more, or it is no file.
    Unknown,
    Absent,
    Id(String),
}

impl Project {
    /// Notes what git took back, and what of this it brought again since. state has the
    /// files of the project as they are now. Returns the files it took back.
    ///
    /// A merge of which nothing is left counts as undone, as if `agent undo` had done it.
    /// If only some of its files are gone, these count as restored alone. A reset leaves
    /// files alone that were in no commit, for one.
    pub(super) fn notice_git(&mut self, state: &Snapshot, for_show: bool) -> Result<Vec<String>> {
        let store = &self.folder.store;
        let current = store.current();
        let has_gone = current.jumps.iter().any(|jump| jump.by_git)
            || current.undos.iter().any(Undo::is_by_git);
        let moves_of_head = MovesOfHead::read(&store.workspace);
        let goes_back = |moves: &[Move], time: i64| {
            moves.iter().any(Move::goes_back) || moves_of_head.is_reset_since(time)
        };
        let all_since = |one: &Exchange| {
            let time = one.time(store);
            let moves = moves_of_head.since(time, one.git_log);
            (moves, goes_back(moves, time), time)
        };
        let merges = self.list.exchanges.iter().filter(|one| one.is_merge());
        let merges: Vec<&Exchange> = merges.collect();
        if !has_gone && !merges.iter().any(|one| all_since(one).1) {
            return Ok(Vec::new());
        }
        let undone = Past::new(PROJECT, store).undone();
        let mut missing = Vec::new();
        // How many files of each merge the project still counts as having.
        let mut left: Vec<usize> = Vec::new();
        // What the project counts as having, by path.
        let mut live: BTreeMap<String, Vec<(usize, Change)>> = BTreeMap::new();
        // The last merge of each file that is still in it.
        let mut present: BTreeMap<String, usize> = BTreeMap::new();
        let mut again: BTreeMap<String, usize> = BTreeMap::new();
        let mut redone: Vec<(&Undo, usize, Vec<Change>)> = Vec::new();
        for (merge, one) in merges.iter().enumerate() {
            left.push(0);
            let (moves, can_be_gone, time) = all_since(one);
            let changes = changes_of(store, one)?;
            let look = |(path, before, after): &Change| {
                let file = store.find_file(&state.root, path);
                let now = has_change(store, file.as_ref(), before.as_ref(), after.as_ref())?;
                anyhow::Ok((file, now))
            };
            if undone.contains_key(&one.step) {
                let mut undos = current.undos.iter().rev();
                let undo = undos.find(|undo| {
                    undo.steps.contains(&one.step) && current.builds_on(undo.sequence)
                });
                let Some(undo) = undo.filter(|undo| undo.is_by_git()) else {
                    continue;
                };
                let mut is_back = true;
                for change in &changes {
                    is_back = is_back && look(change)?.1 == Has::Yes;
                }
                if is_back {
                    redone.push((undo, merge, changes));
                }
                continue;
            }
            for change in changes {
                let path = &change.0;
                let has = current.file_builds_on(path, one.to_at, one.to_at);
                if has {
                    left[merge] += 1;
                    let all = live.entry(path.clone()).or_default();
                    all.push((merge, change.clone()));
                }
                let by_git = || current.last_jump_of(path).is_some_and(|jump| jump.by_git);
                if has && !can_be_gone || !has && !by_git() {
                    continue;
                }
                let (file, now) = look(&change)?;
                let (path, before, after) = change;
                if has && now == Has::Yes {
                    present.insert(path, merge);
                } else if !has && now == Has::Yes {
                    again.insert(path, merge);
                } else if has && now != Has::Yes {
                    // It can be there, and left out of snapshots since.
                    if file.is_none() && fs::exists(&join(&store.workspace, &path)) {
                        continue;
                    }
                    let read = |entry: &TreeEntry| store.objects.get(&entry.hash);
                    missing.push(Missing {
                        path,
                        merge,
                        moves,
                        is_reset: moves.iter().any(Move::is_reset)
                            || moves_of_head.is_reset_since(time),
                        before: before.as_ref().map(read).transpose()?,
                        after: after.as_ref().map(read).transpose()?,
                        now,
                        content: file.as_ref().map(read).transpose()?,
                    });
                }
            }
        }
        // Those that a later one wrote over are not gone.
        missing.retain(|one| {
            let later = present.get(&one.path);
            one.now == Has::No || later.is_none_or(|later| *later < one.merge)
        });
        let gone = taken_by_git(&store.workspace, missing)?;
        let taken: BTreeSet<String> = gone.iter().map(|one| one.path.clone()).collect();
        for one in &gone {
            left[one.merge] -= 1;
            if let Some(all) = live.get_mut(&one.path) {
                all.retain(|(merge, _)| *merge != one.merge);
            }
        }
        // What a later merge brought again is there because of that one.
        let later = |path: &str, merge: usize| {
            let all = live.get(path).into_iter().flatten();
            all.filter(move |(later, _)| *later > merge)
        };
        again.retain(|path, merge| !taken.contains(path) && later(path, *merge).next().is_none());
        let mut is_by_git = Vec::new();
        for (undo, merge, changes) in redone {
            let mut is_brought = false;
            for (path, before, after) in &changes {
                for (_, (_, old, new)) in later(path, merge) {
                    let has = |file: &Option<TreeEntry>| {
                        has_change(store, file.as_ref(), before.as_ref(), after.as_ref())
                    };
                    is_brought |= has(old)? != Has::Yes && has(new)? != Has::No;
                }
            }
            if !is_brought {
                is_by_git.push(undo.id.clone());
            }
        }
        let redone = is_by_git;
        if gone.is_empty() && again.is_empty() && redone.is_empty() {
            return Ok(Vec::new());
        }

        let undos = current.undos.iter().map(|undo| undo.sequence);
        let jumps = current.jumps.iter().map(|jump| jump.at - 1);
        let newest = merges.iter().map(|one| one.to_at).chain(undos).chain(jumps);
        let newest = newest.max().unwrap_or(0);
        let at = match state.sequence {
            // This is the first snapshot that is known to be like this.
            at if at > newest => at,
            _ => store.next_sequence().max(newest + 1),
        };
        let whole = gone.iter().filter(|one| left[one.merge] == 0);
        let whole: BTreeSet<&str> = whole.map(|one| &merges[one.merge].step[..]).collect();
        let mut undos = Vec::new();
        for undone in [
            whole.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            redone,
        ] {
            if !undone.is_empty() {
                undos.push(Undo::by_git(at, undone));
            }
        }
        // By the sequence that each of these files went to.
        let mut places: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
        let mut first: BTreeMap<String, i64> = BTreeMap::new();
        for one in gone.into_iter().filter(|one| left[one.merge] > 0) {
            let to = merges[one.merge].to_at - 1;
            let first = first.entry(one.path).or_insert(to);
            *first = to.min(*first);
        }
        let again = again
            .into_iter()
            .map(|(path, merge)| (path, merges[merge].to_at));
        for (path, to) in first.into_iter().chain(again) {
            places.entry(to).or_default().insert(path);
        }
        let jumps = places.into_iter().map(|(to, files)| Jump {
            at,
            to,
            files: files.into_iter().collect(),
            by_git: true,
        });
        let next = current.with_jumps(jumps).with_undos(undos);
        let store = &mut self.folder.store;
        if for_show {
            store.assume_current(next);
        } else {
            store.set_current(next)?;
        }
        Ok(taken.into_iter().collect())
    }

    /// Files that a copy still has as it brought them into the project, where they are not
    /// like that any more.
    pub(super) fn only_in_copy(
        &self,
        id: &str,
        project: &Snapshot,
        copy: (&Store, &Snapshot),
    ) -> Result<Vec<String>> {
        let store = &self.folder.store;
        let mut found = BTreeSet::new();
        let merges = self.list.exchanges.iter().filter(|one| one.is_merge());
        for one in merges.filter(|one| one.from == id) {
            for (path, before, after) in changes_of(store, one)? {
                // A file that is gone needs no backup.
                let Some(after) = after else {
                    continue;
                };
                let (from, state) = copy;
                let in_copy = from.find_file(&state.root, &path);
                if in_copy.is_none_or(|file| file.hash != after.hash) {
                    continue;
                }
                let now = store.find_file(&project.root, &path);
                if has_change(store, now.as_ref(), before.as_ref(), Some(&after))? == Has::No {
                    found.insert(path);
                }
            }
        }
        Ok(found.into_iter().collect())
    }
}

impl Exchange {
    /// Whether it changed files in the project, and it is known how.
    fn is_merge(&self) -> bool {
        self.to == PROJECT
            && !self.step.is_empty()
            && (self.before, self.after) != (NO_HASH, NO_HASH)
    }

    /// When it was, in ms. Never, if nobody knows.
    fn time(&self, store: &Store) -> i64 {
        match self.time {
            0 => store
                .snapshot(&self.step)
                .map_or(i64::MAX, |merge| merge.timestamp),
            time => time,
        }
    }
}

impl Current {
    /// Where a file went to last, with all others or alone.
    fn last_jump_of(&self, path: &str) -> Option<&Jump> {
        let mut jumps = self.jumps.iter().rev();
        jumps.find(|jump| jump.files.is_empty() || jump.has_file(path))
    }
}

type Change = (String, Option<TreeEntry>, Option<TreeEntry>);

/// The files whose content a merge changed, as they were and as they became.
fn changes_of(store: &Store, merge: &Exchange) -> Result<Vec<Change>> {
    let read = |listing: Hash| match listing {
        NO_HASH => Ok(FileMap::new()),
        listing => store.flatten(&listing),
    };
    let (mut before, mut after) = (read(merge.before)?, read(merge.after)?);
    let paths: BTreeSet<String> = before.keys().chain(after.keys()).cloned().collect();
    let both = paths.into_iter().map(|path| {
        let (before, after) = (before.remove(&path), after.remove(&path));
        (path, before, after)
    });
    let is_changed = |(_, before, after): &Change| {
        before.as_ref().map(|file| file.hash) != after.as_ref().map(|file| file.hash)
    };
    Ok(both.filter(is_changed).collect())
}

/// The same for files that are in the store. Most need not be read.
fn has_change(
    store: &Store,
    now: Option<&TreeEntry>,
    before: Option<&TreeEntry>,
    after: Option<&TreeEntry>,
) -> Result<Has> {
    let hash = |file: Option<&TreeEntry>| file.map(|file| file.hash);
    if hash(now) == hash(after) {
        return Ok(Has::Yes);
    }
    if hash(now) == hash(before) {
        return Ok(Has::No);
    }
    let read = |file: Option<&TreeEntry>| {
        let data = file.map(|file| store.objects.get(&file.hash));
        data.transpose()
    };
    let (now, before, after) = (read(now)?, read(before)?, read(after)?);
    Ok(change_in(
        now.as_deref(),
        before.as_deref(),
        after.as_deref(),
    ))
}

/// Whether the change from before to after is in this content.
fn change_in(now: Option<&[u8]>, before: Option<&[u8]>, after: Option<&[u8]>) -> Has {
    let (before, after) = match (before, after) {
        (Some(before), Some(after)) => (plain(before), plain(after)),
        // A file that was made since is still there, however it goes on.
        (None, _) if now.is_some() => return Has::Yes,
        (_, None) if now.is_none() => return Has::Yes,
        _ => return Has::No,
    };
    let Some(now) = now.map(plain) else {
        return Has::No;
    };
    if before == after {
        return Has::Unclear;
    }
    if now == after {
        return Has::Yes;
    }
    if now == before {
        return Has::No;
    }
    let (Some(now), Some(before), Some(after)) = (as_text(&now), as_text(&before), as_text(&after))
    else {
        return Has::Unclear;
    };
    let stays = |from, to| merge(from, now, to).is_some_and(|text| text == now);
    match (stays(before, after), stays(after, before)) {
        (true, false) => Has::Yes,
        (false, true) => Has::No,
        _ => Has::Unclear,
    }
}

/// Git can write other line ends into the folder than it has in a commit.
fn plain(data: &[u8]) -> Cow<'_, [u8]> {
    match as_text(data) {
        Some(text) if text.contains("\r\n") => text.replace("\r\n", "\n").into_bytes().into(),
        _ => data.into(),
    }
}

/// Those of them that git took out.
fn taken_by_git<'a>(workspace: &str, missing: Vec<Missing<'a>>) -> Result<Vec<Missing<'a>>> {
    if missing.is_empty() {
        return Ok(missing);
    }
    let known = Commits::read(workspace, &missing);
    // Without git, at least nothing is lost if it counts as taken back.
    let Ok(known) = known else {
        let is_gone = |one: &Missing| one.now == Has::No;
        return Ok(missing.into_iter().filter(is_gone).collect());
    };
    // A reset leaves files as they are in the commit.
    let is_as_in_commit = |one: &Missing| {
        let last = one
            .moves
            .last()
            .and_then(|last| known.content(one, &last.to));
        last.is_some_and(|last| last.map(plain) == one.content.as_deref().map(plain))
    };
    let is_left = |one: &Missing, is_clear: bool| {
        let has = |commit: &str| known.has(one, commit);
        let is_same = |step: &Move| {
            let from = known.content(one, &step.from);
            from.is_some() && from == known.content(one, &step.to)
        };
        match left_by(one.moves, has, is_same) {
            Left::TakenByGit => true,
            Left::Kept => false,
            Left::NeverIn => is_clear && one.is_reset,
            Left::Unknown => is_clear,
        }
    };
    let is_taken = |one: &Missing| is_left(one, one.now == Has::No || is_as_in_commit(one));
    let (mut taken, others): (Vec<_>, Vec<_>) = missing.into_iter().partition(is_taken);
    // What was merged on top of something that was in no commit went with it.
    let first: BTreeMap<String, usize> = taken
        .iter()
        .rev()
        .filter(|one| one.now == Has::No)
        .map(|one| (one.path.clone(), one.merge))
        .collect();
    let others = others.into_iter().filter(|one| {
        first.get(&one.path).is_some_and(|first| *first < one.merge) && is_left(one, true)
    });
    taken.extend(others);
    Ok(taken)
}

/// What became of a change, going by the commits that the project was at since.
#[derive(Debug, PartialEq)]
enum Left {
    TakenByGit,
    /// The last commit still has it, or somebody took it out with a commit of their own.
    Kept,
    /// It was in no commit, so a reset can have taken it.
    NeverIn,
    /// The same, but some commits are not there any more.
    Unknown,
}

/// has says whether a commit has the change, or nothing if the commit is not known. is_same
/// says whether a move left the file as it was.
fn left_by(
    moves: &[Move],
    has: impl Fn(&str) -> Option<Has>,
    is_same: impl Fn(&Move) -> bool,
) -> Left {
    /// What became of the change, up to a commit.
    #[derive(Clone, Copy, PartialEq)]
    enum Fate {
        /// It was in none so far.
        NotYet,
        Here,
        /// Somebody took it out with a commit of their own.
        Dropped,
        TakenByGit,
    }
    let mut fate = match moves.first().and_then(|first| has(&first.from)) {
        Some(Has::Yes) => Fate::Here,
        _ => Fate::NotYet,
    };
    let mut is_unknown = false;
    // Whoever comes back to one of these finds it as it was left there.
    let mut dropped_in: BTreeSet<&str> = BTreeSet::new();
    for step in moves {
        is_unknown |= step.goes_back() && has(&step.from).is_none();
        fate = match (has(&step.to), fate) {
            (Some(Has::Yes), _) => Fate::Here,
            (None, fate) => fate,
            _ if is_same(step) => fate,
            _ if dropped_in.contains(&step.to[..]) => Fate::Dropped,
            (_, Fate::Here) if step.goes_back() => Fate::TakenByGit,
            // Somebody wrote over it, and it is still below that.
            (Some(Has::Unclear), Fate::Here) => Fate::Here,
            (_, Fate::Here) => Fate::Dropped,
            (_, fate) => fate,
        };
        if fate == Fate::Dropped {
            dropped_in.insert(&step.to);
        }
    }
    match fate {
        Fate::TakenByGit => Left::TakenByGit,
        Fate::NotYet if is_unknown => Left::Unknown,
        Fate::NotYet => Left::NeverIn,
        Fate::Here | Fate::Dropped => Left::Kept,
    }
}

/// What git has of the files in question.
struct Commits {
    blobs: HashMap<(String, String), Blob>,
    content: HashMap<String, Vec<u8>>,
}

impl Commits {
    fn read(workspace: &str, missing: &[Missing]) -> Result<Commits> {
        // Git must not fetch what it lacks.
        const ENV: &[(&str, &str)] = &[("GIT_NO_LAZY_FETCH", "1")];
        let prefix = prefix(workspace)?;
        let mut wanted: BTreeSet<(&str, &str)> = BTreeSet::new();
        for one in missing.iter().filter(|one| !one.path.contains('\n')) {
            let commits = one.moves.iter().flat_map(|step| [&step.from, &step.to]);
            wanted.extend(commits.map(|commit| (&commit[..], &one.path[..])));
        }
        let commits: BTreeSet<&str> = wanted.iter().map(|(commit, _)| *commit).collect();
        let mut questions = String::new();
        for commit in &commits {
            questions += &format!("{commit}^{{tree}}\n");
        }
        for (commit, path) in &wanted {
            questions += &format!("{commit}:{prefix}{path}\n");
        }
        let args = ["cat-file", "--batch-check=%(objecttype) %(objectname)"];
        let asked = git(workspace, &args).only_folder().env(ENV);
        let answer = asked.input(questions).run()?;
        let mut answers = answer.lines();
        let mut next = || answers.next().context("git cat-file gave too few answers");
        let mut there: BTreeSet<&str> = BTreeSet::new();
        for commit in &commits {
            if next()?.starts_with("tree ") {
                there.insert(commit);
            }
        }
        let mut blobs = HashMap::new();
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for (commit, path) in wanted {
            let line = next()?;
            let blob = match line.strip_prefix("blob ") {
                Some(id) => {
                    ids.insert(id.to_owned());
                    Blob::Id(id.to_owned())
                }
                None if there.contains(commit) && line.ends_with(" missing") => Blob::Absent,
                None => Blob::Unknown,
            };
            blobs.insert((commit.to_owned(), path.to_owned()), blob);
        }

        let mut content = HashMap::new();
        if ids.is_empty() {
            return Ok(Commits { blobs, content });
        }
        let questions: String = ids.iter().flat_map(|id| [&id[..], "\n"]).collect();
        let asked = git(workspace, &["cat-file", "--batch"]).only_folder();
        let asked = asked.env(ENV).input(questions).start();
        let answer = asked.finish_bytes()?;
        let mut rest = &answer[..];
        for id in ids {
            // <id> blob <size>\n<content>\n
            let end = memchr::memchr(b'\n', rest).context("git cat-file ended too early")?;
            let head = String::from_utf8_lossy(&rest[..end]);
            let size = head.rsplit(' ').next().unwrap_or_default().parse::<usize>();
            rest = &rest[end + 1..];
            let Ok(size) = size else {
                continue;
            };
            let data = rest.get(..size).context("git cat-file ended too early")?;
            content.insert(id, data.to_vec());
            rest = rest.get(size + 1..).unwrap_or_default();
        }
        Ok(Commits { blobs, content })
    }

    /// The file in a commit, which can lack it. Nothing if the commit is not known.
    fn content(&self, one: &Missing, commit: &str) -> Option<Option<&[u8]>> {
        match self.blobs.get(&(commit.to_owned(), one.path.clone()))? {
            Blob::Unknown => None,
            Blob::Absent => Some(None),
            Blob::Id(id) => Some(Some(self.content.get(id)?)),
        }
    }

    /// Whether a commit has the change. Nothing if the commit is not known.
    fn has(&self, one: &Missing, commit: &str) -> Option<Has> {
        let data = self.content(one, commit)?;
        Some(change_in(data, one.before.as_deref(), one.after.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_found_under_later_ones() {
        let has = |now: &str| {
            let (before, after) = ("a\nb\nc\nd\ne\n", "a\nB\nc\nd\ne\n");
            change_in(
                Some(now.as_bytes()),
                Some(before.as_bytes()),
                Some(after.as_bytes()),
            )
        };
        assert_eq!(has("a\nB\nc\nd\nE\n"), Has::Yes);
        assert_eq!(has("a\r\nB\r\nc\r\nd\r\ne\r\n"), Has::Yes);
        assert_eq!(has("a\nb\nc\nd\nE\n"), Has::No);
        assert_eq!(has("a\nother\nc\nd\ne\n"), Has::Unclear);
    }

    #[test]
    fn files_that_were_made_or_deleted() {
        let (some, none) = (Some(&b"x"[..]), None);
        assert_eq!(change_in(none, none, some), Has::No);
        assert_eq!(change_in(Some(b"y"), none, some), Has::Yes);
        assert_eq!(change_in(none, some, none), Has::Yes);
        assert_eq!(change_in(some, some, none), Has::No);
        assert_eq!(change_in(none, some, Some(b"y")), Has::No);
    }
}
