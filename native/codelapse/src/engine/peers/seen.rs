//! Which version of each file one agent knows. It only grows by a line at a time, so a
//! read costs next to nothing, and two tools that the agent runs at once lose nothing.
//!
//! Each line has the time, what happened, a hash and a path as JSON. A line that cannot
//! be read is left out: then something is told twice, or not held.

use crate::fs::{self, Mode, Prepared, Sync};
use crate::path::parent;
use crate::util::now_ms;
use anyhow::{Context, Result};
use hashbrown::HashMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};

/// How an agent got to know a version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    /// It read the file, or a note showed what is new in it.
    Read,
    /// It wrote the file.
    Wrote,
    /// An edit was held, and the answer showed what is new.
    Held,
}

/// The version of a file that an agent knows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct View {
    pub hash: String,
    pub at: i64,
    pub how: How,
}

/// All of it for one agent.
#[derive(Default)]
pub struct Seen {
    path: String,
    /// When the agent was first noticed.
    pub since: i64,
    files: HashMap<String, View>,
    /// The version before an edit was held, as long as the agent cannot have read why.
    earlier: HashMap<String, Option<View>>,
    /// How often an edit of a file was held since the last message of the user.
    held: HashMap<String, usize>,
    /// Bytes that it was told since then.
    pub told: usize,
    lines: usize,
    /// What is not written yet.
    new: String,
}

/// A model needs longer than this to read an answer and to try again. What comes sooner
/// was sent together with the edit that was held.
const TOO_SOON: i64 = 1000;
/// Longer lists are cut down with the next message of the user.
const LONG: usize = 1000;
const MOST: usize = 500;
/// More than that is not from this program.
const LARGEST: i64 = 4 << 20;

impl Seen {
    pub fn load(path: String) -> Seen {
        let is_ours = fs::lstat(&path).is_ok_and(|stat| stat.is_file() && stat.size <= LARGEST);
        let text = if is_ours {
            fs::read_text(&path)
        } else {
            String::new()
        };
        let mut seen = Seen {
            path,
            ..Seen::default()
        };
        for line in text.lines() {
            seen.lines += 1;
            seen.follow(line);
        }
        if seen.since == 0 {
            seen.since = now_ms();
            seen.add('S', seen.since, "", "");
        }
        seen
    }

    fn follow(&mut self, line: &str) -> Option<()> {
        let mut parts = line.splitn(4, '\t');
        let at: i64 = parts.next()?.parse().ok()?;
        let (kind, hash) = (parts.next()?, parts.next()?);
        let path = parts.next();
        let how = match kind {
            "S" => {
                self.since = at;
                return None;
            }
            "T" => {
                self.held.clear();
                self.told = 0;
                return None;
            }
            "b" => {
                self.told += hash.parse::<usize>().ok()?;
                return None;
            }
            "r" => How::Read,
            "w" => How::Wrote,
            "h" => How::Held,
            _ => return None,
        };
        let path: String = serde_json::from_str(path?).ok()?;
        let view = View {
            hash: hash.to_owned(),
            at,
            how,
        };
        self.note(path, view);
        None
    }

    fn note(&mut self, path: String, view: View) {
        let (how, at) = (view.how, view.at);
        let old = self.files.insert(path.clone(), view);
        if how != How::Held {
            self.earlier.remove(&path);
            return;
        }
        *self.held.entry(path.clone()).or_default() += 1;
        let was_known = old
            .as_ref()
            .is_none_or(|old| old.how != How::Held || at - old.at > TOO_SOON);
        // Several edits that were sent together all count from the same version.
        if was_known {
            self.earlier.insert(path, old);
        }
    }

    fn add(&mut self, kind: char, at: i64, hash: &str, path: &str) {
        let path = serde_json::to_string(path).unwrap_or_default();
        self.new
            .push_str(&format!("{at}\t{kind}\t{hash}\t{path}\n"));
    }

    /// The version of a file that the agent knows, if any.
    pub fn view(&self, path: &str) -> Option<&View> {
        let view = self.files.get(path)?;
        if view.how == How::Held && now_ms() - view.at < TOO_SOON {
            return self.earlier.get(path)?.as_ref();
        }
        Some(view)
    }

    /// How often an edit of this file was held for the task that the agent is on.
    pub fn times_held(&self, path: &str) -> usize {
        self.held.get(path).copied().unwrap_or_default()
    }

    pub fn set(&mut self, path: &str, hash: &str, how: How) {
        let is_known = |view: &View| view.hash == hash && view.how == how;
        // An agent often reads the same file again.
        if how == How::Read && self.files.get(path).is_some_and(is_known) {
            return;
        }
        let kind = match how {
            How::Read => 'r',
            How::Wrote => 'w',
            How::Held => 'h',
        };
        let at = now_ms();
        self.add(kind, at, hash, path);
        let view = View {
            hash: hash.to_owned(),
            at,
            how,
        };
        self.note(path.to_owned(), view);
    }

    pub fn tell(&mut self, bytes: usize) {
        self.told += bytes;
        self.add('b', now_ms(), &bytes.to_string(), "");
    }

    /// The user has sent a message.
    pub fn begin_turn(&mut self, tmp_dir: &str) -> Result<()> {
        self.held.clear();
        self.earlier.clear();
        self.told = 0;
        if self.lines > LONG {
            let mut views: Vec<(String, View)> = self.files.drain().collect();
            views.sort_by_key(|(_, view)| -view.at);
            views.truncate(MOST);
            self.new.clear();
            self.add('S', self.since, "", "");
            for (path, view) in views.iter().rev() {
                let kind = if view.how == How::Wrote { 'w' } else { 'r' };
                self.add(kind, view.at, &view.hash, path);
            }
            self.files = views.into_iter().collect();
            self.add('T', now_ms(), "", "");
            let text = std::mem::take(&mut self.new);
            self.lines = 0;
            return Prepared::write(&self.path, text.as_bytes(), tmp_dir, Mode::File, Sync::None)
                .and_then(Prepared::put_in_place)
                .context("Cannot save what the agent knows");
        }
        self.add('T', now_ms(), "", "");
        self.save()
    }

    pub fn save(&mut self) -> Result<()> {
        if self.new.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.new);
        let open = || {
            OpenOptions::new()
                .append(true)
                .create(true)
                .open(&self.path)
        };
        let write = || {
            let mut file = open().or_else(|err| match err.kind() {
                ErrorKind::NotFound => {
                    fs::make_dirs(parent(&self.path)).map_err(std::io::Error::other)?;
                    open()
                }
                _ => Err(err),
            })?;
            // At once, so that it cannot mix with what another tool adds.
            file.write_all(text.as_bytes())
        };
        write().with_context(|| format!("Cannot write {}", self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(text: &str) -> Seen {
        let mut seen = Seen::default();
        for line in text.lines() {
            seen.follow(line);
        }
        seen
    }

    #[test]
    fn the_last_version_counts_and_damage_is_left_out() {
        let text = "5\tS\t\t\"\"\n6\tr\taa\t\"a b\\tc\"\nnonsense\n7\tw\tbb\t\"a b\\tc\"\n8\tr\tcc\t\"other\n\0\n9\tb\t70\t\"\"\n";
        let seen = seen(text);
        assert_eq!((seen.since, seen.told), (5, 70));
        let view = seen.view("a b\tc").unwrap();
        assert_eq!((&view.hash[..], view.at, view.how), ("bb", 7, How::Wrote));
        assert_eq!(seen.view("other"), None);
    }

    #[test]
    fn an_edit_that_was_sent_with_a_held_one_is_held_too() {
        let now = now_ms();
        let line = |at: i64, kind: &str, hash: &str| format!("{at}\t{kind}\t{hash}\t\"a\"\n");
        let hash = |text: &str| seen(text).view("a").map(|view| view.hash.clone());
        let read = line(now - 9000, "r", "old");
        let both = read.clone() + &line(now - 20, "h", "new") + &line(now - 10, "h", "new");
        assert_eq!(hash(&both).as_deref(), Some("old"));
        assert_eq!(seen(&both).times_held("a"), 2);
        let long_ago = read + &line(now - 5000, "h", "new");
        assert_eq!(hash(&long_ago).as_deref(), Some("new"));
        // It never read the file.
        assert_eq!(hash(&line(now, "h", "new")), None);
        let turn = both + &format!("{now}\tT\t\t\"\"\n");
        assert_eq!(seen(&turn).times_held("a"), 0);
    }
}
