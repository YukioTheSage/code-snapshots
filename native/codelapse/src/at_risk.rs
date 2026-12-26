//! Which files in a folder exist nowhere else. Before a worktree or a copy is
//! removed, this says what would be lost, and what can be deleted because it is
//! sure to come back.
//!
//! What is not known is at risk. A name such as "dist" or "build" proves nothing,
//! so a folder only counts as made by a tool if that tool left its mark in it. In
//! installed packages, a file counts as edited if the system changed it later than
//! the rest of its package. Programs can set the time of a file back, but not that.

use crate::engine::objects::sha256;
use crate::fs::{self, Stat, StatKind};
use crate::path::{base_name, join, parent};
use crate::util::start_threads;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Mutex;

/// Unpacking one package takes no longer, in nanoseconds. If it does, some of its
/// files are kept without need.
const UNPACKING: i64 = 10_000_000_000;
/// Every tool that makes a cache writes this file into it. See bford.info/cachedir.
const CACHE_TAG: &str = "CACHEDIR.TAG";
const CACHE_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// What package managers write into node_modules when an installation is done.
const NODE_MARKS: [&str; 4] = [
    ".package-lock.json",
    ".yarn-integrity",
    ".yarn-state.yml",
    ".modules.yaml",
];
/// Tools keep caches in node_modules, which change without anybody's work.
pub const NODE_CACHES: [&str; 3] = [".cache", ".vite", ".vite-temp"];

/// What the folder is compared with.
#[derive(Default)]
pub struct Look<'a> {
    pub top: &'a str,
    /// Files that a commit or a snapshot has just like this.
    pub known: HashSet<String>,
    /// Files that it has in another state. They are at risk wherever they are.
    pub changed: HashSet<String>,
    /// Other folders of the same project. What they have is not lost with this one.
    pub others: Vec<String>,
    /// When CodeLapse was done with making the folder, in nanoseconds. Nobody has
    /// edited what is older.
    pub filled: i64,
    /// Paths that are not looked at.
    pub skip: Vec<String>,
}

#[derive(Default, Debug)]
pub struct Found {
    /// All there is, apart from what is known.
    pub files: usize,
    pub bytes: u64,
    /// Files that exist only here. A folder that counts as one thing ends in "/".
    pub at_risk: Vec<String>,
    pub at_risk_bytes: u64,
    /// Folders that a tool makes again.
    pub again: Vec<String>,
    /// Files and folders that can be deleted, because all in them comes back.
    pub spare: Vec<String>,
}

impl Found {
    fn add(&mut self, other: Found) {
        self.files += other.files;
        self.bytes += other.bytes;
        self.at_risk_bytes += other.at_risk_bytes;
        self.at_risk.extend(other.at_risk);
        self.again.extend(other.again);
        self.spare.extend(other.spare);
    }

    fn sort(mut self) -> Found {
        self.at_risk.sort_unstable();
        self.again.sort_unstable();
        self
    }
}

/// Who made the folder that something is in.
#[derive(Clone, Copy, PartialEq)]
enum Maker {
    /// Nobody that is known.
    Unknown,
    /// All in it can go.
    Cache,
    /// A package manager.
    Packages {
        /// When it was done with the last installation.
        done: i64,
        /// When the first file of this package came, if this is in one.
        first: Option<i64>,
        by: Installer,
    },
}

/// What can prove that a file came with a package.
#[derive(Clone, Copy, PartialEq)]
enum Installer {
    /// npm lists the folders that it made. It leaves others alone.
    Npm,
    /// Every package lists its files. The others came when the environment was made.
    Python { made: i64 },
    /// They only say when they were done.
    Other,
}

/// Older than any file, so that no file came with it.
const NEVER: i64 = i64::MIN;

/// A file that changed after this was not put there by the installation.
fn latest(done: i64, first: Option<i64>) -> i64 {
    match first {
        Some(NEVER) => NEVER,
        Some(first) => done.min(first.saturating_add(UNPACKING)),
        None => done,
    }
}

struct Walk<'a> {
    look: &'a Look<'a>,
    /// The folders of packages that npm made, by path.
    listed: Mutex<HashSet<String>>,
    /// Files with several names count once.
    seen: Mutex<HashSet<u64>>,
    /// What the files of Python packages must be like, by path. Without a hash if the
    /// package does not say.
    recorded: Mutex<HashMap<String, Vec<u8>>>,
}

/// Looks at these paths in the folder, or at all of it if one is empty.
pub fn look(look: &Look, paths: &[String]) -> Found {
    start_threads();
    let walk = Walk {
        look,
        listed: Mutex::default(),
        seen: Mutex::default(),
        recorded: Mutex::default(),
    };
    // It also lists the packages of the parts of the project, which have no mark.
    walk.read_npm("node_modules");
    let found = paths.par_iter().with_max_len(1).filter_map(|path| {
        let stat = fs::lstat(&join(look.top, path)).ok()?;
        Some(walk.visit(path, stat, walk.maker_above(path)).0)
    });
    let mut all = Found::default();
    for one in found.collect::<Vec<_>>() {
        all.add(one);
    }
    all.sort()
}

/// How much the files in a folder hold, without those in skip.
pub fn measure(top: &str, skip: &HashSet<String>) -> u64 {
    fn folder(top: &str, path: &str, skip: &HashSet<String>, seen: &Mutex<HashSet<u64>>) -> u64 {
        let entries = fs::list(&join(top, path)).unwrap_or_default();
        let sizes = entries.into_par_iter().with_min_len(16).map(|entry| {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                return 0;
            };
            let path = join(path, &name);
            if path == ".git" || skip.contains(&path) {
                0
            } else if stat.is_dir() {
                folder(top, &path, skip, seen)
            } else {
                size_once(&stat, seen)
            }
        });
        sizes.sum()
    }
    start_threads();
    folder(top, "", skip, &Mutex::default())
}

fn size_once(stat: &Stat, seen: &Mutex<HashSet<u64>>) -> u64 {
    /// Below this it is not worth remembering them.
    const COUNTS: i64 = 64 * 1024;
    let is_again = stat.is_file()
        && stat.size >= COUNTS
        && seen.lock().is_ok_and(|mut seen| !seen.insert(stat.inode));
    if is_again || !stat.is_file() {
        return 0;
    }
    stat.size.max(0) as u64
}

/// When a package manager was done in this node_modules.
fn installed(folder: &str) -> Option<i64> {
    let marks = NODE_MARKS.iter();
    let marks = marks.filter_map(|mark| fs::lstat(&join(folder, mark)).ok());
    let marks = marks.filter(Stat::is_file);
    marks.map(|stat| stat.ctime).max()
}

fn folders(path: &str) -> Vec<String> {
    let entries = fs::list(path).unwrap_or_default().into_iter();
    let entries = entries.filter(|entry| entry.stat.is_ok_and(|stat| stat.is_dir()));
    let names = entries.filter_map(|entry| entry.name.ok());
    names.map(|name| join(path, &name)).collect()
}

/// Joins a path that can begin with "../".
fn join_up<'a>(mut folder: &'a str, mut path: &'a str) -> String {
    while let Some(rest) = path.strip_prefix("../") {
        (folder, path) = (parent(folder), rest);
    }
    join(folder, path)
}

fn is_cache(folder: &str) -> bool {
    let tag = join(folder, CACHE_TAG);
    fs::lstat(&tag).is_ok_and(|stat| stat.is_file() && stat.size < 64 * 1024)
        && fs::read(&tag).is_ok_and(|text| text.starts_with(CACHE_SIGNATURE))
}

/// Whether two files have the same content. Neither is a link.
fn same_content(a: &str, b: &str) -> bool {
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let mut buffers = [vec![0u8; 128 * 1024], vec![0u8; 128 * 1024]];
    loop {
        let [one, two] = &mut buffers;
        let Ok(length) = a.read(one) else {
            return false;
        };
        if length == 0 {
            return b.read(two).is_ok_and(|length| length == 0);
        }
        if b.read_exact(&mut two[..length]).is_err() || one[..length] != two[..length] {
            return false;
        }
    }
}

impl Walk<'_> {
    /// Reads which packages npm has put there. False if npm did not say.
    fn read_npm(&self, folder: &str) -> bool {
        let list = fs::read(&join(&join(self.look.top, folder), NODE_MARKS[0]));
        let list = list.unwrap_or_default();
        let list: serde_json::Value = serde_json::from_slice(&list).unwrap_or_default();
        let Some(packages) = list["packages"].as_object() else {
            return false;
        };
        let packages = packages.keys().map(|path| join(parent(folder), path));
        if let Ok(mut listed) = self.listed.lock() {
            listed.extend(packages);
        }
        true
    }

    fn is_listed(&self, path: &str) -> bool {
        self.listed.lock().is_ok_and(|all| all.contains(path))
    }

    /// Who made a folder with the name node_modules. A name alone proves nothing.
    fn node_maker(&self, path: &str) -> Maker {
        let done = installed(&join(self.look.top, path));
        let by = match done.is_some() && self.read_npm(path) {
            true => Installer::Npm,
            false => Installer::Other,
        };
        if let Some(done) = done {
            return Maker::Packages {
                done,
                first: None,
                by,
            };
        }
        // npm has one list for all parts of a project.
        let inside = format!("{path}/");
        let is_part = |all: std::sync::MutexGuard<HashSet<String>>| {
            all.iter().any(|package| package.starts_with(&inside))
        };
        let done = installed(&join(self.look.top, "node_modules"));
        match done {
            Some(done) if self.listed.lock().is_ok_and(is_part) => Maker::Packages {
                done,
                first: None,
                by: Installer::Npm,
            },
            _ => Maker::Unknown,
        }
    }

    /// When a Python environment was made, and when the last package was installed into
    /// it. Installers write the RECORD of a package after its files, with the hash of each.
    fn installed_python(&self, folder: &str) -> Option<(i64, i64)> {
        let time_of = |path: &str| {
            let stat = fs::lstat(&join(folder, path)).ok();
            stat.filter(Stat::is_file).map(|stat| stat.ctime)
        };
        let mut made = time_of("pyvenv.cfg")?;
        // These come last, all at once. Whoever edits one leaves the others as they are.
        let scripts = ["activate", "activate.csh", "activate.fish", "Activate.ps1"];
        let scripts = scripts
            .iter()
            .filter_map(|name| time_of(&format!("bin/{name}")));
        let scripts: Vec<i64> = scripts.collect();
        if scripts.len() > 2 {
            made = made.max(scripts.into_iter().min().unwrap_or(made));
        }
        let mut packages = vec![join(folder, "Lib/site-packages")];
        for lib in ["lib", "lib64"] {
            let versions = folders(&join(folder, lib)).into_iter();
            packages.extend(versions.map(|version| join(&version, "site-packages")));
        }
        let mut done = made;
        let mut recorded = HashMap::new();
        for place in &packages {
            let infos = folders(place).into_iter();
            for info in infos.filter(|info| info.ends_with(".dist-info")) {
                let path = join(&info, "RECORD");
                let Ok(stat) = fs::lstat(&path) else {
                    continue;
                };
                done = done.max(stat.ctime);
                for line in fs::read_text(&path).lines() {
                    let mut parts = line.rsplitn(3, ',').skip(1);
                    let (Some(hash), Some(file)) = (parts.next(), parts.next()) else {
                        continue;
                    };
                    let hash = hash.strip_prefix("sha256=").unwrap_or_default();
                    // One with a comma in its name has quotes.
                    let file = file.trim_matches('"');
                    let hash = URL_SAFE_NO_PAD.decode(hash.trim_end_matches('='));
                    recorded.insert(join_up(place, file), hash.unwrap_or_default());
                }
            }
        }
        if let Ok(mut all) = self.recorded.lock() {
            all.extend(recorded);
        }
        Some((made, done))
    }

    fn is_recorded(&self, full: &str) -> bool {
        self.recorded.lock().is_ok_and(|all| all.contains_key(full))
    }

    fn is_as_recorded(&self, full: &str) -> bool {
        let wanted = self.recorded.lock().ok();
        let wanted = wanted.and_then(|recorded| recorded.get(full).cloned());
        let wanted = wanted.filter(|hash| hash.len() == 32);
        wanted.is_some_and(|hash| fs::read(full).is_ok_and(|data| sha256(&data)[..] == hash[..]))
    }

    /// Git can name a folder that is inside a cache or inside packages.
    fn maker_above(&self, path: &str) -> Maker {
        let ends = path.match_indices('/').map(|(end, _)| end);
        ends.fold(Maker::Unknown, |maker, end| {
            let path = &path[..end];
            let entries = fs::list(&join(self.look.top, path)).unwrap_or_default();
            self.maker_of(path, &entries, maker)
        })
    }

    fn maker_of(&self, path: &str, entries: &[fs::DirEntry], above: Maker) -> Maker {
        let full = join(self.look.top, path);
        let name = base_name(path);
        match above {
            Maker::Cache => return above,
            Maker::Packages { done, first, by } => {
                let folder = base_name(parent(path));
                if folder == "node_modules" && NODE_CACHES.contains(&name) {
                    return Maker::Cache;
                }
                let is_scope = |name: &str| name.starts_with('@');
                let is_package = !is_scope(name)
                    && name != "node_modules"
                    && (["node_modules", "site-packages"].contains(&folder) || is_scope(folder));
                if !is_package {
                    return above;
                }
                if by == Installer::Npm && !self.is_listed(path) {
                    // It came with the package around it, or somebody put it there.
                    return Maker::Packages {
                        done,
                        first: first.or(Some(NEVER)),
                        by,
                    };
                }
                let files = entries.iter().filter_map(|entry| entry.stat.ok());
                let files = files.filter(Stat::is_file).map(|stat| stat.ctime);
                return Maker::Packages {
                    done,
                    first: files.min().or(first),
                    by,
                };
            }
            Maker::Unknown => {}
        }
        // One that is in the commit came with the project, and says nothing.
        let tag = join(path, CACHE_TAG);
        let is_own = self.look.known.contains(&tag) || self.look.changed.contains(&tag);
        if !path.is_empty() && !is_own && is_cache(&full) {
            return Maker::Cache;
        }
        if name == "node_modules" {
            return self.node_maker(path);
        }
        let python = (!path.is_empty()).then(|| self.installed_python(&full));
        match python.flatten() {
            Some((made, done)) => Maker::Packages {
                done,
                first: None,
                by: Installer::Python { made },
            },
            None => Maker::Unknown,
        }
    }

    /// Whether a file is as the package manager left it.
    fn is_as_installed(&self, path: &str, stat: &Stat, maker: Maker) -> bool {
        let Maker::Packages { done, first, by } = maker else {
            return false;
        };
        if stat.ctime <= self.look.filled {
            return true;
        }
        let is_known = match by {
            // What is not in a package came when the environment was made.
            Installer::Python { made }
                if !path.contains("/site-packages/")
                    && stat.ctime <= latest(i64::MAX, Some(made)) =>
            {
                return true;
            }
            Installer::Python { .. } => self.is_recorded(&join(self.look.top, path)),
            // Packages are folders. Only notes of the tools themselves are next to them.
            Installer::Npm | Installer::Other => {
                first.is_some()
                    || base_name(parent(path)) != "node_modules"
                    || base_name(path).starts_with('.')
            }
        };
        is_known && stat.ctime <= latest(done, first)
    }

    /// Returns also whether all of it can be deleted.
    fn visit(&self, path: &str, stat: Stat, above: Maker) -> (Found, bool) {
        if self.look.skip.iter().any(|skip| skip == path) || path == ".git" {
            return (Found::default(), false);
        }
        if stat.is_dir() {
            self.folder(path, stat, above)
        } else {
            self.file(path, stat, above)
        }
    }

    fn folder(&self, path: &str, stat: Stat, above: Maker) -> (Found, bool) {
        let Ok(entries) = fs::list(&join(self.look.top, path)) else {
            return (one_at_risk(format!("{path}/"), 0, 0), false);
        };
        let mut names = entries
            .iter()
            .filter_map(|entry| entry.name.as_deref().ok());
        // It can have commits, or snapshots, that nobody else has.
        let is_unit = !path.is_empty()
            && (base_name(path) == ".snapshots" || names.any(|name| name == ".git"));
        if is_unit {
            let (files, bytes) = self.count(path);
            return (one_at_risk(format!("{path}/"), files, bytes), false);
        }
        let mut maker = self.maker_of(path, &entries, above);
        // A folder that was moved here brings the times of its files along. Only a move
        // changes its state and not its own time, as a new file in it does.
        if let (
            Maker::Packages {
                done, first: None, ..
            },
            Maker::Packages {
                first: Some(_), by, ..
            },
        ) = (above, maker)
            && stat.ctime != stat.mtime
            && stat.ctime > self.look.filled.max(done)
        {
            maker = Maker::Packages {
                done,
                first: Some(NEVER),
                by,
            };
        }
        let visit = |entry: fs::DirEntry| match (entry.name, entry.stat) {
            (Ok(name), Ok(stat)) => self.visit(&join(path, &name), stat, maker),
            (_, Err(fs::Error::NotFound)) => (Found::default(), true),
            (name, _) => {
                let shown = name.map_or_else(|shown| shown, String::from);
                (one_at_risk(join(path, &shown), 1, 0), false)
            }
        };
        let children: Vec<_> = if entries.len() > 1 {
            let children = entries.into_par_iter().with_min_len(8).map(visit);
            children.collect()
        } else {
            entries.into_iter().map(visit).collect()
        };
        let mut all = Found::default();
        let mut is_whole = maker != Maker::Unknown;
        for (found, can_go) in children {
            is_whole &= can_go;
            all.add(found);
        }
        if is_whole {
            all.spare = vec![path.to_owned()];
        }
        if above == Maker::Unknown && maker != Maker::Unknown {
            all.again.push(path.to_owned());
        }
        (all, is_whole)
    }

    fn file(&self, path: &str, stat: Stat, maker: Maker) -> (Found, bool) {
        if self.look.known.contains(path) {
            let spare = vec![path.to_owned()];
            let found = Found {
                spare,
                ..Found::default()
            };
            return (found, true);
        }
        if stat.kind == StatKind::Link && maker == Maker::Unknown {
            // It only says where something else is. It stays if the folder is kept.
            return (Found::default(), false);
        }
        if stat.kind == StatKind::Other {
            // Sockets and pipes belong to a program that runs, and hold nothing.
            return (Found::default(), true);
        }
        let bytes = size_once(&stat, &self.seen);
        let mut found = Found {
            files: 1,
            bytes,
            ..Found::default()
        };
        let is_changed = self.look.changed.contains(path);
        let name = base_name(path);
        let is_made = match maker {
            Maker::Cache => true,
            // The package manager makes links again.
            Maker::Packages { .. } if stat.kind == StatKind::Link => true,
            Maker::Packages { .. } => {
                self.is_as_installed(path, &stat, maker)
                    || self.is_as_recorded(&join(self.look.top, path))
            }
            Maker::Unknown => false,
        };
        let is_compiled = name.ends_with(".pyc") && base_name(parent(path)) == "__pycache__";
        if !is_changed && (is_made || is_compiled) {
            found.spare.push(path.to_owned());
            return (found, true);
        }
        if !is_changed && self.is_elsewhere(path, &stat) {
            // Not deleted if the folder is kept: the other one can change.
            return (found, false);
        }
        found.at_risk.push(path.to_owned());
        found.at_risk_bytes = bytes;
        (found, false)
    }

    fn is_elsewhere(&self, path: &str, stat: &Stat) -> bool {
        let here = join(self.look.top, path);
        self.look.others.iter().any(|other| {
            let there = join(other, path);
            let Ok(found) = fs::lstat(&there) else {
                return false;
            };
            found.is_file() && stat.size == found.size && same_content(&here, &there)
        })
    }

    fn count(&self, path: &str) -> (usize, u64) {
        let entries = fs::list(&join(self.look.top, path)).unwrap_or_default();
        let counts = entries.into_par_iter().with_min_len(16).map(|entry| {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                return (1, 0);
            };
            if stat.is_dir() {
                self.count(&join(path, &name))
            } else {
                (1, size_once(&stat, &self.seen))
            }
        });
        counts.reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }
}

fn one_at_risk(path: String, files: usize, bytes: u64) -> Found {
    Found {
        files,
        bytes,
        at_risk: vec![path],
        at_risk_bytes: bytes,
        ..Found::default()
    }
}
