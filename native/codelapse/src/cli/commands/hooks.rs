//! Git hooks that take a snapshot before a rebase, a merge and a push. They
//! never stop git: if the snapshot fails, they say so and git goes on. A hook
//! that was there is kept as <hook>.codelapse-original and runs first; what it
//! answers counts.
//!
//! Git runs none for a fast-forward merge, and none with --no-verify.

use crate::cli::call::{Call, Reply};
use crate::fs::{self, Mode, Sync};
use crate::git::{git, prefix};
use crate::path::{from_system, is_full, join};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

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
"$CODELAPSE" git auto-commit @OPERATION --description "@DESCRIPTION" </dev/null >/dev/null 2>&1 || echo "codelapse: @OPERATION snapshot failed (git continues)" >&2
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
}

fn hooks_folder(call: &Call) -> Result<String> {
    prefix(call.workspace())?;
    let answer = git(call.workspace(), &["rev-parse", "--git-path", "hooks"]).run()?;
    let folder = answer.trim();
    if folder.is_empty() || folder.starts_with('~') {
        bail!("Cannot tell where git keeps its hooks: {folder:?}");
    }
    Ok(if is_full(folder) {
        folder.to_owned()
    } else {
        join(call.workspace(), folder)
    })
}

fn describe(hook: &Hook, action: &str) -> Value {
    json!({ "hook": hook.name, "action": action })
}

pub fn run_install(call: &Call) -> Result<Reply> {
    let folder = hooks_folder(call)?;
    let only_upgrade = call.has("upgrade");
    let program = std::env::current_exe().context("Cannot tell where this program is")?;
    let program = program
        .to_str()
        .context("The path of this program is not text")?;
    let program = format!("'{}'", from_system(program).replace('\'', r"'\''"));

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
    fs::make_dirs(&folder).with_context(|| format!("Cannot create {folder}"))?;
    let mut results = Vec::new();
    for hook in &HOOKS {
        let place = Place::new(&folder, hook);
        if only_upgrade && !place.is_ours() {
            results.push(describe(hook, "unchanged"));
            continue;
        }
        let action = if !fs::exists(&place.path) {
            "installed"
        } else if place.is_ours() {
            "upgraded"
        } else {
            rename(&place.path, &place.original)?;
            "chained"
        };
        let text = TEXT
            .replace("@NAME", hook.name)
            .replace("@OPERATION", hook.operation)
            .replace("@DESCRIPTION", hook.description)
            .replace("@PROGRAM", &program);
        fs::write_safely(&place.path, text.as_bytes(), &folder, Mode::Program)
            .with_context(|| format!("Cannot write {}", place.path))?;
        results.push(describe(hook, action));
    }
    Ok(Reply::new().with("results", results))
}

/// Leaves every hook that is not from CodeLapse as it is.
pub fn run_uninstall(call: &Call) -> Result<Reply> {
    let folder = hooks_folder(call)?;
    let mut results = Vec::new();
    for hook in &HOOKS {
        let place = Place::new(&folder, hook);
        if !place.is_ours() {
            results.push(describe(hook, "unchanged"));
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
