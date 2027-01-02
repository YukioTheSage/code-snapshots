//! Copies folders on several threads.

use super::real_path;
use crate::fs::{self, Expected, FolderPair, GitStat, Mode, Stat, StatKind};
use crate::git::is_linked_worktree;
use crate::path::{base_name, is_full, is_under, join, parent};
use crate::util::start_threads;
use anyhow::{Context, Result};
use compact_str::CompactString;
use rayon::Scope;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use xxhash_rust::xxh3::Xxh3;

/// Files next to each other are copied by one thread, this many at a time.
const TOGETHER: usize = 48;

/// What a file must look like to be copied.
enum Wanted {
    /// The number of the file in git's list, and its state there.
    #[cfg_attr(windows, allow(dead_code))]
    Tracked {
        number: usize,
        stat: GitStat,
        mode: Mode,
    },
    Seen(Stat),
}

pub struct File {
    name: CompactString,
    is_link: bool,
    wanted: Wanted,
}

/// What to copy of a folder.
#[derive(Default)]
pub struct Folder {
    files: Vec<File>,
    folders: BTreeMap<CompactString, Folder>,
    /// What it was like, if the copy must have the same permissions.
    seen: Option<Stat>,
}

impl Folder {
    pub fn folders(&self) -> impl Iterator<Item = (&str, &Folder)> {
        self.folders
            .iter()
            .map(|(name, inside)| (&name[..], inside))
    }

    pub fn has_file(&self, name: &str) -> bool {
        self.files.iter().any(|file| file.name == name)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }

    /// Takes the files with these names out of the folder at a path.
    pub fn split_off(&mut self, path: &str, names: &[&str]) -> Folder {
        let mut taken = Folder::default();
        let from = self.inside(path);
        let (some, rest) = std::mem::take(&mut from.files)
            .into_iter()
            .partition(|file| names.contains(&&file.name[..]));
        from.files = rest;
        taken.inside(path).files = some;
        taken
    }

    /// Whether there is a file, link or folder at a path.
    pub fn has(&self, path: &str) -> bool {
        self.find(path).is_some()
            || (self.find(parent(path))).is_some_and(|folder| folder.has_file(base_name(path)))
    }

    pub fn find(&self, path: &str) -> Option<&Folder> {
        path.split('/')
            .try_fold(self, |folder, part| folder.folders.get(part))
    }

    /// The folder at a path inside this one, which is added if needed.
    fn inside(&mut self, path: &str) -> &mut Folder {
        let parts = path.split('/').filter(|part| !part.is_empty());
        parts.fold(self, |folder, part| {
            folder.folders.entry(part.into()).or_default()
        })
    }
}

/// Everything git's list has, apart from what is left out, and files that are
/// older than the rules for them. Git does not write a file again when rules
/// for line endings or filters change, but a new worktree has the new ones.
/// all_rules is when the rules for all files changed, in seconds.
#[cfg(unix)]
pub fn tracked(index: &super::index::Index, leave_out: &[&str], all_rules: u32) -> Folder {
    use super::index::EntryKind;
    /// Files that are written together are not in order.
    const TOGETHER: u32 = 2;
    let mut rules: hashbrown::HashMap<&str, u32> = hashbrown::HashMap::new();
    rules.insert("", all_rules);
    for entry in &index.entries {
        let path = index.path(entry);
        if path.ends_with(".gitattributes") && base_name(path) == ".gitattributes" {
            let changed = rules.entry(parent(path)).or_default();
            *changed = (*changed).max(entry.stat.mtime[0]);
        }
    }
    let leave_out: hashbrown::HashSet<&str> = leave_out.iter().copied().collect();
    let mut top = Folder::default();
    let entries = index.entries.iter().enumerate();
    let mut entries = entries
        .filter(|(_, entry)| {
            let is_left = !leave_out.is_empty() && leave_out.contains(index.path(entry));
            !is_left && (index.is_settled(entry) || entry.kind == EntryKind::Submodule)
        })
        .peekable();
    while let Some((_, first)) = entries.peek() {
        let dir = parent(index.path(first));
        let folder = top.inside(dir);
        let mut above = Some(dir);
        let mut changed = 0;
        while let Some(dir) = above {
            changed = changed.max(rules.get(dir).copied().unwrap_or(0));
            above = (!dir.is_empty()).then(|| parent(dir));
        }
        while let Some((number, entry)) =
            entries.next_if(|(_, entry)| parent(index.path(entry)) == dir)
        {
            let name = base_name(index.path(entry)).into();
            if entry.kind == EntryKind::Submodule {
                // Git makes an empty folder for it.
                folder.folders.entry(name).or_default();
                continue;
            }
            if entry.stat.mtime[0].saturating_add(TOGETHER) < changed {
                continue;
            }
            folder.files.push(File {
                name,
                is_link: entry.kind == EntryKind::Link,
                wanted: Wanted::Tracked {
                    number,
                    stat: entry.stat,
                    mode: if entry.kind == EntryKind::Program {
                        Mode::Program
                    } else {
                        Mode::File
                    },
                },
            });
        }
    }
    top
}

/// One of the paths that a new worktree gets although git does not track them.
pub struct Extra {
    pub path: String,
    pub what: Folder,
    /// Changes whenever any file in it does.
    pub print: String,
    /// Links that name a place in the worktree by its full path.
    pub links: Vec<String>,
    /// It holds a Python environment, which knows the folder it was made in.
    pub has_python: bool,
    /// Files that say that all is there, and so are to be copied last.
    pub last: Folder,
}

struct Walk<'a> {
    top: &'a str,
    /// Never copied: the new worktree itself.
    except: &'a str,
    /// Names of folders in node_modules that are left out.
    leave_out: &'a [&'a str],
}

/// What was found in one folder.
#[derive(Default)]
struct Found {
    what: Folder,
    print: u128,
    links: Vec<String>,
    has_python: bool,
}

/// Looks at a path in the worktree at top. None if there is nothing.
pub fn look(top: &str, path: &str, except: &str, leave_out: &[&str]) -> Result<Option<Extra>> {
    let full = join(top, path);
    let stat = match fs::lstat(&full) {
        Err(fs::Error::NotFound) => return Ok(None),
        other => other.with_context(|| format!("Cannot look at {path}"))?,
    };
    let walk = Walk {
        top,
        except,
        leave_out,
    };
    let name = CompactString::from(base_name(path));
    let mut what = Folder::default();
    let above = what.inside(parent(path));
    let found = if stat.is_dir() {
        let found = walk.folder(path, stat);
        let Some(mut found) = found.with_context(|| format!("Cannot read {path}"))? else {
            return Ok(None);
        };
        let inside = std::mem::take(&mut found.what);
        above.folders.insert(name, inside);
        found
    } else {
        let mut found = Found::default();
        let mut print = Xxh3::new();
        walk.file(path, name, stat, &mut found, &mut print)?;
        found.print = print.digest128();
        above.files = std::mem::take(&mut found.what.files);
        found
    };
    Ok(Some(Extra {
        path: path.to_owned(),
        what,
        print: format!("{:032x}", found.print),
        links: found.links,
        has_python: found.has_python,
        last: Folder::default(),
    }))
}

impl Walk<'_> {
    /// None for what stays where it is: snapshots, and other worktrees.
    fn folder(&self, path: &str, stat: Stat) -> Result<Option<Found>> {
        let full = join(self.top, path);
        let is_left_out = || {
            self.leave_out.contains(&base_name(path)) && base_name(parent(path)) == "node_modules"
        };
        if base_name(path) == ".snapshots" || full == self.except || is_left_out() {
            return Ok(None);
        }
        let mut entries = fs::list(&full)?;
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let mut names = entries.iter().map(|entry| entry.name.as_deref());
        if names.any(|name| name == Ok(".git")) && is_linked_worktree(&full) {
            return Ok(None);
        }
        let mut found = Found::default();
        // Windows can be late with telling the folder above of a change.
        let is_late = cfg!(windows) && !self.leave_out.is_empty();
        found.what.seen = Some(if is_late { fs::lstat(&full)? } else { stat });
        let mut print = Xxh3::new();
        let mut inside = Vec::new();
        for entry in entries {
            let name = entry
                .name
                .map_err(|shown| anyhow::anyhow!("the name of {path}/{shown} is not valid text"))?;
            match entry.stat {
                Ok(stat) if stat.is_dir() => inside.push((name, stat)),
                Ok(stat) => {
                    self.file(&join(path, &name), name, stat, &mut found, &mut print)?;
                }
                Err(fs::Error::NotFound) => {}
                Err(err) => return Err(err).with_context(|| join(path, &name)),
            }
        }
        let visit =
            |(name, stat): (CompactString, Stat)| match self.folder(&join(path, &name), stat) {
                Ok(child) => Ok(child.map(|child| (name, child))),
                Err(err) => Err(err),
            };
        let children: Vec<_> = if inside.len() > 1 {
            let children = inside.into_par_iter().with_max_len(1).map(visit);
            children.collect::<Result<_>>()?
        } else {
            inside.into_iter().map(visit).collect::<Result<_>>()?
        };
        for (name, child) in children.into_iter().flatten() {
            print.update(name.as_bytes());
            print.update(b"/");
            print.update(&child.print.to_le_bytes());
            found.links.extend(child.links);
            found.has_python |= child.has_python;
            found.what.folders.insert(name, child.what);
        }
        found.print = print.digest128();
        Ok(Some(found))
    }

    fn file(
        &self,
        path: &str,
        name: CompactString,
        stat: Stat,
        found: &mut Found,
        print: &mut Xxh3,
    ) -> Result<()> {
        match stat.kind {
            StatKind::File => {}
            StatKind::Link => {
                let target = match fs::read_folder_link(&join(self.top, path)) {
                    Err(_) if cfg!(windows) => anyhow::bail!(
                        "{path} is a link to a file, and those cannot be copied on Windows"
                    ),
                    other => other?,
                };
                if std::str::from_utf8(&target).is_ok_and(|to| inside(to, self.top).is_some()) {
                    found.links.push(path.to_owned());
                }
            }
            // Sockets and pipes belong to a program that runs.
            _ => return Ok(()),
        }
        print.update(name.as_bytes());
        print.update(&[0, stat.kind as u8]);
        for number in [stat.size, stat.mtime, stat.ctime, stat.inode as i64] {
            print.update(&number.to_le_bytes());
        }
        found.has_python |= name == "pyvenv.cfg";
        found.what.files.push(File {
            name,
            is_link: stat.kind == StatKind::Link,
            wanted: Wanted::Seen(stat),
        });
        Ok(())
    }
}

/// Whether nothing was added to or taken out of the folders since they were looked at.
/// Files that changed meanwhile are not copied, so that is known already.
pub fn is_as_seen(top: &str, folder: &Folder) -> bool {
    let is_same = |seen: &Stat| {
        let now = fs::lstat(top);
        now.is_ok_and(|now| now.same_state(seen) && now.ctime == seen.ctime)
    };
    let inside: Vec<_> = folder.folders.iter().collect();
    folder.seen.as_ref().is_none_or(is_same)
        && inside
            .par_iter()
            .with_min_len(4)
            .all(|(name, child)| is_as_seen(&join(top, name), child))
}

#[derive(Default)]
pub struct Copied {
    /// The new state of files in git's list.
    pub tracked: Vec<(usize, GitStat)>,
    /// Files that git does not know and that could not be copied, and why.
    pub failed: Vec<(String, String)>,
}

/// Copies what the folders say from one place to another. What git tracks may
/// be missing afterwards, and git then writes it.
pub fn copy(from: &str, to: &str, folders: &[&Folder]) -> Result<Copied> {
    start_threads();
    let copied = Mutex::new(Copied::default());
    let pair = Arc::new(FolderPair::open(from, to).context("Cannot open the folder")?);
    let copy_all = || {
        for folder in folders {
            rayon::scope(|scope| copy_folder(scope, folder, "", pair.clone(), &copied));
        }
    };
    if fs::wants_one_thread(to) {
        let one = rayon::ThreadPoolBuilder::new().num_threads(1).build()?;
        one.install(copy_all);
    } else {
        copy_all();
    }
    // A folder that nobody may write to has to be filled first.
    for folder in folders {
        set_modes(folder, to);
    }
    Ok(copied.into_inner().unwrap_or_default())
}

fn copy_folder<'a>(
    scope: &Scope<'a>,
    folder: &'a Folder,
    path: &str,
    pair: Arc<FolderPair>,
    copied: &'a Mutex<Copied>,
) {
    for (name, child) in &folder.folders {
        let (pair, path) = (pair.clone(), join(path, name));
        scope.spawn(move |scope| match pair.enter(name) {
            Ok(inside) => copy_folder(scope, child, &path, Arc::new(inside), copied),
            Err(err) => add_failed(child, &path, &err.to_string(), copied),
        });
    }
    let mut parts = folder.files.chunks(TOGETHER);
    let first = parts.next();
    for files in parts {
        let (pair, path) = (pair.clone(), path.to_owned());
        scope.spawn(move |_| copy_files(files, &path, &pair, copied));
    }
    if let Some(files) = first {
        copy_files(files, path, &pair, copied);
    }
}

fn add(copied: &Mutex<Copied>, found: Copied) {
    if let Ok(mut copied) = copied.lock() {
        copied.tracked.extend(found.tracked);
        copied.failed.extend(found.failed);
    }
}

/// Git writes the tracked ones that are missing, so only others count.
fn add_failed(folder: &Folder, path: &str, reason: &str, copied: &Mutex<Copied>) {
    if folder.seen.is_some() {
        let failed = vec![(path.to_owned(), reason.to_owned())];
        add(
            copied,
            Copied {
                failed,
                ..Copied::default()
            },
        );
    }
    for (name, child) in &folder.folders {
        add_failed(child, &join(path, name), reason, copied);
    }
}

fn copy_files(files: &[File], path: &str, pair: &FolderPair, copied: &Mutex<Copied>) {
    let mut buffer = Vec::new();
    let mut found = Copied::default();
    for file in files {
        let (expected, mode) = match &file.wanted {
            Wanted::Tracked { stat, mode, .. } => (Expected::Git(stat), *mode),
            Wanted::Seen(stat) => (Expected::Seen(stat), Mode::Exact(stat.mode)),
        };
        let result = if file.is_link {
            pair.copy_link(&file.name, expected)
        } else {
            pair.copy_file(&file.name, expected, mode, &mut buffer)
        };
        match (&file.wanted, result) {
            (Wanted::Tracked { number, .. }, Ok(Some(stat))) => {
                found.tracked.push((*number, stat));
            }
            (Wanted::Tracked { .. }, _) | (_, Ok(Some(_))) => {}
            (Wanted::Seen(_), result) => {
                let reason = match result {
                    Err(err) => err.to_string(),
                    Ok(_) => "it changed while it was copied".into(),
                };
                found.failed.push((join(path, &file.name), reason));
            }
        }
    }
    add(copied, found);
}

fn set_modes(folder: &Folder, full: &str) {
    for (name, child) in &folder.folders {
        set_modes(child, &join(full, name));
    }
    if let Some(seen) = folder.seen
        && fs::lstat(full).is_ok_and(|stat| stat.is_dir() && stat.mode != seen.mode)
    {
        let _ = fs::set_mode(full, seen.mode);
    }
}

/// Where a full path leads to inside a folder, beginning with "/". On Windows the same
/// place can have several names, and a link that is not found out would lead from the
/// new folder into the old one.
fn inside(target: &str, folder: &str) -> Option<String> {
    if !is_full(target) {
        return None;
    }
    let rest = |target: &str, folder: &str| {
        is_under(target, folder).then(|| target[folder.len()..].to_owned())
    };
    rest(target, folder).or_else(|| {
        if !cfg!(windows) {
            return None;
        }
        rest(&real_path(target).ok()?, &real_path(folder).ok()?)
    })
}

/// Points links that named a place in one worktree to the same one in another.
/// They are in at for now, and work once they are in to.
pub fn move_links(from: &str, at: &str, to: &str, links: &[String]) -> Result<()> {
    for path in links {
        let link = join(at, path);
        let Ok(target) = fs::read_folder_link(&link).map(String::from_utf8) else {
            continue;
        };
        let Ok(target) = target else {
            continue;
        };
        // Already led to the new folder. A worktree inside the old one would else
        // be taken for a place in the old one, and the link would be led astray.
        if inside(&target, to).is_some() {
            continue;
        }
        let Some(rest) = inside(&target, from) else {
            continue;
        };
        fs::remove_folder_link(&link)
            .and_then(|()| fs::make_folder_link(&link, [to, &rest].concat().as_bytes()))
            .with_context(|| format!("Cannot change the link {path}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What fs says about links is only used here on Windows, so this goes through all
    /// of it: finding them, copying them, and leading them to another place.
    #[test]
    fn links_to_folders_are_copied_and_led_to_the_new_place() {
        let temp = std::env::temp_dir().join(format!("codelapse-links-{}", std::process::id()));
        let base = crate::path::from_system(temp.to_str().unwrap());
        fs::make_dirs(&base).unwrap();
        let base = real_path(&base).unwrap();
        let (old, new) = (join(&base, "old"), join(&base, "new"));
        for folder in ["old/part", "old/node_modules/a", "other", "new"] {
            fs::make_dirs(&join(&base, folder)).unwrap();
        }
        std::fs::write(join(&old, "part/x.txt"), "old").unwrap();
        for (name, target) in [("in", "old/part"), ("out", "other"), ("gone", "old/none")] {
            let link = join(&old, &format!("node_modules/{name}"));
            fs::make_folder_link(&link, join(&base, target).as_bytes()).unwrap();
        }
        let extra = look(&old, "node_modules", "", &[]).unwrap().unwrap();
        assert_eq!(extra.links.len(), 2);
        let copied = copy(&old, &new, &[&extra.what]).unwrap();
        assert!(copied.failed.is_empty(), "{:?}", copied.failed);
        move_links(&old, &new, &new, &extra.links).unwrap();
        let leads_to = |name: &str| {
            let link = join(&new, &format!("node_modules/{name}"));
            String::from_utf8(fs::read_folder_link(&link).unwrap()).unwrap()
        };
        assert_eq!(leads_to("in"), join(&new, "part"));
        assert_eq!(leads_to("gone"), join(&new, "none"));
        assert_eq!(leads_to("out"), join(&base, "other"));
        fs::make_dirs(&join(&new, "part")).unwrap();
        std::fs::write(join(&new, "node_modules/in/x.txt"), "new").unwrap();
        assert_eq!(fs::read_text(&join(&old, "part/x.txt")), "old");
        assert_eq!(fs::read_text(&join(&new, "part/x.txt")), "new");
        // Only the links go, and nothing that they lead to.
        fs::remove_tree(&join(&new, "node_modules")).unwrap();
        assert!(fs::exists(&join(&new, "part/x.txt")));
        fs::remove_tree(&base).unwrap();
    }
}
