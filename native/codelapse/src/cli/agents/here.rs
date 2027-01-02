//! What an agent hears about others that work in the same folder. See engine/peers for
//! how it is known what is news.
//!
//! An edit is held once if it touches lines that others changed and the agent cannot know,
//! if it no longer fits because of them, or if it uses a name that is gone. A command is
//! held once if it would take away what others did. Everything else is said after a step.

use super::alert::Listener;
use super::edits::{Edited, is_made};
use super::find;
use super::sweep::{Kind, Sweep, places, sweeps_in};
use crate::dates;
use crate::diff::LineDiff;
use crate::engine::alerts::{Change, Standing, show_changes, standing};
use crate::engine::copies::others::{Content, Theirs};
use crate::engine::peers::seen::How;
use crate::engine::peers::{GONE, Here, Me, News, Now, Who, hash_of};
use crate::engine::repair::command::commands_in;
use crate::engine::save::{self, Details};
use crate::engine::{Access, Config, Snapshot, Store, steps};
use crate::fs;
use crate::git::{STATUS_ARGS, Status, git, prefix};
use crate::path::{inside, is_under, join};
use crate::util::now_ms;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

/// Files that are shown with their changes at once.
const MOST_SHOWN: usize = 3;
/// Bytes of the changes in one file.
const LONGEST: usize = 2000;
/// Bytes for one message of the user. After that, changes are named but not shown.
const ENOUGH: usize = 24_000;
/// So often is an edit of some lines in one file held for one message of the user. Agents
/// that change the same line in turn know by then that they do.
const MOST_HELD: usize = 3;
/// Files of others that are compared with what an agent writes.
const MOST_COMPARED: usize = 40;
/// Better no news than late news.
const PATIENCE: Duration = Duration::from_millis(300);

const HEAD: &str = "[CodeLapse] Others work in this folder at the same time as you. This is only for you to know; do not do their tasks.";

/// A step that has ended.
pub struct Ended<'a> {
    pub saved: Option<&'a Snapshot>,
    /// The name of the tool, in small letters and without "_".
    pub tool: &'a str,
    pub input: &'a Value,
    /// The files that an edit names, by the path in the project and as they are written.
    pub named: Vec<(String, String)>,
    pub command: &'a str,
    pub folder: &'a str,
    pub began: Option<i64>,
}

pub struct Folder<'a> {
    listener: &'a Listener<'a>,
    here: Here<'a>,
    parts: Vec<String>,
    shown: usize,
}

impl<'a> Folder<'a> {
    pub fn load(listener: &'a Listener<'a>) -> Folder<'a> {
        let me = Me {
            agent: listener.agent.name,
            session: listener.session,
            worker: listener.worker,
        };
        Folder {
            here: Here::load(listener.workspace, &listener.store_dir(), me),
            listener,
            parts: Vec::new(),
            shown: 0,
        }
    }

    /// Notes something for this agent. False if it had that already.
    fn is_new(&self, parts: &[&str]) -> bool {
        // Rather twice than never.
        self.listener.is_new_here(parts).unwrap_or(true)
    }

    // ---- Before a step ----

    /// Why an edit is held, if it is.
    pub fn hold(&mut self, store: &mut Store, edits: &[Edited]) -> Result<Option<String>> {
        for edit in edits {
            let now = Now::read(self.listener.workspace, &edit.path);
            if self.here.can_be_news(&edit.path, &now, false) {
                self.hold_lines(store, edit, &now);
            }
        }
        for edit in edits {
            if self.parts.is_empty() && !self.here.is_alone() {
                self.hold_names(store, edit);
            }
        }
        // The same edit cannot be made again if its old text is gone.
        let again = if edits.iter().any(|edit| edit.after.is_some()) {
            " If the same edit is right, make it again and it goes through."
        } else {
            ""
        };
        let text = (!self.parts.is_empty()).then(|| {
            format!(
                "{HEAD}\n\n{}\n\nLook at the file as it is now, and make your edit so that both works stay.{again}",
                self.parts.join("\n\n")
            )
        });
        self.finish(text)
    }

    fn hold_lines(&mut self, store: &mut Store, edit: &Edited, now: &Now) {
        let path = &edit.path;
        let is_often = self.here.seen.times_held(path) >= MOST_HELD;
        let Some(news) = self.here.news(store, path, now, false) else {
            return;
        };
        let by = if news.who.is_empty() {
            "somebody"
        } else {
            "another agent"
        };
        // Such as a log. Nobody can tell what is in it, and nobody has to.
        let is_unclear = news.who.is_empty() && news.before == Content::Unread;
        // An edit that names the text it replaces takes away nothing else.
        let is_whole = edit.expected.is_empty() || edit.after.is_none();
        if is_unclear && !(is_whole && self.is_saved(store, path, now)) {
            return;
        }
        let why = match &edit.after {
            None if now.hash == GONE => "the file is not there any more".to_owned(),
            None => format!("{by} changed the text that it replaces"),
            Some(after) => {
                let theirs = theirs_of(&news);
                let what = standing(&theirs, after);
                if what == Standing::Same {
                    return;
                }
                // Whoever writes all of a file from memory loses what is new, however often.
                let is_whole = edit.expected.is_empty();
                let is_busy = news.who.iter().any(|who| who.is_at_work);
                let is_fine = !is_busy && is_known(&news, after, &edit.expected);
                // Without the version that it knows, nobody can tell which lines are new.
                let is_unclear = news.before == Content::Unread;
                if !is_whole && (is_often || is_fine || is_unclear) {
                    return;
                }
                if edit.expected.is_empty() {
                    format!("it would replace what {by} wrote there")
                } else {
                    format!("{by} changed the same lines")
                }
            }
        };
        let since = if news.was_known {
            " since you last saw the file"
        } else {
            ""
        };
        let shown = self.shown_news(&news, true);
        self.parts.push(format!(
            "{path} is as it was: your edit was not made yet, because {why}{since}.\n{shown}"
        ));
        self.here.seen.set(path, &now.hash, How::Held);
    }

    /// Whether snapshots hold a file, so that it is not an ignored one. What is new is saved
    /// for that, which the step would do next anyway.
    fn is_saved(&self, store: &mut Store, path: &str, now: &Now) -> bool {
        let details = Details {
            description: "Before an edit that was held".into(),
            tags: steps::TAGS.map(str::to_owned).to_vec(),
            ..Details::default()
        };
        if save::create_if_changed(store, self.listener.config, details).is_err() {
            return false;
        }
        if now.hash != GONE {
            let last = store.last_full_snapshot();
            return last.is_some_and(|last| store.find_file(&last.root, path).is_some());
        }
        // It is gone, so an older one has to have it.
        const MOST: usize = 50;
        let mut newest_first = store.snapshots().iter().rev().take(MOST);
        newest_first.any(|one| store.find_file(&one.root, path).is_some())
    }

    /// An edit that begins to use what another agent has renamed, removed or defined in
    /// another way.
    fn hold_names(&mut self, store: &Store, edit: &Edited) {
        let Some(after) = &edit.after else {
            return;
        };
        let now = Content::read(self.listener.workspace, &edit.path);
        let mine = Change::new(&edit.path, &now, after);
        if !mine.adds_names() {
            return;
        }
        let files = self.here.changed_files();
        let files = files.into_iter().filter(|path| *path != edit.path);
        for path in files.take(MOST_COMPARED) {
            let now = Now::read(self.listener.workspace, &path);
            if !self.here.can_be_news(&path, &now, false)
                || self.here.seen.times_held(&path) >= MOST_HELD
            {
                continue;
            }
            let Some(news) = self.here.news(store, &path, &now, false) else {
                continue;
            };
            let theirs = theirs_of(&news);
            let used = mine.uses(&Change::of(&theirs));
            let certain = used.iter().filter(|one| one.is_certain);
            let names: Vec<&str> = certain.map(|one| &one.name[..]).collect();
            if names.is_empty() || news.who.is_empty() {
                continue;
            }
            let shown = self.shown_news(&news, true);
            self.parts.push(format!(
                "{} is as it was: your edit was not made yet, because it uses {}, which another agent changed in {path}.\n{shown}",
                edit.path,
                names.join(", "),
            ));
            self.here.seen.set(&path, &now.hash, How::Held);
        }
    }

    /// Why a command is held that would also take away what others did, if it is.
    pub fn hold_command(&mut self, command: &str, folder: &str) -> Result<Option<String>> {
        if self.here.is_alone() {
            return Ok(None);
        }
        for sweep in sweeps_in(command, folder) {
            if let Some(part) = self.reached(&sweep) {
                self.parts.push(part);
            }
        }
        let text = (!self.parts.is_empty()).then(|| {
            format!(
                "{HEAD}\n\n{}\n\nIf you mean it like that, run the same command again and it goes through.",
                self.parts.join("\n\n")
            )
        });
        self.finish(text)
    }

    fn reached(&self, sweep: &Sweep) -> Option<String> {
        const MOST_NAMED: usize = 8;
        let workspace = self.listener.workspace;
        let is_reached = |path: &str| match &sweep.places {
            None => true,
            Some(places) => {
                let full = join(workspace, path);
                places.iter().any(|place| is_under(&full, place))
            }
        };
        let others = self.here.at_work().into_iter();
        let mut others: Vec<(Who, Vec<String>)> = others
            .map(|(who, files)| {
                let files = files.into_iter().filter(|path| is_reached(path));
                (who, files.cloned().collect())
            })
            .collect();
        if sweep.places.is_some() && sweep.kind == Kind::Replaces {
            // Whoever knows what is in a file may do with it what it wants.
            for (_, files) in &mut others {
                files.retain(|path| {
                    let now = Now::read(workspace, path);
                    now.hash != GONE
                        && self
                            .here
                            .seen
                            .view(path)
                            .is_none_or(|view| view.hash != now.hash)
                });
            }
        }
        if matches!(sweep.kind, Kind::Discards | Kind::Commits | Kind::Staged) {
            let all: BTreeSet<&String> = others.iter().flat_map(|(_, files)| files).collect();
            let open = not_committed(workspace, &all, sweep.kind == Kind::Staged);
            for (_, files) in &mut others {
                files.retain(|path| open.contains(path));
            }
        }
        if sweep.kind == Kind::Switches {
            others.retain(|(who, _)| !who.is_own_helper);
        }
        others.retain(|(_, files)| !files.is_empty());
        let names = others.iter().flat_map(|(who, files)| {
            let who = [&who.session[..], &who.worker, &who.turn];
            who.into_iter().chain(files.iter().map(String::as_str))
        });
        // Whoever insisted to stage all of it is not asked again for the commit.
        let what = match sweep.kind {
            Kind::Commits | Kind::Staged => "commit",
            _ => &sweep.name,
        };
        let mut about: Vec<&str> = vec!["sweep", what];
        about.extend(names);
        if others.is_empty() || !self.is_new(&about) {
            return None;
        }
        let mut lines = vec![format!(
            "`{}` was not run yet, because {}",
            sweep.name,
            match sweep.kind {
                Kind::Discards => "it would also take back what others changed and did not commit:",
                Kind::Replaces => "it would delete or replace what others are working on:",
                Kind::Commits => "it would also commit what others have not finished:",
                Kind::Staged => "it would also commit what others have staged and not finished:",
                Kind::Switches =>
                    "the folder has one branch for everybody, and others are at work in it:",
            }
        )];
        for (who, files) in &others {
            let mut named: Vec<&str> = files.iter().map(String::as_str).collect();
            let more = named.len().saturating_sub(MOST_NAMED);
            named.truncate(MOST_NAMED);
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            lines.push(format!(
                "- {}{more}: {}",
                named.join(", "),
                self.described(who)
            ));
        }
        let mut files = others.iter().flat_map(|(_, files)| files);
        let shared = files.find(|path| self.here.is_own(path));
        lines.push(match sweep.kind {
            // `git checkout -- <file>` is meant for its own changes, and takes all of them.
            Kind::Discards if shared.is_some() => format!(
                "To take back only what you did yourself: `codelapse agent steps --session {} --file {}` lists your steps there, and `codelapse agent undo <id>` takes one back and keeps what others did.",
                self.listener.session,
                // It is typed where the agent is.
                shared.map_or(String::new(), |path| {
                    match self.listener.folder == self.listener.workspace {
                        true => path.clone(),
                        false => join(self.listener.workspace, path),
                    }
                })
            ),
            Kind::Discards => "Name only your own files, such as `git restore <file>` or `git stash push -- <file>`.".into(),
            Kind::Commits | Kind::Staged => "All share one list of staged files. To commit only your own, whatever else is staged: `git add <file>`, then `git commit -m <message> -- <file>`.".into(),
            Kind::Replaces => "Look at the files first. If your task needs this, keep what the others did.".into(),
            Kind::Switches => "What they do next would land on that branch too. Stay on this one if your task allows it. For a branch of your own, `codelapse copy add <name>` or `git worktree add` gives you a folder of your own.".into(),
        });
        Some(lines.join("\n"))
    }

    // ---- After a step ----

    /// What to know about files that the agent has just read.
    pub fn after_read(&mut self, paths: &[String]) -> Result<Option<String>> {
        let mut open = None;
        for path in paths {
            let now = Now::read(self.listener.workspace, path);
            if self.here.can_be_news(path, &now, true) {
                if open.is_none() {
                    let config = Config {
                        timeout: PATIENCE,
                        ..self.listener.config.clone()
                    };
                    let store = Store::open(self.listener.workspace, &config, Access::Read);
                    open = Some(store?);
                }
                if let Some(store) = &open {
                    self.tell_read(store, path, &now, false);
                }
            }
            if now.hash != GONE {
                self.here.seen.set(path, &now.hash, How::Read);
            }
        }
        self.told()
    }

    fn tell_read(&mut self, store: &Store, path: &str, now: &Now, is_shown: bool) {
        let news = self.here.news(store, path, now, true);
        // Whoever reads a file sees what the user did there.
        if let Some(news) = news.filter(|news| !news.who.is_empty()) {
            let shown = self.shown_news(&news, is_shown);
            self.parts.push(shown);
        }
    }

    /// What to know after an edit or a command.
    pub fn after_step(&mut self, store: &Store, step: &Ended) -> Result<Option<String>> {
        if let Some(began) = step.began {
            self.check_made(step, began);
        }
        let changed = self.follow_changes(store, step)?;
        self.follow_command(store, step, &changed);
        if !self.here.is_alone() {
            self.compare_names(store, step)?;
        }
        self.told()
    }

    /// Two edits at the same moment: each tool reads the file, and the second one writes
    /// what it had read before the first one wrote.
    fn check_made(&mut self, step: &Ended, began: i64) {
        for (path, typed) in &step.named {
            if !self.here.changed_since(path, began) && !self.is_edited_now(path, began) {
                continue;
            }
            let now = Now::read(self.listener.workspace, path);
            let text = now.content.text().unwrap_or_default();
            if is_made(step.tool, step.input, typed, text) == Some(false) {
                self.parts.push(format!(
                    "{path}: your edit is not in the file, because another agent wrote it at the same moment. Read the file and make your edit again."
                ));
                self.here.seen.set(path, &now.hash, How::Read);
            }
        }
    }

    fn is_edited_now(&self, path: &str, began: i64) -> bool {
        const LONGEST: i64 = 60_000;
        let me = Me {
            agent: self.listener.agent.name,
            session: self.listener.session,
            worker: self.listener.worker,
        };
        let files = [path.to_owned()];
        Here::others_edit(&self.listener.store_dir(), &files, me, began - LONGEST)
    }

    /// Looks at each file that the step changed: whether the agent knew what was in it, and
    /// if not, whether that is still there. Returns the files.
    fn follow_changes(&mut self, store: &Store, step: &Ended) -> Result<BTreeSet<String>> {
        let Some(saved) = step.saved else {
            return Ok(BTreeSet::new());
        };
        let Some(own) = &saved.step else {
            return Ok(BTreeSet::new());
        };
        let (old, new) = (store.flatten(&own.before)?, store.flatten(&own.after)?);
        let paths: BTreeSet<String> = old.keys().chain(new.keys()).cloned().collect();
        let mut has_lost = false;
        let mut left_out = Vec::new();
        for path in &paths {
            let after = hash_of(new.get(path));
            let was = Now::hashed(hash_of(old.get(path)));
            if self.here.can_be_news(path, &was, false) {
                if self.shown >= MOST_SHOWN {
                    // It is told when the agent comes back to the file.
                    left_out.push(&path[..]);
                    continue;
                }
                let was = Now::stored(store, old.get(path));
                if let Some(news) = self.here.news(store, path, &was, false) {
                    let after = Now::stored(store, new.get(path)).content;
                    has_lost |= self.tell_change(&news, &after, step);
                }
            }
            self.here.seen.set(path, &after, How::Wrote);
        }
        if !left_out.is_empty() {
            let count = left_out.len();
            left_out.truncate(8);
            self.parts.push(format!(
                "Your step also changed {count} more files that others changed: {}{}",
                left_out.join(", "),
                if count > left_out.len() { ", ..." } else { "." }
            ));
        }
        if has_lost {
            self.parts.push(format!(
                "Put back what was not yours to change. To take back all of your last step: codelapse agent undo {}",
                saved.id
            ));
        }
        Ok(paths)
    }

    /// Returns whether something of the others is gone.
    fn tell_change(&mut self, news: &News, after: &Content, step: &Ended) -> bool {
        let edits = super::edits::edited(step.tool, step.input, &|_| news.now.clone());
        let expected = edits.first().map_or("", |edit| &edit.expected);
        let is_there =
            standing(&theirs_of(news), after) == Standing::Same || is_known(news, after, expected);
        if news.who.is_empty() && news.before == Content::Unread && expected.is_empty() {
            self.parts.push(format!(
                "{} was changed after you last saw it, and no agent did it. It was probably the user. No snapshot has the version that you saw, so look whether your step kept what was new.",
                news.path
            ));
            self.shown += 1;
            return true;
        }
        if is_there && news.who.is_empty() {
            return false;
        }
        let shown = self.shown_news(news, true);
        self.parts.push(if is_there {
            shown
        } else {
            format!(
                "Your last step took out or changed what others did in {}, which you had not seen.\n{shown}",
                news.path
            )
        });
        !is_there
    }

    /// Files that a command names, such as with cat or sed -n.
    fn follow_command(&mut self, store: &Store, step: &Ended, changed: &BTreeSet<String>) {
        const MOST: usize = 10;
        if step.command.is_empty() {
            return;
        }
        let workspace = self.listener.workspace;
        let mut files = BTreeSet::new();
        for ran in commands_in(step.command, step.folder) {
            for word in ran.words.iter().skip(1) {
                if files.len() == MOST || !word.contains(['.', '/']) || word.starts_with('-') {
                    continue;
                }
                let full = places(std::slice::from_ref(word), &ran.folder);
                let Some(path) = inside(workspace, &full[0]) else {
                    continue;
                };
                let stat = fs::lstat(&join(workspace, &path));
                if stat.is_ok_and(|stat| stat.is_file()) && !changed.contains(&path) {
                    files.insert(path);
                }
            }
        }
        for path in files {
            let now = Now::read(workspace, &path);
            if self.here.can_be_news(&path, &now, true) {
                if self.shown >= MOST_SHOWN {
                    continue;
                }
                self.tell_read(store, &path, &now, true);
            }
            self.here.seen.set(&path, &now.hash, How::Read);
        }
    }

    /// What this step uses of what others are changing, and the other way round.
    fn compare_names(&mut self, store: &Store, step: &Ended) -> Result<()> {
        const MOST_OWN: usize = 5;
        let Some(own) = step.saved.and_then(|saved| saved.step.as_ref()) else {
            return Ok(());
        };
        let others = self.here.at_work();
        if others.is_empty() {
            return Ok(());
        }
        let (old, new) = (store.flatten(&own.before)?, store.flatten(&own.after)?);
        let paths: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
        if paths.len() > MOST_OWN {
            return Ok(());
        }
        let texts: Vec<(&String, Content, Content)> = paths
            .into_iter()
            .map(|path| {
                let of = |entry| Now::stored(store, entry).content;
                (path, of(old.get(path)), of(new.get(path)))
            })
            .collect();
        let mine: Vec<Change> = texts
            .iter()
            .map(|(path, before, after)| Change::new(path, before, after))
            .collect();
        let mut compared = 0;
        for (who, files) in &others {
            for path in files {
                if texts.iter().any(|(own, ..)| own == path) || compared == MOST_COMPARED {
                    continue;
                }
                compared += 1;
                let Some(theirs) = self.here.work_on(store, who, path) else {
                    continue;
                };
                let change = Change::of(&theirs);
                for mine in &mine {
                    let used = mine.uses(&change);
                    let names: Vec<&str> = used.iter().map(|one| &one.name[..]).collect();
                    let about = ["inside", &who.session, &who.worker, &who.turn, path];
                    if !names.is_empty()
                        && self.here.can_be_news(
                            path,
                            &Now::read(self.listener.workspace, path),
                            false,
                        )
                        && self.is_new(&about)
                    {
                        self.parts.push(format!(
                            "What you just wrote in {} uses {}, which is being changed in {path} by {}",
                            mine.path(),
                            names.join(", "),
                            self.described(who)
                        ));
                    }
                    mine.touched();
                    for one in change.uses(mine).iter().filter(|one| one.is_certain) {
                        let about = [
                            "use",
                            &who.session,
                            &who.worker,
                            path,
                            mine.path(),
                            &one.name,
                        ];
                        if self.is_new(&about) {
                            self.parts.push(format!(
                                "You just changed {} in {}, and new code in {path} uses it. That is by {} Keep it working for both.",
                                one.name,
                                mine.path(),
                                self.described(who)
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Who is at work here, for an agent that gets a task or comes across them.
    pub fn after_request(&mut self) -> Result<Option<String>> {
        self.told()
    }

    // ---- In words ----

    /// Others that this agent has not heard of yet.
    fn newcomers(&self) -> Vec<String> {
        const MOST: usize = 4;
        const MOST_NAMED: usize = 5;
        let others = self.here.at_work().into_iter();
        let others = others.filter(|(who, _)| !who.is_own_helper && !who.request.is_empty());
        let mut lines = Vec::new();
        for (who, files) in others.take(MOST) {
            if self.is_new(&["asked", &who.session, &who.turn]) {
                let more = files.len().saturating_sub(MOST_NAMED);
                let named = files.iter().take(MOST_NAMED);
                let named: Vec<&str> = named.map(|path| &path[..]).collect();
                lines.push(format!(
                    "{} is at work here. It was asked: \"{}\". So far it changed {}{}.",
                    capital(&name_of(&who)),
                    who.request,
                    named.join(", "),
                    match more {
                        0 => String::new(),
                        more => format!(" and {more} more"),
                    }
                ));
            }
        }
        lines
    }

    fn told(&mut self) -> Result<Option<String>> {
        let mut parts = self.newcomers();
        parts.append(&mut self.parts);
        let text = (!parts.is_empty()).then(|| format!("{HEAD}\n\n{}", parts.join("\n\n")));
        self.finish(text)
    }

    /// Notes what the agent knows now.
    fn finish(&mut self, text: Option<String>) -> Result<Option<String>> {
        if let Some(text) = &text {
            self.here.seen.tell(text.len());
        }
        if self.listener.has_store() {
            self.here.seen.save()?;
        }
        Ok(text)
    }

    /// Who somebody is, and what for. The whole request is only said once.
    fn described(&self, who: &Who) -> String {
        const SHORT: usize = 60;
        let state = if who.is_at_work {
            format!(
                ", still at work (last step {} ago)",
                dates::length(now_ms() - who.last)
            )
        } else {
            ", which is not at work any more".into()
        };
        let sure = if who.overlaps {
            " Commands of several agents ran at that moment, so some of it may be from another one."
        } else {
            ""
        };
        let request = if who.request.is_empty() || who.is_own_helper {
            String::new()
        } else if self.is_new(&["asked", &who.session, &who.turn]) {
            format!(" It was asked: \"{}\".", who.request)
        } else {
            let start: String = who.request.chars().take(SHORT).collect();
            let dots = if start.len() < who.request.len() {
                "..."
            } else {
                ""
            };
            format!(" It was asked: \"{start}{dots}\".")
        };
        format!("{}{state}.{request}{sure}", name_of(who))
    }

    /// What is new in a file: who did it, and the lines.
    fn shown_news(&mut self, news: &News, is_shown: bool) -> String {
        const MOST_NAMED: usize = 3;
        let path = &news.path;
        let did = match (&news.renamed, &news.before, &news.now) {
            (Some(name), ..) => format!("{path} has a new name, {name}"),
            (_, Content::None, _) => format!("{path} is new"),
            (_, _, Content::None) => format!("{path} was deleted"),
            _ => format!("{path} was changed"),
        };
        let mut text = match (&news.who[..], news.cause) {
            ([], Some(cause)) => format!("{did}. {cause}."),
            ([], None) => format!(
                "{did}, and no agent did it. It was probably the user or a program of the user, so keep it."
            ),
            (who, _) => {
                let who: Vec<String> = who
                    .iter()
                    .take(MOST_NAMED)
                    .map(|who| self.described(who))
                    .collect();
                let more = if news.is_more {
                    " After that, it was changed by somebody who is no agent."
                } else {
                    ""
                };
                format!("{did} by {}{more}", who.join(" Also by "))
            }
        };
        self.shown += 1;
        let (before, now) = (news.before.text().unwrap_or(""), news.now.text());
        let Some(now) = now.filter(|_| news.before != Content::Unread) else {
            return text;
        };
        let is_long = self.here.seen.told > ENOUGH;
        if is_shown && !is_long {
            let shown = show_changes(before, now, LONGEST);
            if !shown.is_empty() {
                text.push_str("\nWhat is new there:\n");
                text.push_str(shown.trim_end());
            }
        } else if news.before != Content::None {
            text.push_str(&format!("\nNew there: {}.", lines_of(before, now)));
        }
        if news.who.iter().any(|who| who.is_at_work) {
            text.push_str(
                "\nIt may not be finished. Build on it, and leave those lines alone if your task allows it.",
            );
        }
        text
    }
}

fn theirs_of(news: &News) -> Theirs {
    Theirs {
        path: news.path.clone(),
        before: news.before.clone(),
        after: news.now.clone(),
        renamed: news.renamed.clone(),
    }
}

/// Whether the agent has shown that it knows the lines that it takes out, as it had to
/// name them. It can have found them with a search, which no hook tells of.
fn is_known(news: &News, after: &Content, expected: &str) -> bool {
    let texts = (news.now.text(), after.text());
    let (Some(now), Some(after)) = texts else {
        return false;
    };
    let before = news.before.text().unwrap_or("");
    let lines: Vec<&str> = now.lines().collect();
    let range = |range: std::ops::Range<usize>| range.collect::<BTreeSet<usize>>();
    let theirs = LineDiff::new(before, now, false).hunks(0);
    let theirs: BTreeSet<usize> = theirs.into_iter().flat_map(|one| range(one.new)).collect();
    let mine = LineDiff::new(now, after, false).hunks(0);
    let mine: BTreeSet<usize> = mine.into_iter().flat_map(|one| range(one.old)).collect();
    let mut both = theirs.intersection(&mine).peekable();
    both.peek().is_some()
        && both.all(|line| {
            let line = lines.get(*line).map_or("", |line| line.trim());
            expected.contains(line)
        })
}

/// "lines 3 to 5, 9, something was removed after line 12"
fn lines_of(before: &str, now: &str) -> String {
    const MOST: usize = 8;
    let hunks = LineDiff::new(before, now, false).hunks(0);
    let mut lines = Vec::new();
    let mut removed = Vec::new();
    for hunk in hunks.iter().take(MOST) {
        let (start, end) = (hunk.new.start + 1, hunk.new.end);
        match hunk.new.len() {
            0 => removed.push(hunk.new.start.to_string()),
            1 => lines.push(start.to_string()),
            _ => lines.push(format!("{start} to {end}")),
        }
    }
    let mut parts = Vec::new();
    if !lines.is_empty() {
        let is_one = lines.len() == 1 && !lines[0].contains(' ');
        let word = if is_one { "line" } else { "lines" };
        parts.push(format!("{word} {}", lines.join(", ")));
    }
    if !removed.is_empty() {
        parts.push(format!(
            "something was removed after line {}",
            removed.join(", ")
        ));
    }
    if hunks.len() > MOST {
        parts.push("and more".into());
    }
    parts.join(", ")
}

fn name_of(who: &Who) -> String {
    match (&who.worker[..], who.is_own_helper) {
        ("", true) => "the agent that you help".into(),
        (_, true) => "another helper of this session".into(),
        _ => {
            let title = find(&who.agent).map_or("", |agent| agent.title);
            format!("another agent ({title})")
        }
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

/// Which of these files have something that is in no commit, or is staged for the next one.
fn not_committed(
    workspace: &str,
    files: &BTreeSet<&String>,
    only_staged: bool,
) -> BTreeSet<String> {
    if files.is_empty() {
        return BTreeSet::new();
    }
    let mut args = STATUS_ARGS.to_vec();
    args.extend(["--untracked-files=all", "--"]);
    args.extend(files.iter().map(|path| &path[..]));
    let answer = git(workspace, &args).only_folder().run();
    let (Ok(answer), Ok(prefix)) = (answer, prefix(workspace)) else {
        // Without git the command does nothing anyway.
        return BTreeSet::new();
    };
    let changes = Status::parse(&answer).changes.into_iter();
    let changes = changes.filter(|change| !only_staged || change.staged);
    let paths = changes.flat_map(|change| [Some(change.path), change.from]);
    let paths = paths.flatten().filter_map(|path| {
        let path = path.strip_prefix(prefix.trim_end_matches('/'))?;
        Some(path.trim_start_matches('/').to_owned())
    });
    paths.collect()
}

/// The answer that holds a step.
pub fn held(text: &str) -> Value {
    json!({ "permissionDecision": "deny", "permissionDecisionReason": text })
}
