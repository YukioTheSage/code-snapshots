//! What others did, for the agents here. The program in the background works it out and
//! writes it down, so that a hook only has to read one small file and what it shows.

use super::common::{Difference, Peer};
use super::state::{Maybe, is_crlf, with_ends};
use super::Link;
use crate::diff::as_text;
use crate::engine::copies::others::{Content, LARGEST, MOST_READ, Other, Theirs};
use crate::engine::steps::Task;
use crate::fs;
use crate::path::join;
use crate::util::now_ms;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const NEWS: &str = "news";
const SEEN: &str = "seen";

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct News {
    pub device: String,
    pub name: String,
    pub request: String,
    pub is_at_work: bool,
    /// What was changed there, and is not here like that.
    pub files: Vec<File>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct File {
    pub path: String,
    pub before: Maybe,
    pub after: Maybe,
    /// It is not known what both had.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

/// When the server last heard of each computer, by the clock here.
pub type Seen = HashMap<String, i64>;

impl News {
    pub fn new(peer: &Peer, differing: &[Difference]) -> News {
        let changed = differing.iter().filter(|one| one.is_changed_there());
        let files = changed.map(|one| File {
            path: one.path.clone(),
            before: one.base.item(),
            after: one.theirs,
            unsure: one.base == super::common::Base::Unknown,
        });
        News {
            device: peer.device.clone(),
            name: peer.state.name.clone(),
            request: peer.state.request.clone(),
            is_at_work: peer.state.is_at_work,
            files: files.collect(),
        }
    }
}

pub fn save(link: &Link, news: &[News]) -> Result<()> {
    link.write(NEWS, &news)
}

pub fn load(link: &Link) -> Vec<News> {
    link.read(NEWS).unwrap_or_default()
}

pub fn seen(link: &Link) -> Seen {
    link.read(SEEN).unwrap_or_default()
}

pub fn save_seen(link: &Link, seen: &Seen) -> Result<()> {
    link.write(SEEN, seen)
}

/// The same as look_at_others for copies. Files in first are always read.
pub fn look_at_computers(link: &Link, workspace: &str, first: &[String]) -> Vec<Other> {
    let seen = seen(link);
    let contact = link.contact().worked_at;
    let others = load(link).into_iter().map(|mut news| {
        news.files.sort_by_key(|file| !first.contains(&file.path));
        news.files.truncate(MOST_READ);
        let files = news.files.into_iter().map(|file| {
            // As the file here has them, so that its lines can be compared.
            let own = fs::read(&join(workspace, &file.path));
            let crlf = own.is_ok_and(|data| is_crlf(&data));
            let read = |item: &Maybe| content(link, item, crlf);
            Theirs {
                before: read(&file.before),
                after: read(&file.after),
                path: file.path,
                renamed: None,
            }
        });
        let mut other = Other {
            is_computer: true,
            last_heard: quiet_for(contact, seen.get(&news.device).copied()),
            name: news.name,
            task: Some(Task {
                request: news.request,
                is_at_work: news.is_at_work,
            }),
            files: files.collect(),
        };
        other.find_new_names();
        other
    });
    others.collect()
}

fn content(link: &Link, item: &Maybe, crlf: bool) -> Content {
    let Some(item) = item else {
        return Content::None;
    };
    if !item.kind.is_regular() || item.size > LARGEST {
        return Content::Unread;
    }
    let data = link.blob(&item.hash).map(|data| with_ends(data, crlf));
    let text = data.as_deref().and_then(as_text);
    text.map_or(Content::Unread, |text| Content::Text(text.to_owned()))
}

/// For how long nothing can have come from there, if that is long.
pub fn quiet_for(contact: i64, seen: Option<i64>) -> Option<String> {
    const LONG: i64 = 3 * 60 * 1000;
    let last = seen.unwrap_or(contact).min(contact);
    let quiet = now_ms() - last;
    if last == 0 || quiet < LONG {
        return None;
    }
    let minutes = quiet / 60_000;
    Some(match minutes {
        ..120 => format!("{minutes} minutes"),
        120..2880 => format!("{} hours", minutes / 60),
        _ => format!("{} days", minutes / 1440),
    })
}
