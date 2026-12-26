//! Worktrees made in advance. A spare is a folder with all files and the list
//! git needs for them, but git does not know of it. To use one, git registers
//! an empty worktree, and the folder takes its place. That is a rename, so it
//! takes as long for ten files as for a million.
//!
//! In .git/codelapse:
//!
//! ```text
//! settings.json        how many to keep, and what to include
//! problem              why the last one could not be made
//! lock, prepare.lock   see Repo::lock and prepare
//! spares/<id>/files    the folder
//! spares/<id>/index    git's list
//! spares/<id>/info.json
//! building-<id>        one that is being made
//! taken-<id>           one that is being used
//! removed-<id>         a worktree that git is being told to forget
//! trash/<id>           what is to be deleted
//! ```
//!
//! What else is there after a crash is deleted by the next `tidy`.

use super::files::Extra;
use super::{Place, Repo, Source, copy_extras, look_at_all};
use crate::fs::{self, Mode, Sync};
use crate::path::{join, parent};
use crate::util::{crash_point, random_hex, warn};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Each takes as much room as the worktree itself.
pub const MOST: usize = 20;

#[derive(Serialize, Deserialize, Clone)]
pub struct Settings {
    pub count: usize,
    pub include: Vec<String>,
    /// The worktree they are copied from.
    pub source: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Info {
    commit: String,
    /// See Settings::rules.
    #[serde(default)]
    rules: String,
    include: Vec<Included>,
}

#[derive(Serialize, Deserialize)]
struct Included {
    path: String,
    print: String,
}

pub struct Spare {
    dir: String,
    info: Info,
}

/// What a new worktree got from a spare.
pub struct Used {
    pub commit: String,
    /// The included paths that are as they should be.
    pub has: Vec<String>,
}

fn spares(repo: &Repo) -> String {
    join(&repo.home, "spares")
}

fn names(dir: &str) -> Vec<String> {
    let entries = fs::list(dir).unwrap_or_default();
    let names = entries.into_iter().filter_map(|entry| entry.name.ok());
    names.map(String::from).collect()
}

fn read_json<T: for<'a> Deserialize<'a>>(path: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_json(path: &str, value: &impl Serialize) -> Result<()> {
    let text = serde_json::to_vec(value)?;
    fs::write_soon(path, &text, parent(path), Mode::File)
        .with_context(|| format!("Cannot write {path}"))
}

pub fn settings(repo: &Repo) -> Option<Settings> {
    read_json(&join(&repo.home, "settings.json"))
}

/// How many are ready.
pub fn count(repo: &Repo) -> usize {
    names(&spares(repo)).len()
}

/// Why there are fewer than there should be.
pub fn problem(repo: &Repo) -> String {
    fs::read_text(&join(&repo.home, "problem"))
}

/// A place that nothing uses, for something that is to be deleted.
fn trash_place(repo: &Repo) -> Result<String> {
    let trash = join(&repo.home, "trash");
    fs::make_dirs(&trash).with_context(|| format!("Cannot create {trash}"))?;
    Ok(join(&trash, &random_hex::<8>()))
}

/// Moves a folder. One that nobody may write to cannot be moved to another
/// place either, so that is changed.
pub fn rename_folder(from: &str, to: &str) -> fs::Result<()> {
    match fs::rename(from, to, Sync::None) {
        Err(fs::Error::Denied) if cfg!(unix) => {
            let found = fs::lstat(from)?;
            if !found.is_dir() || found.mode & 0o200 != 0 {
                return Err(fs::Error::Denied);
            }
            fs::set_mode(from, found.mode | 0o700)?;
            fs::rename(from, to, Sync::None).inspect_err(|_| {
                let _ = fs::set_mode(from, found.mode);
            })
        }
        other => other,
    }
}

pub fn throw_away(repo: &Repo, path: &str) -> Result<()> {
    if fs::exists(path) {
        let trash = trash_place(repo)?;
        rename_folder(path, &trash).with_context(|| format!("Cannot move {path}"))?;
    }
    Ok(())
}

// ---- Using one ----

/// Whether two commits have other rules for how files are written. Git writes
/// only the files that differ, so the others would keep the old line endings.
fn other_rules(repo: &Repo, a: &str, b: &str) -> bool {
    let args = [
        "diff-tree",
        "-r",
        "--name-only",
        "--no-renames",
        "-z",
        a,
        b,
        "--",
        ":(top,glob)**/.gitattributes",
    ];
    // Without an answer, the old commit may be gone.
    !repo.git(&args).run().is_ok_and(|answer| answer.is_empty())
}

/// Takes a spare, best one of the same commit. The caller holds the lock.
pub fn take(repo: &Repo, commit: &str) -> Result<Option<Spare>> {
    let dir = spares(repo);
    let mut found: Vec<(bool, String, Info)> = names(&dir)
        .into_iter()
        .filter_map(|name| {
            let info: Info = read_json(&join(&dir, &format!("{name}/info.json")))?;
            Some((info.commit != commit, name, info))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut unfit = String::new();
    for (is_other, name, info) in found {
        if is_other && (info.commit == unfit || other_rules(repo, &info.commit, commit)) {
            unfit = info.commit;
            continue;
        }
        let taken = join(&repo.home, &format!("taken-{name}"));
        // On Windows it can be in use, for example by a virus scanner.
        if fs::rename(&join(&dir, &name), &taken, Sync::None).is_ok() {
            crash_point();
            return Ok(Some(Spare { dir: taken, info }));
        }
    }
    Ok(None)
}

impl Spare {
    /// Whether its files were written the way they would be now.
    pub fn has_rules(&self, rules: &str) -> bool {
        self.info.rules == rules
    }

    pub fn give_back(&self, repo: &Repo) {
        if let Some((_, name)) = self.dir.rsplit_once("taken-") {
            let _ = fs::rename(&self.dir, &join(&spares(repo), name), Sync::None);
        }
    }

    /// Puts the files where git has registered an empty worktree. Without a
    /// result nothing has changed there, and it is to be filled in another way.
    pub fn move_to(
        &self,
        repo: &Repo,
        path: &str,
        admin: &str,
        extras: &[Extra],
    ) -> Result<Option<Used>> {
        let files = join(&self.dir, "files");
        let mut has = Vec::new();
        for included in &self.info.include {
            // It is only right if nothing was installed or built since.
            let is_same =
                |extra: &&Extra| extra.path == included.path && extra.print == included.print;
            if extras.iter().any(|extra| is_same(&extra)) {
                has.push(included.path.clone());
            } else {
                throw_away(repo, &join(&files, &included.path))?;
            }
        }
        // Git trusts a list only for files that are older than it.
        let index = join(&self.dir, "index");
        fs::touch(&index).context("Cannot use the spare worktree")?;
        if !swap(&files, path)? {
            self.give_back(repo);
            return Ok(None);
        }
        crash_point();
        fs::rename(&index, &join(admin, "index"), Sync::None)
            .context("Cannot move the list of files")?;
        let _ = fs::remove_tree(&self.dir);
        Ok(Some(Used {
            commit: self.info.commit.clone(),
            has,
        }))
    }
}

/// Puts a folder in the place of one that holds only a .git file, and gives it
/// that file.
fn swap(files: &str, path: &str) -> Result<bool> {
    let (link, moved) = (join(path, ".git"), join(files, ".git"));
    // The user may have made the folder, and let nobody else look into it.
    let mode = fs::lstat(path).map(|stat| stat.mode);
    mode.and_then(|mode| fs::set_mode(files, mode))
        .with_context(|| format!("Cannot look at {path}"))?;
    match fs::rename(&link, &moved, Sync::None) {
        Err(fs::Error::CrossDevice) => return Ok(false),
        other => other.context("Cannot move .git")?,
    }
    crash_point();
    if fs::remove_dir(path).is_ok() {
        if fs::rename(files, path, Sync::None).is_ok() {
            return Ok(true);
        }
        fs::mkdir(path).with_context(|| format!("Cannot create {path}"))?;
    }
    // A program uses one of the two folders, so what is in it is moved.
    for name in names(files) {
        fs::rename(&join(files, &name), &join(path, &name), Sync::None)
            .with_context(|| format!("Cannot move {name} to {path}"))?;
    }
    if !fs::list(files).is_ok_and(|left| left.is_empty()) {
        bail!("Cannot move everything to {path}");
    }
    Ok(true)
}

// ---- Making them ----

/// Keeps this many ready from now on. With 0 there are none any more.
pub fn prepare(repo: &Repo, count: usize, include: Vec<String>) -> Result<usize> {
    if count > MOST {
        bail!("At most {MOST} spare worktrees can be kept ready");
    }
    let mut wanted = Vec::new();
    for path in &include {
        super::check_include(repo, path)?;
        super::add_include(&mut wanted, path);
    }
    let include = wanted;
    let _lock = repo
        .lock("prepare.lock", Duration::from_secs(600))?
        .context("Another command is still preparing worktrees")?;
    let path = join(&repo.home, "settings.json");
    if count == 0 {
        let _ = fs::remove(&path);
    } else {
        let source = repo.top.clone();
        write_json(
            &path,
            &Settings {
                count,
                include,
                source,
            },
        )?;
    }
    work(repo)
}

/// Deletes what is left of old worktrees, and makes the spares that are
/// missing. Returns how many are ready.
pub fn tidy(repo: &Repo) -> Result<usize> {
    // Whoever has the lock does all there is to do, and looks again at the end.
    match repo.lock("prepare.lock", Duration::ZERO)? {
        Some(_lock) => work(repo),
        None => Ok(count(repo)),
    }
}

fn work(repo: &Repo) -> Result<usize> {
    let result = loop {
        let result = clean(repo).and_then(|()| fill_up(repo));
        // Something can have been used or removed while this was at work.
        let wanted = settings(repo).map_or(0, |settings| settings.count);
        let is_done = names(&join(&repo.home, "trash")).is_empty() && count(repo) >= wanted;
        if result.is_err() || is_done {
            break result;
        }
    };
    let problem = join(&repo.home, "problem");
    match &result {
        Ok(()) => {
            let _ = fs::remove(&problem);
        }
        Err(err) => {
            let text = format!("{err:#}");
            let _ = fs::write_soon(&problem, text.as_bytes(), &repo.home, Mode::File);
        }
    }
    result.map(|()| count(repo))
}

fn clean(repo: &Repo) -> Result<()> {
    {
        // Nobody is using a spare while this has the lock.
        let _lock = repo.lock_worktrees()?;
        for name in names(&repo.home) {
            let is_left = |start: &&str| name.starts_with(start);
            if ["taken-", "building-", "removed-", "t-"]
                .iter()
                .any(is_left)
            {
                throw_away(repo, &join(&repo.home, &name))?;
            }
        }
        let wanted = settings(repo).map_or(0, |settings| settings.count);
        for name in names(&spares(repo)).iter().skip(wanted) {
            throw_away(repo, &join(&spares(repo), name))?;
        }
    }
    let trash = join(&repo.home, "trash");
    for name in names(&trash) {
        let path = join(&trash, &name);
        fs::remove_tree(&path).with_context(|| format!("Cannot delete {path}"))?;
    }
    Ok(())
}

fn fill_up(repo: &Repo) -> Result<()> {
    let Some(settings) = settings(repo) else {
        return Ok(());
    };
    let source = Repo::find(&settings.source)
        .ok()
        .filter(|source| source.common == repo.common)
        .with_context(|| {
            format!(
                "The worktree {} is gone. Prepare spares from another one",
                settings.source
            )
        })?;
    // What was installed or committed since shows here.
    let commit = source.head()?;
    let extras = extras_of(&source, &settings)?;
    let rules = super::Settings::ask(&source).answer().rules(&source);
    for name in names(&spares(repo)) {
        let dir = join(&spares(repo), &name);
        let info: Option<Info> = read_json(&join(&dir, "info.json"));
        let is_fresh = info.is_some_and(|info| {
            info.commit == commit
                && info.rules == rules
                && info.include.len() == extras.len()
                && extras.iter().all(|extra| {
                    let same = |had: &Included| had.path == extra.path && had.print == extra.print;
                    info.include.iter().any(same)
                })
        });
        if !is_fresh {
            // The old one can be used until the new one is ready.
            build(repo, &source, &commit, &settings)?;
            let _lock = repo.lock_worktrees()?;
            throw_away(repo, &dir)?;
        }
    }
    while count(repo) < settings.count {
        build(repo, &source, &commit, &settings)?;
    }
    Ok(())
}

fn extras_of(source: &Repo, settings: &Settings) -> Result<Vec<Extra>> {
    let mut include = source.usable(settings.include.clone())?;
    super::add_listed(source, &mut include)?;
    look_at_all(source, &include, "")
}

fn build(repo: &Repo, source: &Repo, commit: &str, settings: &Settings) -> Result<()> {
    let name = random_hex::<8>();
    let dir = join(&repo.home, &format!("building-{name}"));
    let files = join(&dir, "files");
    let made = (|| {
        fs::make_dirs(&files).with_context(|| format!("Cannot create {files}"))?;
        let place: Place = Spare::place(&files, &join(&dir, "index"), source);
        let git_settings = super::Settings::ask(source).answer();
        if !Source::ask(source, commit).copy(source, &git_settings, &place)? {
            place.write_missing(commit)?;
        }
        crash_point();
        let extras = extras_of(source, settings)?;
        let problems = copy_extras(source, &files, &extras.iter().collect::<Vec<_>>())?;
        if let Some(problem) = problems.first() {
            bail!("{problem}");
        }
        let include = extras.into_iter().map(|extra| Included {
            path: extra.path,
            print: extra.print,
        });
        let info = Info {
            commit: commit.to_owned(),
            rules: git_settings.rules(source),
            include: include.collect(),
        };
        write_json(&join(&dir, "info.json"), &info)?;
        fs::make_dirs(&spares(repo)).context("Cannot create the folder for spares")?;
        // It can be used long after a power cut, when nobody would think that
        // files are empty because they never reached the drive.
        let _ = fs::sync_all(&repo.home);
        crash_point();
        fs::rename(&dir, &join(&spares(repo), &name), Sync::None)
            .context("Cannot finish the spare worktree")
    })();
    if made.is_err() {
        let _ = fs::remove_tree(&dir);
    }
    made
}

/// Starts a program that does `tidy`, and does not wait for it.
pub fn tidy_later(repo: &Repo) {
    let has_work = settings(repo).is_some() || !names(&join(&repo.home, "trash")).is_empty();
    if !has_work || std::env::var_os("CODELAPSE_NO_BACKGROUND").is_some() {
        return;
    }
    // Windows removes no folder that a program was started in. From the .git
    // folder, the main worktree is found, unless there is none.
    let same = Repo::find(&repo.common).is_ok_and(|found| found.common == repo.common);
    let folder = if same { &repo.common } else { &repo.top };
    let started = std::env::current_exe().and_then(|program| {
        let mut command = Command::new(program);
        command
            .args(["worktree", "tidy", "--silent"])
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        fs::detach(&mut command);
        command.spawn()
    });
    match started {
        // This program may go on for long, and then has to take note of the end.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(err) => warn(format!(
            "Warning: the next spare worktree was not started: {err}"
        )),
    }
}
