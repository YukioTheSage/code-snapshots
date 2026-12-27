//! What two computers both had last of a file, and who changed it since.
//!
//! Each version has a number, and says which others it builds on. The last one that both
//! have in their notes is where their ways parted. There can be two of them, if each took
//! over the work of the other at the same time: then both together are, merged.
//!
//! Work also gets from one computer to the other by git or by hand, and then the same
//! version has two numbers. That is why the content and the times are looked at too, but
//! only for what came after the last version that both know.

use super::Link;
use super::log::short;
use super::state::{Item, LARGEST, Listing, Maybe, NOW, State, Version, item_of, key};
use crate::diff::{as_text, merge};
use crate::engine::Kind;
use crate::engine::objects::sha256;
use crate::git::{self, git};
use crate::proved::{Take, take};
use anyhow::{Context, Result};
use std::collections::HashSet;

/// A file that is not the same on both computers.
#[derive(Clone, Debug)]
pub struct Difference {
    pub path: String,
    pub base: Base,
    /// The versions that the base was made of.
    pub parted_at: Vec<Version>,
    pub mine: Maybe,
    pub theirs: Maybe,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Base {
    Known(Maybe),
    /// It was different from the start, and git does not know it either.
    Unknown,
}

impl Base {
    /// What a merge starts from. Without anything, both versions are kept.
    pub fn item(self) -> Maybe {
        match self {
            Base::Known(item) => item,
            Base::Unknown => None,
        }
    }
}

impl Difference {
    pub fn is_changed_there(&self) -> bool {
        match self.base {
            Base::Known(base) => key(&base) != key(&self.theirs),
            // A file that only one of them has is new there.
            Base::Unknown => self.theirs.is_some(),
        }
    }

    pub fn is_changed_here(&self) -> bool {
        match self.base {
            Base::Known(base) => key(&base) != key(&self.mine),
            Base::Unknown => self.mine.is_some(),
        }
    }
}

/// The versions that both had last. me and them are the computers whose notes these are,
/// or none if they are of several.
///
/// Both computers have to find the same here, or each would take from the other what
/// that one had just taken back.
pub fn last_common(mine: &[Version], me: &str, theirs: &[Version], them: &str) -> Vec<Version> {
    let mut common = Vec::new();
    let (mut after, mut after_there) = (0, 0);
    for (at, version) in mine.iter().enumerate() {
        let Some(there) = theirs.iter().position(|other| other.is_same(version)) else {
            continue;
        };
        (after, after_there) = (at + 1, after_there.max(there + 1));
        let other = &theirs[there];
        let which = if other.is_without { other } else { version };
        common.push(Version {
            until: version.until.min(other.until),
            ..which.clone()
        });
    }
    // Then they may have come to the same in another way. If one of them went back to
    // something older, that is a change like any other, and the later one counts.
    let is_own = |version: &&Version, by: &str| {
        !version.is_without && (by.is_empty() || version.by.is_empty() || version.by == by)
    };
    let mut met: Option<((i64, i64), Version)> = None;
    for version in mine[after..].iter().filter(|version| is_own(version, me)) {
        for other in theirs[after_there..]
            .iter()
            .filter(|other| is_own(other, them))
        {
            let order = (
                version.until.min(other.until),
                version.until.max(other.until),
            );
            if key(&version.item) == key(&other.item)
                && met.as_ref().is_none_or(|(best, _)| *best < order)
            {
                let mut both = Version {
                    until: order.0,
                    ..version.clone()
                };
                other.add_to(&mut both.builds_on);
                met = Some((order, both));
            }
        }
    }
    if let Some((_, both)) = met {
        return vec![both];
    }
    let is_last = |one: &&Version| {
        let mut others = common.iter().filter(|other| !other.is_same(one));
        !others.any(|other| one.is_part_of(other))
    };
    common.iter().filter(is_last).cloned().collect()
}

/// What a merge starts from if the ways parted at these versions.
fn base_of(
    link: &Link,
    parted_at: &[Version],
    mine: &[Version],
    theirs: &[Version],
    depth: usize,
) -> Base {
    const DEEPEST: usize = 5;
    let Some((first, others)) = parted_at.split_first() else {
        return Base::Unknown;
    };
    let mut all = first.clone();
    for one in others {
        if depth == DEEPEST {
            return Base::Unknown;
        }
        let past = |version: &Version| -> Vec<Version> {
            let (near, far) = if theirs.last().is_some_and(|last| last.by == version.by) {
                (theirs, mine)
            } else {
                (mine, theirs)
            };
            let far = far
                .iter()
                .filter(|one| !near.iter().any(|known| known.is_same(one)));
            let past = far.chain(near).filter(|one| one.is_part_of(version));
            past.chain([version]).cloned().collect()
        };
        let (left, right) = (past(&all), past(one));
        let common = last_common(&left, &all.by, &right, &one.by);
        let base = base_of(link, &common, &left, &right, depth + 1);
        let Some(item) = merge_items(link, base, &all.item, &one.item) else {
            return Base::Unknown;
        };
        let mut builds_on = all.builds_on.clone();
        all.add_to(&mut builds_on);
        one.add_to(&mut builds_on);
        all = Version {
            item,
            builds_on,
            ..Version::default()
        };
    }
    Base::Known(all.item)
}

/// Both versions in one, or nothing if they do not fit together.
pub fn merge_items(link: &Link, base: Base, a: &Maybe, b: &Maybe) -> Option<Maybe> {
    if key(a) == key(b) {
        return Some(*a);
    }
    let Base::Known(base) = base else { return None };
    match take(key(a) == key(&base), key(b) == key(&base), false) {
        Take::Theirs => return Some(*b),
        Take::Ours => return Some(*a),
        Take::Neither => {}
    }
    let (base, a, b) = (base?, (*a)?, (*b)?);
    let are_files = [base, a, b].iter().all(|item| item.kind.is_regular());
    let read = |item: &Item| link.blob(&item.hash).filter(|_| are_files);
    let (base_data, a_data, b_data) = (read(&base)?, read(&a)?, read(&b)?);
    let text = merge(as_text(&base_data)?, as_text(&a_data)?, as_text(&b_data)?)?;
    let merged = Item {
        kind: if a.kind == base.kind { b.kind } else { a.kind },
        hash: sha256(text.as_bytes()),
        size: text.len() as i64,
        crlf: a.crlf,
    };
    link.put_blob(&merged.hash, text.as_bytes()).ok()?;
    Some(Some(merged))
}

/// What another computer has and had.
pub struct Peer {
    pub device: String,
    pub state: State,
    pub files: Listing,
    pub commits: Vec<String>,
}

impl Peer {
    /// Whether this can be a different project, going by the files here.
    pub fn shares_nothing(&self, link: &Link) -> bool {
        let data = crate::fs::read(&link.path("files")).unwrap_or_default();
        let mine = super::state::decode(&data).unwrap_or_default();
        let mut files = mine.iter();
        !files.any(|(path, item)| {
            self.files
                .get(path)
                .is_some_and(|one| one.hash == item.hash)
        })
    }

    /// What it had of a file. The one that it has now is last.
    pub fn versions(&self, path: &str) -> Vec<Version> {
        let item = self.files.get(path).copied();
        match self.state.versions.get(path) {
            Some(versions) if !versions.is_empty() => versions.clone(),
            // It has not heard yet that somebody has this file in another way.
            _ => vec![Version {
                item,
                until: NOW,
                ..Version::default()
            }],
        }
    }
}

/// Whether a file counts as the same. If the system of one of them has no mark for
/// programs, or cannot make links everywhere, that says nothing.
fn is_same(a: &Maybe, b: &Maybe, no_modes: bool) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.hash == b.hash && (a.kind == b.kind || no_modes),
        (Some(one), None) | (None, Some(one)) => no_modes && one.kind == Kind::Link,
    }
}

/// The files that differ, without what both had.
pub fn differing(mine: &Listing, peer: &Peer) -> Vec<Difference> {
    let no_modes = peer.state.no_modes || cfg!(windows);
    let paths = mine
        .keys()
        .chain(peer.files.keys().filter(|path| !mine.contains_key(*path)));
    let all = paths.map(|path| (path, mine.get(path).copied(), peer.files.get(path).copied()));
    let differing = all.filter(|(_, mine, theirs)| !is_same(mine, theirs, no_modes));
    let differing = differing.map(|(path, mine, mut theirs)| {
        if let (true, Some(mine), Some(theirs)) = (no_modes, &mine, &mut theirs)
            && theirs.kind.is_regular()
            && mine.kind.is_regular()
        {
            theirs.kind = mine.kind;
        }
        Difference {
            path: path.clone(),
            base: Base::Unknown,
            parted_at: Vec::new(),
            mine,
            theirs,
        }
    });
    let mut differing: Vec<_> = differing.collect();
    differing.sort_by(|a, b| a.path.cmp(&b.path));
    differing
}

/// Fills in what both had last, from the notes of both and from git.
pub fn find_bases(
    link: &Link,
    differing: &mut [Difference],
    peer: &Peer,
    versions: impl Fn(&str) -> Vec<Version>,
    commits: &[String],
) -> Result<()> {
    let no_modes = peer.state.no_modes || cfg!(windows);
    let with_kind = |mut version: Version, kind: Option<Kind>| {
        if let (true, Some(item), Some(kind)) = (no_modes, &mut version.item, kind)
            && item.kind.is_regular()
        {
            item.kind = kind;
        }
        version
    };
    let (me, them) = (short(&link.settings.device), short(&peer.device));
    let mut notes = Vec::with_capacity(differing.len());
    for one in differing.iter_mut() {
        let kind = one.mine.or(one.theirs).map(|item| item.kind);
        let kind = kind.filter(|kind| kind.is_regular());
        let same_kind = |all: Vec<Version>| -> Vec<Version> {
            all.into_iter().map(|one| with_kind(one, kind)).collect()
        };
        let mine = same_kind(versions(&one.path));
        let theirs = same_kind(peer.versions(&one.path));
        one.parted_at = last_common(&mine, &me, &theirs, &them);
        notes.push((mine, theirs));
    }
    if let Some(commit) = common_commit(commits, &peer.commits)
        && !differing.is_empty()
        // Without git, there is less to go by, as in a project that does not use it.
        && let Ok((at, files)) = files_at(link, commit, differing)
    {
        for (one, file) in differing.iter_mut().zip(files) {
            let Some(mut file) = file else { continue };
            if one.parted_at.iter().any(|last| last.until >= at) {
                continue;
            }
            if let Some(file) = &mut file {
                let kinds = one.mine.or(one.theirs).map(|item| item.kind);
                file.kind = kinds.unwrap_or(file.kind);
            }
            one.parted_at = vec![Version {
                item: file,
                until: at,
                ..Version::default()
            }];
        }
    }
    for (one, (mine, theirs)) in differing.iter_mut().zip(notes) {
        one.base = base_of(link, &one.parted_at, &mine, &theirs, 0);
    }
    Ok(())
}

/// The newest commit that both have. Each list has the newest ones first.
fn common_commit<'a>(mine: &[String], theirs: &'a [String]) -> Option<&'a String> {
    let mine: HashSet<&String> = mine.iter().collect();
    theirs.iter().find(|commit| mine.contains(commit))
}

/// The last commits that this folder builds on.
pub fn commits_of(workspace: &str) -> Vec<String> {
    let (_, head) = git::read_head(workspace);
    if head.is_empty() {
        return Vec::new();
    }
    let args = ["rev-list", "--topo-order", "--max-count=2000", &head];
    let list = git(workspace, &args).only_folder().run();
    let list = list.unwrap_or_default();
    list.lines().map(str::to_owned).collect()
}

/// When a commit was made, and these files as they are in it. Nothing for a file that
/// cannot be told.
fn files_at(link: &Link, commit: &str, paths: &[Difference]) -> Result<(i64, Vec<Option<Maybe>>)> {
    let workspace = &link.settings.project;
    let args = ["show", "-s", "--format=%ct", commit];
    let at = git(workspace, &args).only_folder().run()?;
    let at = at.trim().parse::<i64>().context("git gives no time")? * 1000;
    let above = git::prefix(workspace)?;

    let is_plain = |path: &str| !path.contains('\n');
    let mut input = String::new();
    for one in paths.iter().filter(|one| is_plain(&one.path)) {
        input += &format!("{commit}:{above}{}\n", one.path);
    }
    let git = git(workspace, &["cat-file", "--batch"]).input(input);
    let answer = git.only_folder().start().finish_bytes()?;
    let mut rest = &answer[..];
    let mut files = Vec::with_capacity(paths.len());
    for one in paths {
        if !is_plain(&one.path) {
            files.push(None);
            continue;
        }
        let end = rest.iter().position(|byte| *byte == b'\n');
        let (line, after) = rest.split_at(end.context("git stopped early")?);
        rest = &after[1..];
        let line = String::from_utf8_lossy(line);
        if line.ends_with(" missing") {
            files.push(Some(None));
            continue;
        }
        let mut words = line.rsplit(' ');
        let size: usize = words
            .next()
            .unwrap_or_default()
            .parse()
            .context("git said")?;
        let is_file = words.next() == Some("blob");
        let data = rest.get(..size).context("git stopped early")?;
        rest = rest.get(size + 1..).context("git stopped early")?;
        files.push(if !is_file {
            // There was a folder.
            Some(None)
        } else if size as i64 > LARGEST {
            None
        } else {
            let (item, data) = item_of(Kind::File, data.to_vec());
            link.put_blob(&item.hash, &data)?;
            Some(Some(item))
        });
    }
    Ok((at, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(
        by: &str,
        number: u64,
        text: &str,
        until: i64,
        builds_on: &[(&str, u64)],
    ) -> Version {
        Version {
            item: (!text.is_empty()).then(|| item_of(Kind::File, text.into()).0),
            until,
            by: by.into(),
            number,
            builds_on: builds_on
                .iter()
                .map(|(by, number)| ((*by).into(), *number))
                .collect(),
            is_without: false,
        }
    }

    fn find(mine: &[Version], theirs: &[Version]) -> Vec<Maybe> {
        let items =
            |found: Vec<Version>| -> Vec<Maybe> { found.iter().map(|one| one.item).collect() };
        let found = items(last_common(mine, "a", theirs, "b"));
        let mut other = items(last_common(theirs, "b", mine, "a"));
        if found != other {
            other.reverse();
        }
        assert_eq!(found, other);
        found
    }

    #[test]
    fn the_later_move_counts() {
        let sides = |mine: &[(&str, i64)], theirs: &[(&str, i64)]| {
            let all = |by: &str, side: &[(&str, i64)]| -> Vec<Version> {
                let side = side.iter().zip(0..);
                side.map(|((text, until), number)| version(by, number, text, *until, &[]))
                    .collect()
            };
            find(&all("a", mine), &all("b", theirs))
        };
        let is = |text: &str| vec![version("", 0, text, 0, &[]).item];
        assert_eq!(sides(&[("0", 5), ("1", NOW)], &[("0", NOW)]), is("0"));
        assert_eq!(
            sides(&[("0", 5), ("1", 9), ("2", NOW)], &[("0", 6), ("1", NOW)]),
            is("1")
        );
        assert_eq!(sides(&[("", 5), ("1", NOW)], &[("", NOW)]), is(""));
        assert_eq!(sides(&[("1", NOW)], &[("2", NOW)]), vec![]);
        // One made it and took it back after the other had got it.
        assert_eq!(
            sides(&[("0", 5), ("1", 9), ("0", NOW)], &[("0", 7), ("1", NOW)]),
            is("1")
        );
    }

    #[test]
    fn versions_with_numbers_say_more_than_times() {
        let item = |text: &str| version("", 0, text, 0, &[]).item;
        // b took over the file when a had deleted it already.
        let mine = [
            version("a", 0, "", 5, &[]),
            version("a", 1, "1", 9, &[("a", 0)]),
            version("a", 2, "", NOW, &[("a", 1)]),
        ];
        let theirs = [
            version("b", 0, "", 20, &[]),
            version("a", 0, "", 20, &[]),
            version("a", 1, "1", 20, &[("a", 0)]),
            version("b", 1, "1", NOW, &[("a", 1), ("b", 0)]),
        ];
        assert_eq!(find(&mine, &theirs), [item("1")]);
        // Each took over the work of the other at the same time.
        let mine = [
            version("a", 0, "0", 5, &[]),
            version("a", 1, "1", 9, &[("a", 0)]),
            version("b", 0, "0", 9, &[]),
            version("b", 1, "2", 9, &[("b", 0)]),
            version("a", 2, "12", NOW, &[("a", 1), ("b", 1)]),
        ];
        let theirs = [
            version("b", 0, "0", 5, &[]),
            version("b", 1, "2", 7, &[("b", 0)]),
            version("b", 2, "3", 9, &[("b", 1)]),
            version("a", 0, "0", 9, &[]),
            version("a", 1, "1", 9, &[("a", 0)]),
            version("b", 3, "13", NOW, &[("a", 1), ("b", 2)]),
        ];
        assert_eq!(find(&mine, &theirs), [item("1"), item("2")]);
    }
}
