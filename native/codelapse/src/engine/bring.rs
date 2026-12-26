//! Brings what changed in one folder into another one that began from the same
//! files, and keeps what was changed there. Two changes of one file are put
//! together line by line. Where both changed the same lines, or in another way
//! that cannot be put together, it is a clash, and both versions can be kept.

use super::absent::{Absences, Reason};
use super::change::{Files, InTheWay, State};
use super::compare::differing_across;
use super::tree::FileMap;
use super::{Hash, Kind, Snapshot, Store, TreeEntry};
use crate::diff::{BOTH_END, BOTH_START, as_text, merge, merge_with_both};
use crate::fs;
use crate::path::{base_name, join, parent};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How messages call the folders, and the lines between two versions in a copy.
pub const PROJECT: &str = "project";
pub const COPY: &str = "copy";
const MINE: &str = "this copy";

/// A file that both sides changed, in ways that cannot be put together.
pub struct Clash {
    pub path: String,
    pub reason: String,
    pub kept: Option<Kept>,
    /// The cause is a file that is in no snapshot, so an update does not bring it.
    pub is_outside: bool,
}

/// Where the versions of both sides are.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kept {
    /// One after the other in the file itself.
    InFile,
    /// The one from the other side is in a file of its own, with this path.
    Beside(String),
    /// One side deleted the file, so there is only one version, and it is there.
    Only,
}

/// A clash in a copy that somebody still has to settle.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Unsettled {
    pub path: String,
    /// The file with the other version. Without it both are in the file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub beside: String,
}

impl Unsettled {
    /// Whether both versions are still there.
    pub fn is_open(&self, workspace: &str) -> bool {
        if !self.beside.is_empty() {
            return fs::exists(&join(workspace, &self.beside));
        }
        let marks = [
            format!("{BOTH_START} {MINE}"),
            format!("{BOTH_END} {PROJECT}"),
        ];
        let data = fs::read(&join(workspace, &self.path)).unwrap_or_default();
        let text = String::from_utf8_lossy(&data);
        let mut lines = text.lines();
        lines.any(|line| marks.iter().any(|mark| line.trim_end() == mark))
    }
}

/// What to bring, and where to.
pub struct Wish<'a> {
    pub to: &'a Store,
    pub from: &'a Store,
    /// The other folder as it is now.
    pub state: &'a Snapshot,
    /// The files that both had last.
    pub base: Hash,
    /// The files where things are brought to, as they are now.
    pub files: Hash,
    /// Into a copy, where both versions are kept if there is a clash. In the
    /// project nothing is written then.
    pub into_copy: bool,
}

pub struct Plan<'a> {
    /// The files that the other side changed.
    paths: Vec<String>,
    pub files: Files<'a>,
    /// Files that were changed on both sides, and are put together.
    pub merged: BTreeSet<String>,
    pub clashes: Vec<Clash>,
    /// Something is in the way, so nothing can be changed at all.
    pub is_blocked: bool,
    /// These are not in the other folder's snapshot, but may well be there. They
    /// stay as they were at the base.
    pub left_out: Vec<(String, State)>,
}

/// What became of a file that both sides changed.
enum Together {
    Is(State),
    /// The text with both versions in it.
    SameLines(String),
    /// The side that things are brought to has deleted it.
    DeletedHere,
    DeletedThere,
    NoText,
}

pub fn plan<'a>(wish: &Wish<'a>) -> Result<Plan<'a>> {
    let mut absences = Absences::new(wish.from, wish.state)?;
    let (mut old, mut new) = (FileMap::new(), FileMap::new());
    let mut left_out = Vec::new();
    let mut paths = Vec::new();
    for (path, before, after) in
        differing_across(wish.from, Some(wish.to), wish.base, wish.state.root)?
    {
        if after.is_none() && absences.reason(&path)? != Reason::Gone {
            left_out.push((path, before));
            continue;
        }
        old.extend(before.map(|before| (path.clone(), before)));
        new.extend(after.map(|after| (path.clone(), after)));
        paths.push(path);
    }

    let mut plan = Plan {
        paths: Vec::new(),
        files: Files::new(wish.to, Some(wish.from)),
        merged: BTreeSet::new(),
        clashes: Vec::new(),
        is_blocked: false,
        left_out,
    };
    // The other version of these goes into a file beside them.
    let mut beside = BTreeMap::new();
    plan.files.look_ahead(&paths.iter().collect::<Vec<_>>());
    for path in &paths {
        plan.bring(
            wish,
            path,
            (old.get(path), new.get(path)),
            &old,
            &mut beside,
        )?;
    }
    plan.clear_the_way(wish, &paths, &new, &mut beside)?;
    if wish.into_copy && !plan.is_blocked {
        for (path, reason) in beside {
            let place = plan.put_beside(&path, &new[&path])?;
            plan.clash(path, reason, Some(Kept::Beside(place)));
        }
    } else {
        for (path, reason) in beside {
            let is_outside = plan.is_outside(wish, &path);
            plan.clashes.push(Clash {
                path,
                reason,
                kept: None,
                is_outside,
            });
        }
    }
    plan.clashes.sort_by(|a, b| a.path.cmp(&b.path));
    plan.paths = paths;
    Ok(plan)
}

impl Plan<'_> {
    fn clash(&mut self, path: impl Into<String>, reason: impl Into<String>, kept: Option<Kept>) {
        self.clashes.push(Clash {
            path: path.into(),
            reason: reason.into(),
            kept,
            is_outside: false,
        });
    }

    fn bring(
        &mut self,
        wish: &Wish,
        path: &str,
        (old, new): (Option<&TreeEntry>, Option<&TreeEntry>),
        all_old: &FileMap,
        beside: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        let (here, there) = if wish.into_copy {
            (COPY, PROJECT)
        } else {
            (PROJECT, COPY)
        };
        let now = match self.files.now(path, all_old) {
            Ok(now) => now,
            // It is gone here as well.
            Err(InTheWay::Above | InTheWay::Folder) if new.is_none() => return Ok(()),
            Err(InTheWay::Above) => {
                let reason = format!("a folder above it was replaced in the {here}");
                beside.insert(path.to_owned(), reason);
                return Ok(());
            }
            Err(InTheWay::Folder) => {
                beside.insert(path.to_owned(), folder_in_place(here));
                return Ok(());
            }
            Err(InTheWay::Unreadable) => {
                self.is_blocked = true;
                self.clash(path, format!("it cannot be read in the {here}"), None);
                return Ok(());
            }
        };
        let kept = |kept| wish.into_copy.then_some(kept);
        let state = match self.put_together(path, old, new, now)? {
            Together::Is(state) => state,
            Together::SameLines(text) => {
                self.clash(path, "both changed the same lines", kept(Kept::InFile));
                let (hash, size) = self.files.make(text.into_bytes());
                self.files.wanted[path]
                    .clone()
                    .map(|now| TreeEntry { hash, size, ..now })
            }
            Together::DeletedHere => {
                let reason = format!("the {here} deleted it and the {there} changed it");
                self.clash(path, reason, kept(Kept::Only));
                new.cloned()
            }
            Together::DeletedThere => {
                let reason = format!("the {there} deleted it and the {here} changed it");
                self.clash(path, reason, kept(Kept::Only));
                return Ok(());
            }
            Together::NoText => {
                let reason = "both changed it, and it is not text";
                beside.insert(path.to_owned(), reason.into());
                return Ok(());
            }
        };
        self.files.wanted.insert(path.to_owned(), state);
        Ok(())
    }

    fn put_together(
        &mut self,
        path: &str,
        old: Option<&TreeEntry>,
        new: Option<&TreeEntry>,
        now: State,
    ) -> Result<Together> {
        let is = |a: Option<&TreeEntry>, b: Option<&TreeEntry>| super::change::is_same(a, b);
        if is(now.as_ref(), old) {
            return Ok(Together::Is(new.cloned()));
        }
        if is(now.as_ref(), new) {
            return Ok(Together::Is(now));
        }
        let (Some(new), Some(now)) = (new, &now) else {
            return Ok(if now.is_none() {
                Together::DeletedHere
            } else {
                Together::DeletedThere
            });
        };
        let kinds = [Some(new.kind), Some(now.kind), old.map(|old| old.kind)];
        if !kinds.into_iter().flatten().all(Kind::is_regular) {
            return Ok(Together::NoText);
        }
        let mut state = now.clone();
        if old.is_some_and(|old| old.kind == now.kind) {
            state.kind = new.kind;
        }
        if old.is_some_and(|old| old.hash == now.hash) {
            (state.hash, state.size) = (new.hash, new.size);
        } else if now.hash != new.hash && old.is_none_or(|old| old.hash != new.hash) {
            let base = match old {
                Some(old) => self.files.content(path, &old.hash)?,
                None => Vec::new(),
            };
            let mine = self.files.content(path, &now.hash)?;
            let theirs = self.files.content(path, &new.hash)?;
            let (Some(base), Some(mine), Some(theirs)) =
                (as_text(&base), as_text(&mine), as_text(&theirs))
            else {
                return Ok(Together::NoText);
            };
            let Some(text) = merge(base, mine, theirs) else {
                let text = merge_with_both(base, mine, theirs, [MINE, PROJECT]);
                return Ok(Together::SameLines(text));
            };
            (state.hash, state.size) = self.files.make(text.into_bytes());
            self.merged.insert(path.to_owned());
        }
        Ok(Together::Is(Some(state)))
    }

    /// A new file cannot come where a file stays above it, or files below it.
    fn clear_the_way(
        &mut self,
        wish: &Wish,
        paths: &[String],
        new: &FileMap,
        beside: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        let here = if wish.into_copy { COPY } else { PROJECT };
        for path in paths.iter().filter(|path| new.contains_key(*path)) {
            if !self.files.is_new(path) {
                continue;
            }
            let ends = path.match_indices('/').map(|(end, _)| end);
            let mut above = ends.map(|end| &path[..end]);
            let reason = if above.any(|above| matches!(self.files.wanted.get(above), Some(Some(_))))
            {
                format!("a folder above it is a file in the {here}")
            } else if self.has_others_inside(&wish.to.workspace, path) {
                folder_in_place(here)
            } else {
                continue;
            };
            self.files.wanted.insert(path.clone(), None);
            self.clashes.retain(|clash| clash.path != *path);
            beside.insert(path.clone(), reason);
        }
        Ok(())
    }

    /// Whether what is in the way of a file is in no snapshot.
    fn is_outside(&self, wish: &Wish, path: &str) -> bool {
        let ends = path.match_indices('/').map(|(end, _)| end);
        let mut all = ends.map(|end| &path[..end]).chain([path]);
        let in_the_way = all.find(|path| {
            let stat = fs::lstat(&join(&wish.to.workspace, path));
            stat.is_ok_and(|stat| !stat.is_dir())
        });
        if let Some(file) = in_the_way {
            return wish.to.find_file(&wish.files, file).is_none();
        }
        // Files that are to go are not in the way.
        let is_kept = |path: String| !matches!(self.files.wanted.get(&path), Some(None));
        let mut has_kept = false;
        if let Some(folder) = wish.to.find_entry(&wish.files, path) {
            let looked = wish.to.each_file(&folder.hash, path, &mut |path, _| {
                has_kept |= is_kept(path);
            });
            has_kept |= looked.is_err();
        }
        !has_kept
    }

    fn has_others_inside(&self, workspace: &str, folder: &str) -> bool {
        let full = join(workspace, folder);
        if !fs::lstat(&full).is_ok_and(|stat| stat.is_dir()) {
            return false;
        }
        let Ok(entries) = fs::list(&full) else {
            return true;
        };
        entries.into_iter().any(|entry| {
            let path = join(folder, &entry.name.unwrap_or_else(|shown| shown.into()));
            if entry.stat.is_ok_and(|stat| stat.is_dir()) {
                self.has_others_inside(workspace, &path)
            } else {
                !matches!(self.files.wanted.get(&path), Some(None))
            }
        })
    }

    /// Puts a file next to the one it would have replaced: "logo.from-project.png".
    fn put_beside(&mut self, path: &str, file: &TreeEntry) -> Result<String> {
        const MOST: usize = 1000;
        let mut folder = parent(path);
        let is_folder = |plan: &Self, folder: &str| {
            let full = join(&plan.files.store.workspace, folder);
            fs::lstat(&full).is_ok_and(|stat| stat.is_dir())
                && !matches!(plan.files.wanted.get(folder), Some(Some(_)))
        };
        while !folder.is_empty() && !is_folder(self, folder) {
            folder = parent(folder);
        }
        let name = base_name(path);
        let (stem, end) = match name.rfind('.') {
            Some(at) if at > 0 => name.split_at(at),
            _ => (name, ""),
        };
        for number in 1..MOST {
            let number = match number {
                1 => String::new(),
                number => format!("-{number}"),
            };
            let place = join(folder, &format!("{stem}.from-{PROJECT}{number}{end}"));
            let is_taken = self.files.wanted.contains_key(&place)
                || !matches!(self.files.now(&place, &FileMap::new()), Ok(None));
            if !is_taken {
                self.files.wanted.insert(place.clone(), Some(file.clone()));
                return Ok(place);
            }
        }
        bail!("Nothing was changed. There is no free name for the other version of {path}")
    }

    /// The files that already were as wanted.
    pub fn same(&self) -> Vec<String> {
        let paths = self.paths.iter();
        let same = paths.filter(|path| self.files.is_as_wanted(path));
        same.cloned().collect()
    }

    /// What somebody has to settle in the copy.
    pub fn unsettled(&self) -> Vec<Unsettled> {
        let open = self.clashes.iter().filter_map(|clash| {
            let beside = match clash.kept.as_ref()? {
                Kept::InFile => String::new(),
                Kept::Beside(place) => place.clone(),
                Kept::Only => return None,
            };
            Some(Unsettled {
                path: clash.path.clone(),
                beside,
            })
        });
        open.collect()
    }
}

fn folder_in_place(side: &str) -> String {
    format!("there is a folder in its place in the {side}")
}
