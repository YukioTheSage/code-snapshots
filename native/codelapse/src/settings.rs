//! Settings live in .vscode/codelapse.json, shared with the extension. What
//! counts is the default, then the file, then the environment, and last what
//! "serve" was started with: VS Code has settings of its own.
//!
//! A change is made to the file alone: nothing from the environment is ever
//! written into it, and keys this program does not know stay as they are.

use crate::engine::Config;
use crate::fs::{self, Mode, Stat, StatKind};
use crate::json::{self, get_path, merge, remove_path, set_path};
use crate::path::{base_name, inside, is_git_name, join, parent};
use crate::util::warn;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Number,
    Flag,
    List,
    Group,
}

pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    /// As JSON.
    default: &'static str,
    /// The smallest number, or 1 for a text that must not be empty.
    least: i64,
    /// The variable that can set it, if any.
    pub env: &'static str,
}

pub const DEFAULT_LOCATION: &str = ".snapshots";

const fn setting(key: &'static str, kind: Kind, default: &'static str, least: i64) -> Setting {
    Setting {
        key,
        kind,
        default,
        least,
        env: "",
    }
}

impl Setting {
    const fn or(self, env: &'static str) -> Setting {
        Setting { env, ..self }
    }
}

/// A group comes before what is in it.
pub static SETTINGS: &[Setting] = &[
    setting("snapshotLocation", Kind::Text, r#"".snapshots""#, 1).or("CODELAPSE_SNAPSHOT_LOCATION"),
    setting("maxSnapshots", Kind::Number, "1000", 1).or("CODELAPSE_MAX_SNAPSHOTS"),
    setting("maxSnapshotStoreBytes", Kind::Number, "0", 0),
    setting("maxFileBytes", Kind::Number, "104857600", 0),
    setting("autoSnapshot", Kind::Group, r#"{"rules":[]}"#, 0),
    setting(RULES, Kind::List, "[]", 0),
    setting("agentAlerts", Kind::Flag, "true", 0),
    setting(SAVE_REQUESTS, Kind::Flag, "false", 0),
    setting(PACKAGES, Kind::Flag, "true", 0),
    setting("git", Kind::Group, r#"{"addCommitInfo":true}"#, 0),
    setting("git.addCommitInfo", Kind::Flag, "true", 0),
    setting(
        "semanticSearch",
        Kind::Group,
        r#"{"enabled":false,"chunkSize":200,"autoIndex":false,"provider":"","apiKey":""}"#,
        0,
    ),
    setting("semanticSearch.enabled", Kind::Flag, "false", 0),
    setting("semanticSearch.chunkSize", Kind::Number, "200", 1),
    setting("semanticSearch.autoIndex", Kind::Flag, "false", 0),
    setting("semanticSearch.provider", Kind::Text, r#""""#, 0),
    setting(SEARCH_KEY, Kind::Text, r#""""#, 0).or("GEMINI_API_KEY"),
];

/// Whether installed packages come along to new worktrees and copies.
pub const PACKAGES: &str = "copyPackages";
/// The rules for automatic snapshots.
pub const RULES: &str = "autoSnapshot.rules";
/// Whether to keep what the user asks agents for.
pub const SAVE_REQUESTS: &str = "saveAgentRequests";
pub const SEARCH_KEY: &str = "semanticSearch.apiKey";

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "string",
            Kind::Number => "number",
            Kind::Flag => "boolean",
            Kind::List => "array",
            Kind::Group => "object",
        }
    }

    fn of(value: &Value) -> Option<Kind> {
        Some(match value {
            Value::Null => return None,
            Value::String(_) => Kind::Text,
            Value::Number(_) => Kind::Number,
            Value::Bool(_) => Kind::Flag,
            Value::Array(_) => Kind::List,
            Value::Object(_) => Kind::Group,
        })
    }
}

impl Setting {
    pub fn find(key: &str) -> Option<&'static Setting> {
        SETTINGS.iter().find(|setting| setting.key == key)
    }

    pub fn known(key: &str) -> Result<&'static Setting> {
        Setting::find(key).with_context(|| {
            format!(
                "Invalid configuration key path \"{key}\". Use \"codelapse config list\" to view valid keys."
            )
        })
    }

    pub fn default_value(&self) -> Value {
        serde_json::from_str(self.default).expect("the defaults are JSON")
    }

    /// Whether this is the setting called key, or in the group of that name.
    pub fn is_in(&self, key: &str) -> bool {
        self.key
            .strip_prefix(key)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    }

    /// The search key and provider are absent until they are set.
    fn is_always_there(&self) -> bool {
        self.kind != Kind::Group && self.default != r#""""#
    }

    /// The value the environment gives it. A useless one is ignored.
    pub fn in_environment(&self) -> Option<Value> {
        if self.env.is_empty() {
            return None;
        }
        let text = std::env::var(self.env)
            .ok()
            .filter(|text| !text.is_empty())?;
        if self.kind != Kind::Number {
            return Some(text.into());
        }
        let number = text
            .parse()
            .ok()
            .filter(|number: &i64| *number >= self.least);
        if number.is_none() {
            warn(format!(
                "Ignoring {}=\"{text}\": it must be a number of at least {}",
                self.env, self.least
            ));
        }
        number.map(Value::from)
    }

    /// What is wrong with a value for it, or nothing.
    fn problem(&self, value: &Value) -> Option<String> {
        const MOST: f64 = (1u64 << 53) as f64;
        if Kind::of(value) != Some(self.kind) {
            return Some(expects(self.key, self.kind, value));
        }
        match value {
            Value::String(text) if self.least > 0 && text.is_empty() => {
                Some(format!("{} must not be empty", self.key))
            }
            Value::Number(number) => {
                let number = number.as_f64().unwrap_or(f64::INFINITY);
                if number < self.least as f64 {
                    Some(format!("{} must be at least {}", self.key, self.least))
                } else if number.fract() != 0.0 || number > MOST {
                    Some(format!("{} must be a whole number", self.key))
                } else {
                    None
                }
            }
            // The only list is that of the automatic snapshots.
            Value::Array(rules) => rules
                .iter()
                .enumerate()
                .find_map(|(i, rule)| rule_problem(&format!("{}[{i}]", self.key), rule)),
            _ => None,
        }
    }
}

fn expects(key: &str, wanted: Kind, value: &Value) -> String {
    let received = Kind::of(value).map_or("null", Kind::name);
    format!(
        "Configuration key \"{key}\" expects {}, received {received}",
        wanted.name()
    )
}

fn rule_problem(at: &str, rule: &Value) -> Option<String> {
    if !rule.is_object() {
        return Some(expects(at, Kind::Group, rule));
    }
    if json::text(rule, "pattern").is_empty() {
        return Some(format!("{at}.pattern must be a non-empty string"));
    }
    let minutes = rule
        .get("intervalMinutes")
        .filter(|minutes| minutes.is_number());
    if minutes.is_none_or(|minutes| number_of(minutes) < 1.0) {
        return Some(format!("{at}.intervalMinutes must be at least 1"));
    }
    let enabled = rule
        .get("enabled")
        .filter(|enabled| !enabled.is_boolean())?;
    Some(expects(&format!("{at}.enabled"), Kind::Flag, enabled))
}

pub fn number_of(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// What is wrong with the settings in value. With only, just that setting is
/// looked at, or that group.
pub fn problems(value: &Value, only: Option<&str>) -> Vec<String> {
    SETTINGS
        .iter()
        .filter(|setting| only.is_none_or(|only| setting.is_in(only)))
        .filter_map(|setting| setting.problem(get_path(value, setting.key)?))
        .collect()
}

/// Keys this program does not know, or a newer or older one does.
pub fn unknown_keys(value: &Value) -> Vec<String> {
    fn collect(value: &Value, group: &str, keys: &mut Vec<String>) {
        for (name, item) in value.as_object().into_iter().flatten() {
            let key = if group.is_empty() {
                name.clone()
            } else {
                format!("{group}.{name}")
            };
            match Setting::find(&key) {
                None => keys.push(key),
                Some(setting) if setting.kind == Kind::Group => collect(item, &key, keys),
                Some(_) => {}
            }
        }
    }
    let mut keys = Vec::new();
    collect(value, "", &mut keys);
    keys
}

/// Removes a setting, or all of them, and leaves unknown keys in place.
pub fn remove(value: &mut Value, only: Option<&str>) {
    for setting in SETTINGS {
        if only.is_some_and(|only| !setting.is_in(only)) {
            continue;
        }
        // A group goes when the last thing in it does.
        let is_real_group = |item: &Value| setting.kind == Kind::Group && item.is_object();
        if get_path(value, setting.key).is_some_and(|item| !is_real_group(item)) {
            remove_path(value, setting.key);
        }
    }
}

/// Every setting that is always there, as it is without a file.
pub fn defaults() -> Value {
    let mut value = json!({});
    for setting in SETTINGS.iter().filter(|setting| setting.is_always_there()) {
        set_path(&mut value, setting.key, setting.default_value());
    }
    value
}

/// All settings with their defaults filled in. Those in over win.
pub fn load(workspace: &str, over: &Value) -> Result<Value> {
    let file = File::read(workspace)?;
    let problems = problems(&file.value, None);
    if !problems.is_empty() {
        bail!("{}: {}", path(workspace), problems.join("; "));
    }
    let mut value = defaults();
    merge(&mut value, &file.value);
    for setting in SETTINGS {
        if let Some(item) = setting.in_environment() {
            set_path(&mut value, setting.key, item);
        }
    }
    merge(&mut value, over);
    Ok(value)
}

/// What the engine needs of the settings.
pub fn to_config(workspace: &str, settings: &Value, timeout: Duration) -> Result<Config> {
    let number = |key| get_path(settings, key).map_or(0, |value| number_of(value) as i64);
    Ok(Config {
        location: check_location(workspace, json::text(settings, "snapshotLocation"))?,
        max_snapshots: number("maxSnapshots") as usize,
        max_store_bytes: number("maxSnapshotStoreBytes") as u64,
        max_file_bytes: number("maxFileBytes"),
        add_commit_info: get_path(settings, "git.addCommitInfo") == Some(&Value::Bool(true)),
        agent_alerts: get_path(settings, "agentAlerts") == Some(&Value::Bool(true)),
        save_requests: get_path(settings, SAVE_REQUESTS) == Some(&Value::Bool(true)),
        timeout,
    })
}

/// Returns the snapshot folder as a path in the workspace.
pub fn check_location(workspace: &str, typed: &str) -> Result<String> {
    inside(workspace, typed)
        .filter(|path| !is_git_name(base_name(path)))
        .with_context(|| format!("The snapshot folder must be inside the workspace, not {typed:?}"))
}

/// The same for a new setting. What is in Git's own folder is Git's. Snapshots that are
/// there already are still read.
pub fn check_new_location(workspace: &str, typed: &str) -> Result<String> {
    let location = check_location(workspace, typed)?;
    if location.split('/').any(is_git_name) {
        bail!("The snapshot folder cannot be inside Git's own folder, as {typed:?} is");
    }
    Ok(location)
}

pub fn path(workspace: &str) -> String {
    join(workspace, ".vscode/codelapse.json")
}

/// The settings file as it is, or an empty one.
pub struct File {
    path: String,
    pub value: Value,
    mode: Mode,
}

impl File {
    pub fn read(workspace: &str) -> Result<File> {
        let path = path(workspace);
        let mut data = Vec::new();
        let mode = match fs::read_into(&path, &mut data) {
            Err(fs::Error::NotFound) => Mode::File,
            // It may hold a key, so it keeps its permissions.
            Ok(Stat { mode, .. }) => Mode::Exact(mode),
            Err(err) => return Err(err).with_context(|| format!("Cannot read {path}")),
        };
        let text = String::from_utf8_lossy(&data);
        let value = if text.trim().is_empty() {
            json!({})
        } else {
            json::parse(&text).map_err(|err| anyhow!("{path} is {err}"))?
        };
        if !value.is_object() {
            bail!("{path} must hold an object");
        }
        Ok(File { path, value, mode })
    }

    pub fn write(&self) -> Result<()> {
        let folder = parent(&self.path);
        for part in [folder, &self.path] {
            if fs::lstat(part).is_ok_and(|stat| stat.kind == StatKind::Link) {
                bail!("Refusing to write {part}: it is a link");
            }
        }
        fs::make_dirs(folder).with_context(|| format!("Cannot create {folder}"))?;
        fs::write_safely(&self.path, &json::pretty(&self.value), folder, self.mode)
            .with_context(|| format!("Cannot write {}", self.path))
    }
}

pub const REDACTED: &str = "[REDACTED]";

/// The settings without keys and tokens.
pub fn redact(value: &Value) -> Value {
    const SECRET: [&str; 3] = ["apikey", "token", "secret"];
    match value {
        Value::Array(items) => items.iter().map(redact).collect(),
        Value::Object(items) => {
            let hide = |(name, item): (&String, &Value)| {
                let folded = name.to_lowercase();
                let is_secret = SECRET.iter().any(|word| folded.contains(word));
                (
                    name.clone(),
                    if is_secret {
                        REDACTED.into()
                    } else {
                        redact(item)
                    },
                )
            };
            Value::Object(items.iter().map(hide).collect())
        }
        other => other.clone(),
    }
}
