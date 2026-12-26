//! Worktrees. How they are made so fast is in `crate::worktree`.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::fs;
use crate::git::check_branch_name;
use crate::path::{base_name, join, shown};
use crate::setup::{self, Note};
use crate::worktree::kept::{self, Info};
use crate::worktree::merged::Main;
use crate::worktree::{self, Added, Removal, Repo, Wish, Worktree, spare};
use anyhow::{Context, Result};
use serde_json::{Value, json};

const INCLUDE: Opt = Opt::value(
    "include",
    "paths",
    "Also copy these, which git does not track, such as node_modules",
)
.short("i");
/// The same for copies.
pub const NO_SETUP: Opt = Opt::flag("no-setup", "Do not run the setup command");
pub const NO_PACKAGES: Opt = Opt::flag("no-packages", "Do not copy the installed packages");
pub const NO_BACKUP: Opt = Opt::flag(
    "no-backup",
    "Delete it for good, also what exists only there",
);
pub const DETAILS: Opt = Opt::flag(
    "details",
    "Also show the size, ignored files and, for a worktree, whether its work is merged",
)
.short("d");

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
        NO_PACKAGES,
        NO_SETUP,
    ]),
    Command::new(
        "worktree list",
        "",
        "List the worktrees, and removed ones that can come back",
        run_list,
    )
    .alias("ls")
    .options(&[DETAILS]),
    Command::new(
        "worktree remove",
        "<path>",
        "Remove a worktree, but not its branch. What exists only there is kept for 30 days",
        run_remove,
    )
    .alias("rm")
    .options(&[
        Opt::flag(
            "force",
            "Also with work that is not committed, which is kept too",
        )
        .short("f"),
        NO_BACKUP,
    ]),
    Command::new(
        "worktree restore",
        "[path]",
        "Bring a removed worktree back (default: the last one)",
        run_restore,
    )
    .alias("undo")
    .options(&[Opt::value(
        "path",
        "folder",
        "Where to put it (default: where it was)",
    )]),
    Command::new(
        "worktree forget",
        "<path>",
        "Delete for good what was kept of a removed worktree",
        run_forget,
    ),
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
        NO_PACKAGES,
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
    // Without the option, a worktree also gets no packages if the spares have none.
    let packages = call.copies_packages()
        && (call.has("include") || spare::settings(&repo).is_none_or(|settings| settings.packages));
    let wish = Wish {
        packages,
        branch,
        from: call.text("from"),
        detach,
        include: wanted(call, &repo)?,
        path: path.clone(),
    };
    let mut added = worktree::add(&repo, &wish)?;
    spare::tidy_later(&repo);
    let setup = run_setup(call, &repo, &added);
    if let Some(answer) = &setup {
        added.warnings.extend(setup::warning(answer));
        added.packages.look_again(&repo.top, &added.path);
    }
    if setup.as_ref().is_none_or(|answer| answer["ok"] == true) {
        added
            .warnings
            .extend(added.packages.advice(setup.is_some()));
    }
    let mut reply = Reply::new()
        .with("path", shown(&added.path))
        .with("branch", or_null(added.branch))
        .with("commit", added.commit)
        .with("fromSpare", added.from_spare)
        .with("included", added.included)
        .with("packages", added.packages.show())
        .with("port", added.port);
    if let Some(answer) = setup {
        reply.set("setup", answer);
    }
    if !added.warnings.is_empty() {
        reply.set("warnings", added.warnings);
    }
    Ok(reply)
}

/// Runs the command that the user saved for new worktrees, if there is one.
fn run_setup(call: &Call, repo: &Repo, added: &Added) -> Option<Value> {
    if call.has("no-setup") {
        return None;
    }
    let path = &added.path;
    let run = || -> Result<Option<Value>> {
        let project = setup::project_of(path)?;
        let Some(command) = setup::command_of(&project)? else {
            return Ok(None);
        };
        let place = setup::Place {
            folder: path,
            notes: &repo.admin(path)?,
            project: &project,
            port: added.port,
        };
        setup::run(&place, &command, Some((&added.packages, &repo.top))).map(Some)
    };
    run().unwrap_or_else(|err| Some(json!({ "ok": false, "error": format!("{err:#}") })))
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
    kept::recover_if_needed(&repo)?;
    let all = worktree::list(&repo)?;
    let main = all.first().map_or("", |main| &main.branch);
    let main = call
        .has("details")
        .then(|| Main::find(&repo, main))
        .flatten();
    let details: Vec<Value> = if call.has("details") {
        crate::util::start_threads();
        // Each one starts programs, and waits for them.
        let threads = all.iter().map(|one| {
            let (repo, main) = (&repo, main.as_ref());
            move || look_closer(repo, one, main)
        });
        in_threads(threads.collect())
    } else {
        vec![json!({}); all.len()]
    };
    let mut shown_all = Vec::new();
    for (worktree, details) in all.into_iter().zip(details) {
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
        if let Ok(admin) = repo.admin(&worktree.path) {
            if let Some(port) = Note::read(&admin).port {
                item["port"] = port.into();
            }
            if let Some(state) = setup::state(&admin) {
                item["setup"] = state.into();
            }
        }
        if let (Some(item), Value::Object(details)) = (item.as_object_mut(), details) {
            item.extend(details);
        }
        shown_all.push(item);
    }
    let removed = kept::all(&repo);
    let mut reply = Reply::new()
        .with("worktrees", shown_all)
        .with("spares", spares(&repo))
        .with("removed", removed.iter().map(show_kept).collect::<Value>());
    if call.has("details") {
        reply.set("mainBranch", main.map(|main| main.name));
    }
    Ok(reply)
}

/// Runs these at the same time, a few at once. The answers are in the same order.
fn in_threads<T: Send>(tasks: Vec<impl FnOnce() -> T + Send>) -> Vec<T> {
    const AT_ONCE: usize = 4;
    let mut answers = Vec::new();
    let mut tasks = tasks.into_iter().peekable();
    while tasks.peek().is_some() {
        let some: Vec<_> = tasks.by_ref().take(AT_ONCE).collect();
        std::thread::scope(|scope| {
            let running: Vec<_> = some.into_iter().map(|task| scope.spawn(task)).collect();
            for one in running {
                let answer = one.join();
                answers.push(answer.unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
            }
        });
    }
    answers
}

/// What takes a while to find out about a worktree.
fn look_closer(repo: &Repo, worktree: &Worktree, main: Option<&Main>) -> Value {
    if worktree.is_missing || worktree.is_unfinished() {
        return json!({});
    }
    let mut item = json!({});
    let path = &worktree.path;
    let is_main_branch = main.is_some_and(|main| main.name == worktree.branch);
    if let Some(main) = main.filter(|_| !is_main_branch) {
        match main.state(repo, &worktree.commit) {
            Ok(state) => {
                item["merged"] = state.how().is_some().into();
                if let Some(how) = state.how() {
                    item["mergedBy"] = how.into();
                }
            }
            Err(_) => item["merged"] = Value::Null,
        }
    } else if main.is_none() {
        item["merged"] = Value::Null;
    }
    let admin = repo.admin(path).unwrap_or_else(|_| repo.common.clone());
    let looked = worktree::survey(repo, path, &admin, worktree)
        .and_then(|survey| Ok((survey.look(repo, path, Note::read(&admin).filled)?, survey)));
    let skip = match looked {
        Ok((found, survey)) => {
            item["uncommitted"] = survey.uncommitted().into();
            item["ignored"] = show_found(&found, worktree.is_main);
            item["size"] = found.bytes.into();
            survey.ignored.into_iter().collect()
        }
        Err(err) => {
            item["problem"] = format!("{err:#}").into();
            Default::default()
        }
    };
    let ignored = item["size"].as_u64().unwrap_or(0);
    item["size"] = (ignored + crate::at_risk::measure(path, &skip)).into();
    item
}

/// More than this nobody wants to read in a list.
const NAMED: usize = 20;

/// The files that git or snapshots leave out. Nothing is only in the main worktree
/// that anybody would remove.
pub fn show_found(found: &crate::at_risk::Found, is_main: bool) -> Value {
    let mut item = json!({
        "files": found.files,
        "bytes": found.bytes,
        "canBeMadeAgain": found.again,
    });
    if !is_main {
        item["onlyHere"] = found.at_risk.iter().take(NAMED).cloned().collect();
        item["onlyHereCount"] = found.at_risk.len().into();
        item["onlyHereBytes"] = found.at_risk_bytes.into();
    }
    item
}

/// A removed worktree that can come back.
fn show_kept(info: &Info) -> Value {
    let mut item = json!({
        "id": info.id,
        "path": shown(&info.path),
        "branch": or_null(info.branch.clone()),
        "commit": info.commit,
        "removedAt": info.removed_at,
        "keptUntil": info.until(),
        "onlyHere": info.at_risk,
        "onlyHereCount": info.at_risk_count,
        "onlyHereBytes": info.at_risk_bytes,
        "notKept": info.again,
    });
    if info.is_returning() {
        item["unfinished"] = true.into();
    }
    item
}

fn spares(repo: &Repo) -> Value {
    let settings = spare::settings(repo);
    let mut state = json!({
        "ready": spare::count(repo),
        "wanted": settings.as_ref().map_or(0, |settings| settings.count),
        "included": settings.as_ref().map_or(Vec::new(), |settings| settings.include.clone()),
    });
    if settings.is_some_and(|settings| !settings.packages) {
        state["packages"] = false.into();
    }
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
    let how = Removal {
        force: call.has("force"),
        no_backup: call.has("no-backup"),
    };
    let kept = worktree::remove(&repo, path, &how, &call.session.folder)?;
    spare::tidy_later(&repo);
    let mut reply = Reply::new().with("path", shown(path)).with("removed", true);
    if let Some(info) = kept {
        reply.set("kept", show_kept(&info));
        let undo = format!("codelapse worktree restore \"{}\"", shown(&info.path));
        reply.set(
            "message",
            kept_message(info.at_risk_count, info.until(), &info.again, &undo),
        );
    }
    Ok(reply)
}

/// What people have to know once something was removed. The same for copies.
pub fn kept_message(count: usize, until: i64, again: &[String], undo: &str) -> String {
    let what = match count {
        0 => "What was only there is kept".into(),
        1 => "1 file or folder that was only there is kept".into(),
        _ => format!("{count} files that were only there are kept"),
    };
    let day = crate::dates::day(until);
    let again = match again {
        [] => String::new(),
        _ => format!(
            " Not kept, as a tool makes them again: {}.",
            crate::util::name_some(again)
        ),
    };
    format!("{what} until {day}.{again} Undo with: {undo}")
}

fn run_restore(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let typed = call.arg(0);
    let other = call.text("path").map(|path| call.session.typed_path(path));
    let other = other.as_deref().map(|path| path.trim_end_matches('/'));
    let full = call.session.typed_path(typed);
    let back = kept::restore(
        &repo,
        typed,
        full.trim_end_matches('/'),
        other,
        call.copies_packages(),
    )?;
    spare::tidy_later(&repo);
    let mut reply = Reply::new()
        .with("path", shown(&back.path))
        .with("branch", or_null(back.branch))
        .with("commit", back.commit)
        .with("port", back.port)
        .with("missing", back.missing.clone());
    if !back.missing.is_empty() {
        reply.set("message", missing_message(&back.missing, &back.partly));
    }
    if !back.warnings.is_empty() {
        reply.set("warnings", back.warnings);
    }
    Ok(reply)
}

pub fn missing_message(missing: &[String], partly: &[String]) -> String {
    let message = format!(
        "Not kept, as a tool makes them again: {}. Install or build again there",
        crate::util::name_some(missing)
    );
    match partly {
        [] => message,
        // npm ci, for example, deletes the folder first.
        _ => format!(
            "{message}. Files that you changed are back in {}, so copy those before you install",
            crate::util::name_some(partly)
        ),
    }
}

fn run_forget(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let typed = call.arg(0);
    let full = call.session.typed_path(typed);
    let info = kept::forget(&repo, typed, full.trim_end_matches('/'))?;
    spare::tidy_later(&repo);
    Ok(Reply::new()
        .with("path", shown(&info.path))
        .with("forgotten", true))
}

fn run_prepare(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    let count = call.number("count", 0)?.unwrap_or(1);
    let include = include(call, &repo)?;
    spare::prepare(&repo, count, include, call.copies_packages())?;
    Ok(Reply::new().with("spares", spares(&repo)))
}

fn run_tidy(call: &Call) -> Result<Reply> {
    let repo = Repo::find(call.workspace())?;
    spare::tidy(&repo)?;
    Ok(Reply::new().with("spares", spares(&repo)))
}
