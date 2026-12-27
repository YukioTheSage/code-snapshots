//! Copies of the project, for agents that work at the same time.

use crate::cli::agents::AGENTS;
use crate::cli::call::{Call, Reply, Session};
use crate::cli::command::{Command, Opt};
use crate::cli::show;
use crate::engine::bring::{Clash, Kept};
use crate::engine::copies::spares::{Extras, Included, MOST};
use crate::engine::copies::{
    self, Brought, Outcome, Project, Seen, carry, check_name, has_link_above,
};
use crate::engine::{Config, Store};
use crate::fs;
use crate::git::find_repository;
use crate::path::{base_name, is_full, is_safe, is_under, join, parent, shown};
use crate::util::run_later;
use crate::worktree;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const INCLUDE: Opt = Opt::value(
    "include",
    "paths",
    "Also copy these, which snapshots leave out, such as node_modules",
)
.short("i");
const DRY_RUN: Opt = Opt::flag("dry-run", "Only show what would change");

pub static COMMANDS: &[Command] = &[
    Command::new(
        "copy add",
        "<name>",
        "Make a copy of the project, in which an agent can work alone",
        run_add,
    )
    .options(&[
        Opt::value(
            "from",
            "snapshot",
            "Begin with this snapshot (default: the files as they are now)",
        ),
        Opt::value(
            "path",
            "folder",
            "Where to put it (default: <project>-copies/<name>, next to the project)",
        ),
        INCLUDE,
    ]),
    Command::new(
        "copy list",
        "",
        "List the copies, what was done in each, and which files several of them changed",
        run_list,
    )
    .alias("ls"),
    Command::new(
        "copy compare",
        "[name]",
        "Show what was changed in a copy, file by file, and by which agent",
        run_compare,
    )
    .options(&[Opt::flag(
        "content",
        "Also show the text that each file had before",
    )]),
    Command::new(
        "copy merge",
        "[name]",
        "Bring the work in a copy into the project, unless both changed the same lines",
        run_merge,
    )
    .options(&[DRY_RUN]),
    Command::new(
        "copy update",
        "[name]",
        "Bring what is new in the project into a copy, with both versions where they clash",
        run_update,
    )
    .options(&[DRY_RUN]),
    Command::new(
        "copy take",
        "[name]",
        "Bring what was done in another copy so far into this one, before either is merged",
        run_take,
    )
    .options(&[
        Opt::value(
            "copy",
            "name",
            "Which copy gets it (default: the one this is run in)",
        ),
        DRY_RUN,
    ]),
    Command::new(
        "copy settle",
        "<file>",
        "Solve a conflict in a copy by taking the version of one side",
        run_settle,
    )
    .options(&[
        Opt::value(
            "keep",
            "side",
            "\"copy\" for the version it had, \"project\" for the other one",
        ),
        Opt::value(
            "copy",
            "name",
            "Which copy (default: the one this is run in)",
        ),
    ]),
    Command::new(
        "copy remove",
        "<name>",
        "Delete a copy, unless it has work that is not in the project",
        run_remove,
    )
    .alias("rm")
    .options(&[Opt::flag("force", "Also when work in it would be lost").short("f")]),
    Command::new(
        "copy prepare",
        "",
        "Keep copies ready, so that the next ones take almost no time",
        run_prepare,
    )
    .options(&[
        Opt::value("count", "number", "How many; 0 stops it")
            .short("c")
            .default("1"),
        INCLUDE,
    ]),
    Command::new(
        "copy tidy",
        "",
        "Delete what stopped commands left, and make missing spare copies now",
        run_tidy,
    ),
];

/// The settings of another folder. What the command was given counts there too.
fn config_of(call: &Call, folder: &str) -> Result<Config> {
    let session = Session {
        folder: folder.to_owned(),
        workspace: folder.to_owned(),
        ..call.session.clone()
    };
    session.config()
}

fn open(call: &Call) -> Result<Project> {
    let config_of = |folder: &str| config_of(call, folder);
    let found = copies::find(&call.session.folder, &config_of);
    let folder = found.as_deref().unwrap_or(call.workspace());
    Project::open(folder, &config_of)
}

/// The copy that was named, or else the one the command was run in.
fn named(call: &Call, project: &Project) -> Result<String> {
    let typed = Some(call.arg(0)).filter(|name| !name.is_empty());
    let name = typed.map(str::to_owned).or_else(|| project.here.clone());
    name.context("Name a copy, or run this in one. \"codelapse copy list\" shows them")
}

// ---- add ----

fn run_add(call: &Call) -> Result<Reply> {
    let name = call.arg(0);
    check_name(name)?;
    let mut project = open_outside(call)?;
    let top = project.path().to_owned();
    let mut include = include(call, project.store())?;
    if include.is_empty() {
        // Without the option, a copy gets what the spares have.
        include = still_usable(&project, project.spares().wanted.include);
    }
    let path = place(call, &top, name)?;
    let (copy, extras) = project.add(name, &path, call.text("from"))?;
    let lacks_spares = project.lacks_spares();
    // Others can go on while the rest is copied.
    drop(project);

    let mut warnings = Vec::new();
    let settings = [".vscode/codelapse.json"];
    let own = settings
        .into_iter()
        .chain(AGENTS.iter().map(|agent| agent.file));
    for file in own {
        if let Err(err) = carry(&top, &path, file) {
            warnings.push(format!("Not copied: {file} ({err:#})"));
        }
    }
    let from_spare = extras.is_some();
    let included = add_included(&top, &path, &include, extras, &mut warnings);
    if let Err(err) = included {
        warnings.push(format!("Not all of --include was copied: {err:#}"));
    }
    if lacks_spares
        && std::env::var_os("CODELAPSE_NO_BACKGROUND").is_none()
        && let Err(err) = run_later(&top, &["copy", "tidy", "--silent"])
    {
        warnings.push(format!("The next spare copy was not started: {err}"));
    }
    let mut reply = Reply::new()
        .with("name", copy.name)
        .with("path", shown(&copy.path))
        .with("project", shown(&top))
        .with("from", copy.from)
        .with("fromSpare", from_spare)
        .with("included", include);
    if !warnings.is_empty() {
        reply.set("warnings", warnings);
    }
    Ok(reply)
}

/// In a larger repository a copy would show up as new files there.
fn folder_of_copies(top: &str) -> String {
    let around = find_repository(top).map_or(top.to_owned(), |found| found.top);
    format!("{around}-copies")
}

/// The project, for what cannot be done in a copy.
fn open_outside(call: &Call) -> Result<Project> {
    let project = open(call)?;
    if let Some(here) = &project.here {
        bail!(
            "This folder is copy {here} itself. Run this in the project: {}",
            shown(project.path())
        );
    }
    Ok(project)
}

/// Where the copy goes. The folder above it is made, and links are followed, so that
/// it is known by the same path from now on.
fn place(call: &Call, top: &str, name: &str) -> Result<String> {
    let path = match call.text("path") {
        Some(typed) => call.session.typed_path(typed),
        None => join(&folder_of_copies(top), name),
    };
    let path = path.trim_end_matches('/');
    let is_name = !matches!(base_name(path), "" | "." | "..");
    if !is_full(path) || parent(path).is_empty() || !is_name {
        bail!("{path} cannot be the folder of a copy");
    }
    if !worktree::is_free(path) {
        bail!("{path} exists already and is not empty");
    }
    let above = worktree::real_or_gone(parent(path))?;
    let place = join(&above, base_name(path));
    let is_inside =
        is_under(&place, top) || worktree::real_path(top).is_ok_and(|top| is_under(&place, &top));
    if is_inside {
        bail!("A copy cannot be inside the project. Name a folder somewhere else with --path");
    }
    fs::make_dirs(&above).with_context(|| format!("Cannot create {above}"))?;
    Ok(place)
}

fn can_be_included(path: &str) -> bool {
    is_safe(path) && !path.split('/').any(|name| name == ".snapshots")
}

fn is_in_snapshots(store: &Store, path: &str) -> bool {
    let last = store.newest_full_snapshot();
    last.is_some_and(|last| store.find_entry(&last.root, path).is_some())
}

/// What can still be included of what was named earlier.
fn still_usable(project: &Project, mut include: Vec<String>) -> Vec<String> {
    include.retain(|path| {
        can_be_included(path)
            && fs::exists(&join(project.path(), path))
            && !is_in_snapshots(project.store(), path)
    });
    include
}

fn include(call: &Call, store: &Store) -> Result<Vec<String>> {
    let mut include = Vec::new();
    for typed in call.list("include") {
        let path = call.inside(&typed)?;
        if !can_be_included(&path) {
            bail!("Cannot include {typed}");
        }
        if !fs::exists(&join(&store.workspace, &path)) {
            bail!("Cannot include {path}: it does not exist");
        }
        if is_in_snapshots(store, &path) {
            bail!("Cannot include {path}: snapshots have it, so the copy gets it anyway");
        }
        worktree::add_include(&mut include, &path);
    }
    Ok(include)
}

fn add_included(
    top: &str,
    to: &str,
    include: &[String],
    ready: Option<Extras>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let extras = if include.is_empty() {
        Vec::new()
    } else {
        worktree::look_at_all(top, include, to)?
    };
    let mut all = Vec::new();
    for extra in &extras {
        // What was made in advance is only right if nothing was installed or built since.
        let is_moved = ready.as_ref().is_some_and(|ready| {
            let mut included = ready.included.iter();
            let is_same = included.any(|one| one.path == extra.path && one.print == extra.print);
            is_same && move_into(&ready.folder, to, &extra.path)
        });
        if !is_moved {
            all.push(extra);
        }
    }
    if let Some(ready) = ready {
        // It is in no snapshot, and only takes up room.
        let _ = fs::remove_tree(&ready.folder);
    }
    warnings.extend(worktree::copy_extras(top, to, &all)?);
    for extra in &extras {
        worktree::files::move_links(top, to, &extra.links)?;
    }
    warnings.extend(worktree::python_warning(&extras));
    Ok(())
}

fn move_into(from: &str, to: &str, path: &str) -> bool {
    let place = join(to, path);
    !fs::exists(&place)
        && !has_link_above(to, path)
        && fs::make_dirs(parent(&place)).is_ok()
        && fs::rename_folder(&join(from, path), &place).is_ok()
}

// ---- spares ----

fn run_prepare(call: &Call) -> Result<Reply> {
    let count = call.number("count", 0)?.unwrap_or(1);
    let mut project = open_outside(call)?;
    let include = include(call, project.store())?;
    project.want_spares(count, include)?;
    let top = project.path().to_owned();
    drop(project);
    fill_up(call, &top)?;
    Ok(Reply::new().with("spares", spares(&open(call)?)))
}

fn run_tidy(call: &Call) -> Result<Reply> {
    let top = open(call)?.path().to_owned();
    if let Err(err) = fill_up(call, &top) {
        // It mostly runs where nobody sees what it says.
        open(call)?.note_problem(format!("{err:#}"))?;
        return Err(err);
    }
    Ok(Reply::new().with("spares", spares(&open(call)?)))
}

/// Makes the spares that are missing. Others can use the project meanwhile.
fn fill_up(call: &Call, top: &str) -> Result<()> {
    let config_of = |folder: &str| config_of(call, folder);
    // Some can be used while this is at work, but it must not go on for ever.
    for _ in 0..MOST * 2 {
        let project = Project::open(top, &config_of)?;
        let wanted = project.spares().wanted;
        if wanted.count == 0 {
            break;
        }
        let include = still_usable(&project, wanted.include);
        drop(project);
        let extras = worktree::look_at_all(top, &include, "")?;
        let included: Vec<_> = extras
            .iter()
            .map(|extra| Included {
                path: extra.path.clone(),
                print: extra.print.clone(),
            })
            .collect();

        let mut project = Project::open(top, &config_of)?;
        let above = worktree::real_or_gone(&folder_of_copies(top))?;
        fs::make_dirs(&above).with_context(|| format!("Cannot create {above}"))?;
        let Some(mut spare) = project.start_spare(&above, &included)? else {
            break;
        };
        drop(project);
        spare.write()?;
        if !extras.is_empty() {
            let all: Vec<_> = extras.iter().collect();
            let problems = worktree::copy_extras(top, &spare.extras_folder()?, &all)?;
            if let Some(problem) = problems.first() {
                bail!("{problem}");
            }
            spare.set_included(included);
        }
        Project::open(top, &config_of)?.finish_spare(spare)?;
    }
    Ok(())
}

fn spares(project: &Project) -> Value {
    let count = project.spares();
    let mut state = json!({
        "ready": count.ready,
        "wanted": count.wanted.count,
        "included": count.wanted.include,
    });
    if !count.problem.is_empty() {
        state["problem"] = count.problem.into();
    }
    state
}

// ---- list ----

/// More than this nobody wants to read in a list.
const NAMED: usize = 20;

fn run_list(call: &Call) -> Result<Reply> {
    if !has_store(call)? {
        // Looking must not leave a store in a project that has none.
        return Ok(Reply::new()
            .with("project", call.workspace())
            .with("copies", json!([]))
            .with("changedInSeveral", json!([]))
            .with("spares", json!({ "ready": 0, "wanted": 0, "included": [] })));
    }
    let mut project = open(call)?;
    let seen = project.look(&|folder| config_of(call, folder))?;
    let mut changed_in: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for Seen { copy, found } in &seen {
        for path in found.iter().flat_map(|work| &work.changed) {
            changed_in.entry(path).or_default().push(&copy.name);
        }
    }
    let overlaps: Value = changed_in
        .iter()
        .filter(|(_, copies)| copies.len() > 1)
        .map(|(path, copies)| json!({ "path": path, "copies": copies }))
        .collect();
    let here = project.here.as_deref();
    let shown_all: Value = seen.iter().map(|seen| show_copy(seen, here)).collect();
    Ok(Reply::new()
        .with("project", shown(project.path()))
        .with("copies", shown_all)
        .with("changedInSeveral", overlaps)
        .with("spares", spares(&project)))
}

fn show_copy(seen: &Seen, here: Option<&str>) -> Value {
    let copy = &seen.copy;
    let mut item = json!({
        "name": copy.name,
        "path": shown(&copy.path),
        "createdAt": copy.created_at,
        "from": copy.from,
        "current": here == Some(&copy.name),
    });
    match &seen.found {
        Ok(work) => {
            item["changedCount"] = work.changed.len().into();
            item["changed"] = work.changed.iter().take(NAMED).cloned().collect();
            item["newInProject"] = work.behind.into();
            if let Some(at) = work.changed_at {
                item["changedAt"] = at.into();
            }
            if !work.agents.is_empty() {
                item["agents"] = titles(&work.agents);
            }
            if !work.under_way.is_empty() {
                item["underWay"] = work.under_way.clone().into();
            }
            if !work.unsettled.is_empty() {
                let two = work.unsettled.iter();
                item["twoVersionsIn"] = two.map(|one| one.path.clone()).collect();
            }
            let two = work.unsettled.iter().map(|one| {
                let mut open = json!({ "path": one.path });
                if !one.beside.is_empty() {
                    open["projectVersion"] = one.beside.as_str().into();
                }
                if !one.from.is_empty() {
                    open["from"] = one.from.as_str().into();
                }
                open
            });
            let undecided = work.undecided.iter();
            let undecided = undecided.map(|one| {
                let mut open = json!({ "path": one.path, "deletedIn": one.deleted_in });
                if !one.from.is_empty() {
                    open["from"] = one.from.as_str().into();
                }
                open
            });
            let open: Vec<_> = two.chain(undecided).collect();
            if !open.is_empty() {
                item["conflicts"] = open.into();
            }
        }
        Err(err) => item["problem"] = format!("{err:#}").into(),
    }
    item
}

fn has_store(call: &Call) -> Result<bool> {
    let config_of = |folder: &str| config_of(call, folder);
    if copies::find(&call.session.folder, &config_of).is_some() {
        return Ok(true);
    }
    let location = &call.config()?.location;
    Ok(fs::exists(&join(
        &join(call.workspace(), location),
        "store",
    )))
}

/// The names of agents as people know them.
fn titles(names: &[String]) -> Value {
    let title = |name: &String| {
        let agent = AGENTS.iter().find(|agent| agent.name == name);
        agent.map_or(name.as_str(), |agent| agent.title).to_owned()
    };
    names.iter().map(title).collect()
}

// ---- compare ----

fn run_compare(call: &Call) -> Result<Reply> {
    /// Counting lines takes longer than all the rest.
    const SHOWN: usize = 500;
    let mut project = open(call)?;
    let name = named(call, &project)?;
    let found = project.compare(&name, SHOWN, &|folder| config_of(call, folder))?;
    let files = found.files.iter().take(SHOWN).map(|file| {
        let mut item = json!({
            "path": file.path,
            "status": match (file.is_new, file.is_gone) {
                (true, _) => "added",
                (_, true) => "deleted",
                _ => "modified",
            },
        });
        if let Some((added, removed)) = file.lines() {
            item["linesAdded"] = added.into();
            item["linesRemoved"] = removed.into();
        }
        if !file.agents.is_empty() {
            item["agents"] = titles(&file.agents);
        }
        if call.has("content") {
            item["before"] = file.before.clone().into();
        }
        item
    });
    Ok(Reply::new()
        .with("copy", found.copy.name.as_str())
        .with("path", shown(&found.copy.path))
        .with("project", shown(project.path()))
        .with("total", found.files.len())
        .with("files", files.collect::<Value>()))
}

// ---- settle ----

fn run_settle(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let keep_copy = match call.text("keep") {
        Some("copy") => true,
        Some("project") => false,
        _ => bail!("Say which version to take, with --keep copy or --keep project"),
    };
    let name = call.text("copy").map(str::to_owned);
    let name = name.or_else(|| project.here.clone());
    let name = name.context("Name the copy with --copy, or run this in one")?;
    // As the lists of conflicts show it, from the top of the copy.
    let file = call.arg(0).replace('\\', "/");
    let file = file.trim_start_matches("./");
    let done = project.settle(&name, file, keep_copy, &|folder| config_of(call, folder))?;
    let mut reply = Reply::new()
        .with("copy", done.copy.name.as_str())
        .with("path", shown(&done.copy.path))
        .with("file", file)
        .with("kept", call.text("keep"))
        .with("conflictsLeft", done.left);
    if let Some(snapshot) = &done.snapshot {
        reply.set("snapshot", show::snapshot(snapshot));
    }
    Ok(reply)
}

// ---- merge and update ----

fn run_merge(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let name = named(call, &project)?;
    let for_show = call.has("dry-run");
    let brought = project.merge(&name, &|folder| config_of(call, folder), for_show)?;
    let name = &brought.copy.name;
    let mut reply = show_brought(&project, &brought);
    match brought.outcome {
        Outcome::Unsettled => fail_unsettled(&mut reply, name),
        Outcome::Refused => {
            reply.fail();
            let outside = brought.clashes.iter().filter(|clash| clash.is_outside);
            let outside: Vec<_> = outside.map(|clash| clash.path.clone()).collect();
            let error = if outside.is_empty() {
                format!(
                    "Nothing was changed. The project and the copy both changed the files in conflicts. Get both versions into the copy with: codelapse copy update {name}. Settle them there, and merge again"
                )
            } else {
                format!(
                    "Nothing was changed. In the project, something that snapshots leave out is in the place of {}. Move it away there, or use another name in the copy, and merge again",
                    crate::util::name_some(&outside)
                )
            };
            reply.set("error", error);
        }
        Outcome::Done if !for_show => {
            let count = count(&brought);
            reply.set(
                "message",
                match count {
                    0 => format!(
                        "The project already has all the work of copy {name}{}",
                        carried(&brought)
                    ),
                    _ => format!(
                        "Merged copy {name}: {}{}{}",
                        files(count),
                        carried(&brought),
                        along(&brought)
                    ),
                },
            );
        }
        Outcome::Done => {}
    }
    Ok(reply.with_cleaned(project.store()))
}

fn run_update(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let name = named(call, &project)?;
    let for_show = call.has("dry-run");
    let brought = project.update(&name, &|folder| config_of(call, folder), for_show)?;
    let name = &brought.copy.name;
    let mut reply = show_brought(&project, &brought);
    match brought.outcome {
        Outcome::Unsettled => fail_unsettled(&mut reply, name),
        Outcome::Refused => {
            reply.fail();
            reply.set(
                "error",
                "Nothing was changed, because of the files in conflicts",
            );
        }
        Outcome::Done if !for_show => {
            let count = count(&brought);
            let text = match (count, brought.clashes.is_empty()) {
                (0, true) => format!("Copy {name} already has everything from the project"),
                (_, true) => format!("Updated copy {name}: {}", files(count)),
                (_, false) => format!(
                    "Updated copy {name}: {}. Both sides changed the files in conflicts. Settle them before you merge",
                    files(count)
                ),
            };
            reply.set("message", text);
        }
        Outcome::Done => {}
    }
    Ok(reply)
}

fn run_take(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let into = call.text("copy").map(str::to_owned);
    let into = into.or_else(|| project.here.clone());
    let into =
        into.context("Run this in the copy that is to get it, or name that one with --copy")?;
    let others = project.others(&into);
    let from = match (call.arg(0), &others[..]) {
        ("", [only]) => only.clone(),
        ("", []) => bail!("There is no other copy to take from"),
        ("", _) => bail!(
            "Name the copy to take from. There are: {}",
            others.join(", ")
        ),
        (name, _) => name.to_owned(),
    };
    let for_show = call.has("dry-run");
    let config_of = |folder: &str| config_of(call, folder);
    let brought = project.take(&into, &from, &config_of, for_show)?;
    let name = &brought.copy.name;
    let mut reply = show_brought(&project, &brought);
    reply.set("from", from.as_str());
    match brought.outcome {
        Outcome::Unsettled => fail_unsettled(&mut reply, name),
        Outcome::Refused => {
            reply.fail();
            reply.set(
                "error",
                "Nothing was changed, because of the files in conflicts",
            );
        }
        Outcome::Done if !for_show => {
            let count = count(&brought);
            let text = match (count, brought.clashes.is_empty()) {
                (0, true) => format!("Copy {name} already has everything from copy {from}"),
                (_, true) if brought.is_from_at_work => format!(
                    "Took {} from copy {from}. Its agent is still at work, so some of it may be half done. If something in it is broken, leave that alone and run this again later",
                    files(count)
                ),
                (_, true) => format!("Took {} from copy {from}", files(count)),
                (_, false) => format!(
                    "Took {} from copy {from}. Both changed the files in conflicts. Settle them before you go on",
                    files(count)
                ),
            };
            reply.set("message", text);
        }
        Outcome::Done => {}
    }
    Ok(reply)
}

/// Why a merge brings less than was done in the copy.
fn carried(brought: &Brought) -> String {
    let names = brought.carried_by.join(", ");
    match brought.carried_by.len() {
        0 => String::new(),
        1 => format!(". Some of its work came earlier, with copy {names}, which had taken it"),
        _ => format!(". Some of its work came earlier, with copies {names}, which had taken it"),
    }
}

/// What a merge brought besides the work of its own copy, which nobody may expect.
fn along(brought: &Brought) -> String {
    if brought.along.is_empty() {
        return String::new();
    }
    let copies = |names: &[&str]| {
        let word = if names.len() == 1 { "copy" } else { "copies" };
        format!("{word} {}", names.join(", "))
    };
    let all: Vec<&str> = brought.along.iter().map(|one| &one.name[..]).collect();
    let at_work = brought.along.iter().filter(|one| one.is_at_work);
    let at_work: Vec<&str> = at_work.map(|one| &one.name[..]).collect();
    let mut text = format!(
        ". It had taken work from {}, which is now in the project too",
        copies(&all)
    );
    if !at_work.is_empty() {
        text += &format!(
            ". Agents are still at work in {}, so that part may be half done until it is merged as well. Tell the user",
            copies(&at_work)
        );
    }
    text
}

fn fail_unsettled(reply: &mut Reply, name: &str) {
    reply.fail();
    reply.set(
        "error",
        format!(
            "Nothing was changed. Copy {name} still has two versions of the files in conflicts. Choose what counts, and delete the lines or the file named there"
        ),
    );
}

fn count(brought: &Brought) -> usize {
    brought.added.len() + brought.modified.len() + brought.deleted.len()
}

fn files(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

fn show_brought(project: &Project, brought: &Brought) -> Reply {
    let mut reply = Reply::new()
        .with("copy", brought.copy.name.as_str())
        .with("path", shown(&brought.copy.path))
        .with("project", shown(project.path()))
        .with(
            "changes",
            json!({
                "added": brought.added,
                "modified": brought.modified,
                "deleted": brought.deleted,
            }),
        );
    if !brought.merged.is_empty() {
        reply.set("mergedByLine", brought.merged.clone());
    }
    if !brought.moved.is_empty() {
        let moved = brought.moved.iter();
        let moved = moved.map(|moved| json!({ "from": moved.from, "to": moved.to }));
        reply.set("followedRenames", moved.collect::<Value>());
    }
    if !brought.clashes.is_empty() {
        let clashes = brought.clashes.iter();
        reply.set("conflicts", clashes.map(show_clash).collect::<Value>());
    }
    if !brought.along.is_empty() {
        let along = brought.along.iter();
        let along = along.map(|one| json!({ "copy": one.name, "isAtWork": one.is_at_work }));
        reply.set("alsoFrom", along.collect::<Value>());
    }
    if let Some(snapshot) = &brought.snapshot {
        reply.set("snapshot", show::snapshot(snapshot));
    }
    reply.with_skipped(&brought.skipped)
}

fn show_clash(clash: &Clash) -> Value {
    let mut item = json!({ "path": clash.path, "reason": clash.reason });
    if clash.is_outside {
        item["leftOutOfSnapshots"] = true.into();
    }
    if let Some(side) = clash.deleted_in {
        item["deletedIn"] = side.into();
    }
    match &clash.kept {
        Some(Kept::InFile) => {
            item["settle"] =
                "Both versions are in the file. Edit it, and delete the lines with <<<<<<<, ======= and >>>>>>>".into();
        }
        Some(Kept::Beside(path)) => {
            item["projectVersion"] = path.as_str().into();
            item["settle"] =
                "The other version is in projectVersion. Take over what you need, and delete that file".into();
        }
        Some(Kept::Only) => {
            item["settle"] =
                "The version that was changed is in the copy. Delete it if the file is to go"
                    .into();
        }
        None => {}
    }
    item
}

// ---- remove ----

fn run_remove(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let folder = &call.session.folder;
    let here = worktree::real_path(folder).unwrap_or_else(|_| folder.clone());
    let config = |folder: &str| config_of(call, folder);
    let copy = project.remove(call.arg(0), call.has("force"), &here, &config)?;
    // The folder for all copies goes with the last one.
    if parent(&copy.path).ends_with("-copies") {
        let _ = fs::remove_dir(parent(&copy.path));
    }
    Ok(Reply::new()
        .with("name", copy.name)
        .with("path", shown(&copy.path))
        .with("removed", true))
}
