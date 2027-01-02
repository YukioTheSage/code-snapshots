//! Makes a git commit from a snapshot. It works like a restore: the files are
//! changed, git makes the commit, and only then is the journal removed.
//! Whatever goes wrong before that, the files, the index and the branch end up
//! as they were.
//!
//! When the files already are as in the snapshot, as after a restore, the
//! commit gets those of them that git has not committed. Other work, staged or
//! not, stays as it is.

use super::absent::{Absences, Reason};
use super::restore::{Journal, Plan, Planner, carry_out, undo};
use super::{Config, Kind, Skipped, Snapshot, Store};
use crate::fs;
use crate::git::{self, ChangeKind, STATUS_ARGS, Status, check_branch_name, git, read_head};
use crate::path::{is_under, join};
use crate::util::{crash_point, drop_later, name_some, warn};
use anyhow::{Context, Error, Result, anyhow, bail};
use hashbrown::HashSet;

/// Set for hooks that run while a snapshot is being committed.
pub const COMMITTING: &str = "CODELAPSE_COMMITTING";

pub struct Wish<'a> {
    pub message: Option<&'a str>,
    /// A branch to create for the commit.
    pub new_branch: Option<&'a str>,
    /// Also files git does not track yet.
    pub untracked: bool,
}

pub struct Commit {
    pub hash: String,
    pub branch: String,
    pub message: String,
    /// Whether git knows where to push the branch.
    pub has_upstream: bool,
    /// What the snapshot does not have, or the commit does not.
    pub skipped: Vec<Skipped>,
}

pub fn commit(store: &mut Store, config: &Config, target: &Snapshot, wish: Wish) -> Result<Commit> {
    let workspace = store.workspace.clone();
    if let Some(name) = wish.new_branch {
        check_branch_name(name)?;
    }
    if wish
        .message
        .is_some_and(|message| message.trim().is_empty())
    {
        bail!("Commit message must not be empty");
    }
    let prefix = git::prefix(&workspace)?;
    let asked_status = git(&workspace, STATUS_ARGS).start();
    let asked_files = git(&workspace, &["ls-files", "-z"]).start();
    let before = Status::parse(&asked_status.finish()?);
    let files = asked_files.finish()?;
    let dirty = check_is_clean(&workspace, &before, &prefix, &config.location).err();

    let tracked = files.split_terminator('\0').collect();
    let (plan, mut left_out) = plan_commit(store, config, target, &tracked, wish.untracked)?;
    let Plan {
        mut journal,
        mut skipped,
        ..
    } = plan;
    let message = wish.message.map_or_else(|| describe(target), str::to_owned);
    let hash = if journal.is_empty() {
        let changed = find_uncommitted(store, target, &before, &prefix, &config.location)?;
        let mut new = find_untracked(store, target, &tracked)?;
        if !wish.untracked {
            left_out.append(&mut new);
            left_out.sort_unstable();
            left_out.dedup();
        }
        if changed.is_empty() && new.is_empty() {
            return Err(nothing_to_commit(target, &left_out));
        }
        commit_present(
            &workspace,
            &before,
            &changed,
            &new,
            wish.new_branch,
            &message,
        )?
    } else {
        if let Some(dirty) = dirty {
            return Err(dirty);
        }
        keep_for_undo(store, &journal)?;
        journal.head = if before.commit.is_empty() {
            "none".into()
        } else {
            before.commit.clone()
        };
        carry_out(store, &mut journal)?;
        let hash = match make_commit(&workspace, &journal, wish.new_branch, &message) {
            Ok(hash) => hash,
            Err(reason) => return Err(put_back(store, &journal, &before, wish.new_branch, reason)),
        };
        crash_point();
        Journal::remove(store)?;
        hash
    };

    skipped.extend(
        left_out
            .into_iter()
            .map(|path| Skipped::new(path, "git does not track this file; use -u to include it")),
    );
    Ok(Commit {
        hash,
        branch: wish.new_branch.unwrap_or(&before.branch).to_owned(),
        message,
        has_upstream: wish.new_branch.is_none() && !before.upstream.is_empty(),
        skipped,
    })
}

fn nothing_to_commit(target: &Snapshot, left_out: &[String]) -> Error {
    if left_out.is_empty() {
        return anyhow!(
            "Snapshot {} matches the working tree; there is nothing to commit.",
            target.id
        );
    }
    anyhow!(
        "Snapshot {} only adds files git has not tracked ({}); nothing was staged or written. Re-run with -u, --include-untracked to include them.",
        target.id,
        name_some(left_out)
    )
}

fn describe(target: &Snapshot) -> String {
    let description = match target.description.as_str() {
        "" => "No description",
        text => text,
    };
    format!("Snapshot {}: {description}", target.id)
}

/// Nothing that is not committed may be lost, or end up in this commit.
fn check_is_clean(workspace: &str, status: &Status, prefix: &str, location: &str) -> Result<()> {
    let snapshots = format!("{prefix}{location}");
    for change in &status.changes {
        let path = change.path.trim_end_matches('/');
        if !change.staged && is_under(path, &snapshots) {
            continue;
        }
        if change.kind == ChangeKind::Untracked
            && is_under(&snapshots, path)
            && holds_only_snapshots(workspace, prefix, path, &snapshots)
        {
            continue;
        }
        // Elsewhere in a larger repository only what is staged matters,
        // because it would become part of this commit.
        if change.staged || change.path.starts_with(prefix) {
            bail!(
                "Refusing to write the snapshot over a dirty working tree: commit or stash your changes first (`git status` lists them)."
            );
        }
    }
    Ok(())
}

/// git names a folder in which it tracks nothing as a whole. The snapshot
/// folder can be all there is in it.
fn holds_only_snapshots(workspace: &str, prefix: &str, path: &str, snapshots: &str) -> bool {
    let Some(inside) = path.strip_prefix(prefix) else {
        return false;
    };
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--",
        inside,
    ];
    let files = git(workspace, &args)
        .env(&[("GIT_LITERAL_PATHSPECS", "1")])
        .run();
    files.is_ok_and(|files| {
        let mut files = files.split_terminator('\0');
        files.all(|file| is_under(&format!("{prefix}{file}"), snapshots))
    })
}

/// Lists the changes the commit can hold, and the files it leaves out. What
/// git does not track is only written when that was asked for, and is never
/// deleted.
fn plan_commit(
    store: &Store,
    config: &Config,
    target: &Snapshot,
    tracked: &HashSet<&str>,
    untracked: bool,
) -> Result<(Plan, Vec<String>)> {
    let mut planner = Planner::new(store, target, true);
    if target.is_selective {
        planner.select(&[])?;
    } else {
        drop_later(planner.compare(config, false)?);
    }
    let is_new = |path: &str| !tracked.contains(path);
    let want = &planner.want;
    planner
        .have
        .retain(|path, _| !is_new(path) || want.contains_key(path));

    let mut left_out: Vec<_> = planner
        .want
        .keys()
        .filter(|path| is_new(path))
        .cloned()
        .collect();
    if untracked {
        left_out = only_ignored(&store.workspace, &left_out);
    }
    for path in &left_out {
        planner.want.remove(path);
        planner.have.remove(path);
    }
    if !target.is_selective {
        planner.plan_deletes()?;
    }
    planner.plan_writes()?;
    Ok((planner.finish()?, left_out))
}

/// git refuses files it is told to ignore.
fn only_ignored(workspace: &str, paths: &[String]) -> Vec<String> {
    if paths.is_empty() {
        return Vec::new();
    }
    let asked = git(workspace, &["check-ignore", "-z", "--stdin"]).input(paths.join("\0"));
    // It ends with an error when there are none.
    let answer = asked.run().unwrap_or_default();
    answer.split_terminator('\0').map(str::to_owned).collect()
}

/// Files of the snapshot that are there, and that git neither tracks nor ignores.
fn find_untracked(
    store: &Store,
    target: &Snapshot,
    tracked: &HashSet<&str>,
) -> Result<Vec<String>> {
    let files = store.flatten(&target.root)?;
    let is_new = |path: &String| {
        target.covers(path)
            && !tracked.contains(path.as_str())
            && fs::exists(&join(&store.workspace, path))
    };
    let mut new: Vec<_> = files.into_keys().filter(is_new).collect();
    let ignored = only_ignored(&store.workspace, &new);
    new.retain(|path| !ignored.contains(path));
    new.sort_unstable();
    Ok(new)
}

/// The files of the workspace that are as in the snapshot, but not as in the
/// last commit.
fn find_uncommitted(
    store: &Store,
    target: &Snapshot,
    status: &Status,
    prefix: &str,
    location: &str,
) -> Result<Vec<String>> {
    let mut absences = Absences::new(store, target)?;
    let mut found = Vec::new();
    for change in &status.changes {
        if change.kind == ChangeKind::Untracked {
            continue;
        }
        for path in [Some(&change.path), change.from.as_ref()]
            .into_iter()
            .flatten()
        {
            let Some(path) = path.strip_prefix(prefix) else {
                continue;
            };
            if is_under(path, location) {
                continue;
            }
            let entry = store.find_entry(&target.root, path);
            let is_as_saved = if entry.is_some_and(|entry| entry.kind != Kind::Dir) {
                target.covers(path)
            } else {
                !fs::exists(&join(&store.workspace, path)) && absences.reason(path)? == Reason::Gone
            };
            if is_as_saved {
                found.push(path.to_owned());
            }
        }
    }
    Ok(found)
}

/// Commits these files as they are now, and nothing else that is staged.
fn commit_present(
    workspace: &str,
    before: &Status,
    changed: &[String],
    new: &[String],
    new_branch: Option<&str>,
    message: &str,
) -> Result<String> {
    let list =
        |paths: &[String]| -> String { paths.iter().flat_map(|path| [path, "\0"]).collect() };
    let make = || {
        if let Some(name) = new_branch {
            git(workspace, &["checkout", "-q", "-b", name]).run()?;
        }
        if !new.is_empty() {
            let args = ["update-index", "--add", "-z", "--stdin"];
            git(workspace, &args).input(list(new)).run()?;
        }
        let args = [
            "commit",
            "-q",
            "-m",
            message,
            "--only",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        git(workspace, &args)
            .input(list(changed) + &list(new))
            .env(&[(COMMITTING, "1"), ("GIT_LITERAL_PATHSPECS", "1")])
            .run()?;
        let hash = git(workspace, &["rev-parse", "HEAD"]).run()?;
        anyhow::Ok(hash.trim().to_owned())
    };
    make().map_err(|reason| {
        if !new.is_empty() {
            let args = ["update-index", "--force-remove", "-z", "--stdin"];
            let _ = git(workspace, &args).input(list(new)).run();
        }
        if let Some(name) = new_branch
            && let Err(err) = drop_new_branch(workspace, before, name)
        {
            warn(format!("Warning: {err:#}"));
        }
        reason.context("Nothing was committed and the files are as they were")
    })
}

/// git has all of these files, so they need no backup snapshot. The store
/// needs their content until the commit is made.
fn keep_for_undo(store: &mut Store, journal: &Journal) -> Result<()> {
    for change in journal.replaced() {
        if store.objects.has(&change.before.hash) {
            continue;
        }
        let full = join(&store.workspace, &change.path);
        let data = if change.before.kind == Kind::Link {
            fs::read_link(&full)
        } else {
            fs::read(&full)
        };
        if !data.is_ok_and(|data| store.objects.put(&data) == change.before.hash) {
            bail!(
                "Nothing was changed. {} was edited while the commit was being prepared. Try again.",
                change.path
            );
        }
    }
    store.objects.finish()
}

/// Returns the hash of the commit.
fn make_commit(
    workspace: &str,
    journal: &Journal,
    new_branch: Option<&str>,
    message: &str,
) -> Result<String> {
    let run = |args: &[&str]| git(workspace, args).run();
    if let Some(name) = new_branch {
        run(&["checkout", "-q", "-b", name])?;
        crash_point();
    }
    let changes = journal.deletes.iter().chain(&journal.writes);
    let list: String = changes.flat_map(|change| [&change.path, "\0"]).collect();
    // This takes paths as they are, and any number of them.
    let args = [
        "update-index",
        "--add",
        "--remove",
        "--replace",
        "-z",
        "--stdin",
    ];
    git(workspace, &args).input(list).run()?;
    crash_point();
    if run(&["diff", "--cached", "--name-only", "-z"])?.is_empty() {
        bail!(
            "Snapshot {} is the same as the working tree for git; there is nothing to commit.",
            journal.target
        );
    }
    let args = ["commit", "-q", "-m", message];
    git(workspace, &args).env(&[(COMMITTING, "1")]).run()?;
    Ok(run(&["rev-parse", "HEAD"])?.trim().to_owned())
}

/// Undoes everything, and tells why.
fn put_back(
    store: &mut Store,
    journal: &Journal,
    before: &Status,
    new_branch: Option<&str>,
    reason: Error,
) -> Error {
    if let Err(err) = undo(store, journal) {
        return Error::msg(format!("{reason:#}. {err:#}"));
    }
    let _ = git(&store.workspace, &["reset", "-q"]).run();
    if let Some(name) = new_branch
        && let Err(err) = drop_new_branch(&store.workspace, before, name)
    {
        warn(format!("Warning: {err:#}"));
    }
    Error::msg(format!(
        "Nothing was committed and the files are as they were. {reason:#}"
    ))
}

/// Goes back without touching any files, as they are already as before.
fn drop_new_branch(workspace: &str, before: &Status, name: &str) -> Result<()> {
    if read_head(workspace).0 != name || before.branch == name {
        return Ok(());
    }
    let go_back = || {
        if before.branch == "HEAD" {
            git(workspace, &["checkout", "-q", "--detach"]).run()?;
        } else {
            let old = format!("refs/heads/{}", before.branch);
            git(workspace, &["symbolic-ref", "HEAD", &old]).run()?;
        }
        if !before.commit.is_empty() {
            git(workspace, &["branch", "-q", "-D", name]).run()?;
        }
        anyhow::Ok(())
    };
    go_back().with_context(|| format!("the new branch {name} could not be removed"))
}
