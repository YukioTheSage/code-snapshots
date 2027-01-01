//! Git hooks that take a snapshot before a rebase, a merge and a push. They
//! never stop git: if the snapshot fails, they say so and git goes on. A hook
//! that was there is kept as <hook>.codelapse-original and runs first; what it
//! answers counts.
//!
//! All worktrees of a repository share the hooks, and git runs them at the top of
//! one. A hook therefore knows the projects by their way from there.
//!
//! Git runs none for a fast-forward merge, and none with --no-verify.

use crate::cli::call::{Call, Reply};
use crate::engine::Access;
use crate::fs::{self, Mode, Sync};
use crate::git::{common_dir, find_repository, git, prefix};
use crate::path::{from_system, is_full, join, without_dots};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// How a line that names a project starts in a hook.
const PROJECT: &str = "snapshot_of '";

/// The second line of every hook from CodeLapse.
const MARK: &str = "# codelapse-managed-hook";

const TEXT: &str = r#"#!/bin/sh
# codelapse-managed-hook
# Installed by "codelapse git install-hooks"; removed by "codelapse git uninstall-hooks".
HOOKS_DIR=$(dirname "$0")
if [ -x "$HOOKS_DIR/@NAME.codelapse-original" ]; then
  "$HOOKS_DIR/@NAME.codelapse-original" "$@" || exit $?
fi
CODELAPSE=@PROGRAM
[ -x "$CODELAPSE" ] || CODELAPSE=codelapse
snapshot_of() {
  [ -d "./$1" ] || return 0
  (cd "./$1" && "$CODELAPSE" git auto-commit @OPERATION --description "@DESCRIPTION") </dev/null >/dev/null 2>&1 || echo "codelapse: @OPERATION snapshot failed (git continues)" >&2
}
@PROJECTS
exit 0
"#;

struct Hook {
    name: &'static str,
    operation: &'static str,
    description: &'static str,
}

const HOOKS: [Hook; 3] = [
    Hook {
        name: "pre-rebase",
        operation: "pre-rebase",
        description: "Snapshot before git rebase",
    },
    Hook {
        name: "pre-merge-commit",
        operation: "pre-merge",
        description: "Snapshot before git merge",
    },
    Hook {
        name: "pre-push",
        operation: "pre-push",
        description: "Snapshot before git push",
    },
];

/// A hook as it is in a repository.
struct Place {
    path: String,
    /// Where the hook that was there before is kept.
    original: String,
}

impl Place {
    fn new(folder: &str, hook: &Hook) -> Place {
        let path = join(folder, hook.name);
        Place {
            original: format!("{path}.codelapse-original"),
            path,
        }
    }

    fn is_ours(&self) -> bool {
        fs::read_text(&self.path).lines().nth(1) == Some(MARK)
    }

    /// The projects a hook from CodeLapse is for. Those of older versions did
    /// not say.
    fn projects(&self) -> Vec<String> {
        if !self.is_ours() {
            return Vec::new();
        }
        let text = fs::read_text(&self.path);
        let quoted = text
            .lines()
            .filter_map(|line| line.strip_prefix(PROJECT)?.strip_suffix('\''));
        quoted
            .map(|project| project.replace(r"'\''", "'"))
            .collect()
    }

    fn write(&self, folder: &str, hook: &Hook, program: &str, projects: &[String]) -> Result<()> {
        let projects: Vec<_> = projects
            .iter()
            .map(|project| format!("{PROJECT}{}'", project.replace('\'', r"'\''")))
            .collect();
        let text = TEXT
            .replace("@NAME", hook.name)
            .replace("@OPERATION", hook.operation)
            .replace("@DESCRIPTION", hook.description)
            .replace("@PROGRAM", program)
            .replace("@PROJECTS", &projects.join("\n"));
        fs::write_safely(&self.path, text.as_bytes(), folder, Mode::Program)
            .with_context(|| format!("Cannot write {}", self.path))
    }
}

/// The program as it is written in a hook.
fn quoted_program() -> Result<String> {
    let program = std::env::current_exe().context("Cannot tell where this program is")?;
    let program = program
        .to_str()
        .context("The path of this program is not text")?;
    Ok(format!("'{}'", from_system(program).replace('\'', r"'\''")))
}

/// The way from the top of the repository to the workspace.
fn project_of(call: &Call) -> Result<String> {
    let project = prefix(call.workspace())?;
    let project = project.trim_end_matches('/');
    if project.contains('\n') {
        bail!("Refusing to install hooks: the name of the project folder has more than one line");
    }
    Ok(if project.is_empty() { "." } else { project }.to_owned())
}

/// The hooks of this repository can be in a folder that others use too, when
/// core.hooksPath says so for all of them. Snapshots would then be taken in
/// every one of those.
fn check_is_own_folder(workspace: &str, folder: &str) -> Result<()> {
    let real = |path: &str| {
        // The folder itself may not be there yet.
        let mut above = std::path::Path::new(path).ancestors();
        above.find_map(|path| std::fs::canonicalize(path).ok())
    };
    let top = find_repository(workspace).map(|repository| repository.top);
    let own: Vec<_> = [top, common_dir(workspace)]
        .into_iter()
        .flatten()
        .filter_map(|path| real(&path))
        .collect();
    let is_own = real(folder).is_some_and(|folder| own.iter().any(|own| folder.starts_with(own)));
    if !is_own {
        bail!(
            "Refusing to install hooks: git takes them from {folder} (core.hooksPath), which is outside this repository, so other repositories may use them too. Set core.hooksPath for this repository alone, or call \"codelapse git auto-commit <operation>\" from your own hooks."
        );
    }
    Ok(())
}

fn hooks_folder(call: &Call) -> Result<String> {
    prefix(call.workspace())?;
    let answer = git(call.workspace(), &["rev-parse", "--git-path", "hooks"]).run()?;
    let folder = from_system(answer.trim());
    if folder.is_empty() || folder.starts_with('~') {
        bail!("Cannot tell where git keeps its hooks: {folder:?}");
    }
    let folder = if is_full(&folder) {
        folder
    } else {
        join(call.workspace(), &folder)
    };
    Ok(without_dots(&folder))
}

fn describe(hook: &Hook, action: &str) -> Value {
    json!({ "hook": hook.name, "action": action })
}

pub fn run_install(call: &Call) -> Result<Reply> {
    let folder = hooks_folder(call)?;
    let only_upgrade = call.has("upgrade");
    let program = quoted_program()?;
    let project = project_of(call)?;
    if !only_upgrade {
        check_is_own_folder(call.workspace(), &folder)?;
    }

    // Everything is checked before anything is changed.
    for hook in &HOOKS {
        let place = Place::new(&folder, hook);
        if only_upgrade && !place.is_ours() {
            continue;
        }
        let Place { path, original } = &place;
        if fs::exists(original) && !fs::exists(path) {
            bail!("Refusing to install hooks: {path} is missing but {original} is there");
        }
        if fs::exists(original) && !place.is_ours() {
            bail!(
                "Refusing to install hooks: {path} is not from CodeLapse, and {original} is there already"
            );
        }
    }
    if !only_upgrade && project != "." {
        // The snapshot folder shows the hooks that this folder is the project.
        call.open(Access::Write)?;
    }
    fs::make_dirs(&folder).with_context(|| format!("Cannot create {folder}"))?;
    let mut results = Vec::new();
    for hook in &HOOKS {
        let place = Place::new(&folder, hook);
        if only_upgrade && !place.is_ours() {
            results.push(describe(hook, "unchanged"));
            continue;
        }
        let mut projects = place.projects();
        if projects.is_empty() || (!only_upgrade && !projects.contains(&project)) {
            projects.push(project.clone());
        }
        let action = if !fs::exists(&place.path) {
            "installed"
        } else if place.is_ours() {
            "upgraded"
        } else {
            rename(&place.path, &place.original)?;
            "chained"
        };
        place.write(&folder, hook, &program, &projects)?;
        results.push(describe(hook, action));
    }
    Ok(Reply::new().with("results", results))
}

/// Leaves every hook that is not from CodeLapse as it is, and keeps those that
/// other projects in the repository need.
pub fn run_uninstall(call: &Call) -> Result<Reply> {
    let folder = hooks_folder(call)?;
    let (program, project) = (quoted_program()?, project_of(call)?);
    let mut results = Vec::new();
    for hook in &HOOKS {
        let place = Place::new(&folder, hook);
        if !place.is_ours() {
            results.push(describe(hook, "unchanged"));
            continue;
        }
        let mut others = place.projects();
        others.retain(|other| *other != project);
        if !others.is_empty() {
            place.write(&folder, hook, &program, &others)?;
            results.push(describe(hook, "kept for other projects"));
            continue;
        }
        fs::remove(&place.path).with_context(|| format!("Cannot remove {}", place.path))?;
        results.push(describe(hook, "removed"));
        if fs::exists(&place.original) {
            rename(&place.original, &place.path)?;
            results.push(describe(hook, "restored"));
        }
    }
    Ok(Reply::new().with("results", results))
}

fn rename(from: &str, to: &str) -> Result<()> {
    fs::rename(from, to, Sync::Full).with_context(|| format!("Cannot rename {from}"))
}
