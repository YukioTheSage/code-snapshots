//! Git worktrees that are ready sooner than with "git worktree add". Git
//! itself registers and unregisters them, so they are ordinary ones for every
//! other tool.
//!
//! There are two ways. `spare` keeps finished folders ready, and moves one into
//! place. Without one, the files are copied from the worktree the command was
//! run in, which is quicker than unpacking them. Either way git compares the
//! result with the commit where the two could differ, and writes what is
//! missing.

pub mod files;
mod hook;
// Windows only asks it what git tracks.
#[cfg_attr(windows, allow(dead_code))]
mod index;
pub mod spare;

use crate::fs::{self, StatKind};
use crate::git::{self, Git, Repository, check_branch_name, git, is_commit, read_ref};
use crate::json;
use crate::path::{base_name, from_system, inside, is_full, is_safe, is_under, join, parent};
use crate::settings;
use crate::util::{cores, crash_point, hex, random_hex, start_threads};
use anyhow::{Context, Result, bail};
use files::{Extra, Folder};
use serde_json::Value;
use sha1::{Digest, Sha1};
use spare::Spare;
use std::fs::{File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

/// Why git keeps a worktree locked while its files are still on their way.
const UNFINISHED: &str = "codelapse has not finished this worktree";

/// Paths that every new worktree gets, in the way of a .gitignore file.
const INCLUDE_FILE: &str = ".worktreeinclude";

/// The repository, seen from one of its worktrees.
pub struct Repo {
    /// The top folder of this worktree.
    pub top: String,
    git_dir: String,
    /// The .git folder that all worktrees share.
    common: String,
    /// What this module keeps, inside common.
    home: String,
}

impl Repo {
    pub fn find(folder: &str) -> Result<Repo> {
        let Repository { top, git_dir } =
            git::find_repository(folder).context("Not a Git repository")?;
        let common = git::common_dir(folder).context("Not a Git repository")?;
        // Without the dots that the file of a linked worktree has.
        let common = real_path(&common)?;
        // Links that name a place in the worktree have the real path. Windows
        // would turn the letter of a network drive into something else.
        let top = if cfg!(windows) { top } else { real_path(&top)? };
        Ok(Repo {
            top,
            git_dir,
            home: join(&common, "codelapse"),
            common,
        })
    }

    fn git<'a>(&'a self, args: &'a [&'a str]) -> Git<'a> {
        git(&self.top, args).only_folder()
    }

    /// The commit something stands for.
    fn resolve(&self, name: &str) -> Result<String> {
        let wanted = format!("{name}^{{commit}}");
        let args = [
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &wanted,
        ];
        let answer = self.git(&args).run();
        let commit = answer.unwrap_or_default().trim().to_owned();
        if !is_commit(&commit) {
            bail!("There is no commit {name:?}");
        }
        Ok(commit)
    }

    fn find_ref(&self, name: &str) -> Option<String> {
        if fs::exists(&join(&self.common, "reftable")) {
            return self.resolve(name).ok();
        }
        read_ref(&self.common, name)
    }

    fn head(&self) -> Result<String> {
        let (_, commit) = git::read_head(&self.top);
        if !commit.is_empty() {
            return Ok(commit);
        }
        self.resolve("HEAD")
            .context("A worktree needs a commit to start from, and there is none yet")
    }

    /// The path from the top folder to something the user typed, as seen from a
    /// folder in this worktree.
    pub fn typed(&self, folder: &str, typed: &str) -> Result<String> {
        let above = git::prefix(folder)?;
        let path = from_system(typed);
        let found = if is_full(&path) {
            let here = inside(folder, &path).map(|path| above + &path);
            here.or_else(|| inside(&self.top, &path))
        } else {
            let mut parts: Vec<&str> = above.split('/').filter(|part| !part.is_empty()).collect();
            let mut is_inside = true;
            for part in path.split('/') {
                match part {
                    "" | "." => {}
                    ".." => is_inside &= parts.pop().is_some(),
                    part => parts.push(part),
                }
            }
            is_inside.then(|| parts.join("/"))
        };
        found.filter(|path| is_safe(path)).with_context(|| {
            format!("Cannot include {typed:?}: it must be a path inside the worktree")
        })
    }

    /// The included paths that can still be copied. One that git tracks by now
    /// comes from the commit.
    pub fn usable(&self, include: Vec<String>) -> Result<Vec<String>> {
        let mut usable = Vec::new();
        for path in include {
            if fs::exists(&join(&self.top, &path)) && !has_tracked(self, &path)? {
                usable.push(path);
            }
        }
        Ok(usable)
    }

    /// Held by commands that register worktrees or take spares. Git's own
    /// commands trip over each other when several register one at a time.
    fn lock(&self, name: &str, timeout: Duration) -> Result<Option<File>> {
        fs::make_dirs(&self.home).with_context(|| format!("Cannot create {}", self.home))?;
        let path = join(&self.home, name);
        let mut options = OpenOptions::new();
        let file = options.read(true).write(true).create(true).truncate(false);
        let file = file
            .open(&path)
            .with_context(|| format!("Cannot open {path}"))?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::Error(err)) => {
                    return Err(err).with_context(|| format!("Cannot lock {path}"));
                }
                Err(TryLockError::WouldBlock) if started.elapsed() >= timeout => return Ok(None),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    fn lock_worktrees(&self) -> Result<File> {
        self.lock("lock", Duration::from_secs(60))?
            .context("Another command is still making a worktree")
    }
}

/// A full path without links and dots, the way this program writes paths.
pub fn real_path(path: &str) -> Result<String> {
    let real = std::fs::canonicalize(path).with_context(|| format!("Cannot find {path}"))?;
    let real = from_system(real.to_str().context("The path is not text")?);
    Ok(match real.strip_prefix("//?/UNC/") {
        Some(share) => format!("//{share}"),
        None => real.trim_start_matches("//?/").to_owned(),
    })
}

/// The same for a path whose last parts may not exist.
pub fn real_or_gone(path: &str) -> Result<String> {
    match real_path(path) {
        Err(_) if !parent(path).is_empty() && !matches!(base_name(path), "." | "..") => {
            Ok(join(&real_or_gone(parent(path))?, base_name(path)))
        }
        other => other,
    }
}

// ---- Adding ----

pub struct Wish<'a> {
    /// The full path of the new folder.
    pub path: String,
    /// The branch to use, which is made if there is none.
    pub branch: Option<&'a str>,
    /// Where a new branch starts.
    pub from: Option<&'a str>,
    /// No branch at all.
    pub detach: bool,
    /// Paths that git does not track, to have in the worktree as well.
    pub include: Vec<String>,
}

pub struct Added {
    pub path: String,
    /// Empty when there is none.
    pub branch: String,
    pub commit: String,
    pub from_spare: bool,
    /// The paths that were included.
    pub included: Vec<String>,
    /// What the user should know, although the worktree can be used.
    pub warnings: Vec<String>,
}

/// What git has to be told to register the worktree.
struct Start<'a> {
    commit: String,
    /// A branch that is made for it.
    new_branch: Option<&'a str>,
    /// What to check out: a branch, or a commit.
    target: String,
    /// The branch of a server that the new one follows.
    follows: bool,
}

pub fn add(repo: &Repo, wish: &Wish) -> Result<Added> {
    let start = find_start(repo, wish)?;
    let mut include = Vec::new();
    for path in &wish.include {
        check_include(repo, path)?;
        add_include(&mut include, path);
    }
    add_listed(repo, &mut include)?;

    let lock = repo.lock_worktrees()?;
    // Another command may have made it while this one waited.
    check_free(&wish.path)?;
    let spare = spare::take(repo, &start.commit)?;
    let settings = Settings::ask(repo);
    // Asked now, because git answers while the worktree is registered.
    let source = spare.is_none().then(|| Source::ask(repo, &start.commit));
    let admin = match register(repo, wish, &start) {
        Ok(admin) => admin,
        Err(err) => {
            if let Some(spare) = spare {
                spare.give_back(repo);
            }
            return Err(err);
        }
    };
    let mut lock = Some(lock);
    let filled = (|| {
        let path = real_path(&wish.path)?;
        let settings = settings.answer();
        let place = Place::worktree(&path, &admin);
        let commit = git::read_head(&path).1;
        let commit = if commit.is_empty() {
            start.commit.clone()
        } else {
            commit
        };
        let extras = look_at_all(&repo.top, &include, &path)?;
        let used = match &spare {
            Some(spare) if spare.has_rules(&settings.rules(repo)) => {
                spare.move_to(repo, &path, &admin, &extras)?
            }
            Some(spare) => {
                spare.give_back(repo);
                None
            }
            None => None,
        };
        // Others can go on while the files are copied.
        lock.take();
        crash_point();
        let from_spare = used.is_some();
        let (is_exact, has) = match used {
            Some(used) => (used.commit == commit, used.has),
            None => {
                let source = source.unwrap_or_else(|| Source::ask(repo, &start.commit));
                let is_exact = source.copy(repo, &settings, &place)? && commit == start.commit;
                (is_exact, Vec::new())
            }
        };
        if !is_exact {
            place.write_missing(&commit)?;
        }
        crash_point();
        let missing: Vec<&Extra> = extras
            .iter()
            .filter(|extra| !has.contains(&extra.path))
            .collect();
        let mut warnings = copy_extras(&repo.top, &path, &missing)?;
        for extra in &extras {
            files::move_links(&repo.top, &path, &extra.links)?;
        }
        warnings.extend(python_warning(&extras));
        crash_point();
        // Only now does it count as a worktree like any other.
        fs::remove(&join(&admin, "locked")).context("Cannot unlock the worktree")?;
        warnings.extend(hook::run(repo, &settings, &path, &commit));
        Ok(Added {
            branch: match git::read_head(&path).0 {
                name if name == "HEAD" => String::new(),
                name => name,
            },
            path,
            commit,
            from_spare,
            included: extras.into_iter().map(|extra| extra.path).collect(),
            warnings,
        })
    })();
    drop(lock);
    if filled.is_err() {
        take_back(repo, wish, &start);
    }
    filled
}

fn find_start<'a>(repo: &Repo, wish: &Wish<'a>) -> Result<Start<'a>> {
    if wish.detach {
        if wish.branch.is_some() {
            bail!("A detached worktree has no branch. Leave one of the two out");
        }
        let commit = wish
            .from
            .map_or_else(|| repo.head(), |from| repo.resolve(from))?;
        return Ok(Start {
            target: commit.clone(),
            commit,
            new_branch: None,
            follows: false,
        });
    }
    let branch = wish.branch.unwrap_or_default();
    check_branch_name(branch)?;
    if let Some(commit) = repo.find_ref(&format!("refs/heads/{branch}")) {
        if wish.from.is_some() {
            bail!("The branch {branch} exists already, so it cannot start somewhere else");
        }
        return Ok(Start {
            commit,
            new_branch: None,
            target: branch.to_owned(),
            follows: false,
        });
    }
    let on_server = format!("origin/{branch}");
    let (commit, target, follows) = match wish.from {
        Some(from) => (repo.resolve(from)?, None, false),
        None => match repo.find_ref(&format!("refs/remotes/{on_server}")) {
            Some(commit) => (commit, Some(on_server), true),
            None => (repo.head()?, None, false),
        },
    };
    Ok(Start {
        target: target.unwrap_or_else(|| commit.clone()),
        commit,
        new_branch: Some(branch),
        follows,
    })
}

/// Lets git register the worktree, without any files in it, and returns the
/// folder where git keeps what is only about this one.
fn register(repo: &Repo, wish: &Wish, start: &Start) -> Result<String> {
    let mut args = vec![
        "worktree",
        "add",
        "--quiet",
        "--no-checkout",
        "--lock",
        "--reason",
        UNFINISHED,
    ];
    // Following a branch is written to .git/config, for which git allows only
    // one command at a time. So this is only done where it is wanted.
    match start.new_branch {
        Some(name) if start.follows => args.extend(["--track", "-b", name]),
        Some(name) => args.extend(["--no-track", "-b", name]),
        None if wish.detach => args.push("--detach"),
        None => {}
    }
    args.extend(["--", &wish.path, &start.target]);
    let mut made_branch = false;
    let mut wait = Duration::from_millis(10);
    loop {
        let Err(err) = repo.git(&args).run() else {
            break;
        };
        let text = err.to_string();
        // Another program that uses git was in the way for a moment.
        let is_passing = ["could not lock", "commondir", "Unable to create"]
            .iter()
            .any(|sign| text.contains(sign));
        // It can fail after it has made the branch.
        if let Some(name) = start.new_branch
            && !made_branch
            && !text.contains("already exists")
            && repo.find_ref(&format!("refs/heads/{name}")).as_deref() == Some(&start.commit)
        {
            made_branch = true;
            args.truncate(7);
            args.extend(["--", &wish.path, name]);
        }
        if !is_passing || wait > Duration::from_millis(1000) {
            if made_branch {
                take_back_branch(repo, start);
            }
            if text.contains("missing but already registered")
                || text.contains("missing but locked")
            {
                bail!(
                    "{0} is still registered as a worktree, but its folder is gone. Remove it first with: codelapse worktree remove \"{0}\"",
                    wish.path
                );
            }
            return Err(err);
        }
        std::thread::sleep(wait);
        wait *= 3;
    }
    let admin = admin_dir(&wish.path);
    if admin.is_err() {
        take_back(repo, wish, start);
    }
    admin
}

fn admin_dir(worktree: &str) -> Result<String> {
    let found = git::find_repository(worktree).filter(|found| found.top == worktree);
    let found = found.with_context(|| format!("{worktree} is not a worktree"))?;
    if !fs::exists(&join(&found.git_dir, "commondir")) {
        bail!("{worktree} is not a linked worktree");
    }
    Ok(found.git_dir)
}

/// After a failure, nothing of the new worktree stays.
fn take_back(repo: &Repo, wish: &Wish, start: &Start) {
    let _ = fs::remove_tree(&wish.path);
    let args = ["worktree", "remove", "--force", "--force", "--", &wish.path];
    let _ = repo.git(&args).run();
    take_back_branch(repo, start);
}

fn take_back_branch(repo: &Repo, start: &Start) {
    let Some(name) = start.new_branch else {
        return;
    };
    // Only as long as it is where it was made.
    let full = format!("refs/heads/{name}");
    let deleted = repo.git(&["update-ref", "-d", &full, &start.commit]).run();
    if deleted.is_ok() && start.follows {
        let section = format!("branch.{name}");
        let _ = repo.git(&["config", "--remove-section", &section]).run();
    }
}

/// All settings of git for this repository.
struct Settings(String);

struct AskedSettings(git::Running);

impl AskedSettings {
    fn answer(self) -> Settings {
        Settings(self.0.finish().unwrap_or_default())
    }
}

impl Settings {
    fn ask(repo: &Repo) -> AskedSettings {
        AskedSettings(repo.git(&["config", "--list", "-z"]).start())
    }

    fn all(&self) -> impl Iterator<Item = (&str, &str)> {
        let all = self.0.split('\0');
        all.map(|setting| setting.split_once('\n').unwrap_or((setting, "true")))
    }

    /// What says which files a worktree has, and how they are written. A spare
    /// made under other rules cannot be used.
    fn rules(&self, repo: &Repo) -> String {
        const NAMES: [&str; 6] = [
            "core.attributesfile",
            "core.autocrlf",
            "core.eol",
            "core.sparsecheckout",
            "core.sparsecheckoutcone",
            "core.symlinks",
        ];
        let mut hash = Sha1::new();
        for (name, value) in self.all() {
            if NAMES.contains(&name) || name.starts_with("filter.") {
                hash.update(format!("{name}={value}\0"));
            }
        }
        for file in [
            join(&repo.common, "info/attributes"),
            join(&repo.git_dir, "info/sparse-checkout"),
        ] {
            hash.update(fs::read(&file).unwrap_or_default());
            hash.update(b"\0");
        }
        hex(&hash.finalize())
    }

    /// Whether every file of a commit is in the worktree with the line endings
    /// it has in git, and git's list has the format that is known here.
    #[cfg(unix)]
    fn is_plain(&self) -> bool {
        let is_off = |value: &str| {
            let off = ["false", "no", "off", "0", ""];
            off.iter().any(|word| value.eq_ignore_ascii_case(word))
        };
        !self.0.is_empty()
            && !self.all().any(|(name, value)| match name {
                "core.sparsecheckout" => !is_off(value),
                // The files here may be older than this setting.
                "core.autocrlf" => !is_off(value) && !value.eq_ignore_ascii_case("input"),
                "core.eol" => value.eq_ignore_ascii_case("crlf"),
                "extensions.objectformat" => !value.eq_ignore_ascii_case("sha1"),
                _ => false,
            })
    }
}

// ---- Files of git ----

/// Where files are to be written, and how git is told about it.
struct Place<'a> {
    files: &'a str,
    index: String,
    git_dir: &'a str,
}

impl<'a> Place<'a> {
    fn worktree(files: &'a str, admin: &'a str) -> Place<'a> {
        Place {
            files,
            index: join(admin, "index"),
            git_dir: admin,
        }
    }

    /// Lets git write every file that is missing or not that of the commit.
    /// Files that are right already are not touched.
    fn write_missing(&self, commit: &str) -> Result<()> {
        let env = [
            ("GIT_DIR", self.git_dir),
            ("GIT_WORK_TREE", self.files),
            ("GIT_INDEX_FILE", &self.index),
        ];
        let workers = format!("checkout.workers={}", cores());
        let args = [
            "-c",
            &workers,
            "read-tree",
            "--reset",
            "-u",
            "--no-recurse-submodules",
            commit,
        ];
        git(self.files, &args)
            .only_folder()
            .env(&env)
            .run()
            .context("Git could not write the files of the worktree")?;
        Ok(())
    }
}

/// The files of the present worktree, for copying.
struct Source {
    #[cfg(unix)]
    commit: String,
    /// The hash of the commit's tree.
    #[cfg(unix)]
    tree: git::Running,
}

#[cfg(unix)]
impl Source {
    fn ask(repo: &Repo, commit: &str) -> Source {
        let tree = format!("{commit}^{{tree}}");
        Source {
            commit: commit.to_owned(),
            tree: repo.git(&["rev-parse", "--verify", &tree]).start(),
        }
    }

    /// Copies what is the same in the commit. Returns whether that was all,
    /// so that git has nothing left to do.
    fn copy(self, repo: &Repo, settings: &Settings, place: &Place) -> Result<bool> {
        let tree = self.tree.finish()?;
        if !settings.is_plain() {
            return Ok(false);
        }
        let Some(index) = index::Index::read(&join(&repo.git_dir, "index")) else {
            return Ok(false);
        };
        let answer = if index.tree().as_deref() == Some(tree.trim()) {
            Vec::new()
        } else {
            let args = [
                "diff-index",
                "--cached",
                "--raw",
                "-z",
                "--no-renames",
                &self.commit,
                "--",
            ];
            repo.git(&args).start().finish_bytes()?
        };
        let Some(differences) = index::read_differences(&answer) else {
            return Ok(false);
        };
        // These rules say how other files are written.
        if differences
            .iter()
            .any(|path| base_name(path) == ".gitattributes")
        {
            return Ok(false);
        }
        // Newer rules than the files were written with may be in this one.
        let rules = fs::stat(&join(&repo.common, "info/attributes"));
        let rules = rules.map_or(0, |stat| (stat.mtime / 1_000_000_000) as u32);
        let folder = files::tracked(&index, &differences, rules);
        let copied = files::copy(&repo.top, place.files, &[&folder])?;
        let submodules = index
            .entries
            .iter()
            .filter(|entry| entry.kind == index::EntryKind::Submodule);
        let is_all = differences.is_empty()
            && copied.tracked.len() + submodules.count() == index.entries.len();
        index
            .write(&place.index, &copied.tracked)
            .context("Cannot write the list of files for git")?;
        Ok(is_all)
    }
}

/// On NTFS, git with several workers was quicker than copying: a virus scanner
/// looks at every file that is read as well as at those that are written.
#[cfg(windows)]
impl Source {
    fn ask(_repo: &Repo, _commit: &str) -> Source {
        Source {}
    }

    fn copy(self, _repo: &Repo, _settings: &Settings, _place: &Place) -> Result<bool> {
        Ok(false)
    }
}

// ---- Files git does not track ----

fn check_include(repo: &Repo, path: &str) -> Result<()> {
    if !is_safe(path) {
        bail!("Cannot include {path:?}: it must be a path inside the worktree");
    }
    if !fs::exists(&join(&repo.top, path)) {
        bail!("Cannot include {path}: it does not exist");
    }
    if has_tracked(repo, path)? {
        bail!("Cannot include {path}: git tracks files in it, and those come from the commit");
    }
    Ok(())
}

fn has_tracked(repo: &Repo, path: &str) -> Result<bool> {
    if let Some(index) = index::Index::read(&join(&repo.git_dir, "index")) {
        let mut paths = index.entries.iter().map(|entry| index.path(entry));
        return Ok(paths.any(|tracked| is_under(tracked, path)));
    }
    let args = ["ls-files", "-z", "--", path];
    let literally = [("GIT_LITERAL_PATHSPECS", "1")];
    Ok(!repo.git(&args).env(&literally).run()?.is_empty())
}

/// Nothing is copied twice, so what is inside another one is left out.
pub fn add_include(include: &mut Vec<String>, path: &str) {
    if !include.iter().any(|other| is_under(path, other)) {
        include.retain(|other| !is_under(other, path));
        include.push(path.to_owned());
    }
}

/// Adds the ignored files that .worktreeinclude names.
fn add_listed(repo: &Repo, include: &mut Vec<String>) -> Result<()> {
    if !fs::exists(&join(&repo.top, INCLUDE_FILE)) {
        return Ok(());
    }
    let from = format!("--exclude-from={INCLUDE_FILE}");
    let args = [
        "ls-files",
        "--others",
        "--ignored",
        &from,
        "--directory",
        "-z",
    ];
    let named = repo.git(&args).run()?;
    if named.is_empty() {
        return Ok(());
    }
    // It ends with an error when none of them is ignored.
    let ignored = repo.git(&["check-ignore", "-z", "--stdin"]).input(named);
    for path in ignored.run().unwrap_or_default().split('\0') {
        let path = path.trim_end_matches('/');
        if is_safe(path) {
            add_include(include, path);
        }
    }
    Ok(())
}

pub fn look_at_all(top: &str, include: &[String], except: &str) -> Result<Vec<Extra>> {
    start_threads();
    let found = include
        .iter()
        .map(|path| files::look(top, path, except))
        .collect::<Result<Vec<_>>>()?;
    Ok(found.into_iter().flatten().collect())
}

/// Returns warnings about what could not be copied.
pub fn copy_extras(top: &str, to: &str, extras: &[&Extra]) -> Result<Vec<String>> {
    if extras.is_empty() {
        return Ok(Vec::new());
    }
    let folders: Vec<&Folder> = extras.iter().map(|extra| &extra.what).collect();
    let copied = files::copy(top, to, &folders)?;
    let failed: Vec<String> = copied
        .failed
        .iter()
        .map(|(path, reason)| format!("{path} ({reason})"))
        .collect();
    Ok(if failed.is_empty() {
        Vec::new()
    } else {
        vec![format!("Not copied: {}", crate::util::name_some(&failed))]
    })
}

pub fn python_warning(extras: &[Extra]) -> Option<String> {
    let paths: Vec<String> = extras
        .iter()
        .filter(|extra| extra.has_python)
        .map(|extra| extra.path.clone())
        .collect();
    (!paths.is_empty()).then(|| {
        format!(
            "{} holds a Python environment, which still uses the folder it was made in. Make it again in the new one.",
            paths.join(", ")
        )
    })
}

// ---- Listing and removing ----

#[derive(Default)]
pub struct Worktree {
    pub path: String,
    pub branch: String,
    pub commit: String,
    pub is_main: bool,
    pub is_current: bool,
    /// Why it is locked, which can be empty.
    pub locked: Option<String>,
    /// Its folder is gone.
    pub is_missing: bool,
}

impl Worktree {
    /// The command that made it was stopped.
    pub fn is_unfinished(&self) -> bool {
        self.locked.as_deref() == Some(UNFINISHED)
    }
}

pub fn list(repo: &Repo) -> Result<Vec<Worktree>> {
    let text = repo.git(&["worktree", "list", "--porcelain", "-z"]).run()?;
    let here = real_path(&repo.top)?;
    let mut found: Vec<Worktree> = Vec::new();
    for line in text.split('\0') {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        if word == "worktree" {
            let path = from_system(rest);
            found.push(Worktree {
                is_main: found.is_empty(),
                is_current: path == repo.top || real_path(&path).is_ok_and(|path| path == here),
                path,
                ..Worktree::default()
            });
        }
        let Some(worktree) = found.last_mut() else {
            continue;
        };
        match word {
            "HEAD" => worktree.commit = rest.to_owned(),
            "branch" => {
                worktree.branch = rest.strip_prefix("refs/heads/").unwrap_or(rest).to_owned();
            }
            "locked" => worktree.locked = Some(rest.to_owned()),
            "prunable" => worktree.is_missing = true,
            _ => {}
        }
    }
    // Git does not say this of a locked one.
    for worktree in &mut found {
        worktree.is_missing |= worktree.locked.is_some() && !fs::exists(&worktree.path);
    }
    Ok(found)
}

/// Removes a worktree, but not its branch. Without force, only if nothing is
/// lost that git or CodeLapse could not bring back.
pub fn remove(repo: &Repo, path: &str, force: bool, here: &str) -> Result<()> {
    let all = list(repo)?;
    let real = real_or_gone(path)?;
    let same = |worktree: &&Worktree| {
        worktree.path == real || real_path(&worktree.path).is_ok_and(|path| path == real)
    };
    let worktree = all
        .iter()
        .find(same)
        .with_context(|| format!("{path} is not a worktree of this repository"))?;
    if worktree.is_main {
        bail!("{path} is the main worktree, which holds the repository itself");
    }
    if let Some(reason) = worktree
        .locked
        .as_ref()
        .filter(|_| !worktree.is_unfinished())
    {
        let reason = if reason.is_empty() {
            "no reason given"
        } else {
            reason
        };
        bail!("{path} is locked ({reason}). Unlock it first with: git worktree unlock");
    }
    if real_path(here).is_ok_and(|here| is_under(&here, &real)) {
        bail!("You are inside {path}. Go to another folder first");
    }
    let inner = all
        .iter()
        .find(|other| other.path != worktree.path && is_under(&other.path, &real));
    if let Some(inner) = inner {
        bail!(
            "{} is another worktree inside this one. Remove that first",
            inner.path
        );
    }
    if worktree.is_unfinished() && !force {
        bail!(
            "{path} was never finished, or is still being made. Use --force if no other command is making it"
        );
    }
    if fs::exists(&real) {
        // Something else can be there by now, which nobody asked to delete.
        if !worktree.is_unfinished() && !is_free(&real) && !is_ours(repo, &real) {
            bail!(
                "{path} is no longer the worktree git knows: its .git file is gone or belongs to something else. Move or delete the folder yourself, and then run this again"
            );
        }
        if !force && !is_free(&real) {
            check_nothing_lost(repo, &real, worktree)?;
        }
        move_away(repo, &real, worktree)?;
        return Ok(());
    }
    unregister(repo, &worktree.path)
}

/// Whether the folder is a worktree of this repository.
fn is_ours(repo: &Repo, path: &str) -> bool {
    let admin = admin_dir(path).and_then(|admin| real_path(&admin));
    admin.is_ok_and(|admin| parent(&admin) == join(&repo.common, "worktrees"))
}

fn unregister(repo: &Repo, path: &str) -> Result<()> {
    // Twice, because one that was never finished is still locked.
    let args = ["worktree", "remove", "--force", "--force", "--", path];
    repo.git(&args).run().map(drop)
}

fn check_nothing_lost(repo: &Repo, path: &str, worktree: &Worktree) -> Result<()> {
    let admin = admin_dir(path)?;
    let args = [
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
        "--ignored=matching",
    ];
    let status = git(path, &args).only_folder().run()?;
    let changes = git::Status::parse(&status).changes.into_iter();
    let mut changed: Vec<String> = changes.map(|change| change.path).collect();
    changed.extend(hidden_changes(path, &admin)?);
    if !changed.is_empty() {
        bail!(
            "{path} has changes that are not committed: {}. Commit them, or use --force to lose them",
            crate::util::name_some(&changed)
        );
    }
    if fs::exists(&join(&admin, "modules")) {
        bail!(
            "{path} has submodules, whose commits may exist nowhere else. Use --force to lose them"
        );
    }
    if worktree.branch.is_empty() {
        let args = ["for-each-ref", "--count=1", "--contains", &worktree.commit];
        if repo.git(&args).run()?.trim().is_empty() {
            bail!(
                "{path} has commits that are in no branch. Make one with: git branch <name> {}, or use --force to lose them",
                &worktree.commit[..worktree.commit.len().min(12)]
            );
        }
    }
    let ignored = status
        .split('\0')
        .filter_map(|item| item.strip_prefix("! "));
    let mut places: Vec<String> = ignored
        .map(|item| item.trim_end_matches('/').to_owned())
        .collect();
    let location = settings::load(path, &Value::Null)
        .and_then(|found| settings::check_location(path, json::text(&found, "snapshotLocation")));
    places.extend(location);
    if places.iter().any(|place| has_snapshots(&join(path, place))) {
        bail!("{path} has CodeLapse snapshots of its own. Use --force to lose them");
    }
    Ok(())
}

/// Whether a folder is where snapshots are kept, and has any.
fn has_snapshots(folder: &str) -> bool {
    let is_empty = |entries: Vec<_>| entries.is_empty();
    match fs::list(&join(folder, "store/snapshots")) {
        Ok(entries) => !is_empty(entries),
        // The format of older versions.
        Err(_) => base_name(folder) == ".snapshots" && fs::exists(&join(folder, "index.json")),
    }
}

/// Changed files that git was told not to look at, and so does not tell of.
fn hidden_changes(path: &str, admin: &str) -> Result<Vec<String>> {
    let index = join(admin, "index");
    // A list that can be read here has no such files.
    if index::Index::read(&index).is_some() {
        return Ok(Vec::new());
    }
    let files = git(path, &["ls-files", "-v", "-z"]).only_folder().run()?;
    let hidden: Vec<&str> = files
        .split('\0')
        .filter_map(|line| line.split_once(' '))
        .filter(|(mark, file)| {
            let is_hidden = *mark == "S" || mark.starts_with(|c: char| c.is_ascii_lowercase());
            is_hidden && fs::exists(&join(path, file))
        })
        .map(|(_, file)| file)
        .collect();
    if hidden.is_empty() {
        return Ok(Vec::new());
    }
    // Asked with a list that does not have these marks.
    let copy = join(admin, &format!("codelapse-{}", random_hex::<8>()));
    let env = [("GIT_INDEX_FILE", copy.as_str())];
    let names = hidden.join("\0");
    let changed = (|| {
        let list = fs::read(&index).with_context(|| format!("Cannot read {index}"))?;
        fs::write(&copy, &list, fs::Mode::File, fs::Sync::None)
            .with_context(|| format!("Cannot write {copy}"))?;
        for mark in ["--no-assume-unchanged", "--no-skip-worktree"] {
            let args = ["update-index", mark, "-z", "--stdin"];
            let marked = git(path, &args).only_folder().env(&env);
            marked.input(names.clone()).run()?;
        }
        // This also reads files that only look different.
        let args = [
            "diff",
            "--name-only",
            "--no-ext-diff",
            "--no-textconv",
            "-z",
        ];
        git(path, &args).only_folder().env(&env).run()
    })();
    let _ = fs::remove(&copy);
    let changed: std::collections::HashSet<String> =
        changed?.split('\0').map(str::to_owned).collect();
    // Others that are missing were left out of the worktree on purpose.
    let hidden = hidden.into_iter().filter(|file| changed.contains(*file));
    Ok(hidden.map(str::to_owned).collect())
}

/// Moving a folder takes no time, however much is in it. It is deleted later,
/// by `spare::tidy`. Windows moves none that a program still uses, so then
/// nothing has happened to it.
fn move_away(repo: &Repo, path: &str, worktree: &Worktree) -> Result<()> {
    let _lock = repo.lock_worktrees()?;
    // Not with the trash yet, which others empty at any time.
    let gone = join(&repo.home, &format!("removed-{}", random_hex::<8>()));
    match fs::rename_folder(path, &gone) {
        Ok(()) => {}
        Err(fs::Error::CrossDevice) => {
            unlock_unfinished(path, worktree)?;
            fs::remove_tree(path).with_context(|| format!("Cannot delete all of {path}"))?;
            return unregister(repo, &worktree.path);
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!("Cannot remove {path}, and nothing was changed. A program may be using it")
            });
        }
    }
    crash_point();
    if let Err(err) = unregister(repo, &worktree.path) {
        // Another git can have found out that it is gone, which is as good.
        let is_known = list(repo)?.iter().any(|one| one.path == worktree.path);
        if is_known {
            let _ = fs::rename(&gone, path, fs::Sync::None);
            return Err(err);
        }
    }
    spare::throw_away(repo, &gone)
}

fn unlock_unfinished(path: &str, worktree: &Worktree) -> Result<()> {
    if worktree.is_unfinished() {
        let _ = fs::remove(&join(&admin_dir(path)?, "locked"));
    }
    Ok(())
}

/// Whether there is nothing at path that a new worktree would be in the way of.
pub fn is_free(path: &str) -> bool {
    match fs::lstat(path) {
        Err(_) => true,
        Ok(stat) => {
            stat.kind == StatKind::Dir && fs::list(path).is_ok_and(|entries| entries.is_empty())
        }
    }
}

/// Checked before anything is made. Git would say the same, but only later.
pub fn check_free(path: &str) -> Result<()> {
    if !is_full(path) || parent(path).is_empty() {
        bail!("{path} cannot be a worktree");
    }
    if !is_free(path) {
        bail!("{path} exists already and is not empty");
    }
    Ok(())
}

impl Spare {
    fn place<'a>(files: &'a str, index: &str, repo: &'a Repo) -> Place<'a> {
        Place {
            files,
            index: index.to_owned(),
            git_dir: &repo.git_dir,
        }
    }
}
