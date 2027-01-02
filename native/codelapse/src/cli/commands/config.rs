//! Show and change the settings.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::engine::store::check_holds_nothing_else;
use crate::fs::{self, Mode, StatKind};
use crate::json::{self, Object, get_path, remove_path, set_path};
use crate::path::{join, parent, shown};
use crate::settings::{
    self, DEFAULT_LOCATION, File, Kind, REDACTED, SEARCH_KEY, SETTINGS, Setting, check_location,
    check_new_location, problems, redact, unknown_keys,
};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

pub static COMMANDS: &[Command] = &[
    Command::new(
        "config get",
        "[key]",
        "Show the settings, or one of them",
        run_get,
    ),
    Command::new("config set", "<key> <value>", "Change a setting", run_set),
    Command::new(
        "config reset",
        "[key]",
        "Set everything, or one setting, back to its default",
        run_reset,
    ),
    Command::new(
        "config list",
        "",
        "List all settings and their defaults",
        run_list,
    ),
    Command::new("config validate", "", "Check the settings", run_validate),
    Command::new(
        "config export",
        "<file-path>",
        "Write the settings to a file, without keys and tokens",
        run_export,
    )
    .options(&[Opt::value("format", "format", "json or yaml").short("f")]),
    Command::new(
        "config import",
        "<file-path>",
        "Read the settings from a file",
        run_import,
    )
    .options(&[Opt::flag(
        "merge",
        "Keep the settings the file does not have",
    )]),
];

/// The one setting the command is about, if it is not about all of them.
fn chosen_key<'a>(call: &'a Call) -> Option<&'a str> {
    Some(call.arg(0)).filter(|key| !key.is_empty())
}

fn run_get(call: &Call) -> Result<Reply> {
    let settings = settings::load(call.workspace(), &call.session.settings)?;
    let key = chosen_key(call);
    let mut reply = Reply::new();
    let value = match key {
        Some(key) => get_path(&settings, key).cloned(),
        None => Some(settings),
    };
    if let Some(value) = value {
        reply.set("config", value);
    }
    Ok(reply.with("key", key.unwrap_or("all")))
}

fn parse_value(setting: &Setting, typed: &str) -> Result<Value> {
    if setting.kind == Kind::Text {
        return Ok(typed.into());
    }
    match json::parse(typed) {
        Err(err) if typed.starts_with(['{', '[']) => bail!("Invalid JSON value: {err}"),
        // Whatever it is, the check that follows says what was expected.
        other => Ok(other.unwrap_or_else(|_| typed.into())),
    }
}

fn run_set(call: &Call) -> Result<Reply> {
    let key = call.arg(0);
    let value = parse_value(Setting::known(key)?, call.arg(1))?;
    let mut file = File::read(call.workspace())?;
    let old_location = json::text(&file.value, "snapshotLocation").to_owned();
    set_path(&mut file.value, key, value.clone());
    // Other settings may be wrong; this is also how they are put right.
    if let Some(problem) = problems(&file.value, Some(key)).into_iter().next() {
        bail!(problem);
    }
    let mut warning = None;
    if key == "snapshotLocation" {
        let new = value.as_str().unwrap_or_default();
        let location = check_new_location(call.workspace(), new)?;
        check_holds_nothing_else(call.workspace(), &location)?;
        let old = if old_location.is_empty() {
            DEFAULT_LOCATION
        } else {
            &old_location
        };
        if old != new {
            warning = Some(format!("Snapshots that are in {old} are not moved."));
        }
    }
    let mut hidden = SETTINGS.iter().filter(|setting| setting.is_in(key));
    if let Some(setting) = hidden.find(|setting| setting.in_environment().is_some()) {
        warning = Some(format!(
            "{} is set in the environment and is used instead of this value.",
            setting.env
        ));
    }
    file.write()?;
    let mut reply = Reply::new().with("key", key).with("value", value);
    if let Some(warning) = warning {
        reply.set("warning", warning);
    }
    Ok(reply.with("message", "Configuration updated successfully"))
}

fn run_reset(call: &Call) -> Result<Reply> {
    let mut file = File::read(call.workspace())?;
    let key = chosen_key(call);
    let setting = key.map(Setting::known).transpose()?;
    settings::remove(&mut file.value, key);
    file.write()?;
    let reply = Reply::new().with("key", key.unwrap_or("all"));
    Ok(match setting {
        Some(setting) => reply.with("resetValues", setting.default_value()).with(
            "message",
            format!("Configuration key \"{}\" reset to default", setting.key),
        ),
        None => reply
            .with("resetValues", settings::defaults())
            .with("message", "All configuration reset to defaults"),
    })
}

fn run_list(_: &Call) -> Result<Reply> {
    let mut schema = Object::new();
    for setting in SETTINGS {
        let about = json!({
            "type": setting.kind.name(),
            "default": setting.default_value(),
            "description": format!("Configuration for {}", setting.key),
        });
        schema.insert(setting.key.into(), about);
    }
    let mut keys: Vec<_> = SETTINGS.iter().map(|setting| setting.key).collect();
    keys.sort_unstable();
    Ok(Reply::new()
        .with("schema", schema)
        .with("availableKeys", keys))
}

fn run_validate(call: &Call) -> Result<Reply> {
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    match File::read(call.workspace()) {
        Err(err) => errors.push(format!("{err:#}")),
        Ok(file) => {
            errors = problems(&file.value, None);
            let location = json::text(&file.value, "snapshotLocation");
            if !location.is_empty()
                && let Err(err) = check_location(call.workspace(), location)
            {
                errors.push(format!("{err:#}"));
            }
            let unknown = unknown_keys(&file.value);
            warnings.extend(
                unknown
                    .iter()
                    .map(|key| format!("Unknown configuration key \"{key}\"")),
            );
        }
    }
    let used = SETTINGS
        .iter()
        .filter(|setting| setting.in_environment().is_some());
    warnings.extend(used.map(|setting| {
        format!(
            "{} is set in the environment and is used for {}",
            setting.env, setting.key
        )
    }));
    Ok(Reply::new()
        .with("isValid", errors.is_empty())
        .with("errors", errors)
        .with("warnings", warnings))
}

fn run_export(call: &Call) -> Result<Reply> {
    let Some(format) = ["json", "yaml"]
        .into_iter()
        .find(|format| *format == call.text("format").unwrap_or("json"))
    else {
        let typed = call.text("format").unwrap_or_default();
        bail!("Unknown format \"{typed}\". Use json or yaml.");
    };
    let path = join(call.workspace(), &call.inside(call.arg(0))?);
    let mut settings = settings::load(call.workspace(), &call.session.settings)?;
    remove_path(&mut settings, SEARCH_KEY);
    if fs::lstat(&path).is_ok_and(|stat| stat.kind != StatKind::File) {
        bail!("{} is not a file that can be replaced", call.arg(0));
    }
    let folder = parent(&path);
    // JSON is also YAML.
    let data = json::pretty(&redact(&settings));
    fs::make_dirs(folder)
        .and_then(|()| fs::write_safely(&path, &data, folder, Mode::File))
        .map_err(|err| anyhow!("Cannot write {path}: {err}"))?;
    Ok(Reply::new()
        .with("filePath", shown(&path))
        .with("format", format)
        .with(
            "message",
            "Configuration exported successfully (sensitive values redacted)",
        ))
}

fn run_import(call: &Call) -> Result<Reply> {
    let typed = call.arg(0);
    let path = join(call.workspace(), &call.inside(typed)?);
    let given = json::read_file(&path, typed)?;
    if !given.is_object() {
        bail!("{typed} must hold an object");
    }
    let problems = problems(&given, None);
    if !problems.is_empty() {
        bail!(problems.join("; "));
    }
    if let Some(location) = given.get("snapshotLocation").and_then(Value::as_str) {
        let location = check_new_location(call.workspace(), location)?;
        check_holds_nothing_else(call.workspace(), &location)?;
    }
    let merge = call.has("merge");
    let mut file = File::read(call.workspace())?;
    if !merge {
        settings::remove(&mut file.value, None);
    }
    let mut imported = Vec::new();
    for setting in SETTINGS {
        let Some(value) = get_path(&given, setting.key).filter(|value| *value != REDACTED) else {
            continue;
        };
        let is_value = setting.kind != Kind::Group;
        if is_value {
            set_path(&mut file.value, setting.key, value.clone());
        }
        // A merge names every value, a replacement what it replaced.
        if if merge {
            is_value
        } else {
            !setting.key.contains('.')
        } {
            imported.push(setting.key);
        }
    }
    file.write()?;
    let mut reply = Reply::new()
        .with("filePath", typed)
        .with("merge", merge)
        .with("importedKeys", imported);
    let unknown = unknown_keys(&given);
    if !unknown.is_empty() {
        reply.set(
            "warning",
            format!("Left out unknown keys: {}", unknown.join(", ")),
        );
    }
    Ok(reply.with("message", "Configuration imported successfully"))
}
