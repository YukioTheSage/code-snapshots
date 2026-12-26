//! Work with git. Each command asks git a fixed number of questions, however
//! many files there are, and those that do not depend on each other run
//! together.

use super::hooks::{run_install, run_uninstall};
use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::engine::Access;
use crate::engine::commit::{COMMITTING, Wish, commit};
use crate::engine::compare_commit::{ask_for_files, compare_with_commit};
use crate::engine::history::Status as FileStatus;
use crate::engine::save::{self, Details};
use crate::git::{STATUS_ARGS, Status, check_branch_name, git, list_branches, prefix, read_head};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

pub static COMMANDS: &[Command] = &[
    Command::new(
        "git info",
        "",
        "Show the branch, commit and remote",
        run_info,
    ),
    Command::new("git branches", "", "List the branches", run_branches),
    Command::new("git branch", "<name>", "Create a branch", run_branch).options(&[Opt::flag(
        "checkout",
        "Also switch to it",
    )
    .short("c")]),
    Command::new("git checkout", "<name>", "Switch to a branch", run_checkout),
    Command::new(
        "git delete-branch",
        "<name>",
        "Delete a branch",
        run_delete_branch,
    )
    .options(&[Opt::flag("force", "Also when it is not merged").short("f")]),
    Command::new(
        "git commit",
        "<snapshot-id>",
        "Make a git commit from a snapshot",
        run_commit,
    )
    .options(&[
        Opt::value("message", "message", "Commit message").short("m"),
        Opt::value("branch", "name", "Create a new branch for the commit").short("b"),
        Opt::flag("include-untracked", "Also files git does not track yet").short("u"),
        Opt::flag("push", "Push the commit").short("p"),
    ]),
    Command::new(
        "git auto-commit",
        "<operation>",
        "Take a snapshot before a git operation",
        run_auto_commit,
    )
    .options(&[
        Opt::value("description", "text", "Snapshot description").short("d"),
        Opt::flag("include-untracked", "Only recorded in the notes").short("u"),
    ]),
    Command::new(
        "git compare",
        "<snapshot-id> <commit-hash>",
        "Compare a snapshot with a commit",
        run_compare,
    )
    .options(&[Opt::flag(
        "files",
        "Also count lines and list the files by kind of change",
    )
    .short("f")]),
    Command::new(
        "git changes",
        "",
        "List files that differ from the last commit",
        run_changes,
    ),
    Command::new("git log", "", "List the last commits", run_log).options(&[Opt::value(
        "limit",
        "number",
        "How many (default 10)",
    )
    .short("l")]),
    Command::new(
        "git install-hooks",
        "",
        "Take a snapshot before every rebase, merge and push",
        run_install,
    )
    .options(&[Opt::flag(
        "upgrade",
        "Only renew the hooks that are installed, after CodeLapse moved",
    )]),
    Command::new(
        "git uninstall-hooks",
        "",
        "Remove what install-hooks added",
        run_uninstall,
    ),
];

fn run_info(call: &Call) -> Result<Reply> {
    let workspace = call.workspace();
    prefix(workspace)?;
    let asked_status = git(workspace, STATUS_ARGS).start();
    let asked_remote = git(workspace, &["remote", "get-url", "origin"]).start();
    let status = Status::parse(&asked_status.finish()?);
    let mut reply = Reply::new().with("currentBranch", status.branch);
    if !status.commit.is_empty() {
        reply.set("commitHash", status.commit);
    }
    if let Ok(remote) = asked_remote.finish() {
        reply.set("remoteUrl", remote.trim());
    }
    Ok(reply
        .with("hasChanges", !status.changes.is_empty())
        .with("branches", list_branches(workspace)?))
}

fn run_branches(call: &Call) -> Result<Reply> {
    let branches = list_branches(call.workspace())?;
    Ok(Reply::new()
        .with("currentBranch", read_head(call.workspace()).0)
        .with("branches", branches))
}

/// The branch the command is about. Nothing that git takes for an option gets
/// through.
fn branch_name<'a>(call: &'a Call) -> Result<&'a str> {
    check_branch_name(call.arg(0))?;
    prefix(call.workspace())?;
    Ok(call.arg(0))
}

fn run_branch(call: &Call) -> Result<Reply> {
    let name = branch_name(call)?;
    let checkout = call.has("checkout");
    let args: &[&str] = if checkout {
        &["checkout", "-q", "-b", name]
    } else {
        &["branch", name]
    };
    git(call.workspace(), args).run()?;
    Ok(Reply::new().with("branch", name).with("checkout", checkout))
}

fn run_checkout(call: &Call) -> Result<Reply> {
    let name = branch_name(call)?;
    // The dashes say that this is not the name of a file.
    git(call.workspace(), &["checkout", "-q", name, "--"]).run()?;
    Ok(Reply::new().with("branch", name))
}

fn run_delete_branch(call: &Call) -> Result<Reply> {
    let name = branch_name(call)?;
    let delete = if call.has("force") { "-D" } else { "-d" };
    git(call.workspace(), &["branch", delete, name]).run()?;
    Ok(Reply::new().with("branch", name).with("deleted", true))
}

fn run_changes(call: &Call) -> Result<Reply> {
    let prefix = prefix(call.workspace())?;
    let args = [
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
    ];
    let status = Status::parse(&git(call.workspace(), &args).run()?);
    let inside = |path: &str| path.strip_prefix(&prefix).unwrap_or(path).to_owned();
    let mut changes = Vec::with_capacity(status.changes.len());
    for change in &status.changes {
        let mut shown = json!({ "file": inside(&change.path), "status": change.kind.text() });
        if let Some(from) = &change.from {
            shown["from"] = inside(from).into();
        }
        shown["staged"] = change.staged.into();
        changes.push(shown);
    }
    let total = changes.len();
    Ok(Reply::new().with("changes", changes).with("total", total))
}

fn run_log(call: &Call) -> Result<Reply> {
    let limit = call.number("limit", 1)?.unwrap_or(10);
    prefix(call.workspace())?;
    let limit = format!("-n{limit}");
    // Any other character than \0 can be part of a message or a name.
    let format = "--format=%H%x00%s%x00%an%x00%ai";
    let args = [
        "log",
        "-z",
        &limit,
        "--no-decorate",
        "--no-show-signature",
        format,
    ];
    let text = git(call.workspace(), &args).run()?;
    let fields: Vec<_> = text.split('\0').collect();
    let commits: Vec<Value> = fields
        .chunks_exact(4)
        .map(|commit| {
            json!({
                "hash": commit[0],
                "message": commit[1],
                "author": commit[2],
                "date": commit[3],
            })
        })
        .collect();
    let total = commits.len();
    Ok(Reply::new().with("commits", commits).with("total", total))
}

/// Takes a snapshot before a git operation. The hooks use this.
fn run_auto_commit(call: &Call) -> Result<Reply> {
    let operation = call.arg(0);
    if operation.trim().is_empty() {
        bail!("The operation must not be empty");
    }
    let reply = Reply::new().with("operation", operation);
    if std::env::var_os(COMMITTING).is_some_and(|value| !value.is_empty()) {
        // This hook belongs to "git commit <snapshot>", which holds the store
        // and has just checked that nothing is unsaved.
        return Ok(reply.with(
            "message",
            format!("No auto-snapshot needed before {operation}"),
        ));
    }
    let description = call
        .text("description")
        .filter(|typed| !typed.trim().is_empty());
    let details = Details {
        description: description.map_or_else(
            || format!("Auto-snapshot before {operation}"),
            str::to_owned,
        ),
        tags: vec!["auto".into(), "git".into()],
        notes: format!(
            "Created automatically before the git operation \"{operation}\" (includeUntracked: {}).",
            call.has("include-untracked")
        ),
        ..Details::default()
    };
    let mut store = call.open(Access::Write)?;
    let Some(snapshot) = save::create_if_changed(&mut store, call.config()?, details)? else {
        let last = store.last_full_snapshot();
        let last = last.map(|last| json!({ "id": last.id, "description": last.description }));
        return Ok(reply.with("snapshot", last).with(
            "message",
            format!("No auto-snapshot needed before {operation}: the last snapshot has everything"),
        ));
    };
    Ok(reply
        .with(
            "snapshot",
            json!({ "id": snapshot.id, "description": snapshot.description }),
        )
        .with(
            "message",
            format!("Auto-snapshot created before {operation}"),
        )
        .with_cleaned(&store)
        .with_skipped(&snapshot.skipped))
}

fn run_commit(call: &Call) -> Result<Reply> {
    let wish = Wish {
        message: call.text("message"),
        new_branch: call.text("branch"),
        untracked: call.has("include-untracked"),
    };
    let made = {
        let mut store = call.open(Access::Write)?;
        let target = store.find_snapshot(call.arg(0))?.clone();
        commit(&mut store, call.config()?, &target, wish)?
        // Hooks that run on a push may want the store, which is closed here.
    };
    if call.has("push") {
        let first = ["push", "-u", "origin", &made.branch];
        let args = if made.has_upstream {
            &first[..1]
        } else {
            &first[..]
        };
        git(call.workspace(), args)
            .run()
            .with_context(|| format!("Commit {} was made, but not pushed", made.hash))?;
    }
    Ok(Reply::new()
        .with("snapshotId", call.arg(0))
        .with("commitHash", made.hash)
        .with("branch", made.branch)
        .with("message", made.message)
        .with_skipped(&made.skipped))
}

fn run_compare(call: &Call) -> Result<Reply> {
    let typed = call.arg(1);
    if !(4..=64).contains(&typed.len()) || !typed.bytes().all(|c| c.is_ascii_hexdigit()) {
        bail!("Invalid commit hash: \"{typed}\"");
    }
    prefix(call.workspace())?;
    let files = ask_for_files(call.workspace(), typed);
    let store = call.open(Access::Read)?;
    let snapshot = store.find_snapshot(call.arg(0))?;
    let with_files = call.has("files");
    let found = compare_with_commit(&store, call.config()?, snapshot, files, with_files)?;

    let mut differences = Vec::with_capacity(found.len());
    for difference in &found {
        let mut shown = json!({ "file": difference.path, "changeType": difference.status.text() });
        if let Some(lines) = difference.lines {
            shown["linesAdded"] = lines.added.into();
            shown["linesRemoved"] = lines.removed.into();
        }
        differences.push(shown);
    }
    let mut reply = Reply::new()
        .with("snapshotId", call.arg(0))
        .with("commitHash", typed)
        .with("differences", differences);
    if with_files {
        let paths = |status: FileStatus| -> Vec<&str> {
            let same = found
                .iter()
                .filter(|difference| difference.status == status);
            same.map(|difference| difference.path.as_str()).collect()
        };
        let changes = json!({
            "added": paths(FileStatus::Added),
            "modified": paths(FileStatus::Modified),
            "deleted": paths(FileStatus::Deleted),
        });
        reply.set("fileChanges", changes);
    }
    Ok(reply.with_skipped(&snapshot.skipped))
}
