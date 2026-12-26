//! Worktrees. How they are made so fast is in `crate::worktree`.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::fs;
use crate::git::check_branch_name;
use crate::path::{base_name, join, shown};
use crate::worktree::{self, Repo, Wish, spare};
use anyhow::{Context, Result};
use serde_json::{Value, json};

const INCLUDE: Opt = Opt::value(
    "include",
    "paths",
    "Also copy these, which git does not track, such as node_modules",
)
.short("i");

pub static COMMANDS: &[Command] = &[
    Command::new(
        "worktree add",
        "<path> [branch]",
        "Make a git worktree, on a new branch unless the branch exists",
        run_add,
    )
    .options(&[
        Opt::value(
            "from",
            "commit",
            "Where a new branch starts (default: here)",
        ),
        Opt::flag("detach", "Use no branch").short("d"),
        INCLUDE,
    ]),
    Command::new("worktree list", "", "List the worktrees", run_list).alias("ls"),
    Command::new(
        "worktree remove",
        "<path>",
        "Remove a worktree, but not its branch",
        run_remove,
    )
    .alias("rm")
    .options(&[Opt::flag("force", "Also when work in it would be lost").short("f")]),
    Command::new(
        "worktree prepare",
        "",
        "Keep worktrees ready, so that the next ones take no time",
        run_prepare,
    )
    .options(&[
        Opt::value("count", "number", "How many; 0 stops it")
            .short("c")
            .default("1"),
        INCLUDE,
    ]),
    Command::new(
        "worktree tidy",
        "",
        "Delete removed worktrees and make missing spares now",
        run_tidy,
    ),
];

/// The project can be a part of the worktree. A path is one in the folder the
/// command runs in, or else one in the project.
fn include(call: &Call, repo: &Repo) -> Result<Vec<String>> {
    let find = |typed: &String| {
        let here = repo.typed(&call.session.folder, typed);
        match here {
            Ok(path) if fs::exists(&join(&repo.top, &path)) => Ok(path),
            _ => repo.typed(call.workspace(), typed),
        }
    };
    call.list("include").iter().map(find).collect()
}

/// Without the option, a worktree gets what the spares have.
fn wanted(call: &Call, repo: &Repo) -> Result<Vec<String>> {
    if call.has("include") {
        return include(call, repo);
    }
    let prepared = spare::settings(repo).map_or(Vec::new(), |settings| settings.include);
    repo.usable(prepared)
}

fn run_add(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let path = call.session.typed_path(call.arg(0));
    let path = path.trim_end_matches('/').to_owned();
    worktree::check_free(&path)?;
    let detach = call.has("detach");
    let branch = Some(call.arg(1)).filter(|name| !name.is_empty());
    let branch = branch.or_else(|| (!detach).then(|| base_name(&path)));
    if let Some(name) = branch.filter(|_| call.arg(1).is_empty()) {
        check_branch_name(name).context(
            "The name of the folder cannot be that of a branch. Name one after the path, or use --detach",
        )?;
    }
    let wish = Wish {
        branch,
        from: call.text("from"),
        detach,
        include: wanted(call, &repo)?,
        path: path.clone(),
    };
    let added = worktree::add(&repo, &wish)?;
    spare::tidy_later(&repo);
    let mut reply = Reply::new()
        .with("path", shown(&added.path))
        .with("branch", or_null(added.branch))
        .with("commit", added.commit)
        .with("fromSpare", added.from_spare)
        .with("included", added.included);
    if !added.warnings.is_empty() {
        reply.set("warnings", added.warnings);
    }
    Ok(reply)
}

fn or_null(text: String) -> Value {
    if text.is_empty() {
        Value::Null
    } else {
        text.into()
    }
}

fn run_list(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let mut shown_all = Vec::new();
    for worktree in worktree::list(&repo)? {
        let mut item = json!({
            "path": shown(&worktree.path),
            "commit": worktree.commit,
            "main": worktree.is_main,
            "current": worktree.is_current,
        });
        if worktree.is_unfinished() {
            item["unfinished"] = true.into();
        } else if let Some(reason) = worktree.locked {
            item["locked"] = reason.into();
        }
        if worktree.is_missing {
            item["missing"] = true.into();
        }
        item["branch"] = or_null(worktree.branch);
        shown_all.push(item);
    }
    let reply = Reply::new()
        .with("worktrees", shown_all)
        .with("spares", spares(&repo));
    Ok(reply)
}

fn spares(repo: &Repo) -> Value {
    let settings = spare::settings(repo);
    let mut state = json!({
        "ready": spare::count(repo),
        "wanted": settings.as_ref().map_or(0, |settings| settings.count),
        "included": settings.map_or(Vec::new(), |settings| settings.include),
    });
    match spare::problem(repo) {
        problem if problem.is_empty() => {}
        problem => state["problem"] = problem.into(),
    }
    state
}

fn run_remove(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let path = call.session.typed_path(call.arg(0));
    let path = path.trim_end_matches('/');
    worktree::remove(&repo, path, call.has("force"), &call.session.folder)?;
    spare::tidy_later(&repo);
    Ok(Reply::new().with("path", shown(path)).with("removed", true))
}

fn run_prepare(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let count = call.number("count", 0)?.unwrap_or(1);
    spare::prepare(&repo, count, include(call, &repo)?)?;
    Ok(Reply::new().with("spares", spares(&repo)))
}

fn run_tidy(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    spare::tidy(&repo)?;
    Ok(Reply::new().with("spares", spares(&repo)))
}
