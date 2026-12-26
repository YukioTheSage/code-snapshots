//! Adds the hooks to the file where an agent looks for them, and takes them out
//! again. Whatever else is in the file stays.

use super::{Agent, HOOK_COMMAND, Layout};
use crate::fs::{self, Mode, StatKind};
use crate::json::{self, Object};
use crate::path::{join, parent};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// Seconds. An agent that waits longer goes on without the snapshot.
const PATIENCE: u64 = 30;
/// Codex allows no more for this one.
const AFTER_INTERRUPT: u64 = 3;

struct File<'a> {
    path: String,
    agent: &'a Agent,
    /// What is in it, unless there is none.
    value: Option<Value>,
}

/// Returns what was done.
pub fn install(workspace: &str, agent: &Agent) -> Result<&'static str> {
    let file = File::open(workspace, agent)?;
    let mut value = file.value.clone().unwrap_or_else(|| match agent.layout {
        Layout::Groups => json!({}),
        Layout::Plain | Layout::Shells => json!({ "version": 1 }),
    });
    let had_some = take_out(&mut value);
    for event in agent.events {
        let hooks = value["hooks"][*event].take();
        let mut hooks = match hooks {
            Value::Null => Vec::new(),
            Value::Array(hooks) => hooks,
            _ => bail!(
                "Nothing was changed. {} has hooks that are not a list",
                file.path
            ),
        };
        hooks.push(entry(agent, event));
        value["hooks"][*event] = hooks.into();
    }
    if file.value.as_ref() == Some(&value) {
        return Ok("unchanged");
    }
    file.write(&value)?;
    Ok(if had_some { "updated" } else { "installed" })
}

pub fn uninstall(workspace: &str, agent: &Agent) -> Result<&'static str> {
    let file = File::open(workspace, agent)?;
    let Some(mut value) = file.value.clone() else {
        return Ok("unchanged");
    };
    if !take_out(&mut value) {
        return Ok("unchanged");
    }
    let is_all = |(name, value): (&String, &Value)| {
        name == "version" || name == "hooks" && value.as_object().is_some_and(Object::is_empty)
    };
    if value
        .as_object()
        .is_some_and(|value| value.iter().all(is_all))
    {
        fs::remove(&file.path).with_context(|| format!("Cannot remove {}", file.path))?;
    } else {
        file.write(&value)?;
    }
    Ok("removed")
}

/// Whether some agent is followed in this folder.
pub fn is_set_up(folder: &str) -> bool {
    let mut agents = super::AGENTS.iter();
    agents.any(|agent| fs::read_text(&join(folder, agent.file)).contains(HOOK_COMMAND))
}

impl File<'_> {
    fn open<'a>(workspace: &str, agent: &'a Agent) -> Result<File<'a>> {
        let path = join(workspace, agent.file);
        // A cloned project must not make this write somewhere else.
        for (end, _) in agent
            .file
            .match_indices('/')
            .chain([(agent.file.len(), "")])
        {
            let part = join(workspace, &agent.file[..end]);
            if fs::lstat(&part).is_ok_and(|stat| stat.kind == StatKind::Link) {
                bail!("Refusing to write {path}: {part} is a link");
            }
        }
        let value = if fs::exists(&path) {
            let value = json::read_file(&path, &path)
                .context("Nothing was changed. Correct the file, or add the hooks by hand")?;
            let is_right = value.is_object() && value.get("hooks").is_none_or(Value::is_object);
            if !is_right {
                bail!("Nothing was changed. {path} does not look like a file with hooks");
            }
            Some(value)
        } else {
            None
        };
        Ok(File { path, agent, value })
    }

    fn write(&self, value: &Value) -> Result<()> {
        let folder = parent(&self.path);
        fs::make_dirs(folder).with_context(|| format!("Cannot create {folder}"))?;
        let mode = match fs::stat(&self.path) {
            Ok(stat) if cfg!(unix) => Mode::Exact(stat.mode),
            _ => Mode::File,
        };
        fs::write_safely(&self.path, &json::pretty(value), folder, mode)
            .with_context(|| format!("Cannot write the hooks of {}", self.agent.title))
    }
}

fn entry(agent: &Agent, event: &str) -> Value {
    let command = format!("{HOOK_COMMAND} {}", agent.name);
    let patience = if event == "Interrupt" {
        AFTER_INTERRUPT
    } else {
        PATIENCE
    };
    match agent.layout {
        Layout::Groups => {
            let hook = json!({ "type": "command", "command": command, "timeout": patience });
            let mut group = Object::new();
            if event.contains("ToolUse") && !agent.tools.is_empty() {
                let tools = match event {
                    "PostToolUse" => format!("{}|{}", agent.tools, agent.reads),
                    _ => agent.tools.to_owned(),
                };
                group.insert("matcher".into(), tools.into());
            }
            group.insert("hooks".into(), json!([hook]));
            group.into()
        }
        Layout::Plain => json!({ "command": command, "timeout": patience }),
        // Copilot does not run a tool when a hook before it fails. A missing
        // program must not stop anybody.
        Layout::Shells => json!({
            "type": "command",
            "bash": format!("{command} || true"),
            "powershell": format!("{command}; exit 0"),
            "timeoutSec": patience,
        }),
    }
}

/// Removes every hook of CodeLapse, and lists that are empty then. Returns
/// whether there were any.
fn take_out(value: &mut Value) -> bool {
    let is_ours = |hook: &Value| {
        ["command", "bash", "powershell"]
            .iter()
            .any(|name| json::text(hook, name).starts_with(HOOK_COMMAND))
    };
    let Some(Value::Object(events)) = value.get_mut("hooks") else {
        return false;
    };
    let mut found = false;
    for hooks in events.values_mut().filter_map(Value::as_array_mut) {
        hooks.retain_mut(|hook| {
            if is_ours(hook) {
                found = true;
                return false;
            }
            let Some(inner) = hook.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let count = inner.len();
            inner.retain(|hook| !is_ours(hook));
            found |= inner.len() < count;
            inner.len() == count || !inner.is_empty()
        });
    }
    if found {
        events.retain(|_, hooks| hooks.as_array().is_none_or(|hooks| !hooks.is_empty()));
    }
    found
}
