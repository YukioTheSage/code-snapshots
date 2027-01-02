//! What an agent hears about others that work in copies of the same project.
//!
//! There are two ways to tell it something. A note comes with the answer of a tool, so
//! the agent has it before it goes on. An edit can also be held: it is not made, the
//! agent hears why, and if it makes the same edit again it goes through. That happens
//! once for each file and other folder, and only where the edit will not fit.

use super::Agent;
use super::edits::Edited;
use super::here::held;
use crate::engine::alerts::{Change, Standing, print_of, show_changes, standing};
use crate::engine::copies::others::{Content, Other, Theirs, look_at_others};
use crate::engine::told::Told;
use crate::engine::{Config, Store};
use crate::link::Link;
use crate::link::news::look_at_computers;
use crate::path::join;
use anyhow::Result;
use serde_json::{Value, json};

/// Files that are shown at once. The rest is told with the next step.
const MOST_SHOWN: usize = 3;
/// Bytes of the changes in one file.
const LONGEST: usize = 2500;

fn head(others: &[Other]) -> String {
    let is_far = |other: &Other| other.is_computer;
    let place = match (others.iter().any(is_far), others.iter().all(is_far)) {
        (false, _) => "in another copy of this project",
        (_, true) => "in this project on another computer",
        _ => "in other copies of this project, here or on another computer",
    };
    format!(
        "[CodeLapse] A note about work that is done at the same time {place}. The user set this up so that all of it fits together."
    )
}

/// A computer can be called like a copy.
fn key_of(other: &Other) -> String {
    let kind = if other.is_computer { "computer " } else { "" };
    format!("{kind}{}", other.name)
}

/// These give a note to the model, and the reason if an edit is held.
pub fn hears(agent: &Agent) -> bool {
    matches!(agent.name, "claude" | "codex" | "copilot")
}

/// Who is to hear something, and where it is at work.
pub struct Listener<'a> {
    pub agent: &'static Agent,
    /// The event, by the name that the program has for it.
    pub event: &'a str,
    pub session: &'a str,
    pub worker: &'a str,
    /// The folder it is in, which can be one inside the workspace.
    pub folder: &'a str,
    pub workspace: &'a str,
    pub config: &'a Config,
    pub config_of: &'a dyn Fn(&str) -> Result<Config>,
    /// If the project is linked with other computers.
    pub link: Option<&'a Link>,
}

/// What a step did, as far as others may care.
#[derive(Default)]
pub struct Done {
    pub read: Vec<String>,
    /// Files with their content before and after it.
    pub wrote: Vec<(String, Content, Content)>,
    /// Files can also be named in a command.
    pub command: String,
}

/// The files that a step changed, while its store is open.
pub fn wrote(
    store: &Store,
    before: &crate::engine::Hash,
    after: &crate::engine::Hash,
) -> Vec<(String, Content, Content)> {
    const MOST: usize = 20;
    let (Ok(old), Ok(new)) = (store.flatten(before), store.flatten(after)) else {
        return Vec::new();
    };
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort_unstable();
    paths.dedup();
    let was = |path: &String| match old.get(path) {
        None => Content::None,
        Some(entry) => Content::stored(store, entry),
    };
    let paths = paths.into_iter().take(MOST);
    paths
        .map(|path| {
            let now = match new.get(path) {
                None => Content::None,
                Some(entry) => Content::stored(store, entry),
            };
            (path.clone(), was(path), now)
        })
        .collect()
}

impl Listener<'_> {
    fn others(&self, first: &[String]) -> Vec<Other> {
        let mut others = look_at_others(self.workspace, self.config, self.config_of, first);
        if let Some(link) = self.link {
            others.extend(look_at_computers(link, self.workspace, first));
        }
        others
    }

    pub fn store_dir(&self) -> String {
        join(&join(self.workspace, &self.config.location), "store")
    }

    /// Whether anything was ever saved here.
    pub fn has_store(&self) -> bool {
        crate::fs::exists(&join(&self.store_dir(), "format"))
    }

    fn told(&self) -> Result<Told> {
        Told::open(&self.store_dir())
    }

    /// Notes something that another agent in this folder did, or was asked.
    pub fn is_new_here(&self, parts: &[&str]) -> Result<bool> {
        let mut told = self.told()?;
        let is_new = self.is_new(&mut told, &[&["here"], parts].concat());
        told.save()?;
        Ok(is_new)
    }

    /// Notes something for this agent. False if it had that already.
    fn is_new(&self, told: &mut Told, parts: &[&str]) -> bool {
        told.is_new(&[&[self.session, self.worker], parts].concat())
    }

    /// The same for a note about failed tests. It is also new if another one came since.
    pub fn is_changed(&self, tests: &str, text: &str) -> bool {
        let note = || -> Result<bool> {
            let mut told = self.told()?;
            let about = [self.session, self.worker, "tests", tests];
            let is_changed = told.is_changed(&about, text);
            told.save()?;
            Ok(is_changed)
        };
        // Rather twice than never.
        note().unwrap_or(true)
    }

    fn is_news(&self, told: &mut Told, other: &Other, file: &Theirs) -> bool {
        self.is_new(
            told,
            &["change", &key_of(other), &file.path, &print_of(file)],
        )
    }

    /// The answer that holds an edit, unless it can go on.
    pub fn hold(&self, edits: &[Edited]) -> Result<Option<Value>> {
        // One whose old text is not there will fail anyway.
        let edits = edits.iter();
        let edits: Vec<(&String, &Content)> = edits
            .filter_map(|edit| Some((&edit.path, edit.after.as_ref()?)))
            .collect();
        let paths: Vec<String> = edits.iter().map(|(path, _)| (*path).clone()).collect();
        let others = self.others(&paths);
        if others.iter().all(|other| other.files.is_empty()) {
            return Ok(None);
        }
        let mut told = self.told()?;
        let mut parts = Vec::new();
        for (path, after) in edits {
            let now = Content::read(self.workspace, path);
            let mine = Change::new(path, &now, after);
            for other in &others {
                for file in &other.files {
                    if parts.len() == MOST_SHOWN {
                        break;
                    }
                    let once = |told: &mut Told, what: &str| {
                        let since = file.before.text().unwrap_or("-");
                        self.is_new(told, &[what, &key_of(other), &file.path, since])
                    };
                    if file.path == *path {
                        if !is_new_clash(file, &now, after) || !once(&mut told, "lines") {
                            continue;
                        }
                        // It is told now, so it need not be told again after the edit.
                        self.is_news(&mut told, other, file);
                        parts.push(format!(
                            "{path} is as it was: your edit was not made yet, because it clashes with other work.\n{}",
                            self.change(&mut told, other, file)
                        ));
                        continue;
                    }
                    let used = mine.uses(&Change::of(file));
                    let certain = used.iter().filter(|one| one.is_certain);
                    let names: Vec<&str> = certain.map(|one| &one.name[..]).collect();
                    if names.is_empty()
                        || !once(&mut told, "names")
                        || !self.is_news(&mut told, other, file)
                    {
                        continue;
                    }
                    parts.push(format!(
                        "{path} is as it was: your edit was not made yet, because it uses {}, which was changed in other work.\n{}",
                        names.join(", "),
                        self.change(&mut told, other, file)
                    ));
                }
            }
        }
        told.save()?;
        if parts.is_empty() {
            return Ok(None);
        }
        let text = format!(
            "{}\n\n{}\n\nIf your edit is still right after that, make it again and it goes through.",
            head(&others),
            parts.join("\n\n")
        );
        Ok(Some(self.answer(held(&text))))
    }

    /// The answer that holds a step.
    pub fn answer_held(&self, text: &str) -> Value {
        self.answer(held(text))
    }

    /// The answer with what the agent has to know after a step, if there is anything.
    pub fn note(&self, done: &Done) -> Result<Option<Value>> {
        let wrote = done.wrote.iter().map(|(path, ..)| path.clone());
        let mut first: Vec<String> = done.read.iter().cloned().chain(wrote).collect();
        let others = self.others(&first);
        if others.is_empty() {
            return Ok(None);
        }
        let all = others.iter().flat_map(|other| &other.files);
        let named = all.filter(|file| is_named(&done.command, &file.path));
        first.extend(named.map(|file| file.path.clone()));

        let wrote = done.wrote.iter();
        let wrote = wrote.map(|(path, before, after)| (path, Change::new(path, before, after)));
        let wrote: Vec<(&String, Change)> = wrote.collect();
        let mut told = self.told()?;
        let mut parts = Vec::new();
        let mut shown = 0;
        for other in &others {
            for file in other.files.iter().filter(|file| first.contains(&file.path)) {
                let mine = Content::read(self.workspace, &file.path);
                let standing = standing(file, &mine);
                if shown == MOST_SHOWN
                    || standing == Standing::Same
                    || !self.is_news(&mut told, other, file)
                {
                    continue;
                }
                shown += 1;
                let clash = match standing {
                    Standing::Clash(_) => "\nThis clashes with what you have in that file now.",
                    _ => "",
                };
                parts.push(format!("{}{clash}", self.change(&mut told, other, file)));
            }
            for (path, mine) in &wrote {
                for file in other.files.iter().filter(|file| file.path != **path) {
                    let theirs = Change::of(file);
                    let used = mine.uses(&theirs);
                    if shown < MOST_SHOWN
                        && !used.is_empty()
                        && self.is_news(&mut told, other, file)
                    {
                        shown += 1;
                        let names: Vec<&str> = used.iter().map(|one| &one.name[..]).collect();
                        parts.push(format!(
                            "What you just wrote in {path} uses {}, which other work changes.\n{}",
                            names.join(", "),
                            self.change(&mut told, other, file)
                        ));
                    }
                    mine.touched();
                    let used = theirs.uses(mine);
                    for one in used.iter().filter(|one| one.is_certain) {
                        let parts_of = ["use", &key_of(other), &file.path, path, &one.name];
                        if self.is_new(&mut told, &parts_of) {
                            parts.push(format!(
                                "You just changed {} in {path}, and {} uses it in {}, which is new there. Both will be merged. {}",
                                one.name,
                                self.who(other),
                                file.path,
                                self.advice(other)
                            ));
                        }
                    }
                }
            }
            let task = other
                .task
                .as_ref()
                .filter(|task| task.is_at_work && !task.request.is_empty());
            if let Some(task) = task
                && self.is_new(&mut told, &["task", &key_of(other), &task.request])
            {
                parts.insert(0, format!(
                    "Another agent is at work {}. It was asked: \"{}\". This is only for you to know; do not do its task.",
                    place(other),
                    task.request
                ));
            }
        }
        told.save()?;
        if parts.is_empty() {
            return Ok(None);
        }
        let text = format!("{}\n\n{}", head(&others), parts.join("\n\n"));
        Ok(Some(self.answer(json!({ "additionalContext": text }))))
    }

    fn who(&self, other: &Other) -> String {
        match &other.task {
            Some(_) => format!("the agent {}", place(other)),
            None if other.is_computer => format!("computer {}", other.name),
            None if other.name.is_empty() => "the project".into(),
            None => format!("copy {}", other.name),
        }
    }

    fn change(&self, told: &mut Told, other: &Other, file: &Theirs) -> String {
        let who = self.who(other);
        let mut who = who.chars();
        let who: String = who
            .next()
            .into_iter()
            .flat_map(char::to_uppercase)
            .chain(who)
            .collect();
        let did = match (&file.renamed, &file.before, &file.after) {
            (Some(name), ..) => format!("renamed {} to {name}", file.path),
            (_, Content::None, _) => format!("created {}", file.path),
            (_, _, Content::None) => format!("deleted {}", file.path),
            _ => format!("changed {}", file.path),
        };
        let request = other.task.as_ref().map_or("", |task| &task.request);
        let why = match request {
            "" => String::new(),
            request => {
                self.is_new(told, &["task", &key_of(other), request]);
                format!(" while working on: \"{request}\"")
            }
        };
        let why = match &other.last_heard {
            None => why,
            Some(time) => {
                format!("{why} (this can be old: nothing was heard from that computer for {time})")
            }
        };
        let texts = (file.before.text(), file.after.text());
        let diff = match texts {
            (before, Some(after)) if file.before != Content::Unread => {
                let shown = show_changes(before.unwrap_or_default(), after, LONGEST);
                match &shown[..] {
                    "" => String::new(),
                    shown => format!("\nIts change so far:\n{shown}"),
                }
            }
            _ => "\n".into(),
        };
        let diff = if diff.is_empty() { "\n".into() } else { diff };
        format!("{who} {did}{why}.{diff}{}", self.advice(other))
    }

    /// What to do about it. Whoever works in the project itself cannot get anything from
    /// a copy but by a merge, which is for the user to decide.
    fn advice(&self, other: &Other) -> String {
        let can_take = other.is_computer || self.is_copy();
        let command = match &other.name[..] {
            name if other.is_computer => format!("codelapse link take {name}"),
            "" => "codelapse copy update".to_owned(),
            name => format!("codelapse copy take {name}"),
        };
        if can_take {
            let is_at_work = other.task.as_ref().is_some_and(|task| task.is_at_work);
            let half = if is_at_work && !other.name.is_empty() {
                " That agent is still at work: if something it brings is broken, leave it alone and run the command again later."
            } else {
                ""
            };
            let to = if other.is_computer {
                "this folder"
            } else {
                "your copy"
            };
            format!(
                "Both works will be merged, so yours has to fit this. Run \"{command}\" now: it brings everything that is new there into {to}, and your own changes stay. Then go on with your task on top of it.{half}"
            )
        } else {
            "That work will be merged into this folder, so yours has to fit it. Leave those lines alone if your task allows it.".into()
        }
    }

    fn is_copy(&self) -> bool {
        let dir = join(&join(self.workspace, &self.config.location), "store");
        crate::engine::copies::CopyOf::read(&dir).is_some()
    }

    fn answer(&self, fields: Value) -> Value {
        let mut answer = json!({});
        if self.agent.name == "copilot" {
            answer = fields.clone();
        }
        answer["hookSpecificOutput"] = json!({ "hookEventName": self.event });
        crate::json::merge(&mut answer["hookSpecificOutput"], &fields);
        answer
    }

    /// A note for the model.
    pub fn answer_text(&self, text: &str) -> Value {
        self.answer(json!({ "additionalContext": text }))
    }
}

fn place(other: &Other) -> String {
    match &other.name[..] {
        name if other.is_computer => format!("on computer {name}"),
        "" => "in the project itself".into(),
        name => format!("in copy {name}"),
    }
}

/// Whether an edit makes a clash that is not there without it.
fn is_new_clash(file: &Theirs, now: &Content, after: &Content) -> bool {
    let Standing::Clash(new) = standing(file, after) else {
        return false;
    };
    match standing(file, now) {
        Standing::Clash(old) => new.iter().any(|name| !old.contains(name)),
        _ => true,
    }
}

/// Whether a command names a file, by its path or the end of it.
fn is_named(command: &str, path: &str) -> bool {
    let is_apart = |c: char| c.is_whitespace() || "'\"`=:;|&<>(),".contains(c);
    let mut words = command
        .split(is_apart)
        .filter(|word| word.contains(['.', '/']));
    words.any(|word| {
        let word = word.trim_start_matches("./");
        let ends_with = |long: &str, end: &str| {
            long.strip_suffix(end)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
        };
        !word.is_empty() && (ends_with(path, word) || ends_with(word, path))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_names_files() {
        let named = |command: &str| is_named(command, "src/user.js");
        assert!(named("sed -n 1,80p src/user.js"));
        assert!(named("cat ./src/user.js | head"));
        assert!(named("cd src && cat 'user.js'"));
        assert!(named("cat /w/app/src/user.js"));
        assert!(!named("cat src/superuser.js"));
        assert!(!named("npm test user"));
        assert!(!named("ls ."));
    }
}
