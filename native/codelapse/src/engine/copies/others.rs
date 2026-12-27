//! What is new in the other folders of a project, seen from one of them: the project
//! itself and each of its copies. This only looks, and waits for nobody for long.

use super::exchanges::{self, Common, Had, Past};
use super::{ConfigOf, Copy, CopyOf, LIST, List, load, load_from};
use crate::diff::{as_text, likeness};
use crate::engine::compare::{Differing, differing_across};
use crate::engine::snapshot::Current;
use crate::engine::steps::{self, Task};
use crate::engine::{Access, Config, Store, TreeEntry};
use crate::fs;
use crate::path::{base_name, join};
use anyhow::Result;
use std::time::Duration;

/// An agent waits for this, so better no news than late news.
const PATIENCE: Duration = Duration::from_millis(300);
/// Only so many files of each folder are read, and only small ones.
pub const MOST_READ: usize = 40;
pub const LARGEST: i64 = 256 * 1024;

/// Another folder of the same project.
pub struct Other {
    /// The name of the copy or the computer. Empty for the project.
    pub name: String,
    /// It is the project on another computer, see link.
    pub is_computer: bool,
    /// For how long nothing was heard from there, if that is long.
    pub last_heard: Option<String>,
    pub task: Option<Task>,
    /// The files that it changed and this folder does not have like that yet.
    pub files: Vec<Theirs>,
}

pub struct Theirs {
    pub path: String,
    /// With all that both folders had.
    pub before: Content,
    /// As it is there now.
    pub after: Content,
    /// Its name there, if it seems to have a new one.
    pub renamed: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Content {
    None,
    Text(String),
    /// Not text, or too much of it.
    Unread,
}

impl Content {
    pub fn text(&self) -> Option<&str> {
        match self {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }

    fn of(data: Option<Vec<u8>>) -> Content {
        let text = data.as_deref().and_then(as_text);
        text.map_or(Content::Unread, |text| Content::Text(text.to_owned()))
    }

    pub fn stored(store: &Store, entry: &TreeEntry) -> Content {
        if !entry.kind.is_regular() || entry.size > LARGEST {
            return Content::Unread;
        }
        Content::of(store.objects.get(&entry.hash).ok())
    }

    /// As it is in a folder now.
    pub fn read(workspace: &str, path: &str) -> Content {
        let full = join(workspace, path);
        match fs::lstat(&full) {
            Err(fs::Error::NotFound) => Content::None,
            Ok(stat) if stat.kind == fs::StatKind::File && stat.size <= LARGEST => {
                Content::of(fs::read(&full).ok())
            }
            _ => Content::Unread,
        }
    }
}

/// The folder in question, and where its project is.
struct Here {
    /// Empty for the project itself.
    id: String,
    project: String,
    config: Config,
}

/// Nothing if the folder is neither a copy nor has any. Both have to name each other,
/// as one of them can be from a stranger.
fn find_here(workspace: &str, config: &Config, config_of: ConfigOf) -> Option<Here> {
    let store = |folder: &str, config: &Config| join(&join(folder, &config.location), "store");
    let own = store(workspace, config);
    let Some(of) = CopyOf::read(&own) else {
        return fs::exists(&join(&own, LIST)).then(|| Here {
            id: exchanges::PROJECT.into(),
            project: workspace.to_owned(),
            config: config.clone(),
        });
    };
    let config = config_of(&of.project).ok()?;
    let list = load_from(&store(&of.project, &config)).ok()?;
    let mut copies = list.copies.iter();
    let is_here = |copy: &Copy| copy.id == of.id && fs::is_same_folder(&copy.path, workspace);
    copies.any(is_here).then_some(Here {
        id: of.id,
        project: of.project,
        config,
    })
}

/// The project that this folder is a copy of, and its settings.
pub fn project_of(
    workspace: &str,
    config: &Config,
    config_of: ConfigOf,
) -> Option<(String, Config)> {
    let here = find_here(workspace, config, config_of)?;
    (here.id != exchanges::PROJECT).then_some((here.project, here.config))
}

/// The copies of a project, and their settings.
pub fn copies_of(workspace: &str, config: &Config, config_of: ConfigOf) -> Vec<(String, Config)> {
    let dir = join(&join(workspace, &config.location), "store");
    if !fs::exists(&join(&dir, LIST)) {
        return Vec::new();
    }
    let list = load_from(&dir).unwrap_or_default();
    let copies = list.copies.into_iter();
    let copies = copies.filter(|copy| !copy.unfinished && !copy.removing);
    let copies = copies.filter_map(|copy| {
        let config = config_of(&copy.path).ok()?;
        let of = CopyOf::read(&join(&join(&copy.path, &config.location), "store"))?;
        let is_it = of.id == copy.id && fs::is_same_folder(&of.project, workspace);
        is_it.then_some((copy.path, config))
    });
    copies.collect()
}

/// What the others have that this folder lacks. Files in first are always read. Whoever
/// is busy or cannot be read is left out.
pub fn look_at_others(
    workspace: &str,
    config: &Config,
    config_of: ConfigOf,
    first: &[String],
) -> Vec<Other> {
    let Some(here) = find_here(workspace, config, config_of) else {
        return Vec::new();
    };
    let config = Config {
        timeout: PATIENCE,
        ..here.config
    };
    let Ok(project) = Store::open(&here.project, &config, Access::Read) else {
        return Vec::new();
    };
    let Ok(list) = load(&project) else {
        return Vec::new();
    };
    let current = if here.id == exchanges::PROJECT {
        project.current().clone()
    } else {
        let own = join(&join(workspace, &config.location), "store/current");
        let data = fs::read(&own).unwrap_or_default();
        serde_json::from_slice(&data).unwrap_or_default()
    };
    let look = Look {
        project: &project,
        list: &list,
        id: &here.id,
        current,
        first,
    };
    let mut others = Vec::new();
    if here.id != exchanges::PROJECT {
        others.extend(look.at("", exchanges::PROJECT, &project).ok());
    }
    let copies = list.copies.iter().filter(|copy| copy.id != here.id);
    for copy in copies.filter(|copy| !copy.unfinished && !copy.removing) {
        others.extend(look.at_copy(copy, config_of).ok().flatten());
    }
    others
}

struct Look<'a> {
    project: &'a Store,
    list: &'a List,
    /// The folder that wants to know.
    id: &'a str,
    current: Current,
    first: &'a [String],
}

impl Look<'_> {
    fn at_copy(&self, copy: &Copy, config_of: ConfigOf) -> Result<Option<Other>> {
        let config = Config {
            timeout: PATIENCE,
            ..config_of(&copy.path)?
        };
        let dir = join(&join(&copy.path, &config.location), "store");
        let of = CopyOf::read(&dir);
        if !of.is_some_and(|of| {
            of.id == copy.id && fs::is_same_folder(&of.project, &self.project.workspace)
        }) {
            return Ok(None);
        }
        let store = Store::open(&copy.path, &config, Access::Read)?;
        self.at(&copy.name, &copy.id, &store).map(Some)
    }

    fn at(&self, name: &str, id: &str, store: &Store) -> Result<Other> {
        let known = Past::of(self.id, self.current.clone()).known(&self.list.exchanges);
        let theirs = Past::new(id, store).known(&self.list.exchanges);
        let common = Common::new(
            self.project,
            self.project,
            [self.current.clone(), store.current().clone()],
            &self.list.exchanges,
            [&known, &theirs],
        );
        let mut other = Other {
            name: name.to_owned(),
            is_computer: false,
            last_heard: None,
            task: steps::last_task(&store.path("")),
            files: Vec::new(),
        };
        // Without anything in common, everything would be news.
        let (Some(base), Some(last)) = (common.last(), store.last_full_snapshot()) else {
            return Ok(other);
        };
        let mut changed = differing_across(self.project, Some(store), base, last.root)?;
        let is_first = |path: &String| self.first.contains(path);
        changed.sort_by_key(|(path, ..)| !is_first(path));
        let changed: Vec<Differing> = changed.into_iter().take(MOST_READ).collect();
        for (path, before, _) in &changed {
            let after = Content::read(&store.workspace, path);
            let mut before = self.content(before.as_ref());
            if matches!(before, Content::Text(_)) {
                before = match common.version(path) {
                    Had::File(_, data) => Content::of(Some(data)),
                    _ => before,
                };
            }
            if before == after && before != Content::Unread {
                // It is as it was again, and no snapshot has that yet.
                continue;
            }
            other.files.push(Theirs {
                path: path.clone(),
                before,
                after,
                renamed: None,
            });
        }
        other.find_new_names();
        Ok(other)
    }

    fn content(&self, entry: Option<&TreeEntry>) -> Content {
        entry.map_or(Content::None, |entry| Content::stored(self.project, entry))
    }
}

impl Other {
    /// Finds out which of the new files are deleted ones with another name, as a merge
    /// does.
    pub fn find_new_names(&mut self) {
        const LEAST: f64 = 0.5;
        for i in 0..self.files.len() {
            let gone = &self.files[i];
            let (Some(before), Content::None) = (gone.before.text(), &gone.after) else {
                continue;
            };
            let new = self.files.iter().enumerate();
            let new = new.filter(|(_, file)| file.before == Content::None);
            let alike = new.filter_map(|(at, file)| {
                let same_name = base_name(&file.path) == base_name(&gone.path);
                let score = likeness(before, file.after.text()?);
                (score >= LEAST).then_some((at, score + if same_name { 0.1 } else { 0.0 }))
            });
            let best = alike.max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((at, _)) = best {
                let (name, after) = (self.files[at].path.clone(), self.files[at].after.clone());
                self.files[i].renamed = Some(name);
                self.files[i].after = after;
            }
        }
    }
}
