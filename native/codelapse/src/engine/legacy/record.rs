//! Reads one snapshot of an older version.

use super::{OldFiles, QUARANTINE};
use crate::engine::{CONNECTION_FILE, Snapshot, TreeEntry};
use crate::fs::{self, Stat};
use crate::json;
use crate::path::{is_safe, join};
use serde_json::Value;
use std::sync::Arc;

pub struct Record {
    /// The name in store/imported.
    pub name: String,
    path: String,
    pub stat: Stat,
    pub state: State,
}

pub enum State {
    Listed,
    Read(Box<Content>),
    /// Its files are being put in the store.
    Working,
    Ready {
        /// Until it is moved.
        snapshot: Option<Box<Snapshot>>,
        files: Arc<OldFiles>,
    },
    /// The record is not a usable snapshot and never will be.
    Damaged(String),
    /// It could not be read this time.
    Unreadable(String),
}

pub struct Content {
    pub snapshot: Snapshot,
    pub entries: Vec<Entry>,
}

pub struct Entry {
    pub path: String,
    /// The snapshot that a difference starts from, or that has the same file.
    pub base: String,
    pub content: Option<String>,
    pub diff: String,
    pub deleted: bool,
    pub problem: Option<&'static str>,
    /// What it turned out to be.
    pub file: TreeEntry,
    pub misread: Option<TreeEntry>,
}

pub fn path(dir: &str, name: &str) -> String {
    let path = join(dir, name);
    if fs::lstat(&path).is_ok_and(|stat| stat.is_file()) {
        return path;
    }
    join(&path, "snapshot.json")
}

pub fn file_state(stat: &Stat) -> String {
    format!("{} {}", stat.size, stat.mtime)
}

pub fn is_id(text: &str) -> bool {
    let good = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-');
    !matches!(text, "" | "." | "..") && text.bytes().all(good)
}

/// A number, which some versions wrote as text.
pub fn number(value: &Value, name: &str) -> i64 {
    let value = value.get(name);
    value
        .and_then(Value::as_f64)
        .or_else(|| value?.as_str()?.parse().ok())
        .unwrap_or(0.0) as i64
}

impl Record {
    pub fn new(dir: &str, name: String) -> Record {
        Record {
            path: path(dir, &name),
            name,
            stat: Stat::default(),
            state: State::Listed,
        }
    }

    pub fn content(&self) -> Option<&Content> {
        match &self.state {
            State::Read(content) => Some(content),
            _ => None,
        }
    }

    pub fn read(&mut self) {
        if !matches!(self.state, State::Listed) {
            return;
        }
        let mut data = Vec::new();
        let read = fs::lstat(&self.path).and_then(|stat| {
            if stat.is_file() {
                fs::read_into(&self.path, &mut data)
            } else {
                Err(fs::Error::IsLink)
            }
        });
        self.state = match read {
            Err(fs::Error::IsLink) => State::Unreadable("it is not a regular file".into()),
            Err(err) => State::Unreadable(err.to_string()),
            Ok(stat) => {
                self.stat = stat;
                match parse(&self.name, data) {
                    Ok(content) => State::Read(Box::new(content)),
                    Err(reason) => State::Damaged(reason),
                }
            }
        };
    }
}

fn parse(name: &str, data: Vec<u8>) -> Result<Content, String> {
    let text = String::from_utf8_lossy(&data);
    let mut value = json::parse(&text).map_err(|err| err.to_string())?;
    drop(data);
    let files = value.get_mut("files").map(Value::take);
    let id = json::text(&value, "id");
    let Some(Value::Object(files)) = files.filter(|_| is_id(id)) else {
        return Err("it does not hold a snapshot".into());
    };
    if !name.starts_with(QUARANTINE) && id != name {
        return Err("it holds another snapshot than its name says".into());
    }
    Ok(Content {
        snapshot: Snapshot::from_old(&value, id),
        entries: files
            .into_iter()
            .map(|(name, file)| Entry::new(&name, file))
            .collect(),
    })
}

impl Entry {
    fn new(name: &str, mut value: Value) -> Entry {
        // On Windows the paths were stored with backslashes.
        let path = name.replace('\\', "/");
        let mut take = |name| match value.get_mut(name).map(Value::take) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        let content = take("content");
        let diff = take("diff").unwrap_or_default();
        let base = take("baseSnapshotId").unwrap_or_default();
        let problem = if json::is_true(&value, "isBinary") && content.is_none() {
            Some("the older version did not save files that are not text")
        } else if path == CONNECTION_FILE {
            Some("it was only good while that VS Code ran")
        } else if !is_safe(&path) {
            Some("its path cannot be used on this computer")
        } else if content.is_none() && base.is_empty() {
            Some("the older version did not save its content")
        } else {
            None
        };
        Entry {
            path,
            base,
            content,
            diff,
            deleted: json::is_true(&value, "deleted"),
            problem,
            file: TreeEntry::default(),
            misread: None,
        }
    }

    pub fn needs_base(&self) -> bool {
        self.problem.is_none() && self.content.is_none()
    }
}
