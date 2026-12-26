//! Rules for automatic snapshots. The extension acts on them; they are kept in
//! the shared settings file. A rule has no id of its own: its pattern is it.

use crate::cli::call::{Call, Reply};
use crate::cli::command::{Command, Opt};
use crate::engine::Access;
use crate::engine::ignore::matches;
use crate::engine::scan::{Folder, Options, scan};
use crate::json::{self, get_path, set_path};
use crate::path::join;
use crate::settings::{File, RULES, problems};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

pub static COMMANDS: &[Command] = &[
    Command::new("rules list", "", "List the rules", run_list).alias("ls"),
    Command::new(
        "rules add",
        "<pattern> <interval>",
        "Add a rule; the interval is in minutes",
        run_add,
    )
    .options(&[
        Opt::value("description", "text", "What the rule is for").short("d"),
        Opt::value("tags", "tags", "Comma-separated tags").short("t"),
        Opt::flag("disabled", "Do not use it yet"),
    ]),
    Command::new(
        "rules update",
        "<rule-id>",
        "Change a rule; its id is its pattern",
        run_update,
    )
    .options(&[
        Opt::value("pattern", "pattern", "New pattern").short("p"),
        Opt::value("interval", "minutes", "New interval").short("i"),
        Opt::value("description", "text", "New description").short("d"),
        Opt::value("tags", "tags", "New comma-separated tags").short("t"),
        Opt::flag("enabled", "Use the rule"),
        Opt::flag("disabled", "Stop using the rule"),
    ]),
    Command::new("rules remove", "<rule-id>", "Remove a rule", run_remove).alias("rm"),
    Command::new(
        "rules toggle",
        "<rule-id>",
        "Turn a rule on or off",
        run_toggle,
    ),
    Command::new(
        "rules test",
        "<pattern>",
        "Show which files a pattern matches",
        run_test,
    )
    .options(&[Opt::value(
        "path",
        "path",
        "Test only this path, which need not exist",
    )]),
];

struct Rules {
    file: File,
    list: Vec<Value>,
}

impl Rules {
    fn read(call: &Call) -> Result<Rules> {
        let file = File::read(call.workspace())?;
        let list = get_path(&file.value, RULES).and_then(Value::as_array);
        Ok(Rules {
            list: list.cloned().unwrap_or_default(),
            file,
        })
    }

    fn write(mut self) -> Result<()> {
        set_path(&mut self.file.value, RULES, self.list.into());
        if let Some(problem) = problems(&self.file.value, Some(RULES)).into_iter().next() {
            bail!(problem);
        }
        self.file.write()
    }

    fn position(&self, pattern: &str) -> Option<usize> {
        self.list
            .iter()
            .position(|rule| json::text(rule, "pattern") == pattern)
    }

    fn find(&self, pattern: &str) -> Result<usize> {
        self.position(pattern)
            .with_context(|| format!("No rule matches \"{pattern}\"."))
    }

    fn check_is_new(&self, pattern: &str) -> Result<()> {
        if self.position(pattern).is_some() {
            bail!("A rule for \"{pattern}\" already exists.");
        }
        Ok(())
    }
}

/// Whether the rule is to be used, if the call says so.
fn enabled(call: &Call) -> Option<bool> {
    if call.has("disabled") || call.has("no-enabled") {
        Some(false)
    } else {
        call.has("enabled").then_some(true)
    }
}

fn minutes(typed: &str) -> Result<Value> {
    match typed.parse::<u32>() {
        Ok(minutes @ 1..) => Ok(minutes.into()),
        _ => bail!("Invalid interval. Must be a number greater than 0."),
    }
}

/// Puts the description and the tags the call gives into the rule.
fn describe(call: &Call, rule: &mut Value) {
    if let Some(description) = call.text("description") {
        rule["description"] = description.into();
    }
    if call.has("tags") {
        rule["tags"] = call.list("tags").into();
    }
}

fn run_list(call: &Call) -> Result<Reply> {
    let list = Rules::read(call)?.list;
    let total = list.len();
    Ok(Reply::new().with("rules", list).with("totalRules", total))
}

fn run_add(call: &Call) -> Result<Reply> {
    let mut rules = Rules::read(call)?;
    let pattern = call.arg(0);
    rules.check_is_new(pattern)?;
    let mut rule = json!({
        "pattern": pattern,
        "intervalMinutes": minutes(call.arg(1))?,
        "enabled": enabled(call).unwrap_or(true),
    });
    describe(call, &mut rule);
    rules.list.push(rule.clone());
    rules.write()?;
    Ok(Reply::new()
        .with("rule", rule)
        .with("message", "Auto-snapshot rule added successfully"))
}

fn run_update(call: &Call) -> Result<Reply> {
    let mut rules = Rules::read(call)?;
    let at = rules.find(call.arg(0))?;
    let pattern = call.text("pattern");
    if let Some(new) = pattern.filter(|new| *new != call.arg(0)) {
        rules.check_is_new(new)?;
    }
    let rule = &mut rules.list[at];
    if let Some(pattern) = pattern {
        rule["pattern"] = pattern.into();
    }
    if let Some(typed) = call.text("interval") {
        rule["intervalMinutes"] = minutes(typed)?;
    }
    if let Some(enabled) = enabled(call) {
        rule["enabled"] = enabled.into();
    }
    describe(call, rule);
    let rule = rule.clone();
    rules.write()?;
    Ok(Reply::new()
        .with("rule", rule)
        .with("message", "Auto-snapshot rule updated successfully"))
}

fn run_remove(call: &Call) -> Result<Reply> {
    let mut rules = Rules::read(call)?;
    let at = rules.find(call.arg(0))?;
    rules.list.remove(at);
    rules.write()?;
    Ok(Reply::new()
        .with("ruleId", call.arg(0))
        .with("message", "Auto-snapshot rule removed successfully"))
}

fn run_toggle(call: &Call) -> Result<Reply> {
    let mut rules = Rules::read(call)?;
    let at = rules.find(call.arg(0))?;
    let rule = &mut rules.list[at];
    // A rule that does not say is in use.
    let was_off = rule.get("enabled") == Some(&Value::Bool(false));
    let enabled = enabled(call).unwrap_or(was_off);
    rule["enabled"] = enabled.into();
    let rule = rule.clone();
    rules.write()?;
    let state = if enabled { "enabled" } else { "disabled" };
    Ok(Reply::new()
        .with("ruleId", call.arg(0))
        .with("enabled", enabled)
        .with("rule", rule)
        .with("message", format!("Auto-snapshot rule {state}")))
}

fn run_test(call: &Call) -> Result<Reply> {
    let patterns = expand_braces(call.arg(0))?;
    let mut paths = if let Some(path) = call.text("path") {
        vec![path.to_owned()]
    } else if call.has("paths") {
        call.list("paths")
    } else {
        all_files(call)?
    };
    paths.retain(|typed| {
        let path = call.inside(typed);
        is_matched(&patterns, path.as_ref().unwrap_or(typed))
    });
    let total = paths.len();
    Ok(Reply::new()
        .with("pattern", call.arg(0))
        .with("matches", paths.clone())
        .with("matched", paths)
        .with("totalMatches", total))
}

/// Every file a snapshot would hold now.
fn all_files(call: &Call) -> Result<Vec<String>> {
    fn collect(folder: &Folder, path: &str, files: &mut Vec<String>) {
        for item in folder.items.iter().filter(|item| !item.gone) {
            let here = join(path, &item.name);
            match &item.child {
                Some(child) => collect(child, &here, files),
                None => files.push(here),
            }
        }
    }
    let store = call.open(Access::Read)?;
    let scan = scan(&store, call.config()?, Options::default())?;
    let mut files = Vec::with_capacity(scan.file_count);
    collect(&scan.root, "", &mut files);
    files.sort_unstable();
    Ok(files)
}

// ---- Patterns ----

fn is_matched(patterns: &[String], path: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| match pattern.strip_prefix('!') {
            Some(pattern) => !matches(pattern, path, false),
            None => matches(pattern, path, false),
        })
}

/// Turns "src/{a,b}/*.{ts,js}" into its four patterns.
fn expand_braces(pattern: &str) -> Result<Vec<String>> {
    const MOST: usize = 10_000;
    let mut todo = vec![pattern.to_owned()];
    let mut done = Vec::new();
    while let Some(text) = todo.pop() {
        let choice = text
            .match_indices('{')
            .find_map(|(start, _)| choices(&text, start));
        match choice {
            None => done.push(text),
            Some((start, choices, end)) => {
                todo.extend(
                    choices
                        .iter()
                        .map(|choice| [&text[..start], choice, &text[end..]].concat()),
                );
            }
        }
        if todo.len() + done.len() > MOST {
            bail!("This pattern stands for too many others");
        }
    }
    Ok(done)
}

/// What is between the commas of the brace at start, and where it ends.
/// Nothing when it has no comma of its own or no end.
fn choices(text: &str, start: usize) -> Option<(usize, Vec<&str>, usize)> {
    if text[..start].ends_with('\\') {
        return None;
    }
    let mut depth = 0;
    let mut from = start + 1;
    let mut choices = Vec::new();
    for (i, c) in text.bytes().enumerate().skip(start) {
        match c {
            b'{' => depth += 1,
            b',' if depth == 1 => {
                choices.push(&text[from..i]);
                from = i + 1;
            }
            b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            choices.push(&text[from..i]);
            return (choices.len() > 1).then_some((start, choices, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braces_are_choices() {
        let expand = |pattern| {
            let mut patterns = expand_braces(pattern).unwrap();
            patterns.sort();
            patterns
        };
        assert_eq!(
            expand("{a,b}/*.{ts,js}"),
            ["a/*.js", "a/*.ts", "b/*.js", "b/*.ts"]
        );
        assert_eq!(expand("{a,{b,c}d}"), ["a", "bd", "cd"]);
        for same in ["{a}", "\\{a,b}", "{a,b", "a,b}"] {
            assert_eq!(expand(same), [same]);
        }
        assert!(expand_braces(&"{a,b}".repeat(20)).is_err());
    }
}
