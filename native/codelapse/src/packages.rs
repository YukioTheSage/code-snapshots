//! Installed packages, which a new worktree or copy gets from the folder that it is
//! made of. Git and snapshots leave them out, and installing them again takes long.
//!
//! The new folder gets files of its own, so that nothing that is edited or installed in
//! one can show up in another. Btrfs, XFS, APFS and Dev Drives let both share their room
//! until one changes. Links to the same files would do that on every drive, but then an
//! edit, and even an installation, reaches all of them.
//!
//! What was installed may not be what the new folder asks for, as its commit can have
//! another lock file. npm and pnpm write down what they installed, and that is compared.
//! Nothing here installs anything: that uses the network and can run what is in the
//! packages. Only the command that the user saved does that, see `setup`.

use crate::at_risk::NODE_CACHES;
use crate::fs;
use crate::path::{base_name, is_under, join, parent};
use crate::util::{crash_point, start_threads};
use crate::worktree::files::{self, Extra, Folder};
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::HashSet;

const FOLDER: &str = "node_modules";
const NPM_LIST: &str = ".package-lock.json";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Manager {
    Npm,
    Pnpm,
    Yarn,
    /// It does not say what it has installed.
    Unknown,
}

/// What each writes into node_modules when it is done, and its lock files.
const MARKS: [(&str, Manager); 4] = [
    (NPM_LIST, Manager::Npm),
    (".modules.yaml", Manager::Pnpm),
    (".yarn-integrity", Manager::Yarn),
    (".yarn-state.yml", Manager::Yarn),
];
/// The first one of npm counts if there are both.
const LOCKS: [(&str, Manager); 6] = [
    ("npm-shrinkwrap.json", Manager::Npm),
    ("package-lock.json", Manager::Npm),
    ("pnpm-lock.yaml", Manager::Pnpm),
    ("yarn.lock", Manager::Yarn),
    ("bun.lock", Manager::Unknown),
    ("bun.lockb", Manager::Unknown),
];
/// They name the version of Node.js, and packages can be built for only one.
const NODE_VERSIONS: [&str; 2] = [".nvmrc", ".node-version"];

impl Manager {
    fn of(folder: &str) -> Option<Manager> {
        let mut marks = MARKS.iter();
        let mark = marks.find(|(name, _)| fs::exists(&join(folder, name)));
        mark.map(|(_, manager)| *manager)
    }

    fn install(self) -> Option<&'static str> {
        match self {
            Manager::Npm => Some("npm install"),
            Manager::Pnpm => Some("pnpm install"),
            Manager::Yarn => Some("yarn install"),
            Manager::Unknown => None,
        }
    }
}

/// Git can write other line endings than a tool did.
fn read_plain(path: &str) -> Option<Vec<u8>> {
    let mut data = fs::read(path).ok()?;
    data.retain(|byte| *byte != b'\r');
    Some(data)
}

/// The lock file in a folder.
fn lock_in(folder: &str) -> Option<(&'static str, Manager)> {
    let mut locks = LOCKS.iter();
    locks
        .find(|(name, _)| fs::exists(&join(folder, name)))
        .copied()
}

/// One installation. All parts of a project can share one.
struct Installation {
    /// The folder that it was made in, "" for the top.
    folder: String,
    by: Manager,
    /// Each folder with packages. The first one belongs to the folder above.
    extras: Vec<Extra>,
    /// What npm says is installed.
    list: Value,
    /// Whether the folders of all of these are there.
    has_all: bool,
    /// Why it is better not copied.
    unfinished: Option<&'static str>,
}

/// The packages of a project.
#[derive(Default)]
pub struct Packages {
    all: Vec<Installation>,
    /// Why some cannot be copied.
    problems: Vec<String>,
}

/// The folders with packages, going by the files that a project has. One that is in the
/// project itself comes with its files.
pub fn beside<'a>(top: &str, files: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut own = HashSet::new();
    let mut folders = Vec::new();
    for path in files {
        let mut parts = path.match_indices(FOLDER);
        let is_whole = |at: usize| {
            let end = at + FOLDER.len();
            (at == 0 || path.as_bytes()[at - 1] == b'/') && path.as_bytes().get(end) == Some(&b'/')
        };
        if let Some((at, _)) = parts.find(|(at, _)| is_whole(*at)) {
            own.insert(&path[..at + FOLDER.len()]);
        } else if base_name(path) == "package.json" {
            folders.push(join(parent(path), FOLDER));
        }
    }
    folders.retain(|folder| {
        let full = join(top, folder);
        // Behind a link would be the packages of somebody else.
        !own.contains(&folder[..])
            && fs::lstat(&full).is_ok_and(|stat| stat.is_dir())
            && fs::list(&full).is_ok_and(|entries| !entries.is_empty())
    });
    // Those that others can be inside of come first.
    folders.sort_by_cached_key(|path| (path.matches('/').count(), path.clone()));
    folders
}

/// Whether an installation is at work here, or was stopped. Going by its list alone, it
/// would look like a finished one, but half of a package can be missing. list is what npm
/// says is installed, path where the folder is in that, and within are its folders.
fn is_at_work(list: &Value, path: &str, within: &Folder) -> bool {
    let folders: Vec<(&str, &Folder)> = within.folders().collect();
    folders.iter().any(|(name, inside)| {
        let here = join(path, name);
        if name.starts_with('@') {
            return is_at_work(list, &here, inside);
        }
        if let Some(hidden) = name.strip_prefix('.') {
            // Where npm puts the old version of a package until the new one is complete.
            return hidden.rsplit_once('-').is_some_and(|(package, random)| {
                random.len() == 8
                    && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && folders.iter().any(|(other, _)| *other == package)
            });
        }
        if list[&here].is_null() {
            // Something else can make folders here too, but not such packages.
            return inside.is_empty() || inside.has_file("package.json");
        }
        let mut inner = inside.folders();
        inner.any(|(name, inner)| name == FOLDER && is_at_work(list, &join(&here, name), inner))
    })
}

/// Leaves out what the user named already.
pub fn not_in(folders: &mut Vec<String>, include: &[String]) {
    folders.retain(|folder| {
        let mut include = include.iter();
        !include.any(|other| is_under(folder, other) || is_under(other, folder))
    });
}

impl Packages {
    /// Looks at these folders, which are in order. except is the new worktree itself.
    pub fn look(top: &str, folders: &[String], except: &str) -> Packages {
        let mut packages = Packages::default();
        if folders.is_empty() {
            return packages;
        }
        start_threads();
        let mut found: Vec<(String, Manager, Vec<&String>)> = Vec::new();
        for path in folders {
            let folder = parent(path);
            let mark = Manager::of(&join(top, path));
            let is_own = mark.is_some() || lock_in(&join(top, folder)).is_some();
            let mut above = found.iter_mut().rev();
            let above = above.find(|(other, ..)| is_under(folder, other));
            match above {
                Some((_, _, paths)) if !is_own => paths.push(path),
                _ => found.push((
                    folder.to_owned(),
                    mark.unwrap_or(Manager::Unknown),
                    vec![path],
                )),
            }
        }
        for (folder, by, paths) in found {
            let looked = paths.iter().map(|path| look_at(top, path, except));
            match looked.collect::<Result<Vec<_>>>() {
                Ok(extras) => {
                    let mut extras: Vec<Extra> = extras.into_iter().flatten().collect();
                    for extra in &mut extras {
                        let marks = MARKS.map(|(name, _)| name);
                        extra.last = extra.what.split_off(&extra.path, &marks);
                    }
                    let mut list = Value::Null;
                    if by == Manager::Npm {
                        list = read_json(&join(&join(top, &folder), FOLDER), NPM_LIST);
                    }
                    let is_there = |path: &str| {
                        let path = join(&folder, path);
                        let mut extras = extras.iter();
                        let around = extras.find(|extra| is_under(&path, &extra.path));
                        match around {
                            Some(extra) => extra.what.has(&path),
                            // A part of the project itself.
                            None => fs::exists(&join(top, &path)),
                        }
                    };
                    let has_all = listed(&list).all(|path| is_there(path));
                    packages.all.push(Installation {
                        unfinished: why_unfinished(top, &folder, by, &extras, &list),
                        has_all,
                        list,
                        folder,
                        by,
                        extras,
                    });
                }
                Err(err) => packages
                    .problems
                    .push(not_copied(&folder, &format!("{err:#}"))),
            }
        }
        packages.all.retain(|one| !one.extras.is_empty());
        packages
    }

    /// Those that can be copied now.
    pub fn extras(&self) -> impl Iterator<Item = &Extra> {
        let all = self.all.iter().filter(|one| one.unfinished.is_none());
        all.flat_map(|one| &one.extras)
    }

    /// Copies these, for a folder that is made in advance.
    pub fn copy(&self, top: &str, to: &str) -> Result<()> {
        for one in self.all.iter().filter(|one| one.unfinished.is_none()) {
            let extras: Vec<&Extra> = one.extras.iter().collect();
            if let Err(reason) = copy(top, to, &extras)? {
                anyhow::bail!("{}", not_copied(&one.folder, &reason));
            }
        }
        Ok(())
    }
}

fn why_unfinished(
    top: &str,
    folder: &str,
    by: Manager,
    extras: &[Extra],
    list: &Value,
) -> Option<&'static str> {
    let top = join(top, folder);
    if by == Manager::Npm {
        let is_at_work = |extra: &Extra| {
            let path = match folder.is_empty() {
                true => &extra.path,
                false => &extra.path[folder.len() + 1..],
            };
            let within = extra.what.find(&extra.path);
            within.is_some_and(|within| is_at_work(&list["packages"], path, within))
        };
        return extras
            .iter()
            .any(is_at_work)
            .then_some("npm is installing there, or was stopped");
    }
    let is_marked = |(_, by): &(_, Manager)| *by != Manager::Unknown;
    // Each of them writes its mark last.
    (by == Manager::Unknown && lock_in(&top).as_ref().is_some_and(is_marked))
        .then_some("it is not known what is installed there. Maybe that is not done yet")
}

fn look_at(top: &str, path: &str, except: &str) -> Result<Option<Extra>> {
    // Caches change all the time while a server runs, and are made again.
    files::look(top, path, except, &NODE_CACHES)
}

fn not_copied(folder: &str, reason: &str) -> String {
    let path = join(folder, FOLDER);
    format!("{path} was not copied: {reason}. Install the packages in the new folder")
}

/// Copies these, or says why there are none now. Half of an installation looks like a
/// whole one, so there is all or nothing.
fn copy(top: &str, to: &str, extras: &[&Extra]) -> Result<std::result::Result<(), String>> {
    let try_copy = |what: &[&Folder]| match files::copy(top, to, what) {
        Err(err) => Err(format!("{err:#}")),
        Ok(copied) => match copied.failed.first() {
            Some((path, reason)) => Err(format!("{path}: {reason}")),
            None => Ok(()),
        },
    };
    let copy_all = || -> std::result::Result<(), String> {
        for extra in extras {
            #[cfg(windows)]
            prepare_folder(&join(to, &extra.path)).map_err(|err| format!("{err:#}"))?;
            try_copy(&[&extra.what])?;
            crash_point();
            if !files::is_as_seen(top, &extra.what) {
                return Err("something was installed there at the same time".into());
            }
        }
        let last: Vec<&Folder> = extras.iter().map(|extra| &extra.last).collect();
        try_copy(&last)
    };
    let copied = copy_all();
    if copied.is_err() {
        for extra in extras {
            let path = join(to, &extra.path);
            fs::remove_tree(&path).with_context(|| format!("Cannot delete {path}"))?;
        }
    }
    crash_point();
    Ok(copied)
}

/// NTFS cannot let copies share their room, but it can compress them. That was not
/// tested on Windows yet, so it has to be asked for.
#[cfg(windows)]
fn prepare_folder(path: &str) -> Result<()> {
    if std::env::var_os("CODELAPSE_COMPRESS_PACKAGES").is_some_and(|value| value == "1") {
        fs::make_dirs(path).with_context(|| format!("Cannot create {path}"))?;
        // Other drives cannot do this, and then the files take their full room.
        let _ = fs::compress_what_comes(path);
    }
    Ok(())
}

// ---- Do they fit? ----

/// How what is installed compares with what the new folder asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fit {
    Same,
    /// An installation has something to do.
    Different,
    Unknown,
}

/// What npm would find in the folder that the setup command runs in.
#[derive(Clone, Copy, Debug)]
pub struct NpmState {
    pub is_same: bool,
    /// The lock file has what package.json asks for. If not, "npm ci" fails.
    pub agrees: bool,
    /// An installation also runs commands of the project itself.
    pub has_scripts: bool,
    /// npm was told to leave some out, such as those for development.
    pub leaves_out: bool,
}

/// What a new folder got.
#[derive(Default)]
pub struct Given {
    installed: Vec<(String, Manager, Fit)>,
    pub copied: Vec<String>,
    /// npm's list of what is installed at the top of the old folder.
    npm: Option<Value>,
    /// Installations of which some packages were missing in the old folder already.
    incomplete: Vec<String>,
    pub warnings: Vec<String>,
}

/// Where packages go.
pub struct Target<'a> {
    /// The new folder.
    pub to: &'a str,
    /// A folder on the same drive in which they are made, so that they only show up when
    /// they are complete. Not needed while nobody uses the new folder.
    pub stage: Option<&'a str>,
    /// The ones that it got already, because it was made in advance.
    pub has: &'a [String],
    /// Packages in it that are complete and stay as they are.
    pub own: &'a [String],
    /// Takes out what does not belong there.
    pub drop: &'a dyn Fn(&str) -> Result<()>,
}

/// Why some are not copied.
enum Not {
    /// It is not worth a word.
    Missed,
    Fit(String),
    /// It can be over in a moment.
    Now(String),
}

/// Gives the new folder its packages.
pub fn give(top: &str, packages: Packages, target: &Target) -> Result<Given> {
    let mut given = Given {
        warnings: packages.problems,
        ..Given::default()
    };
    for mut one in packages.all {
        let mut done = give_one(top, &one, target)?;
        if let Err(Not::Now(_)) = &done {
            let paths: Vec<String> = one.extras.iter().map(|extra| extra.path.clone()).collect();
            let mut now = Packages::look(top, &paths, target.to);
            given.warnings.append(&mut now.problems);
            if now.all.len() != 1 {
                // They are gone, or are not one installation any more.
                given.warnings.extend(now.all.pop().map(|_| {
                    not_copied(
                        &one.folder,
                        "something was installed there at the same time",
                    )
                }));
                continue;
            }
            one = now.all.remove(0);
            let again = Target {
                has: &[],
                ..*target
            };
            done = give_one(top, &one, &again)?;
        }
        match done {
            Ok(paths) => {
                let (old, new) = (join(top, &one.folder), join(target.to, &one.folder));
                let fit = match one.by {
                    Manager::Npm if has_npm_lock(&new) => {
                        fit_of(is_npm_same_as(&old, &new, &one.list, one.has_all))
                    }
                    by => by.fit(&old, &new),
                };
                if one.folder.is_empty() && one.by == Manager::Npm {
                    given.npm = Some(one.list);
                }
                if !one.has_all {
                    given.incomplete.push(one.folder.clone());
                }
                given.copied.extend(paths);
                given.installed.push((one.folder, one.by, fit));
            }
            Err(Not::Missed) => {}
            Err(Not::Fit(reason) | Not::Now(reason)) => {
                given.warnings.push(not_copied(&one.folder, &reason));
            }
        }
    }
    Ok(given)
}

/// Returns the paths that the new folder has now.
fn give_one(
    top: &str,
    one: &Installation,
    target: &Target,
) -> Result<std::result::Result<Vec<String>, Not>> {
    let to = target.to;
    let not = match one.unfinished {
        Some(reason) => Some(Not::Now(reason.into())),
        None => why_not(one, [top, to]),
    };
    let is_wanted = |extra: &&Extra| {
        let folder = join(to, parent(&extra.path));
        not.is_none() && fs::exists(&join(&folder, "package.json"))
    };
    let (wanted, unwanted): (Vec<&Extra>, Vec<&Extra>) = one.extras.iter().partition(is_wanted);
    let is_here = |extra: &&Extra| target.has.contains(&extra.path);
    for extra in unwanted.into_iter().filter(is_here) {
        (target.drop)(&join(to, &extra.path))?;
        remove_empty(to, parent(&extra.path));
    }
    if let Some(not) = not {
        return Ok(Err(not));
    }
    let (there, missing): (Vec<&Extra>, Vec<&Extra>) = wanted.iter().partition(|one| is_here(one));
    let place = target.stage.unwrap_or(to);
    if !missing.is_empty() {
        fs::make_dirs(place).with_context(|| format!("Cannot create {place}"))?;
        if let Err(reason) = copy(top, place, &missing)? {
            for extra in there {
                (target.drop)(&join(to, &extra.path))?;
            }
            return Ok(Err(Not::Now(reason)));
        }
    }
    // Each only once: if the new folder is inside the old one, a link that was moved leads
    // into the old one all the same.
    for (extras, place) in [(there, to), (missing.clone(), place)] {
        for extra in extras {
            files::move_links(top, place, to, &extra.links)?;
        }
    }
    if target.stage.is_some() {
        let own: HashSet<String> = target.own.iter().map(|path| join(to, path)).collect();
        // The one at the top comes last. Without it, tools see that something is missing.
        for extra in missing.iter().rev() {
            let path = &extra.path;
            put_in_place(&join(place, path), &join(to, path), &own)
                .with_context(|| format!("Cannot move {path}"))?;
            crash_point();
        }
    }
    Ok(Ok(wanted.iter().map(|extra| extra.path.clone()).collect()))
}

/// Moves complete packages to where they belong. Files that somebody edited can be there
/// already, as those are kept when a worktree is removed. They stay.
fn put_in_place(from: &str, to: &str, own: &HashSet<String>) -> Result<()> {
    if !fs::exists(to) {
        return Ok(fs::rename_folder(from, to)?);
    }
    let is_folder = |path: &str| fs::lstat(path).is_ok_and(|stat| stat.is_dir());
    let mut names = Vec::new();
    for entry in fs::list(from)? {
        names.push(entry.name.map_err(|_| fs::Error::Other)?);
    }
    names.sort_by_key(|name| MARKS.iter().any(|(mark, _)| name == mark));
    for name in names {
        let (from, to) = (join(from, &name), join(to, &name));
        if !fs::exists(&to) {
            fs::rename(&from, &to, fs::Sync::None)?;
        } else if is_folder(&from) && is_folder(&to) && !own.contains(&to) {
            put_in_place(&from, &to, own)?;
        } else if own.contains(&to) {
            // Only the packages inside it were not kept, if it had any.
            let (from, to) = (join(&from, FOLDER), join(&to, FOLDER));
            if fs::exists(&from) && !own.contains(&to) {
                put_in_place(&from, &to, own)?;
            }
        }
        crash_point();
    }
    Ok(())
}

/// Brings packages back that were not kept, and returns the folders that are complete.
pub fn bring_again(
    top: &str,
    target: &Target,
    folders: &[String],
    warnings: &mut Vec<String>,
) -> Vec<String> {
    let packages = Packages::look(top, folders, target.to);
    match give(top, packages, target) {
        Ok(mut given) => {
            warnings.append(&mut given.warnings);
            warnings.extend(given.advice(true));
            given.copied
        }
        Err(err) => {
            warnings.push(format!("The packages were not brought back: {err:#}"));
            Vec::new()
        }
    }
}

/// Git removes the folders of files that are not in a commit, unless something is in them.
fn remove_empty(top: &str, folder: &str) {
    let above = std::iter::successors(Some(folder), |folder| Some(parent(folder)));
    let mut above = above.take_while(|folder| !folder.is_empty());
    let _ = above.all(|folder| fs::remove_dir(&join(top, folder)).is_ok());
}

/// Why the packages are of no use in the new folder.
fn why_not(one: &Installation, tops: [&str; 2]) -> Option<Not> {
    let [old, new] = &tops.map(|top| join(top, &one.folder));
    if !fs::exists(&join(new, "package.json")) {
        return Some(Not::Missed);
    }
    for name in NODE_VERSIONS {
        let version = |folder: &str| fs::read_text(&join(folder, name)).trim().to_owned();
        let differs = |[old, new]: [&str; 2]| version(old) != version(new);
        if differs([old, new]) || differs(tops) {
            return Some(Not::Fit(format!("{name} is different there")));
        }
    }
    // One of them would delete what another one has installed, or refuse to go on.
    match lock_in(new) {
        Some((name, by)) if by != one.by && lock_in(old).is_none_or(|(old, _)| old != name) => {
            Some(Not::Fit(format!("the project uses {name} there")))
        }
        _ => None,
    }
}

impl Manager {
    fn fit(self, old: &str, new: &str) -> Fit {
        let read = |folder: &str, name: &str| read_plain(&join(folder, name));
        let compare = |a: Option<Vec<u8>>, b: Option<Vec<u8>>| match (a, b) {
            (Some(a), Some(b)) if a == b => Fit::Same,
            (Some(_), Some(_)) => Fit::Different,
            _ => Fit::Unknown,
        };
        let Some((name, by)) = lock_in(new) else {
            return match read(old, "package.json") == read(new, "package.json") {
                true => Fit::Unknown,
                false => Fit::Different,
            };
        };
        match self {
            Manager::Npm if by == Manager::Npm => fit_of(is_npm_same(old, new)),
            // A copy of the lock file, as it was when pnpm was done.
            Manager::Pnpm if by == Manager::Pnpm => {
                compare(read(new, "node_modules/.pnpm/lock.yaml"), read(new, name))
            }
            _ => match compare(read(old, name), read(new, name)) {
                // It is not known if all of that was installed.
                Fit::Same => Fit::Unknown,
                other => other,
            },
        }
    }
}

fn fit_of(is_same: Option<bool>) -> Fit {
    is_same.map_or(Fit::Unknown, |is_same| match is_same {
        true => Fit::Same,
        false => Fit::Different,
    })
}

fn has_npm_lock(folder: &str) -> bool {
    lock_in(folder).is_some_and(|(_, by)| by == Manager::Npm)
}

fn read_json(folder: &str, name: &str) -> Value {
    let data = fs::read(&join(folder, name)).unwrap_or_default();
    serde_json::from_slice(&data).unwrap_or_default()
}

fn read_npm_lock(folder: &str) -> Value {
    lock_in(folder).map_or(Value::Null, |(name, _)| read_json(folder, name))
}

/// Whether the packages in a folder are the ones in its lock file, so that npm has
/// nothing to do. None if that cannot be told. The rest of what npm goes by must be as
/// in the old folder, in which it was installed.
pub fn is_npm_same(old: &str, new: &str) -> Option<bool> {
    let list = read_json(&join(new, FOLDER), NPM_LIST);
    list["packages"].as_object()?;
    let paths: Vec<&String> = listed(&list).collect();
    let has_all = paths
        .par_iter()
        .with_min_len(64)
        .all(|path| fs::exists(&join(new, path)));
    is_npm_same_as(old, new, &list, has_all)
}

/// What npm says is installed. Lock files can hold packages that nothing asks for any
/// more, from a part of the project that is gone. npm lists those as well, but does not
/// install them.
fn listed(list: &Value) -> impl Iterator<Item = &String> {
    let all = list["packages"].as_object().into_iter().flatten();
    let needed = all.filter(|(_, one)| one["extraneous"] != true);
    needed.map(|(path, _)| path)
}

fn is_npm_same_as(old: &str, new: &str, list: &Value, has_all: bool) -> Option<bool> {
    let lock = read_npm_lock(new);
    let (Some(installed), Some(wanted)) =
        (list["packages"].as_object(), lock["packages"].as_object())
    else {
        return None;
    };
    let is_equal = |a: &Value, b: &Value| {
        let mut keys = ["version", "resolved", "integrity", "link"].iter();
        keys.all(|key| a[key] == b[key])
    };
    let missing: Vec<_> = wanted
        .iter()
        .filter(|(path, one)| {
            !path.is_empty() && one["extraneous"] != true && !installed.contains_key(*path)
        })
        .collect();
    // npm goes on without an optional package that cannot be installed.
    let is_left_out = || {
        let before = read_npm_lock(old);
        let used: HashSet<&str> = wanted
            .iter()
            .filter(|(path, _)| path.is_empty() || installed.contains_key(*path))
            .flat_map(|(_, one)| ["dependencies", "optionalDependencies"].map(|key| &one[key]))
            .flat_map(|names| names.as_object().into_iter().flatten())
            .map(|(name, _)| name.as_str())
            .collect();
        missing.iter().all(|(path, one)| {
            let is_optional = one["optional"] == true || one["devOptional"] == true;
            let name = path
                .rsplit_once("node_modules/")
                .map_or("", |(_, name)| name);
            let known = &before["packages"][path.as_str()];
            is_optional
                && (!is_for_here(one)
                    || !used.contains(name)
                    || known.is_object() && is_equal(known, one))
        })
    };
    let is_same = |(path, one): (&String, &Value)| match installed.get(path) {
        Some(has) => is_equal(has, one),
        None => true,
    };
    let settings = |name: &str| read_plain(&join(old, name)) == read_plain(&join(new, name));
    let overrides = |folder: &str| read_json(folder, "package.json")["overrides"].take();
    Some(
        wanted.iter().all(is_same)
            && installed.keys().all(|path| wanted.contains_key(path))
            && has_all
            && (missing.is_empty() || is_left_out())
            && settings(".npmrc")
            && overrides(old) == overrides(new)
            && agrees(new, &lock),
    )
}

/// Whether a package is made for this system.
fn is_for_here(package: &Value) -> bool {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let processor = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    // Each is a list such as ["linux", "darwin"] or ["!win32"].
    let has = |key: &str, here: &str| {
        let Some(names) = package[key].as_array() else {
            return true;
        };
        let mut names = names.iter().filter_map(Value::as_str);
        names.any(|name| {
            name.strip_prefix('!')
                .map_or(name == here, |not| not != here)
        })
    };
    // Which library Linux has is not known here.
    has("os", system) && has("cpu", processor) && package["libc"].is_null()
}

/// The project itself and its parts. All others are packages.
fn parts(lock: &Value) -> impl Iterator<Item = (&String, &Value)> {
    let packages = lock["packages"].as_object().into_iter().flatten();
    packages.filter(|(path, _)| !path.split('/').any(|name| name == FOLDER))
}

/// Whether the lock file was made for what package.json asks for.
fn agrees(folder: &str, lock: &Value) -> bool {
    const KEYS: [&str; 5] = [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
        "workspaces",
    ];
    let is_nothing = |value: &Value| match value {
        Value::Null => true,
        Value::Object(items) => items.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    };
    let mut any = false;
    let all = parts(lock).all(|(path, locked)| {
        any = true;
        let wanted = read_json(&join(folder, path), "package.json");
        wanted.is_object()
            && KEYS.iter().all(|key| {
                let (a, b) = (&wanted[key], &locked[key]);
                a == b || is_nothing(a) && is_nothing(b)
            })
    });
    any && all
}

fn npm_state(old: &str, new: &str, installed: &Value, fit: Fit) -> NpmState {
    // What npm runs in the project itself, and in all its parts.
    const SCRIPTS: [&str; 7] = [
        "preinstall",
        "install",
        "postinstall",
        "prepublish",
        "preprepare",
        "prepare",
        "postprepare",
    ];
    let lock = read_npm_lock(new);
    let has_scripts = parts(&lock).any(|(path, _)| {
        let folder = join(new, path);
        let scripts = read_json(&folder, "package.json")["scripts"].take();
        SCRIPTS.iter().any(|name| !scripts[name].is_null())
            // npm builds these by itself.
            || fs::exists(&join(&folder, "binding.gyp"))
    });
    let had = read_npm_lock(old);
    let had = had["packages"].as_object().into_iter().flatten();
    let installed = &installed["packages"];
    let mut for_development = had.filter(|(_, one)| one["dev"] == true).peekable();
    NpmState {
        leaves_out: for_development.peek().is_some()
            && for_development.all(|(path, _)| installed[path.as_str()].is_null()),
        is_same: fit == Fit::Same,
        agrees: agrees(new, &lock),
        has_scripts,
    }
}

impl Given {
    /// What npm would find at the top of the new folder, if that has its packages.
    pub fn npm_state(&self, top: &str, to: &str) -> Option<NpmState> {
        let list = self.npm.as_ref()?;
        let mut installed = self.installed.iter();
        let (_, _, fit) = installed.find(|(folder, ..)| folder.is_empty())?;
        Some(npm_state(top, to, list, *fit))
    }

    /// Packages that the user named come along whatever they are like. Still, nothing has
    /// to be installed twice.
    pub fn note_named(&mut self, top: &str, to: &str, extras: &[Extra]) {
        for extra in extras
            .iter()
            .filter(|extra| base_name(&extra.path) == FOLDER)
        {
            let folder = parent(&extra.path);
            let (old, new) = (join(top, folder), join(to, folder));
            let Some(by) = Manager::of(&join(top, &extra.path)) else {
                continue;
            };
            let list = match by {
                Manager::Npm => read_json(&join(&old, FOLDER), NPM_LIST),
                _ => Value::Null,
            };
            let named = std::slice::from_ref(extra);
            if why_unfinished(top, folder, by, named, &list).is_some() {
                continue;
            }
            if folder.is_empty() && by == Manager::Npm {
                self.npm = Some(list);
            }
            let fit = by.fit(&old, &new);
            self.installed.push((folder.to_owned(), by, fit));
        }
    }

    /// Looks again, after the setup command has run.
    pub fn look_again(&mut self, top: &str, to: &str) {
        for (folder, by, fit) in &mut self.installed {
            let new = by.fit(&join(top, folder), &join(to, folder));
            // The others are compared with the old folder, which says nothing any more.
            *fit = match by {
                Manager::Npm | Manager::Pnpm => new,
                _ => Fit::Unknown,
            };
        }
    }

    /// Whether nothing has to be installed. None if that is not known.
    pub fn is_up_to_date(&self) -> Option<bool> {
        let mut all = self.installed.iter().map(|(_, _, fit)| *fit);
        if self.installed.is_empty() || all.clone().any(|fit| fit == Fit::Different) {
            return (!self.installed.is_empty()).then_some(false);
        }
        all.all(|fit| fit == Fit::Same).then_some(true)
    }

    pub fn show(&self) -> Value {
        json!({ "copied": self.copied, "upToDate": self.is_up_to_date() })
    }

    /// What the user has to do.
    pub fn advice(&self, has_command: bool) -> Option<String> {
        let mut different = self.installed.iter();
        let (folder, by, _) = different.find(|(_, _, fit)| *fit == Fit::Different)?;
        let path = join(folder, FOLDER);
        let what = by.install().map_or("Install the packages".into(), |line| {
            let place = match folder.is_empty() {
                true => String::new(),
                false => format!(" in {folder}"),
            };
            format!("Run \"{line}\"{place}")
        });
        let why = match self.incomplete.contains(folder) {
            true => "some packages were missing in it already",
            false => "the new folder asks for other packages",
        };
        let mut text = format!(
            "{path} was copied, but {why}. {what} there, which installs only the difference."
        );
        if let (false, Some(line)) = (has_command, by.install()) {
            text += &format!(" To let that happen by itself: codelapse setup \"{line}\"");
        }
        Some(text)
    }
}

// ---- The setup command ----

/// An installation at the start of a command, as in "npm ci && npm run build".
#[derive(PartialEq, Debug)]
pub struct NpmInstall<'a> {
    /// It deletes all packages first.
    is_clean: bool,
    has_no_scripts: bool,
    flags: Vec<&'a str>,
    pub rest: Option<&'a str>,
}

/// None for anything that is not known here in every word, and then it runs as it is.
pub fn npm_install(line: &str) -> Option<NpmInstall<'_>> {
    const CLEAN: [&str; 4] = ["ci", "clean-install", "ic", "install-clean"];
    const PLAIN: [&str; 2] = ["i", "install"];
    // They change what npm says or where it asks, but not what is installed.
    const FLAGS: [&str; 9] = [
        "--no-audit",
        "--no-fund",
        "--no-progress",
        "--no-update-notifier",
        "--offline",
        "--prefer-offline",
        "--quiet",
        "--silent",
        "-s",
    ];
    const NO_SCRIPTS: &str = "--ignore-scripts";
    let (first, rest) = match line.split_once("&&") {
        Some((first, rest)) => (first, Some(rest.trim())),
        None => (line, None),
    };
    if rest.is_some_and(str::is_empty) {
        return None;
    }
    let mut words = first.split(' ').filter(|word| !word.is_empty());
    if words.next() != Some("npm") {
        return None;
    }
    let verb = words.next()?;
    let flags: Vec<&str> = words.collect();
    let is_known = |flag: &&str| FLAGS.contains(flag) || *flag == NO_SCRIPTS;
    let is_clean = CLEAN.contains(&verb);
    (flags.iter().all(is_known) && (is_clean || PLAIN.contains(&verb))).then(|| NpmInstall {
        is_clean,
        has_no_scripts: flags.contains(&NO_SCRIPTS),
        flags,
        rest,
    })
}

/// What to do in place of an installation.
#[derive(PartialEq, Debug)]
pub enum Instead {
    /// It has nothing to do.
    Nothing,
    /// This installs only the difference. It must be checked, as with [`is_npm_same`].
    Run(String),
}

impl NpmInstall<'_> {
    /// None if it has to run as it is.
    pub fn instead(&self, state: &NpmState) -> Option<Instead> {
        if state.is_same && (self.has_no_scripts || !state.has_scripts) {
            return Some(Instead::Nothing);
        }
        // With "npm install", the user also wants the lock file to be brought up to date.
        (self.is_clean && state.agrees && !state.leaves_out).then(|| {
            let words = ["npm", "install", "--no-save"].into_iter();
            let words: Vec<&str> = words.chain(self.flags.iter().copied()).collect();
            Instead::Run(words.join(" "))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_commands_are_taken_apart() {
        let clean = |line| npm_install(line).map(|found| (found.is_clean, found.rest));
        assert_eq!(clean("npm ci"), Some((true, None)));
        assert_eq!(clean("  npm   install --no-audit"), Some((false, None)));
        assert_eq!(
            clean("npm ci --no-fund && npm run build && x"),
            Some((true, Some("npm run build && x")))
        );
        for line in [
            "npm ci --omit=dev",
            "npm install left-pad",
            "npm ci; npm run build",
            "npm ci || true",
            "npm ci & npm start",
            "npm ci > log && x",
            "NODE_ENV=test npm ci",
            "cd web && npm ci",
            "npm ci &&",
            "npm run ci",
            "npx npm ci",
            "npm",
            "pnpm install",
            "",
        ] {
            assert_eq!(npm_install(line), None, "{line}");
        }
    }

    #[test]
    fn an_installation_is_left_out_only_if_it_does_nothing() {
        let state = |is_same, agrees, has_scripts| NpmState {
            is_same,
            agrees,
            has_scripts,
            leaves_out: false,
        };
        let instead = |line, state| npm_install(line).unwrap().instead(&state);
        let run = |line: &str| Some(Instead::Run(line.into()));
        assert_eq!(
            instead("npm ci", state(true, true, false)),
            Some(Instead::Nothing)
        );
        assert_eq!(
            instead("npm i", state(true, true, false)),
            Some(Instead::Nothing)
        );
        assert_eq!(
            instead("npm ci --ignore-scripts", state(true, true, true)),
            Some(Instead::Nothing)
        );
        assert_eq!(
            instead("npm ci", state(true, true, true)),
            run("npm install --no-save")
        );
        assert_eq!(
            instead("npm ci --no-audit", state(false, true, false)),
            run("npm install --no-save --no-audit")
        );
        assert_eq!(instead("npm ci", state(false, false, false)), None);
        assert_eq!(instead("npm i", state(false, true, false)), None);
        assert_eq!(instead("npm i", state(true, true, true)), None);
        let leaves_out = NpmState {
            leaves_out: true,
            ..state(false, true, false)
        };
        assert_eq!(instead("npm ci", leaves_out), None);
    }

    #[test]
    fn packages_are_beside_package_json() {
        let files = [
            "package.json",
            "own/node_modules/a/index.js",
            "own/package.json",
            "x_node_modules/package.json",
        ];
        // None of them exists here.
        assert!(beside("/nowhere", files.into_iter()).is_empty());
    }
}
