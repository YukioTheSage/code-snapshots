//! Copies of the project, for agents that work at the same time.

use crate::cli::agents::AGENTS;
use crate::cli::call::{Call, Reply, Session};
use crate::cli::command::{Command, Opt};
use crate::cli::commands::worktree::{
    DETAILS, NO_BACKUP, NO_PACKAGES, NO_SETUP, kept_message, missing_message, show_found,
};
use crate::cli::show;
use crate::engine::bring::{Clash, Kept};
use crate::engine::copies::listed::listed;
use crate::engine::copies::removed::Removed;
use crate::engine::copies::spares::{Extras, Included, MOST, extras_in};
use crate::engine::copies::{
    self, Brought, Outcome, Project, Seen, carry, check_name, has_link_above,
};
use crate::engine::{Config, Hash, Kind, Store, TreeEntry};
use crate::fs;
use crate::git::find_repository;
use crate::packages::{self, Given, Packages};
use crate::path::{base_name, is_full, is_safe, is_under, join, parent, shown};
use crate::setup::{self, Note};
use crate::util::{crash_point, run_later, start_threads};
use crate::worktree;
use crate::worktree::files::Extra;
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const INCLUDE: Opt = Opt::value(
    "include",
    "paths",
    "Also copy these, which snapshots leave out, such as .env",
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
        NO_PACKAGES,
        NO_SETUP,
    ]),
    Command::new(
        "copy list",
        "",
        "List the copies, what was done in each, and which files several of them changed",
        run_list,
    )
    .alias("ls")
    .options(&[DETAILS]),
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
        "Remove a copy, unless it has work that is not in the project. What exists only there is kept for 30 days",
        run_remove,
    )
    .alias("rm")
    .options(&[
        Opt::flag("force", "Also with work that is not in the project, which is kept too")
            .short("f"),
        NO_BACKUP,
    ]),
    Command::new(
        "copy restore",
        "[name]",
        "Bring a removed copy back (default: the last one)",
        run_restore,
    )
    .alias("undo")
    .options(&[
        Opt::value("as", "name", "Give it another name"),
        Opt::value(
            "path",
            "folder",
            "Where to put it (default: where it was)",
        ),
    ]),
    Command::new(
        "copy forget",
        "<name>",
        "Delete for good what was kept of a removed copy",
        run_forget,
    ),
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
        NO_PACKAGES,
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
    let mut has_packages = call.copies_packages();
    if include.is_empty() {
        // Without the option, a copy gets what the spares have.
        let wanted = project.spares().wanted;
        has_packages &= wanted.count == 0 || wanted.packages;
        include = still_usable(&project, wanted.include);
    }
    add_listed(call, project.store(), &mut include)?;
    let path = place(call, &top, name)?;
    let (copy, extras) = project.add(name, &path, call.text("from"))?;
    // While others wait, so that no two get the same.
    let port = project.give_port(&copy.path, None);
    let notes = project.notes(&copy.path);
    let lacks_spares = project.lacks_spares();
    let folders = match has_packages {
        true => package_folders(project.store(), &copy.from, &include),
        false => Vec::new(),
    };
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
    let packages = Packages::look(&top, &folders, &path);
    let stage = stage(call, &path);
    let given = stage.and_then(|stage| {
        add_included(
            [&top, &path, &stage],
            &include,
            packages,
            extras,
            &mut warnings,
        )
    });
    let mut given = given.unwrap_or_else(|err| {
        warnings.push(format!("Not everything was copied: {err:#}"));
        Given::default()
    });
    Note::complete(port, &notes);
    if lacks_spares
        && std::env::var_os("CODELAPSE_NO_BACKGROUND").is_none()
        && let Err(err) = run_later(&top, &["copy", "tidy", "--silent"])
    {
        warnings.push(format!("The next spare copy was not started: {err}"));
    }
    let setup = run_setup(call, &top, &path, &notes, port, &given);
    if let Some(answer) = &setup {
        warnings.extend(setup::warning(answer));
        given.look_again(&top, &path);
    }
    if setup.as_ref().is_none_or(|answer| answer["ok"] == true) {
        warnings.extend(given.advice(setup.is_some()));
    }
    let mut reply = Reply::new()
        .with("name", copy.name)
        .with("path", shown(&copy.path))
        .with("project", shown(&top))
        .with("from", copy.from)
        .with("fromSpare", from_spare)
        .with("included", include)
        .with("packages", given.show())
        .with("port", port);
    if let Some(answer) = setup {
        reply.set("setup", answer);
    }
    if !warnings.is_empty() {
        reply.set("warnings", warnings);
    }
    Ok(reply)
}

/// Runs the command that the user saved for the project, if there is one.
fn run_setup(
    call: &Call,
    top: &str,
    path: &str,
    notes: &str,
    port: Option<u16>,
    given: &Given,
) -> Option<Value> {
    if call.has("no-setup") {
        return None;
    }
    let run = || -> Result<Option<Value>> {
        let project = setup::project_of(top)?;
        let Some(command) = setup::command_of(&project)? else {
            return Ok(None);
        };
        let place = setup::Place {
            folder: path,
            notes,
            project: top,
            port,
        };
        setup::run(&place, &command, Some((given, top))).map(Some)
    };
    run().unwrap_or_else(|err| Some(json!({ "ok": false, "error": format!("{err:#}") })))
}

/// Adds what .worktreeinclude names, as for worktrees.
fn add_listed(call: &Call, store: &Store, include: &mut Vec<String>) -> Result<()> {
    for path in listed(store, &config_of(call, &store.workspace)?)? {
        if can_be_included(&path) && !is_in_snapshots(store, &path) {
            worktree::add_include(include, &path);
        }
    }
    Ok(())
}

/// Each package.json in a snapshot, and what it has in node_modules itself.
fn package_files(store: &Store, folder: &Hash, path: &str) -> Result<Vec<String>> {
    let entries = store.read_tree(folder)?;
    let is_wanted =
        |entry: &TreeEntry| entry.name == "package.json" || base_name(path) == "node_modules";
    let (folders, files): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|entry| entry.kind == Kind::Dir && !is_wanted(entry));
    let mut found: Vec<String> = files
        .iter()
        .filter(|entry| is_wanted(entry))
        .map(|entry| join(path, &entry.name))
        .collect();
    let inside = folders
        .par_iter()
        .map(|entry| package_files(store, &entry.hash, &join(path, &entry.name)));
    for files in inside.collect::<Result<Vec<_>>>()? {
        found.extend(files);
    }
    Ok(found)
}

/// The folders with packages that come along without being named: those next to a
/// package.json in the snapshot, if snapshots leave them out.
fn package_folders(store: &Store, snapshot: &str, include: &[String]) -> Vec<String> {
    start_threads();
    let found = store.snapshot(snapshot);
    let found = found.and_then(|snapshot| package_files(store, &snapshot.root, "").ok());
    let files = found.unwrap_or_default();
    let mut folders = packages::beside(&store.workspace, files.iter().map(String::as_str));
    folders.retain(|path| !is_in_snapshots(store, path));
    packages::not_in(&mut folders, include);
    folders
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

/// Where packages are put until they are complete.
fn stage(call: &Call, copy: &str) -> Result<String> {
    Ok(extras_in(copy, &config_of(call, copy)?))
}

fn add_included(
    [top, to, stage]: [&str; 3],
    include: &[String],
    packages: Packages,
    ready: Option<Extras>,
    warnings: &mut Vec<String>,
) -> Result<Given> {
    let extras = if include.is_empty() {
        Vec::new()
    } else {
        worktree::look_at_all(top, include, to)?
    };
    // What was made in advance is only right if nothing was installed or built since.
    let is_moved = |extra: &&Extra| {
        ready.as_ref().is_some_and(|ready| {
            let mut included = ready.included.iter();
            let is_same = included.any(|one| one.path == extra.path && one.print == extra.print);
            // Its links still lead into the project. In the copy they may never do that,
            // also not if this is stopped.
            is_same
                && worktree::files::move_links(top, &ready.folder, to, &extra.links).is_ok()
                && move_into(&ready.folder, to, &extra.path)
                && {
                    crash_point();
                    true
                }
        })
    };
    let all: Vec<&Extra> = extras.iter().filter(|extra| !is_moved(extra)).collect();
    let packed: Vec<&Extra> = packages.extras().collect();
    // The one at the top comes last. Without it, tools see that something is missing.
    let has = packed.into_iter().rev().filter(is_moved);
    let has: Vec<String> = has.map(|extra| extra.path.clone()).collect();
    if let Some(ready) = ready {
        // It is in no snapshot, and only takes up room.
        let _ = fs::remove_tree(&ready.folder);
    }
    warnings.extend(worktree::copy_extras(top, to, &all)?);
    for extra in &extras {
        worktree::files::move_links(top, to, to, &extra.links)?;
    }
    warnings.extend(worktree::python_warning(&extras));
    let target = packages::Target {
        to,
        stage: Some(stage),
        has: &has,
        own: &[],
        drop: &|path| Ok(fs::remove_tree(path)?),
    };
    let given = packages::give(top, packages, &target);
    let _ = fs::remove_tree(stage);
    let mut given = given?;
    if warnings.is_empty() {
        given.note_named(top, to, &extras);
    }
    warnings.append(&mut given.warnings);
    Ok(given)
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
    project.want_spares(count, include, call.copies_packages())?;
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
        let mut include = still_usable(&project, wanted.include);
        add_listed(call, project.store(), &mut include)?;
        let last = project.store().newest_full_snapshot();
        let folders = match last.filter(|_| wanted.packages) {
            Some(last) => package_folders(project.store(), &last.id, &include),
            None => Vec::new(),
        };
        drop(project);
        let extras = worktree::look_at_all(top, &include, "")?;
        let packages = Packages::look(top, &folders, "");
        let included: Vec<_> = extras
            .iter()
            .chain(packages.extras())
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
        if !included.is_empty() {
            let folder = spare.extras_folder()?;
            packages.copy(top, &folder)?;
            let all: Vec<_> = extras.iter().collect();
            let problems = worktree::copy_extras(top, &folder, &all)?;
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
    if count.wanted.count > 0 && !count.wanted.packages {
        state["packages"] = false.into();
    }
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
            .with("spares", json!({ "ready": 0, "wanted": 0, "included": [] }))
            .with("removed", json!([])));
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
    let show = |seen: &Seen| {
        let mut item = show_copy(seen, here);
        let (note, setup) = project.note_of(seen);
        if let Some(port) = note.port {
            item["port"] = port.into();
        }
        if let Some(state) = setup {
            item["setup"] = state.into();
        }
        if call.has("details")
            && let Ok((found, known)) =
                project.look_at_left_out(&seen.copy, &|folder| config_of(call, folder))
        {
            item["size"] = (known + found.bytes).into();
            item["ignored"] = show_found(&found, false);
        }
        item
    };
    let shown_all: Value = seen.iter().map(show).collect();
    let removed: Value = project.removed().into_iter().map(show_removed).collect();
    Ok(Reply::new()
        .with("project", shown(project.path()))
        .with("copies", shown_all)
        .with("changedInSeveral", overlaps)
        .with("spares", spares(&project))
        .with("removed", removed))
}

/// A removed copy that can come back.
fn show_removed(removed: &Removed) -> Value {
    let mut item = json!({
        "id": removed.copy.id,
        "name": removed.copy.name,
        "path": shown(&removed.copy.path),
        "removedAt": removed.removed_at,
        "keptUntil": removed.until(),
        "onlyHere": removed.at_risk,
        "onlyHereCount": removed.at_risk_count,
        "onlyHereBytes": removed.at_risk_bytes,
        "notKept": removed.again,
    });
    if removed.is_returning() {
        item["unfinished"] = true.into();
    }
    item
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
                        "The project already has all the work of copy {name}{}{}",
                        carried(&brought),
                        gone_by_git(&brought)
                    ),
                    _ => format!(
                        "Merged copy {name}: {}{}{}{}",
                        files(count),
                        carried(&brought),
                        along(&brought),
                        gone_by_git(&brought)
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
            reply.set("message", text + &gone_by_git(&brought));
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

/// Why a merge brings work again that was merged before.
fn gone_by_git(brought: &Brought) -> String {
    match &brought.gone_by_git[..] {
        [] => String::new(),
        gone => format!(
            ". Git had taken merged work out of the project, in {}. That counts as not merged, and is still in the copies",
            crate::util::name_some(gone)
        ),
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
    if !brought.gone_by_git.is_empty() {
        reply.set("takenBackByGit", brought.gone_by_git.clone());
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

// ---- remove and bring back ----

fn run_remove(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let folder = &call.session.folder;
    let here = worktree::real_path(folder).unwrap_or_else(|_| folder.clone());
    let config = |folder: &str| config_of(call, folder);
    let (force, for_good) = (call.has("force"), call.has("no-backup"));
    let (copy, kept) = project.remove(call.arg(0), force, for_good, &here, &config)?;
    remove_empty_folder(&copy.path);
    let mut reply = Reply::new()
        .with("name", copy.name.as_str())
        .with("path", shown(&copy.path))
        .with("removed", true);
    if let Some(kept) = kept {
        reply.set("kept", show_removed(&kept));
        let undo = format!("codelapse copy restore {}", copy.name);
        let message = kept_message(kept.at_risk_count, kept.until(), &kept.again, &undo);
        reply.set("message", message);
    }
    Ok(reply)
}

/// The folder for all copies goes with the last one.
fn remove_empty_folder(path: &str) {
    if parent(path).ends_with("-copies") {
        let _ = fs::remove_dir(parent(path));
    }
}

fn run_restore(call: &Call) -> Result<Reply> {
    let mut project = open_outside(call)?;
    let path = match call.text("path") {
        Some(_) => Some(place(call, project.path(), call.arg(0))?),
        None => None,
    };
    let config = |folder: &str| config_of(call, folder);
    let mut back = project.restore(call.arg(0), call.text("as"), path.as_deref(), &config)?;
    let mut warnings = Vec::new();
    let last = project.store().newest_full_snapshot();
    if !back.missing.is_empty()
        && call.copies_packages()
        && let Some(last) = last
    {
        let mut folders = package_folders(project.store(), &last.id, &[]);
        folders.retain(|folder| back.missing.contains(folder));
        let (top, path) = (project.path().to_owned(), &back.copy.path);
        // Others can go on while they are copied.
        drop(project);
        let stage = stage(call, path)?;
        let _ = fs::remove_tree(&stage);
        let target = packages::Target {
            to: path,
            stage: Some(&stage),
            has: &[],
            own: &back.own,
            drop: &|_| Ok(()),
        };
        let brought = packages::bring_again(&top, &target, &folders, &mut warnings);
        for all in [&mut back.missing, &mut back.partly] {
            all.retain(|folder| !brought.contains(folder));
        }
        let _ = fs::remove_tree(&stage);
    }
    let mut reply = Reply::new()
        .with("name", back.copy.name)
        .with("path", shown(&back.copy.path))
        .with("port", back.port)
        .with("missing", back.missing.clone());
    if !back.missing.is_empty() {
        reply.set("message", missing_message(&back.missing, &back.partly));
    }
    if !warnings.is_empty() {
        reply.set("warnings", warnings);
    }
    Ok(reply.with_skipped(&back.skipped))
}

fn run_forget(call: &Call) -> Result<Reply> {
    let mut project = open(call)?;
    let removed = project.forget(call.arg(0))?;
    remove_empty_folder(&removed.copy.path);
    Ok(Reply::new()
        .with("name", removed.copy.name)
        .with("forgotten", true))
}
