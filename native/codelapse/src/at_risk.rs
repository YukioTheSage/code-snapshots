//! Which files in a folder exist nowhere else. Before a worktree or a copy is
//! removed, this says what would be lost, and what can be deleted because it is
//! sure to come back.
//!
//! What is not known is at risk. A name such as "dist" or "build" proves nothing,
//! so a folder only counts as made by a tool if that tool left its mark in it. In
//! installed packages, a file counts as edited if the system changed it after the
//! installation that brought its package, see `Arrivals`. Programs can set the time of
//! a file back, but not that one.

use crate::downloads;
use crate::engine::objects::sha256;
use crate::fs::{self, Stat, StatKind};
use crate::path::{base_name, join, parent};
use crate::util::start_threads;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Between the files that one installation writes there is mostly no longer pause than
/// this, in nanoseconds. With npm the longest was 41 ms. Whoever edits a file after it has
/// to wait until the program has ended, which took npm at least 99 ms after the last file.
const PAUSE: i64 = 80_000_000;
/// Files of so many packages in a row are written by an installation, not by a person.
const MANY: usize = 3;
/// Whatever is later than its package by this much hardly came with it.
const LATE: i64 = 10_000_000_000;
/// Python writes the scripts to activate an environment within 1 ms, and ends 3 ms later.
/// The clock of a file can be 4 ms behind.
const LAST_SCRIPTS: i64 = 10_000_000;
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
    /// The main folder, if something is to be deleted. What came with an installation is
    /// then only spare if its content proves that, which takes longer than the times do.
    pub main: Option<&'a str>,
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
    /// Whether only the times say of something that it came with an installation.
    pub is_unsure: bool,
    /// Files that are not as in their package. Only looked for with main.
    pub edited: Vec<Edited>,
    /// Packages of which nothing is spare, so that they are complete without their tool.
    pub own: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edited {
    pub path: String,
    pub bytes: u64,
    /// The times show it too, so that it mostly was in at_risk before.
    pub is_seen: bool,
}

impl Edited {
    /// Adds these to the files that were named when the folder was removed. On Windows, the
    /// time of a file with several names can have been an old one then.
    pub fn add_to(all: Vec<Edited>, names: &mut Vec<String>, count: &mut usize, size: &mut u64) {
        let is_cut = *count > names.len();
        for one in all {
            if one.is_seen && (is_cut || names.contains(&one.path)) {
                continue;
            }
            *count += 1;
            *size += one.bytes;
            names.push(one.path);
        }
    }
}

impl Found {
    fn add(&mut self, other: Found) {
        self.files += other.files;
        self.bytes += other.bytes;
        self.at_risk_bytes += other.at_risk_bytes;
        self.at_risk.extend(other.at_risk);
        self.again.extend(other.again);
        self.spare.extend(other.spare);
        self.is_unsure |= other.is_unsure;
        self.edited.extend(other.edited);
        self.own.extend(other.own);
    }

    /// The folders that need their tool again once all that is spare is deleted. What is
    /// known comes back by itself.
    pub fn incomplete(&self, look: &Look) -> Vec<String> {
        let loses = |folder: &&String| {
            self.spare.iter().any(|path| {
                let rest = path.strip_prefix(folder.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    && !look.known.contains(path)
            })
        };
        self.again.iter().filter(loses).cloned().collect()
    }

    fn sort(mut self) -> Found {
        self.at_risk.sort_unstable();
        self.again.sort_unstable();
        self.edited.sort_unstable();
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
        /// What is older came with the folder when CodeLapse made it.
        filled: i64,
        /// Whether an installer made the package that this is in, if it is in one.
        package: Option<bool>,
        /// Where `installs` says when it was at work.
        root: usize,
        by: Installer,
    },
}

/// What can prove that a file came with a package.
#[derive(Clone, Copy, PartialEq)]
enum Installer {
    /// npm lists the folders that it made. It leaves others alone.
    Npm,
    /// Every package lists its files. The others were there when the environment was
    /// complete.
    Python { made: i64 },
    /// They only say when they were done.
    Other,
}

/// Older than any file, so that no file came with it.
const NEVER: i64 = i64::MIN;

/// When something was installed: the first and the last time of each, and whether it was
/// more than somebody would put there by hand.
type Installs = Vec<(i64, i64, bool)>;
type Check<'a> = dyn Fn(&str) -> bool + Sync + 'a;

/// Finds out when an installer was at work in a folder, by the times of all files in it.
/// It writes many files without a pause, so they come in groups. What somebody changed
/// later is a group of its own, also if more was installed since.
#[derive(Default)]
struct Arrivals {
    /// Each file and folder, with the number of the package it is in, or 0.
    times: Vec<(i64, usize)>,
    /// The first time in each package, and the first one of a file in it.
    first: Vec<(i64, i64)>,
}

impl Arrivals {
    /// Looks at all of node_modules or of a Python environment. is_theirs says whether an
    /// installer knows a package.
    fn of(top: &str, folder: &str, is_theirs: &Check) -> Installs {
        let all = Mutex::default();
        let own = fs::lstat(&join(top, folder)).map_or(0, |stat| stat.ctime);
        Self::visit(top, folder, own, 0, is_theirs, &all);
        all.into_inner().unwrap_or_default().installs()
    }

    fn visit(
        top: &str,
        path: &str,
        own: i64,
        above: usize,
        is_theirs: &Check,
        all: &Mutex<Arrivals>,
    ) -> (i64, i64) {
        static PACKAGES: AtomicUsize = AtomicUsize::new(1);
        let package = match is_package(path) && is_theirs(path) {
            true => PACKAGES.fetch_add(1, Ordering::Relaxed),
            false => above,
        };
        let mut times = vec![(own, package)];
        let mut folders = Vec::new();
        for entry in fs::list(&join(top, path)).unwrap_or_default() {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                continue;
            };
            if stat.is_dir() {
                folders.push((join(path, &name), stat.ctime));
            } else if !name.ends_with(".pyc") {
                times.push((stat.ctime, package));
            }
        }
        // Tools write into their caches at any time.
        folders.retain(|(path, _)| !is_node_cache(path));
        let below: Vec<_> = folders
            .par_iter()
            .map(|(path, own)| (path, Self::visit(top, path, *own, package, is_theirs, all)))
            .collect();
        let first = |times: &[(i64, usize)]| times.iter().map(|(time, _)| *time).min();
        let mut any = first(&times).unwrap_or(own);
        let mut file = first(&times[1..]).unwrap_or(i64::MAX);
        for (path, first) in below {
            // The packages inside this one come on their own.
            if base_name(path) != "node_modules" {
                any = any.min(first.0);
                file = file.min(first.1);
            }
        }
        if let Ok(mut all) = all.lock() {
            all.times.extend(times);
            if package != above {
                all.first.push((any, file));
            }
        }
        (any, file)
    }

    fn installs(mut self) -> Installs {
        self.times.sort_unstable();
        let mut groups: Vec<(i64, i64)> = Vec::new();
        let mut packages: Vec<HashSet<usize>> = Vec::new();
        for (time, package) in self.times {
            match groups.last_mut() {
                Some((_, end)) if time - *end <= PAUSE => *end = time,
                _ => {
                    groups.push((time, time));
                    packages.push(HashSet::new());
                }
            }
            if let Some(some) = packages.last_mut()
                && package != 0
                && some.len() < MANY
            {
                some.insert(package);
            }
        }
        // A package came whole. If only its folder is older, all its files can be edited.
        let group_of = |time: i64| groups.partition_point(|(_, end)| *end < time);
        let mut has_new = vec![false; groups.len()];
        for (any, file) in self.first {
            let group = group_of(any);
            if file == i64::MAX || group_of(file) == group {
                has_new[group] = true;
            }
        }
        let all = groups.into_iter().zip(has_new).zip(packages);
        let all = all.map(|(((start, end), has_new), packages)| {
            let is_many = packages.len() >= MANY;
            (has_new || is_many).then_some((start, end, is_many))
        });
        all.flatten().collect()
    }
}

/// When a file was created and when it was last written, if it was not all at once. Not
/// every system keeps that, and some installers set the times back.
fn written_later(path: &str) -> Option<(i64, i64)> {
    let stat = std::fs::symlink_metadata(path).ok()?;
    let in_nanos = |time: std::io::Result<SystemTime>| {
        let since = time.ok()?.duration_since(UNIX_EPOCH).ok()?;
        i64::try_from(since.as_nanos()).ok()
    };
    let (created, written) = (in_nanos(stat.created())?, in_nanos(stat.modified())?);
    // pnpm only gives a file of its own store one more name.
    (written - created > PAUSE && !has_other_names(&stat)).then_some((created, written))
}

#[cfg(unix)]
fn has_other_names(stat: &std::fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(stat) > 1
}

#[cfg(windows)]
fn has_other_names(_stat: &std::fs::Metadata) -> bool {
    false
}

fn is_node_cache(path: &str) -> bool {
    base_name(parent(path)) == "node_modules" && NODE_CACHES.contains(&base_name(path))
}

/// Whether a folder is where one package is.
fn is_package(path: &str) -> bool {
    let (folder, name) = (base_name(parent(path)), base_name(path));
    let is_scope = |name: &str| name.starts_with('@');
    let is_inside = ["node_modules", "site-packages"].contains(&folder) || is_scope(folder);
    is_inside && !is_scope(name) && name != "node_modules"
}

fn package_around(path: &str) -> &str {
    let mut ends = path.rmatch_indices('/').map(|(end, _)| &path[..end]);
    ends.find(|path| is_package(path)).unwrap_or_default()
}

/// Whether a package makes files when it is installed. One with binding.gyp is built
/// without a script.
fn has_install_script(package: &str) -> bool {
    let text = fs::read(&join(package, "package.json")).unwrap_or_default();
    let about: serde_json::Value = serde_json::from_slice(&text).unwrap_or_default();
    let mut names = ["preinstall", "install", "postinstall"].iter();
    names.any(|name| about["scripts"][name].is_string())
        || fs::exists(&join(package, "binding.gyp"))
}

/// The folder of the Python package that a file is in.
fn package_of(file: &str) -> Option<String> {
    const PLACE: &str = "/site-packages/";
    let start = file.rfind(PLACE)? + PLACE.len();
    let end = start + file[start..].find('/')?;
    Some(file[..end].to_owned())
}

/// Whether somebody added lines to the script that activates a Python environment, as in
/// one command with making it. That is too fast to tell by the time.
fn has_more_lines(script: &str) -> bool {
    let text = fs::read_text(script);
    let last = text.lines().rfind(|line| !line.trim().is_empty());
    last.is_some_and(|line| !line.trim_start().starts_with("hash -r"))
}

/// Windows and pnpm start the programs of packages through small files in .bin.
fn is_starter(path: &str) -> bool {
    let text = fs::read(path).unwrap_or_default();
    let has = |word: &[u8]| text.windows(word.len()).any(|part| part == word);
    text.len() < 16 * 1024 && (has(b"basedir") || has(b"dp0"))
}

/// What npm says about a package that it has put there.
#[derive(Default)]
struct Listed {
    /// The hash of its archive. Empty if it did not come as one.
    integrity: String,
    /// It is in the archive of the package around it.
    is_bundled: bool,
    /// It can make more files, or change its own, when it is installed.
    has_script: bool,
}

/// Whether a file in a package can be deleted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Proof {
    Yes,
    /// It is kept, but nobody is told, as most likely nobody edited it.
    No,
    Edited,
}

/// What a comparison of a file with what npm or pnpm downloaded says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Original {
    Same,
    Differs,
    /// It differs, but the package has a script that can do that.
    MayDiffer,
    /// It is not in the archive, but the script can have made it.
    MayBeMade,
    Unknown,
}

/// For each file of an archive whether it is the same here, unless there is no archive.
type Compared = Arc<OnceLock<Option<HashMap<String, bool>>>>;

struct Walk<'a> {
    look: &'a Look<'a>,
    /// For each folder with packages.
    installs: Mutex<Vec<Installs>>,
    /// The folders of packages that npm made, by path.
    listed: Mutex<HashMap<String, Listed>>,
    /// The packages that were compared with what npm downloaded.
    compared: Mutex<HashMap<String, Compared>>,
    /// Where pnpm has the files that it downloaded.
    pnpm_store: Mutex<Option<String>>,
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
        installs: Mutex::default(),
        listed: Mutex::default(),
        compared: Mutex::default(),
        pnpm_store: Mutex::default(),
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
        let packages = packages.iter().map(|(path, one)| {
            let about = Listed {
                integrity: one["integrity"].as_str().unwrap_or_default().to_owned(),
                is_bundled: one["inBundle"] == true,
                has_script: one["hasInstallScript"] == true,
            };
            (join(parent(folder), path), about)
        });
        if let Ok(mut listed) = self.listed.lock() {
            listed.extend(packages);
        }
        true
    }

    fn is_listed(&self, path: &str) -> bool {
        self.listed.lock().is_ok_and(|all| all.contains_key(path))
    }

    /// Whether a file is as it was downloaded.
    fn original(&self, path: &str, by: Installer) -> Original {
        if by != Installer::Npm {
            let store = self.pnpm_store.lock().ok().and_then(|store| store.clone());
            let Some(store) = store else {
                return Original::Unknown;
            };
            let package = join(self.look.top, package_around(path));
            let is_there = |path: &str| downloads::is_in_store(&store, path);
            return if is_there(&join(self.look.top, path)) {
                Original::Same
            } else if !is_there(&join(&package, "package.json")) {
                // The store can have lost the whole package.
                Original::Unknown
            } else if has_install_script(&package) {
                Original::MayDiffer
            } else {
                Original::Differs
            };
        }
        let ends = path.rmatch_indices('/').map(|(end, _)| &path[..end]);
        let mut packages = ends.filter(|path| is_package(path));
        let found = self.listed.lock().ok().and_then(|all| {
            packages.find_map(|path| {
                let one = all.get(path).filter(|one| !one.is_bundled)?;
                Some((path, one.integrity.clone(), one.has_script))
            })
        });
        let Some((package, integrity, has_script)) = found else {
            return Original::Unknown;
        };
        if integrity.is_empty() {
            return Original::Unknown;
        }
        let Ok(mut all) = self.compared.lock() else {
            return Original::Unknown;
        };
        let compared = Arc::clone(all.entry(package.to_owned()).or_default());
        drop(all);
        let full = join(self.look.top, package);
        let can_wait = self.look.main.is_some();
        let files = compared.get_or_init(|| downloads::compare(&full, &integrity, can_wait));
        let Some(files) = files else {
            return Original::Unknown;
        };
        // npm builds those that have this file, without a script and without a word.
        let has_script = has_script || files.contains_key("binding.gyp");
        match files.get(&path[package.len() + 1..]) {
            Some(true) => Original::Same,
            Some(false) if has_script => Original::MayDiffer,
            None if has_script => Original::MayBeMade,
            _ => Original::Differs,
        }
    }

    /// Whether it is known for sure that an installation brings this file again. The
    /// times say that it came with one.
    fn is_proven(&self, path: &str, stat: &Stat, maker: Maker, main: &str) -> Proof {
        let Maker::Packages {
            filled,
            package,
            root,
            done,
            by,
        } = maker
        else {
            return Proof::No;
        };
        if stat.ctime <= filled {
            return Proof::Yes;
        }
        let full = join(self.look.top, path);
        if let Installer::Python { .. } = by {
            return match self.has_hash(&full) && !self.is_as_recorded(&full) {
                true => Proof::Edited,
                false => Proof::Yes,
            };
        }
        if package.is_none() {
            return Proof::Yes;
        }
        let original = self.original(path, by);
        match original {
            Original::Same => return Proof::Yes,
            Original::Differs => return Proof::Edited,
            Original::MayDiffer | Original::MayBeMade | Original::Unknown => {}
        }
        let there = join(main, path);
        let is_same_size = |there: Stat| there.is_file() && there.size == stat.size;
        if fs::lstat(&there).is_ok_and(is_same_size) && same_content(&full, &there) {
            return Proof::Yes;
        }
        let package = package_around(path);
        let about = join(package, "package.json");
        if original == Original::Unknown
            && fs::exists(&there)
            && path != about
            && same_content(&join(self.look.top, &about), &join(main, &about))
            && !has_install_script(&join(main, package))
        {
            // The same package, but not the same file.
            return Proof::Edited;
        }
        let end = path
            .find("node_modules")
            .map_or(0, |at| at + "node_modules".len());
        let is_doubtful = original != Original::Unknown
            // It is one that the main folder does not have.
            || fs::exists(&join(main, &path[..end]))
            || self.is_late(path, stat)
            || self.is_by_hand(root, stat.ctime, done);
        match is_doubtful {
            true => Proof::No,
            false => Proof::Yes,
        }
    }

    /// Whether a file changed long after its package came.
    fn is_late(&self, path: &str, stat: &Stat) -> bool {
        let files = fs::list(&join(self.look.top, package_around(path))).unwrap_or_default();
        let files = files.into_iter().filter_map(|entry| entry.stat.ok());
        let first = files.filter(Stat::is_file).map(|file| file.ctime).min();
        first.is_some_and(|first| stat.ctime.saturating_sub(first) > LATE)
    }

    /// Whether so little came at that time, before the last installation, that somebody
    /// can have put it there.
    fn is_by_hand(&self, root: usize, time: i64, done: i64) -> bool {
        self.installs.lock().is_ok_and(|all| {
            let at = all[root].partition_point(|(_, end, _)| *end < time);
            let one = all[root].get(at);
            one.is_some_and(|(_, end, is_many)| !is_many && done.saturating_sub(*end) > LATE)
        })
    }

    /// Who made a folder with the name node_modules. A name alone proves nothing.
    fn node_maker(&self, path: &str) -> Option<(i64, Installer)> {
        if let Some(done) = installed(&join(self.look.top, path)) {
            let by = match self.read_npm(path) {
                true => Installer::Npm,
                false => Installer::Other,
            };
            let store = downloads::pnpm_store(&join(self.look.top, path));
            if let (Some(store), Ok(mut known)) = (store, self.pnpm_store.lock()) {
                *known = Some(store);
            }
            return Some((done, by));
        }
        // npm has one list for all parts of a project.
        let inside = format!("{path}/");
        let listed = self.listed.lock().ok()?;
        let is_part = listed.keys().any(|package| package.starts_with(&inside));
        drop(listed);
        let done = installed(&join(self.look.top, "node_modules"))?;
        is_part.then_some((done, Installer::Npm))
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
        let scripts = [
            "activate",
            "activate.bat",
            "activate.csh",
            "activate.fish",
            "Activate.ps1",
            "deactivate.bat",
        ];
        let scripts = scripts.iter().filter_map(|name| {
            time_of(&format!("bin/{name}")).or_else(|| time_of(&format!("Scripts/{name}")))
        });
        let scripts: Vec<i64> = scripts.collect();
        if scripts.len() > 2 {
            made = scripts.into_iter().min().unwrap_or(made);
        }
        // An edited pyvenv.cfg is later than this too.
        made = made.saturating_add(LAST_SCRIPTS);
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

    fn has_hash(&self, full: &str) -> bool {
        let recorded = self.recorded.lock();
        recorded.is_ok_and(|all| all.get(full).is_some_and(|hash| hash.len() == 32))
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
            let full = join(self.look.top, path);
            match fs::lstat(&full) {
                Ok(stat) => self.maker_of(path, &stat, maker),
                Err(_) => Maker::Unknown,
            }
        })
    }

    fn maker_of(&self, path: &str, stat: &Stat, above: Maker) -> Maker {
        // A folder that was moved here brings the times of its files along. Only a move
        // changes its state and not its own time, as a new file in it does.
        let is_moved_after = |time: i64| stat.ctime > time && stat.ctime - stat.mtime > PAUSE;
        let full = join(self.look.top, path);
        let name = base_name(path);
        match above {
            Maker::Cache => return above,
            Maker::Packages {
                done,
                filled,
                mut package,
                root,
                by,
            } => {
                if is_node_cache(path) {
                    return Maker::Cache;
                }
                if is_package(path) {
                    // One that npm does not list came with the package around it, or
                    // somebody put it there.
                    let is_known = by != Installer::Npm || self.is_listed(path);
                    package = Some(is_known || package == Some(true));
                }
                let is_moved = is_moved_after(filled)
                    && !(stat.ctime <= done && self.was_installing(root, stat.ctime));
                return Maker::Packages {
                    done,
                    filled: if is_moved { NEVER } else { filled },
                    package: if is_moved { Some(false) } else { package },
                    root,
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
        let made = if name == "node_modules" {
            self.node_maker(path)
        } else if !path.is_empty() {
            let python = self.installed_python(&full);
            python.map(|(made, done)| (done, Installer::Python { made }))
        } else {
            None
        };
        let Some((done, by)) = made else {
            return Maker::Unknown;
        };
        let filled = match is_moved_after(self.look.filled) {
            true => NEVER,
            false => self.look.filled,
        };
        // Otherwise nothing was installed since.
        let installs = match done > filled {
            true => self.installs_in(path, by),
            false => Installs::new(),
        };
        let Ok(mut all) = self.installs.lock() else {
            return Maker::Unknown;
        };
        all.push(installs);
        Maker::Packages {
            done,
            filled,
            package: None,
            root: all.len() - 1,
            by,
        }
    }

    fn installs_in(&self, path: &str, by: Installer) -> Installs {
        let top = self.look.top;
        match by {
            Installer::Npm => Arrivals::of(top, path, &|package| self.is_listed(package)),
            Installer::Other => Arrivals::of(top, path, &|_| true),
            Installer::Python { .. } => {
                let recorded = self.recorded.lock().map_or_else(
                    |_| HashSet::new(),
                    |all| all.keys().filter_map(|file| package_of(file)).collect(),
                );
                Arrivals::of(top, path, &|package| recorded.contains(&join(top, package)))
            }
        }
    }

    /// Whether an installer was at work at that time.
    fn was_installing(&self, root: usize, time: i64) -> bool {
        self.installs.lock().is_ok_and(|all| {
            let at = all[root].partition_point(|(_, end, _)| *end < time);
            all[root].get(at).is_some_and(|(start, ..)| *start <= time)
        })
    }

    /// Whether a file was created by one installation and written in place after it, which
    /// installers do not do.
    fn is_written_again(&self, root: usize, path: &str) -> bool {
        /// The longest pause in one installation, when the computer is busy.
        const LONG_PAUSE: i64 = 1_000_000_000;
        let Some((created, written)) = written_later(path) else {
            return false;
        };
        let is_one = self.installs.lock().is_ok_and(|all| {
            let all = &all[root];
            let at = |time: i64| all.partition_point(|(_, end, _)| *end < time);
            let some = all.get(at(created)..=at(written)).unwrap_or_default();
            let mut pauses = some.windows(2).map(|pair| pair[1].0 - pair[0].1);
            // It can be created just before a pause.
            some.first()
                .is_some_and(|(start, ..)| *start - created <= LONG_PAUSE)
                && pauses.all(|pause| pause <= LONG_PAUSE)
        });
        !is_one
    }

    /// Whether a file is as the package manager left it.
    fn is_as_installed(&self, path: &str, stat: &Stat, maker: Maker) -> bool {
        let Maker::Packages {
            done,
            filled,
            package,
            root,
            by,
        } = maker
        else {
            return false;
        };
        if stat.ctime <= filled {
            // Windows can keep the old time of a file that was written in place.
            // The store of pnpm still has the name of what was downloaded.
            let edited = package == Some(true)
                && by == Installer::Other
                && self.original(path, by) == Original::Differs;
            return !edited;
        }
        let full = join(self.look.top, path);
        let is_in_time = stat.ctime <= done;
        let came_along = || {
            package == Some(true)
                && is_in_time
                && self.was_installing(root, stat.ctime)
                && !self.is_written_again(root, &full)
        };
        let folder = base_name(parent(path));
        match by {
            // What is not in a package came when the environment was made.
            Installer::Python { made } if !path.contains("/site-packages/") => {
                stat.ctime <= made && !(base_name(path) == "activate" && has_more_lines(&full))
            }
            // The installer writes its own notes a while after the package.
            Installer::Python { .. } if folder.ends_with(".dist-info") => {
                is_in_time && self.is_recorded(&full)
            }
            Installer::Python { .. } => self.is_recorded(&full) && came_along(),
            Installer::Npm | Installer::Other if package.is_some() => came_along(),
            // Packages are folders. Only notes of the tools themselves are next to them.
            // pnpm writes one of them again whenever it starts.
            _ if base_name(path).starts_with(".pnpm-workspace-state") => true,
            Installer::Npm | Installer::Other => {
                is_in_time
                    && match folder {
                        "node_modules" => base_name(path).starts_with('.'),
                        ".bin" => is_starter(&full),
                        _ => true,
                    }
            }
        }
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
        let maker = self.maker_of(path, &stat, above);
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
        } else if is_package(path) && matches!(maker, Maker::Packages { .. }) {
            // The packages inside this one count on their own.
            let is_inside = |spare: &String| spare[path.len()..].contains("/node_modules");
            if all.spare.iter().all(is_inside) {
                all.own.push(path.to_owned());
                if all.spare.is_empty() {
                    // There were none, or those are somebody's own too.
                    all.own.push(join(path, "node_modules"));
                }
            }
        }
        // Not if all of it is in the commit.
        if above == Maker::Unknown && maker != Maker::Unknown && all.files > 0 {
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
        let edited = |is_seen| Edited {
            path: path.to_owned(),
            bytes,
            is_seen,
        };
        let is_made = match maker {
            Maker::Cache => true,
            // The package manager makes links again.
            Maker::Packages { .. } if stat.kind == StatKind::Link => true,
            Maker::Packages {
                filled,
                package,
                done,
                by,
                ..
            } => {
                let is_python = matches!(by, Installer::Python { .. });
                let is_new = stat.ctime > filled && (package.is_some() || is_python);
                if self.is_as_installed(path, &stat, maker) {
                    let proof = self.look.main.filter(|_| !is_changed);
                    match proof.map(|main| self.is_proven(path, &stat, maker, main)) {
                        None => {
                            found.is_unsure = is_new;
                            true
                        }
                        Some(Proof::Yes) => true,
                        Some(Proof::No) => return (found, false),
                        Some(Proof::Edited) => {
                            found.edited.push(edited(false));
                            false
                        }
                    }
                } else if is_python {
                    self.is_as_recorded(&join(self.look.top, path))
                } else {
                    match self.original(path, by) {
                        // It stays, but most likely the script of the package was at work.
                        Original::MayBeMade | Original::MayDiffer
                            if !is_changed && stat.ctime <= done =>
                        {
                            found.is_unsure = true;
                            return (found, false);
                        }
                        Original::Differs
                            if self.look.main.is_some()
                                && !is_changed
                                && !self.is_elsewhere(path, &stat) =>
                        {
                            found.edited.push(edited(true));
                            false
                        }
                        original => original == Original::Same,
                    }
                }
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
