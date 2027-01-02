//! One command being carried out: what it was given, and its answer.

use super::command::Command;
use crate::dates;
use crate::engine::cleanup::Cleaned;
use crate::engine::{Access, Config, Skipped, Store};
use crate::fs;
use crate::json::Object;
use crate::path::{self, from_system, join, parent};
use crate::settings;
use crate::util::{home, warn};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::time::Duration;

/// Where commands are run and what holds for all of them.
#[derive(Clone)]
pub struct Session {
    /// The folder the command was run in.
    pub folder: String,
    /// The project that folder belongs to.
    pub workspace: String,
    pub timeout: Duration,
    /// Settings that win over all others.
    pub settings: Value,
}

impl Session {
    pub fn here(timeout: Duration) -> Result<Session> {
        let folder = std::env::current_dir().context("Cannot find the current folder")?;
        let folder = folder
            .to_str()
            .context("The name of the current folder is not text")?;
        let folder = from_system(folder);
        if is_top_of_drive(&folder) {
            bail!(
                "Refusing to use the top of the drive as the workspace. Run this inside a project folder."
            );
        }
        Ok(Session {
            workspace: find_workspace(&folder, &homes()).to_owned(),
            folder,
            timeout,
            settings: json!({}),
        })
    }

    pub fn config(&self) -> Result<Config> {
        let settings = settings::load(&self.workspace, &self.settings)?;
        settings::to_config(&self.workspace, &settings, self.timeout)
    }

    /// A path as seen from where the command was run.
    pub fn typed_path(&self, typed: &str) -> String {
        let path = from_system(typed);
        let path = if path::is_full(&path) {
            path
        } else {
            join(&self.folder, &path)
        };
        path::without_dots(&path)
    }
}

pub fn is_top_of_drive(folder: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    folder.is_empty() || folder.ends_with(':')
}

/// The nearest folder that looks like a project, or else start itself. The home
/// folder is only the project when the command is run right in it: programs keep
/// their settings there, and VS Code does so in a folder called .vscode.
fn find_workspace<'a>(start: &'a str, homes: &[String]) -> &'a str {
    const SIGNS: [&str; 5] = [
        ".git",
        "package.json",
        ".snapshots",
        "tsconfig.json",
        ".vscode/codelapse.json",
    ];
    std::iter::successors(Some(start), |folder| Some(parent(folder)))
        .take_while(|folder| !folder.is_empty() && !homes.iter().any(|home| is_same(home, folder)))
        .find(|folder| {
            SIGNS
                .iter()
                .any(|sign| fs::stat(&join(folder, sign)).is_ok())
        })
        .unwrap_or(start)
}

/// The home folder, also as the system names it once links are followed.
pub fn homes() -> Vec<String> {
    let home = home();
    let real = home.as_ref().and_then(|home| {
        let real = std::fs::canonicalize(home).ok()?;
        Some(from_system(real.to_str()?))
    });
    home.into_iter().chain(real).collect()
}

pub fn is_same(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.trim_start_matches("//?/").eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// What an option was given.
#[derive(Default)]
pub struct Given {
    pub text: String,
    /// Through the API, where a name may hold a comma.
    pub list: Option<Vec<String>>,
}

pub struct Call<'a> {
    pub command: &'a Command,
    pub session: &'a Session,
    pub args: Vec<String>,
    pub options: HashMap<String, Given>,
    pub from_api: bool,
    config: OnceCell<Config>,
}

impl<'a> Call<'a> {
    pub fn new(command: &'a Command, session: &'a Session) -> Call<'a> {
        Call {
            command,
            session,
            args: Vec::new(),
            options: HashMap::new(),
            from_api: false,
            config: OnceCell::new(),
        }
    }

    pub fn workspace(&self) -> &str {
        &self.session.workspace
    }

    /// An argument, which is empty when it was left out.
    pub fn arg(&self, index: usize) -> &str {
        self.args.get(index).map_or("", String::as_str)
    }

    pub fn has(&self, option: &str) -> bool {
        self.options.contains_key(option)
    }

    pub fn text(&self, option: &str) -> Option<&str> {
        self.options.get(option).map(|given| given.text.as_str())
    }

    /// The items of a comma-separated list.
    pub fn list(&self, option: &str) -> Vec<String> {
        match self.options.get(option) {
            Some(Given {
                list: Some(list), ..
            }) => list.clone(),
            Some(Given { text, .. }) => split_list(text),
            None => Vec::new(),
        }
    }

    pub fn number(&self, option: &str, least: usize) -> Result<Option<usize>> {
        let Some(text) = self.text(option) else {
            return Ok(None);
        };
        match text.parse() {
            Ok(number) if number >= least => Ok(Some(number)),
            _ => bail!("Invalid {option} {text:?}. Use a number of at least {least}."),
        }
    }

    pub fn date(&self, option: &str, at_end: bool) -> Result<Option<i64>> {
        let text = self.text(option);
        text.map(|text| dates::parse(text, at_end)).transpose()
    }

    /// The --format option. The first one is the default.
    pub fn format(&self, known: [&'static str; 2]) -> Result<&'static str> {
        let Some(typed) = self.text("format") else {
            return Ok(known[0]);
        };
        let found = known.into_iter().find(|format| *format == typed);
        found.with_context(|| {
            format!(
                "Unknown format {typed:?}. Use {} or {}.",
                known[0], known[1]
            )
        })
    }

    /// A path the user typed, as snapshots name it. It starts where the command was run,
    /// as for every other program. Through the API, paths start at the workspace.
    pub fn inside(&self, typed: &str) -> Result<String> {
        let workspace = self.workspace();
        let inside = if self.from_api {
            path::inside(workspace, typed)
        } else {
            path::inside_from(workspace, &self.session.folder, typed)
        };
        inside.with_context(|| format!("{typed} is not inside the workspace"))
    }

    /// The same as text for the answer. A wrong one is shown as it was typed.
    pub fn named(&self, typed: &str) -> String {
        self.inside(typed).unwrap_or_else(|_| typed.to_owned())
    }

    /// The paths given with --files.
    pub fn files(&self) -> Result<Vec<String>> {
        self.list("files")
            .iter()
            .map(|typed| self.inside(typed))
            .collect()
    }

    pub fn config(&self) -> Result<&Config> {
        if let Some(config) = self.config.get() {
            return Ok(config);
        }
        let config = self.session.config()?;
        Ok(self.config.get_or_init(|| config))
    }

    /// Whether installed packages come along to new worktrees and copies.
    pub fn copies_packages(&self) -> bool {
        let session = &self.session;
        // Other settings that are wrong are no reason to make no worktree.
        !self.has("no-packages")
            && settings::load(&session.workspace, &session.settings)
                .is_ok_and(|settings| settings.get(settings::PACKAGES) != Some(&false.into()))
    }

    /// The store is locked until what this returns is dropped.
    pub fn open(&self, access: Access) -> Result<Store> {
        Store::open(self.workspace(), self.config()?, access)
    }
}

pub fn split_list(text: &str) -> Vec<String> {
    let items = text.split(',').map(str::trim);
    items
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The answer of a command, whose fields are shown in the order they were
/// added.
pub struct Reply {
    pub fields: Object,
    /// The command ran, but part of what it was asked did not work.
    pub failed: bool,
    /// The command has printed its answer itself.
    pub printed: bool,
    /// What the program ends with, if that says more than whether it worked.
    pub code: Option<i32>,
    /// The same for people, which is printed instead at a terminal.
    pub words: Option<String>,
}

impl Reply {
    pub fn new() -> Reply {
        let mut fields = Object::new();
        fields.insert("success".into(), true.into());
        Reply {
            fields,
            failed: false,
            printed: false,
            code: None,
            words: None,
        }
    }

    pub fn printed() -> Reply {
        Reply {
            printed: true,
            ..Reply::new()
        }
    }

    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        self.fields.insert(name.into(), value.into());
    }

    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Reply {
        self.set(name, value);
        self
    }

    /// Tells what the limits did to older snapshots, if they did anything.
    pub fn with_cleaned(mut self, store: &Store) -> Reply {
        let Cleaned { deleted, too_many } = &store.cleaned;
        if *deleted > 0 {
            self.set("deletedByLimit", *deleted);
        }
        if let Some(too_many) = too_many {
            self.set("keptAboveLimit", too_many.count);
            self.set("warning", too_many.to_string());
        }
        self
    }

    /// Adds files a snapshot does not have, if there are any.
    pub fn with_skipped(mut self, skipped: &[Skipped]) -> Reply {
        super::show::add_skipped(&mut self.fields, skipped);
        self
    }

    pub fn fail(&mut self) {
        self.failed = true;
        self.set("success", false);
    }
}

/// An error with advice of its own, instead of that of the command.
#[derive(Debug)]
pub struct Advice {
    pub error: String,
    pub suggestions: &'static [&'static str],
}

impl std::fmt::Display for Advice {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for Advice {}

/// The space that a deleted snapshot took is given back now. If that fails, a
/// later cleanup does it.
pub fn free_space(store: &mut Store) {
    if let Err(err) = store.collect_garbage() {
        warn(format!("Warning: the space was not freed: {err:#}"));
    }
}
