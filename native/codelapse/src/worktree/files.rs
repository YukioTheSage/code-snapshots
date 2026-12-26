//! Copies folders on several threads.

use crate::fs::{self, Expected, FolderPair, GitStat, Mode, Stat, StatKind};
use crate::git::is_linked_worktree;
use crate::path::{base_name, is_under, join, parent};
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
    /// The permissions, if the copy must have the same.
    mode: Option<u32>,
}

impl Folder {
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
}

struct Walk<'a> {
    top: &'a str,
    /// Never copied: the new worktree itself.
    except: &'a str,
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
pub fn look(top: &str, path: &str, except: &str) -> Result<Option<Extra>> {
    let full = join(top, path);
    let stat = match fs::lstat(&full) {
        Err(fs::Error::NotFound) => return Ok(None),
        other => other.with_context(|| format!("Cannot look at {path}"))?,
    };
    let walk = Walk { top, except };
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
    }))
}

impl Walk<'_> {
    /// None for what stays where it is: snapshots, and other worktrees.
    fn folder(&self, path: &str, stat: Stat) -> Result<Option<Found>> {
        let full = join(self.top, path);
        if base_name(path) == ".snapshots" || full == self.except {
            return Ok(None);
        }
        let mut entries = fs::list(&full)?;
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let mut names = entries.iter().map(|entry| entry.name.as_deref());
        if names.any(|name| name == Ok(".git")) && is_linked_worktree(&full) {
            return Ok(None);
        }
        let mut found = Found::default();
        found.what.mode = Some(stat.mode);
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
            StatKind::Link if cfg!(windows) => {
                anyhow::bail!("{path} is a link, and those cannot be copied on Windows")
            }
            StatKind::Link => {
                let target = fs::read_link(&join(self.top, path))?;
                let is_inside = std::str::from_utf8(&target)
                    .is_ok_and(|target| target.starts_with('/') && is_under(target, self.top));
                if is_inside {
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
    if folder.mode.is_some() {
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
    if let Some(mode) = folder.mode
        && fs::lstat(full).is_ok_and(|stat| stat.is_dir() && stat.mode != mode)
    {
        let _ = fs::set_mode(full, mode);
    }
}

/// Points links that named a place in one worktree to the same one in another.
pub fn move_links(from: &str, to: &str, links: &[String]) -> Result<()> {
    for path in links {
        let link = join(to, path);
        let Ok(target) = fs::read_link(&link).map(String::from_utf8) else {
            continue;
        };
        let Some(rest) = target
            .ok()
            .and_then(|target| is_under(&target, from).then(|| target[from.len()..].to_owned()))
        else {
            continue;
        };
        fs::remove(&link)
            .and_then(|()| fs::make_link(&link, [to, &rest].concat().as_bytes()))
            .with_context(|| format!("Cannot change the link {path}"))?;
    }
    Ok(())
}
