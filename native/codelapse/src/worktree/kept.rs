//! Removed worktrees that can come back. The folder is moved aside whole, which
//! is one step, and later made small: what git or a tool gives back is deleted.
//!
//! In .git/codelapse:
//!
//! ```text
//! kept/<id>/info.json  what it was, see Info
//! kept/<id>/files      the folder
//! kept/<id>/admin      what git knew only about this worktree
//! ```
//!
//! A worktree on another drive than .git goes to `.codelapse-removed/<id>/files`
//! next to where it was, as only a move on the same drive is one step. The commit is
//! kept from git's cleanup by `refs/codelapse/removed/<id>`.
//!
//! Whoever changes something here has the lock of the worktrees. After a crash,
//! `recover` goes on with what `keep` began, and `restore` with what it began itself.

use super::{Repo, Start, Wish, Worktree, admin_dir, list, real_or_gone};
use crate::aside::{
    OUTSIDE, delete_folder, delete_rest, make_outside, make_private, names, remove_outside, until,
};
use crate::at_risk::{self, Found, Look};
use crate::fs::{self, Mode, Sync};
use crate::git::{Git, git};
use crate::packages;
use crate::path::{base_name, is_full, is_safe, join, parent};
use crate::util::{crash_point, now_ms, random_hex, warn};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{Duration, UNIX_EPOCH};

/// What is not taken over from the old worktree: the new one has its own.
const OWN: [&str; 4] = ["HEAD", "commondir", "gitdir", "locked"];

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Info {
    #[serde(skip)]
    pub id: String,
    pub path: String,
    pub branch: String,
    pub commit: String,
    /// In ms.
    pub removed_at: i64,
    /// Where the files are, if not next to this.
    outside: String,
    /// The name of its folder in .git/worktrees.
    admin: String,
    /// Git has forgotten the worktree.
    done: bool,
    /// Git could not say what is in the commit, so nothing is deleted.
    whole: bool,
    /// What comes back anyway was deleted.
    small: bool,
    /// Tracked files that the user had deleted.
    deleted: Vec<String>,
    /// Folders that a tool makes again.
    pub again: Vec<String>,
    /// Those of which something was deleted, or was about to be. A folder that is there
    /// need not be complete: files in it that somebody edited are kept.
    incomplete: Vec<String>,
    /// Packages in those that are complete, as somebody made them.
    own: Vec<String>,
    /// The first files that exist only here, and how many there are.
    pub at_risk: Vec<String>,
    pub at_risk_count: usize,
    pub at_risk_bytes: u64,
    pub port: Option<u16>,
    /// When its files were complete, in nanoseconds.
    filled: i64,
    /// It is on its way back to this path.
    returning: String,
}

impl Info {
    pub fn until(&self) -> i64 {
        until(self.removed_at)
    }

    pub fn is_returning(&self) -> bool {
        !self.returning.is_empty()
    }
}

fn all_kept(repo: &Repo) -> String {
    join(&repo.home, "kept")
}

fn dir_of(repo: &Repo, id: &str) -> String {
    join(&all_kept(repo), id)
}

fn files_of(repo: &Repo, info: &Info) -> String {
    let dir = match info.outside.is_empty() {
        true => dir_of(repo, &info.id),
        false => info.outside.clone(),
    };
    join(&dir, "files")
}

fn ref_of(id: &str) -> String {
    format!("refs/codelapse/removed/{id}")
}

fn save(repo: &Repo, info: &Info) -> Result<()> {
    let dir = dir_of(repo, &info.id);
    let text = serde_json::to_vec(info)?;
    fs::write_safely(&join(&dir, "info.json"), &text, &dir, Mode::Exact(0o600))
        .with_context(|| format!("Cannot write in {dir}"))
}

/// Everything in the folder, also what is not finished.
fn read_all(repo: &Repo) -> Vec<Info> {
    let names = names(&all_kept(repo)).into_iter();
    let read = |id: String| {
        let data = fs::read(&join(&dir_of(repo, &id), "info.json")).ok()?;
        let info: Info = serde_json::from_slice(&data).ok()?;
        let is_ours = info.outside.is_empty()
            || is_full(&info.outside)
                && base_name(&info.outside) == id
                && base_name(parent(&info.outside)) == OUTSIDE;
        is_ours.then_some(Info { id, ..info })
    };
    let mut all: Vec<Info> = names.filter_map(read).collect();
    all.sort_by_key(|info| std::cmp::Reverse(info.removed_at));
    all
}

/// The removed worktrees that can come back, the newest first.
pub fn all(repo: &Repo) -> Vec<Info> {
    let mut all = read_all(repo);
    all.retain(|info| info.done);
    all
}

/// Whether `tidy` has something to do here.
pub fn has_work(repo: &Repo) -> bool {
    read_all(repo).iter().any(|info| {
        !info.done || info.returning.is_empty() && (!info.small && !info.whole || is_over(info))
    })
}

fn is_over(info: &Info) -> bool {
    info.done && info.returning.is_empty() && info.until() < now_ms()
}

/// Whether a worktree that is not finished is one that comes back. Its files must
/// not be taken for those of one that is being made.
pub fn is_returning(repo: &Repo, path: &str) -> bool {
    read_all(repo).iter().any(|info| info.returning == path)
}

// ---- Keeping one ----

/// What is known about a worktree when it is removed.
pub struct Leaving {
    pub found: Found,
    /// Files that are changed or new, as git names them.
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    pub whole: bool,
    pub port: Option<u16>,
    pub filled: i64,
}

/// So many files are named.
const NAMED: usize = 20;

/// Moves the worktree aside and lets git forget it. The caller has the lock.
pub fn keep(repo: &Repo, path: &str, worktree: &Worktree, leaving: Leaving) -> Result<Info> {
    let admin = admin_dir(path)?;
    let mut at_risk = leaving.changed;
    at_risk.extend(leaving.found.at_risk);
    let mut info = Info {
        id: random_hex::<8>(),
        path: path.to_owned(),
        branch: worktree.branch.clone(),
        commit: worktree.commit.clone(),
        removed_at: now_ms(),
        admin: base_name(&admin).to_owned(),
        whole: leaving.whole,
        deleted: leaving.deleted,
        again: leaving.found.again,
        at_risk_count: at_risk.len(),
        at_risk_bytes: leaving.found.at_risk_bytes,
        port: leaving.port,
        filled: leaving.filled,
        ..Info::default()
    };
    at_risk.truncate(NAMED);
    info.at_risk = at_risk;
    let moved = (|| {
        make_private(&all_kept(repo))?;
        make_private(&dir_of(repo, &info.id))?;
        save(repo, &info)?;
        crash_point();
        copy_admin(&admin, &join(&dir_of(repo, &info.id), "admin"))?;
        keep_commit(repo, path, &admin, &info)?;
        crash_point();
        match fs::rename_folder(path, &files_of(repo, &info)) {
            Err(fs::Error::CrossDevice) => {
                info.outside = make_outside(parent(path), &info.id)?;
                save(repo, &info)?;
                crash_point();
                fs::rename_folder(path, &files_of(repo, &info))
            }
            other => other,
        }
        .with_context(|| {
            format!("Cannot remove {path}, and nothing was changed. A program may be using it")
        })
    })();
    if let Err(err) = moved {
        discard(repo, &info);
        return Err(err);
    }
    crash_point();
    if let Err(err) = finish(repo, &mut info) {
        // It is still a worktree for git, so it is put back.
        if fs::rename(&files_of(repo, &info), path, Sync::None).is_ok() {
            discard(repo, &info);
        }
        return Err(err);
    }
    Ok(info)
}

/// Copies what git keeps about this worktree alone, such as its list of files. The
/// commits of submodules can be large, and are moved instead, by `finish`.
fn copy_admin(from: &str, to: &str) -> Result<()> {
    fs::mkdir(to).with_context(|| format!("Cannot create {to}"))?;
    let is_top = base_name(to) == "admin";
    for entry in fs::list(from).with_context(|| format!("Cannot read {from}"))? {
        let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
            continue;
        };
        let (from, to) = (join(from, &name), join(to, &name));
        let is_own = name == "modules" || name.starts_with("codelapse") || OWN.contains(&&*name);
        if is_top && (is_own || fs::is_temporary(&name)) || name.ends_with(".lock") {
            continue;
        }
        if stat.is_dir() {
            copy_admin(&from, &to)?;
        } else if stat.is_file() {
            let data = fs::read(&from).with_context(|| format!("Cannot read {from}"))?;
            fs::write(&to, &data, Mode::File, Sync::None)
                .with_context(|| format!("Cannot write {to}"))?;
            // Git reads a file again if it is as new as the list.
            let time = UNIX_EPOCH + Duration::from_nanos(stat.mtime.max(0) as u64);
            let file = std::fs::OpenOptions::new().write(true).open(&to);
            file.and_then(|file| file.set_modified(time))
                .with_context(|| format!("Cannot write {to}"))?;
        }
    }
    Ok(())
}

/// Git deletes what nothing refers to after a while. What was staged is in no commit
/// yet, so it gets one.
fn keep_commit(repo: &Repo, path: &str, admin: &str, info: &Info) -> Result<()> {
    let run = |args: &[&str]| git(path, args).only_folder().run();
    let staged = || -> Result<String> {
        let head = run(&["rev-parse", "--verify", "HEAD^{tree}"])?;
        let index = join(admin, "index");
        if !fs::exists(&index) {
            bail!("no list of files");
        }
        let tree = run(&["write-tree"])?;
        if tree == head {
            bail!("nothing is staged");
        }
        let args = [
            "-c",
            "user.name=CodeLapse",
            "-c",
            "user.email=codelapse@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            tree.trim(),
            "-p",
            &info.commit,
            "-m",
            "Staged in a removed worktree",
        ];
        run(&args)
    };
    // With conflicts there is no tree. The files themselves are kept anyway.
    let commit = staged().unwrap_or_else(|_| info.commit.clone());
    let args = ["update-ref", &ref_of(&info.id), commit.trim()];
    repo.git(&args).run().map(drop)
}

/// The files are moved. What is left is what git still has to be told.
fn finish(repo: &Repo, info: &mut Info) -> Result<()> {
    let modules = join(&repo.common, &format!("worktrees/{}/modules", info.admin));
    let is_known = |repo: &Repo| -> Result<bool> {
        let all = list(repo)?;
        Ok(all
            .iter()
            .any(|one| one.path == info.path && !fs::exists(&one.path)))
    };
    if is_known(repo)? {
        if fs::exists(&modules) {
            let to = join(&dir_of(repo, &info.id), "admin/modules");
            fs::rename_folder(&modules, &to).with_context(|| format!("Cannot move {modules}"))?;
            crash_point();
        }
        // Another git can have found out that it is gone, which is as good.
        if let Err(err) = super::unregister(repo, &info.path)
            && is_known(repo)?
        {
            let from = join(&dir_of(repo, &info.id), "admin/modules");
            let _ = fs::rename_folder(&from, &modules);
            return Err(err);
        }
    }
    crash_point();
    info.done = true;
    save(repo, info)
}

/// Deletes one for good.
fn discard(repo: &Repo, info: &Info) {
    let _ = repo.git(&["update-ref", "-d", &ref_of(&info.id)]).run();
    if !info.outside.is_empty()
        && let Err(err) = remove_outside(&info.outside)
    {
        warn(format!(
            "Warning: {} is not all deleted: {err}",
            info.outside
        ));
        return;
    }
    if let Err(err) = super::spare::throw_away(repo, &dir_of(repo, &info.id)) {
        warn(format!("Warning: {err:#}"));
    }
}

/// Goes on where a command was stopped. The caller has the lock.
pub fn recover(repo: &Repo) -> Result<()> {
    for id in names(&all_kept(repo)) {
        // It was stopped before it had written anything down.
        if !fs::exists(&join(&dir_of(repo, &id), "info.json")) {
            super::spare::throw_away(repo, &dir_of(repo, &id))?;
        }
    }
    for mut info in read_all(repo).into_iter().filter(|info| !info.done) {
        if fs::exists(&files_of(repo, &info)) {
            finish(repo, &mut info)?;
        } else {
            // The worktree is where it was.
            discard(repo, &info);
        }
    }
    let comes_back = |info: &Info| !info.returning.is_empty();
    for mut info in read_all(repo).into_iter().filter(comes_back) {
        if is_back(repo, &info)? {
            // Only this was left to do.
            discard(repo, &info);
        } else if !is_begun(repo, &info.returning)? {
            info.returning.clear();
            save(repo, &info)?;
        }
    }
    Ok(())
}

/// Whether a worktree is back with everything, and only the note about it is left.
fn is_back(repo: &Repo, info: &Info) -> Result<bool> {
    Ok(info.is_returning()
        && !fs::exists(&files_of(repo, info))
        && !is_begun(repo, &info.returning)?)
}

/// The same for commands that only look, which take no lock unless a crash left
/// something.
pub fn recover_if_needed(repo: &Repo) -> Result<()> {
    let needs = |info: &Info| !info.done || is_back(repo, info).unwrap_or(false);
    if !read_all(repo).iter().any(needs) {
        return Ok(());
    }
    let _lock = repo.lock_worktrees()?;
    recover(repo)
}

/// Deletes those that nobody wanted back. The caller has the lock.
pub fn expire(repo: &Repo) {
    for info in read_all(repo).iter().filter(|info| is_over(info)) {
        discard(repo, info);
    }
}

// ---- Making them small ----

/// What the commit gives back, and what is changed.
pub struct Tracked {
    pub known: HashSet<String>,
    pub changed: HashSet<String>,
}

/// Compares a folder with its list of files and the commit.
///
/// A filter can leave out part of a file when it is committed, as some do with the
/// output of notebooks, or keep it on a server, as Git LFS does. So the commit alone
/// does not bring those files back.
pub fn tracked(repo: &Repo, folder: &str, index: &str, commit: &str) -> Result<Tracked> {
    let env = [
        ("GIT_DIR", repo.common.as_str()),
        ("GIT_WORK_TREE", folder),
        ("GIT_INDEX_FILE", index),
    ];
    let ask = |args: &[&str]| -> Result<Vec<String>> {
        let args = [
            &["-c", "core.fsmonitor=false", "-c", "core.bare=false"],
            args,
        ]
        .concat();
        let answer = git(folder, &args).only_folder().env(&env).run()?;
        let names = answer.split('\0').filter(|name| !name.is_empty());
        Ok(names.map(str::to_owned).collect())
    };
    let mut changed: HashSet<String> = ask(&[
        "diff-files",
        "--name-only",
        "--ignore-submodules=none",
        "-z",
    ])?
    .into_iter()
    .collect();
    changed.extend(ask(&[
        "diff-index",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        commit,
        "--",
    ])?);
    let mut known = HashSet::new();
    for line in ask(&["ls-files", "-v", "-z"])? {
        let (mark, path) = line.split_once(' ').unwrap_or_default();
        // The other marks are for conflicts, and for files git does not look at.
        if mark == "H" && !changed.contains(path) {
            known.insert(path.to_owned());
        } else {
            changed.insert(path.to_owned());
        }
    }
    for (path, _) in filtered(repo, folder, &env, known.iter())? {
        known.remove(&path);
        changed.insert(path);
    }
    Ok(Tracked { known, changed })
}

/// Tracked files that git takes for unchanged, although the commit does not have all that
/// is in them. Git LFS is not one of these: it has the content here or on its server.
pub fn unlike_commit(repo: &Repo, folder: &str) -> Result<Vec<String>> {
    // Git LFS has a check of its own, and is often set up where nothing uses it.
    if !has_filters(repo, |name| name != "lfs") {
        return Ok(Vec::new());
    }
    let answer = git(folder, &["ls-files", "-z"]).only_folder().run()?;
    let paths: Vec<String> = super::names_in(&answer);
    let mut unlike = Vec::new();
    for (path, filter) in filtered(repo, folder, &[], paths.iter())? {
        if filter == "lfs" {
            continue;
        }
        let what = format!(":{path}");
        let args = ["cat-file", "--filters", &what];
        let written = git(folder, &args).only_folder().start().finish_bytes();
        let there = fs::read(&join(folder, &path));
        if !matches!((written, there), (Ok(written), Ok(there)) if written == there) {
            unlike.push(path);
        }
    }
    Ok(unlike)
}

fn has_filters(repo: &Repo, counts: impl Fn(&str) -> bool) -> bool {
    let settings = super::Settings::ask(repo).answer();
    let mut filters = settings
        .all()
        .filter_map(|(key, _)| key.strip_prefix("filter.")?.rsplit_once('.'));
    filters.any(|(name, _)| counts(name))
}

/// The files that go through a program when they are committed, and what it is called.
fn filtered<'a>(
    repo: &Repo,
    folder: &str,
    env: &[(&str, &str)],
    paths: impl Iterator<Item = &'a String>,
) -> Result<Vec<(String, String)>> {
    if !has_filters(repo, |_| true) {
        return Ok(Vec::new());
    }
    let mut names = String::new();
    for path in paths {
        names.push_str(path);
        names.push('\0');
    }
    let args = ["check-attr", "-z", "--stdin", "filter"];
    let ask: Git = git(folder, &args).only_folder().env(env).input(names);
    let answer = ask.run()?;
    let words: Vec<&str> = answer.split('\0').collect();
    let groups = words.chunks_exact(3);
    let used = groups.filter(|group| !["unspecified", "unset"].contains(&group[2]));
    Ok(used
        .map(|group| (group[0].to_owned(), group[2].to_owned()))
        .collect())
}

/// Deletes what comes back anyway. It is worked out here and not before the move, as
/// nobody finds the folder by its old path any more.
pub fn shrink(repo: &Repo) -> Result<()> {
    let is_large = |info: &Info| info.done && !info.small && !info.whole;
    for info in read_all(repo).into_iter().filter(is_large) {
        if !info.returning.is_empty() {
            continue;
        }
        let folder = files_of(repo, &info);
        let index = join(&dir_of(repo, &info.id), "admin/index");
        let found = tracked(repo, &folder, &index, &info.commit).map(|tracked| {
            let look = Look {
                top: &folder,
                known: tracked.known,
                changed: tracked.changed,
                filled: info.filled,
                main: Some(&repo.top),
                ..Look::default()
            };
            let found = at_risk::look(&look, &[String::new()]);
            (found.incomplete(&look), found)
        });
        let _lock = repo.lock_worktrees()?;
        // Somebody can have asked for it meanwhile.
        let now = read_all(repo).into_iter().find(|now| now.id == info.id);
        let Some(mut now) = now.filter(|now| now.returning.is_empty()) else {
            continue;
        };
        match found {
            Err(_) => now.whole = true,
            Ok((incomplete, found)) => {
                now.again = found.again;
                now.own = found.own;
                for (path, bytes) in found.edited {
                    now.at_risk_count += 1;
                    now.at_risk_bytes += bytes;
                    now.at_risk.push(path);
                }
                now.at_risk.truncate(NAMED);
                // Said before the first one goes, as this can be stopped.
                now.incomplete = incomplete;
                save(repo, &now)?;
                crash_point();
                if !now.outside.is_empty() {
                    delete_rest(&now.outside)
                        .with_context(|| format!("Cannot delete in {}", now.outside))?;
                }
                for path in found.spare {
                    let full = join(&folder, &path);
                    if fs::lstat(&full).is_ok_and(|stat| stat.is_dir()) {
                        if now.outside.is_empty() {
                            // This takes no time, and it is deleted without the lock.
                            super::spare::throw_away(repo, &full)?;
                        } else {
                            delete_folder(&now.outside, &full)
                                .with_context(|| format!("Cannot delete {full}"))?;
                        }
                    } else {
                        match fs::remove(&full) {
                            Ok(()) | Err(fs::Error::NotFound) => {}
                            Err(err) => {
                                return Err(err).with_context(|| format!("Cannot delete {full}"));
                            }
                        }
                    }
                    crash_point();
                }
                now.small = true;
            }
        }
        save(repo, &now)?;
    }
    Ok(())
}

// ---- Bringing one back ----

fn is_begun(repo: &Repo, path: &str) -> Result<bool> {
    let mut all = list(repo)?.into_iter();
    Ok(all.any(|one| one.path == path && one.is_unfinished()))
}

pub struct Restored {
    pub path: String,
    pub branch: String,
    pub commit: String,
    /// What was not kept and has to be made again.
    pub missing: Vec<String>,
    /// Those of them that are there, with files that somebody edited.
    pub partly: Vec<String>,
    pub port: Option<u16>,
    pub warnings: Vec<String>,
}

/// The one the user means, by its path, folder name, branch or id. Without a name it
/// is the last one that was removed.
fn find(repo: &Repo, typed: &str, full: &str) -> Result<Info> {
    let all = all(repo);
    if all.is_empty() {
        bail!(
            "No removed worktree is kept. If all of it was in its branch, make it again with: codelapse worktree add"
        );
    }
    if typed.is_empty() {
        return Ok(all[0].clone());
    }
    let real = real_or_gone(full).unwrap_or_default();
    let by_path = all
        .iter()
        .find(|info| info.path == real || info.id == typed);
    let by_name = || {
        let mut all = all.iter();
        all.find(|info| base_name(&info.path) == typed || info.branch == typed)
    };
    by_path.or_else(by_name).cloned().with_context(|| {
        let paths: Vec<String> = all.iter().map(|info| info.path.clone()).collect();
        format!(
            "No removed worktree {typed} is kept. There are: {}",
            crate::util::name_some(&paths)
        )
    })
}

pub fn forget(repo: &Repo, typed: &str, full: &str) -> Result<Info> {
    let _lock = repo.lock_worktrees()?;
    recover(repo)?;
    let info = find(repo, typed, full)?;
    if !info.returning.is_empty() {
        bail!("{} is being brought back", info.path);
    }
    discard(repo, &info);
    Ok(info)
}

/// Brings a worktree back as it was, at its old path or at another one.
pub fn restore(
    repo: &Repo,
    typed: &str,
    full: &str,
    other: Option<&str>,
    packages: bool,
) -> Result<Restored> {
    let lock = repo.lock_worktrees()?;
    if let Some(info) = find(repo, typed, full).ok().filter(|info| {
        let is_there = fs::exists(&join(&info.returning, ".git"));
        is_there && is_back(repo, info).unwrap_or(false)
    }) {
        // It was stopped when all was done, and nobody has got the answer yet.
        let back = answer(&info, info.returning.clone(), Vec::new())?;
        discard(repo, &info);
        return Ok(back);
    }
    recover(repo)?;
    let mut info = find(repo, typed, full)?;
    let mut warnings = Vec::new();
    let path = if !info.returning.is_empty() {
        info.returning.clone()
    } else {
        let path = real_or_gone(other.unwrap_or(&info.path))?;
        if !super::is_free(&path) {
            bail!("{path} exists already and is not empty. Name another folder with --path");
        }
        super::check_free(&path)?;
        info.returning = path.clone();
        save(repo, &info)?;
        crash_point();
        if let Err(err) = register(repo, &info, &path, &mut warnings) {
            info.returning.clear();
            save(repo, &info)?;
            return Err(err);
        }
        path
    };
    crash_point();
    let files = files_of(repo, &info);
    if fs::exists(&files)
        && let Err(err) = put_in_place(&files, &path)
    {
        // Only git's own file is there.
        if fs::list(&path).is_ok_and(|entries| entries.len() <= 1) || !fs::exists(&path) {
            let _ = super::unregister(repo, &path);
            info.returning.clear();
            save(repo, &info)?;
        }
        return Err(err);
    }
    crash_point();
    let admin = admin_dir(&path)?;
    put_admin_back(repo, &info, &admin, &mut warnings)?;
    if !info.whole {
        write_missing(&path, &info).context("Git could not write all files back")?;
    }
    crash_point();
    // What was kept is on the same drive, and this goes with the rest of it.
    let stage = packages.then(|| join(parent(&files), "packages"));
    if let Some(stage) = &stage {
        fs::remove_tree(stage).with_context(|| format!("Cannot delete {stage}"))?;
    }
    let brought = bring_again(repo, &path, &info, stage.as_deref(), &mut warnings);
    if !brought.is_empty() {
        info.incomplete.retain(|name| !brought.contains(name));
        save(repo, &info)?;
    }
    super::note::give_port(repo, &path, &admin, info.port);
    let back = answer(&info, path, warnings)?;
    fs::remove(&join(&admin, "locked")).context("Cannot unlock the worktree")?;
    crash_point();
    discard(repo, &info);
    drop(lock);
    Ok(back)
}

/// What there is to say about a worktree that is back.
fn answer(info: &Info, path: String, warnings: Vec<String>) -> Result<Restored> {
    let (branch, commit) = crate::git::read_head(&path);
    let missing = info.incomplete.clone();
    let partly = missing.iter();
    let partly = partly.filter(|name| fs::exists(&join(&path, name)));
    Ok(Restored {
        branch: match &*branch {
            "HEAD" => String::new(),
            _ => branch,
        },
        commit,
        partly: partly.cloned().collect(),
        missing,
        port: crate::setup::Note::read(&admin_dir(&path)?).port,
        path,
        warnings,
    })
}

/// Lets git know of it again, on its branch if that is still as it was.
fn register(repo: &Repo, info: &Info, path: &str, warnings: &mut Vec<String>) -> Result<()> {
    let branch = &info.branch;
    let short = &info.commit[..info.commit.len().min(12)];
    let now = (!branch.is_empty())
        .then(|| repo.find_ref(&format!("refs/heads/{branch}")))
        .flatten();
    let is_used = !branch.is_empty() && list(repo)?.iter().any(|one| one.branch == *branch);
    let mut why = None;
    if now.as_ref().is_some_and(|now| *now != info.commit) {
        why = Some("has moved on");
    } else if is_used {
        why = Some("is open in another worktree");
    }
    if let Some(why) = why {
        warnings.push(format!(
            "The branch {branch} {why}, so this worktree is at commit {short} without a branch. Your files are as they were"
        ));
    }
    let is_detached = branch.is_empty() || why.is_some();
    let wish = Wish {
        path: path.to_owned(),
        branch: (!is_detached).then_some(branch.as_str()),
        from: None,
        detach: is_detached,
        include: Vec::new(),
        packages: false,
    };
    let start = Start {
        commit: info.commit.clone(),
        new_branch: (!is_detached && now.is_none()).then_some(branch.as_str()),
        target: match is_detached || now.is_none() {
            true => info.commit.clone(),
            false => branch.clone(),
        },
        follows: false,
    };
    super::register(repo, &wish, &start).map(drop)
}

/// Gives the kept folder the file that leads to git, and its old name. Each step can
/// be done again.
fn put_in_place(files: &str, path: &str) -> Result<()> {
    let link = join(path, ".git");
    if fs::exists(&link) {
        match fs::rename(&link, &join(files, ".git"), Sync::None) {
            Err(fs::Error::CrossDevice) => bail!(
                "{path} is on another drive than what was kept. Name a folder next to the old one with --path, and move it with git worktree move"
            ),
            other => other.with_context(|| format!("Cannot move {link}"))?,
        }
        crash_point();
    }
    if fs::exists(path) {
        fs::remove_dir(path).with_context(|| format!("{path} is not empty"))?;
    }
    if let Err(err) = fs::rename_folder(files, path) {
        let _ = fs::mkdir(path);
        let _ = fs::rename(&join(files, ".git"), &link, Sync::None);
        return Err(err).with_context(|| format!("Cannot move the files to {path}"));
    }
    Ok(())
}

/// What git knew about it: staged files, a merge or rebase that is not finished.
fn put_admin_back(repo: &Repo, info: &Info, admin: &str, warnings: &mut Vec<String>) -> Result<()> {
    let kept = join(&dir_of(repo, &info.id), "admin");
    for name in names(&kept) {
        let (from, to) = (join(&kept, &name), join(admin, &name));
        if name == "modules" && base_name(admin) != info.admin {
            // The files of a submodule lead to it by the old name.
            warnings.push(
                "The submodules have to be connected again: git submodule absorbgitdirs, then git submodule update".into(),
            );
        }
        if fs::exists(&to) {
            fs::remove_tree(&to).with_context(|| format!("Cannot replace {to}"))?;
        }
        fs::rename(&from, &to, Sync::None).with_context(|| format!("Cannot move {name}"))?;
        crash_point();
    }
    Ok(())
}

/// Writes the files that were deleted because git has them.
fn write_missing(path: &str, info: &Info) -> Result<()> {
    let run = |args: &[&str], input: Option<String>| {
        let ask = git(path, args).only_folder();
        match input {
            Some(input) => ask.input(input).run(),
            None => ask.run(),
        }
    };
    let gone = run(&["ls-files", "--deleted", "-z"], None)?;
    let on_purpose: HashSet<&str> = info.deleted.iter().map(String::as_str).collect();
    let mut names: Vec<&str> = gone
        .split('\0')
        .filter(|name| !name.is_empty() && !on_purpose.contains(name))
        .collect();
    names.dedup();
    if names.is_empty() {
        return Ok(());
    }
    let workers = format!("checkout.workers={}", crate::util::cores());
    let args = [
        "-c",
        &workers,
        "checkout-index",
        "--index",
        "--force",
        "-z",
        "--stdin",
    ];
    run(&args, Some(names.join("\0") + "\0")).map(drop)
}

/// What every new worktree gets is there again as in a new one. Returns those folders.
fn bring_again(
    repo: &Repo,
    path: &str,
    info: &Info,
    stage: Option<&str>,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    let include = super::spare::settings(repo).map_or(Vec::new(), |settings| settings.include);
    let mut include = repo.usable(include).unwrap_or_default();
    let _ = super::add_listed(repo, &mut include);
    let is_gone = |name: &String| !fs::exists(&join(path, name));
    let bring = info.incomplete.iter();
    let bring = bring.filter(|name| is_safe(name) && include.contains(name) && is_gone(name));
    let mut brought: Vec<String> = bring.cloned().collect();
    let copied = (|| {
        let extras = super::look_at_all(&repo.top, &brought, path)?;
        let all: Vec<_> = extras.iter().collect();
        let problems = super::copy_extras(&repo.top, path, &all)?;
        for extra in &extras {
            super::files::move_links(&repo.top, path, path, &extra.links)?;
        }
        Ok(problems)
    })();
    match copied {
        Ok(problems) => warnings.extend(problems),
        Err(err) => {
            let err: anyhow::Error = err;
            warnings.push(format!(
                "Not brought back: {} ({err:#})",
                brought.join(", ")
            ));
            brought.clear();
        }
    }
    // The main folder need not have them any more.
    brought.retain(|name| fs::exists(&join(path, name)));
    let Some(stage) = stage else {
        return brought;
    };
    let target = packages::Target {
        to: path,
        stage: Some(stage),
        has: &[],
        own: &info.own,
        drop: &|_| Ok(()),
    };
    let mut folders = super::package_folders(repo, &include);
    folders.retain(|folder| info.incomplete.contains(folder));
    brought.extend(packages::bring_again(
        &repo.top, &target, &folders, warnings,
    ));
    brought
}
