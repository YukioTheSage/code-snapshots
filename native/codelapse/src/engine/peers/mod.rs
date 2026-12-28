//! What agents that work in the same folder have to know of each other.
//!
//! Nobody locks a file. An agent can crash, or think for minutes, and would keep all
//! others waiting. Instead, each agent has a list of the version of each file that it
//! knows (`seen`), and one of what it changed (`Did`). What is news for an agent is then
//! simply the difference between the version that it knows and the file as it is now.
//! So nothing is told twice, whoever has read the file needs no note, and an edit is only
//! held if it touches lines that are new to the agent. As soon as it was told, it knows them.
//!
//! All of this only helps: whatever is missing or damaged counts as not known.

pub mod seen;

use self::seen::{How, Seen, View};
use super::copies::others::{Content, LARGEST, Theirs};
use super::objects::{hash_from_hex, sha256};
use super::requests::MODE;
use super::snapshot::{COPY, Snapshot, Step};
use super::steps::{Activity, Sessions};
use super::{Kind, Store, TreeEntry};
use crate::diff::{as_text, likeness};
use crate::fs::{self, Prepared, StatKind, Sync};
use crate::path::{is_safe, join};
use crate::util::{hex, now_ms};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DIR: &str = "peers";
/// What an agent did is forgotten after this.
const LONGEST: i64 = 48 * 60 * 60 * 1000;
/// Files are read whole up to this size, to compare them.
const LARGE: i64 = 4 << 20;
/// A step that changed more files is a formatter, a checkout and such. Others only hear
/// of it if they knew one of these files.
const MANY: usize = 50;
/// Files that are kept for each message, and messages for each agent.
const MOST_FILES: usize = 1000;
const MOST_TASKS: usize = 5;
/// What stands for a file that is not there.
pub const GONE: &str = "-";

/// An agent, or one helper of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Me<'a> {
    pub agent: &'a str,
    pub session: &'a str,
    /// Empty for the agent itself.
    pub worker: &'a str,
}

/// What an agent did in this folder.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Peer {
    pub agent: String,
    pub session: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub worker: String,
    /// Oldest first.
    pub tasks: Vec<Did>,
}

/// What it did for one message of the user.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Did {
    pub turn: String,
    /// In short. Empty for helpers, which work on that of their agent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request: String,
    pub at: i64,
    /// It has given its answer.
    pub is_over: bool,
    pub files: BTreeMap<String, Changed>,
}

/// A file that it changed.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Changed {
    /// As it was before the first change, by its hash.
    pub before: String,
    /// As the last change left it.
    pub after: String,
    pub first: i64,
    pub last: i64,
    /// Together with many others.
    #[serde(skip_serializing_if = "is_false")]
    pub is_one_of_many: bool,
    /// Something else ran at the same time and may have done it.
    #[serde(skip_serializing_if = "is_false")]
    pub overlaps: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Somebody who changed something that an agent has to know.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Who {
    pub agent: String,
    pub session: String,
    pub worker: String,
    /// It belongs to the same session as the agent that hears of it.
    pub is_own_helper: bool,
    pub turn: String,
    pub request: String,
    pub is_at_work: bool,
    /// When it did its last step.
    pub last: i64,
    pub overlaps: bool,
}

/// What is new in a file for an agent.
#[derive(Debug)]
pub struct News {
    pub path: String,
    /// The version that the agent knows, or the one before the others came.
    pub before: Content,
    /// As it is now.
    pub now: Content,
    /// The agent had another version before.
    pub was_known: bool,
    /// Its name now, if it seems to have a new one.
    pub renamed: Option<String>,
    /// Newest first. Empty if no agent did it.
    pub who: Vec<Who>,
    /// How it came, if no agent did it and that is known.
    pub cause: Option<&'static str>,
    /// Somebody who is no agent changed it after them.
    pub is_more: bool,
}

/// A file as it is now, with the hash that stands for it.
pub struct Now {
    pub content: Content,
    pub hash: String,
    mtime: i64,
}

impl Now {
    pub fn read(workspace: &str, path: &str) -> Now {
        let full = join(workspace, path);
        let odd = |hash: String| Now {
            content: Content::Unread,
            hash,
            mtime: 0,
        };
        let stat = match fs::lstat(&full) {
            Ok(stat) => stat,
            Err(fs::Error::NotFound) => {
                return Now {
                    content: Content::None,
                    ..odd(GONE.into())
                };
            }
            Err(_) => return odd("?".into()),
        };
        let mark = || odd(format!("?{}-{}", stat.size, stat.mtime));
        if stat.kind != StatKind::File || stat.size > LARGE {
            return mark();
        }
        let Ok(data) = fs::read(&full) else {
            return mark();
        };
        Now {
            hash: hex(&sha256(&data)),
            content: content_of(&data),
            mtime: stat.mtime,
        }
    }

    /// Only what stands for its content.
    pub fn hashed(hash: String) -> Now {
        Now {
            content: Content::Unread,
            hash,
            mtime: 0,
        }
    }

    /// As it was in a listing.
    pub fn stored(store: &Store, entry: Option<&TreeEntry>) -> Now {
        let hash = hash_of(entry);
        Now {
            content: stored(store, &hash),
            hash,
            mtime: 0,
        }
    }
}

fn content_of(data: &[u8]) -> Content {
    let text = as_text(data).filter(|text| text.len() as i64 <= LARGEST);
    text.map_or(Content::Unread, |text| Content::Text(text.to_owned()))
}

/// The hash that stands for a file in a listing.
pub fn hash_of(entry: Option<&TreeEntry>) -> String {
    match entry {
        None => GONE.into(),
        Some(entry) if matches!(entry.kind, Kind::File | Kind::Exec) => hex(&entry.hash),
        Some(entry) => format!("?{}", hex(&entry.hash)),
    }
}

/// The content with this hash, if a snapshot has it.
fn stored(store: &Store, hash: &str) -> Content {
    if hash == GONE {
        return Content::None;
    }
    let data = hash_from_hex(hash).and_then(|hash| store.objects.get(&hash).ok());
    data.map_or(Content::Unread, |data| content_of(&data))
}

fn id_of(me: Me) -> String {
    hex(&sha256([me.session, me.worker].join("\0").as_bytes())[..12])
}

impl Peer {
    fn load(path: &str) -> Option<Peer> {
        // A project can come with a store that somebody else made.
        let stat = fs::lstat(path).ok()?;
        if !stat.is_file() || stat.size > LARGE {
            return None;
        }
        let mut peer: Peer = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let now = now_ms();
        peer.tasks
            .retain(|did| did.at <= now + 1000 && now - did.at.max(did.last()) < LONGEST);
        for did in &mut peer.tasks {
            did.files
                .retain(|path, file| is_safe(path) && file.last <= now + 1000);
        }
        Some(peer)
    }

    fn is(&self, me: Me) -> bool {
        self.session == me.session && self.worker == me.worker
    }
}

impl Did {
    fn last(&self) -> i64 {
        let files = self.files.values();
        files.map(|file| file.last).max().unwrap_or(self.at)
    }
}

/// What one agent changes in its own record. The lock of the store is held for that.
fn change_own(store: &Store, me: Me, change: impl FnOnce(&mut Peer)) -> Result<()> {
    let dir = store.path(DIR);
    fs::make_dirs(&dir).with_context(|| format!("Cannot create {dir}"))?;
    let path = join(&dir, &format!("{}.did", id_of(me)));
    let mut peer = Peer::load(&path)
        .filter(|peer| peer.is(me))
        .unwrap_or_else(|| Peer {
            session: me.session.into(),
            worker: me.worker.into(),
            ..Peer::default()
        });
    peer.agent = me.agent.into();
    change(&mut peer);
    let old = peer.tasks.len().saturating_sub(MOST_TASKS);
    peer.tasks.drain(..old);
    let data = serde_json::to_vec(&peer)?;
    Prepared::write(&path, &data, &store.tmp_dir(), MODE, Sync::None)
        .and_then(Prepared::put_in_place)
        .context("Cannot save what the agent did")
}

/// The user has sent a message to an agent.
pub fn asked(store: &Store, me: Me, turn: &str, request: &str) -> Result<()> {
    clean_up(store);
    change_own(store, me, |peer| {
        // A request after which no file changed is of no use to anybody.
        peer.tasks.retain(|did| !did.files.is_empty());
        for did in &mut peer.tasks {
            did.is_over = true;
        }
        peer.tasks.push(Did {
            turn: turn.into(),
            request: request.into(),
            at: now_ms(),
            ..Did::default()
        });
    })?;
    let mut seen = Seen::load(seen_path(store.path(""), me));
    seen.begin_turn(&store.tmp_dir())
}

fn seen_path(store_dir: String, me: Me) -> String {
    let store_dir = store_dir.trim_end_matches('/');
    join(store_dir, &format!("{DIR}/{}.seen", id_of(me)))
}

/// Deletes what is about agents that are long gone.
fn clean_up(store: &Store) {
    let dir = store.path(DIR);
    for entry in fs::list(&dir).unwrap_or_default() {
        let is_old = |stat: &fs::Stat| now_ms() - stat.mtime / 1_000_000 > LONGEST;
        if let (Ok(name), Ok(stat)) = (entry.name, entry.stat)
            && is_old(&stat)
        {
            let _ = fs::remove(&join(&dir, &name));
        }
    }
}

/// An agent, or a helper, has stopped.
pub fn stopped(store: &Store, me: Me) -> Result<()> {
    let path = join(&store.path(DIR), &format!("{}.did", id_of(me)));
    let is_open = |peer: Peer| peer.tasks.last().is_some_and(|did| !did.is_over);
    if !Peer::load(&path).is_some_and(is_open) {
        return Ok(());
    }
    change_own(store, me, |peer| {
        for did in &mut peer.tasks {
            did.is_over = true;
        }
    })
}

/// Forgets what was asked in the message with this ID, or in all of them.
pub fn forget_asked(store: &Store, is_it: impl Fn(&str, &str) -> bool) -> Result<()> {
    let dir = store.path(DIR);
    for entry in fs::list(&dir).unwrap_or_default() {
        let Some(name) = entry.name.ok().filter(|name| name.ends_with(".did")) else {
            continue;
        };
        let path = join(&dir, &name);
        let Some(mut peer) = Peer::load(&path) else {
            continue;
        };
        let mut found = false;
        for did in &mut peer.tasks {
            if !did.request.is_empty() && is_it(&peer.session, &did.turn) {
                did.request.clear();
                found = true;
            }
        }
        if found {
            let data = serde_json::to_vec(&peer)?;
            fs::write_safely(&path, &data, &store.tmp_dir(), MODE)
                .with_context(|| format!("Cannot write {path}"))?;
        }
    }
    Ok(())
}

/// Notes what a step changed. The lock of the store is still held, so whoever waited for
/// the step sees this.
pub fn did(store: &Store, me: Me, saved: &Snapshot) -> Result<()> {
    let Some(step) = &saved.step else {
        return Ok(());
    };
    let (old, new) = (store.flatten(&step.before)?, store.flatten(&step.after)?);
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort_unstable();
    paths.dedup();
    let is_one_of_many = paths.len() > MANY;
    let sessions = Sessions::load(&store.path(""));
    let at = now_ms();
    change_own(store, me, |peer| {
        let turn = sessions.task(me.session).map_or("", |(id, _)| id);
        if peer.tasks.last().is_none_or(|did| did.turn != turn) {
            peer.tasks.push(Did {
                turn: turn.into(),
                at,
                ..Did::default()
            });
        }
        let Some(did) = peer.tasks.last_mut() else {
            return;
        };
        // Whoever does something has not finished.
        did.is_over = false;
        for path in paths {
            let after = hash_of(new.get(path));
            let file = did.files.entry(path.clone()).or_insert_with(|| Changed {
                before: hash_of(old.get(path)),
                first: at,
                is_one_of_many,
                ..Changed::default()
            });
            file.after = after;
            file.last = at;
            file.is_one_of_many &= is_one_of_many;
            file.overlaps = step.overlaps;
        }
        while did.files.len() > MOST_FILES {
            let oldest = did.files.iter().min_by_key(|(_, file)| file.last);
            let oldest = oldest.map(|(path, _)| path.clone()).unwrap_or_default();
            did.files.remove(&oldest);
        }
    })
}

/// Everything about the others, for one agent.
pub struct Here<'a> {
    me: Me<'a>,
    workspace: &'a str,
    pub seen: Seen,
    /// All but this agent.
    peers: Vec<Peer>,
    /// What this agent did itself.
    own: Option<Peer>,
    sessions: Sessions,
}

/// A change of another agent that can be news.
struct Entry<'a> {
    peer: &'a Peer,
    did: &'a Did,
    file: &'a Changed,
}

impl<'a> Here<'a> {
    /// This reads a few small files and needs no lock.
    pub fn load(workspace: &'a str, store_dir: &str, me: Me<'a>) -> Here<'a> {
        let dir = join(store_dir, DIR);
        let own = format!("{}.did", id_of(me));
        let now = now_ms();
        let entries = fs::list(&dir).unwrap_or_default().into_iter();
        let names = entries.filter_map(|entry| {
            let is_old = |stat: fs::Stat| now - stat.mtime / 1_000_000 > LONGEST;
            let name = entry.name.ok()?;
            (name.ends_with(".did") && name != own && !entry.stat.is_ok_and(is_old)).then_some(name)
        });
        let peers = names.filter_map(|name| Peer::load(&join(&dir, &name)));
        let peers = peers.filter(|peer| !peer.is(me)).collect();
        Here {
            me,
            workspace,
            seen: Seen::load(seen_path(store_dir.to_owned(), me)),
            peers,
            own: Peer::load(&join(&dir, &own)).filter(|peer| peer.is(me)),
            sessions: Sessions::load(store_dir),
        }
    }

    pub fn is_alone(&self) -> bool {
        self.peers.is_empty()
    }

    /// Whether this agent changed a file itself.
    pub fn is_own(&self, path: &str) -> bool {
        let tasks = self.own.iter().flat_map(|own| &own.tasks);
        tasks.into_iter().any(|did| did.files.contains_key(path))
    }

    fn is_at_work(&self, peer: &Peer, did: &Did) -> bool {
        let is_last = peer.tasks.last().is_some_and(|last| last.turn == did.turn);
        is_last
            && !did.is_over
            && self.sessions.state(&peer.session, did.last()) == Activity::AtWork
    }

    fn who(&self, peer: &Peer, did: &Did, overlaps: bool) -> Who {
        let request = match self.sessions.task(&peer.session) {
            // Helpers only know the message by its ID.
            Some((id, request)) if did.request.is_empty() && id == did.turn => request,
            _ => &did.request,
        };
        Who {
            agent: peer.agent.clone(),
            session: peer.session.clone(),
            worker: peer.worker.clone(),
            is_own_helper: peer.session == self.me.session,
            turn: did.turn.clone(),
            request: request.to_owned(),
            is_at_work: self.is_at_work(peer, did),
            last: did.last().max(if peer.worker.is_empty() {
                self.sessions.last_seen(&peer.session)
            } else {
                0
            }),
            overlaps,
        }
    }

    fn entries<'b>(&'b self, path: &'b str) -> impl Iterator<Item = Entry<'b>> {
        self.peers.iter().flat_map(move |peer| {
            peer.tasks.iter().filter_map(move |did| {
                let file = did.files.get(path)?;
                Some(Entry { peer, did, file })
            })
        })
    }

    /// Others who are at work now and have changed something, with their files. Newest
    /// first.
    pub fn at_work(&self) -> Vec<(Who, Vec<&'_ String>)> {
        let mut found: Vec<(Who, Vec<&String>)> = Vec::new();
        for peer in &self.peers {
            let Some(did) = peer.tasks.last().filter(|did| self.is_at_work(peer, did)) else {
                continue;
            };
            let files = did.files.iter().filter(|(_, file)| !file.is_one_of_many);
            let mut files: Vec<_> = files.collect();
            files.sort_by_key(|(_, file)| -file.last);
            let files: Vec<&String> = files.into_iter().map(|(path, _)| path).collect();
            if !files.is_empty() {
                found.push((self.who(peer, did, false), files));
            }
        }
        found.sort_by_key(|(who, _)| -who.last);
        found
    }

    /// Files of others that can be news, newest first.
    pub fn changed_files(&self) -> Vec<String> {
        let mut files: BTreeMap<&String, i64> = BTreeMap::new();
        for peer in &self.peers {
            for did in &peer.tasks {
                let is_at_work = self.is_at_work(peer, did);
                for (path, file) in &did.files {
                    if (is_at_work && !file.is_one_of_many) || file.last > self.seen.since {
                        let last = files.entry(path).or_default();
                        *last = file.last.max(*last);
                    }
                }
            }
        }
        let mut files: Vec<(&String, i64)> = files.into_iter().collect();
        files.sort_by_key(|(_, last)| -last);
        files.into_iter().map(|(path, _)| path.clone()).collect()
    }

    /// Who else changed this file since then.
    pub fn changed_since(&self, path: &str, since: i64) -> bool {
        self.entries(path).any(|one| one.file.last >= since)
    }

    /// Whether there can be news about a file. This needs no store.
    pub fn can_be_news(&self, path: &str, now: &Now, is_read: bool) -> bool {
        match self.seen.view(path) {
            Some(view) => view.hash != now.hash,
            None => !self.new_to(path, is_read).is_empty(),
        }
    }

    /// What others did to a file that this agent never had. Whoever reads it sees what is
    /// there, and only has to know who is still at work on it.
    fn new_to<'b>(&'b self, path: &'b str, is_read: bool) -> Vec<Entry<'b>> {
        let is_new = |one: &Entry| {
            let is_open = !one.file.is_one_of_many && self.is_at_work(one.peer, one.did);
            is_open || !is_read && one.file.last > self.seen.since
        };
        self.entries(path).filter(is_new).collect()
    }

    /// What is new for this agent in a file that is like this now. is_read says that it has
    /// just read it.
    pub fn news(&self, store: &Store, path: &str, now: &Now, is_read: bool) -> Option<News> {
        let view = self.seen.view(path);
        if view.is_some_and(|view| view.hash == now.hash) {
            return None;
        }
        let mut entries = match view {
            Some(view) => {
                let since = self.entries(path).filter(|one| one.file.last >= view.at);
                since.collect()
            }
            None => self.new_to(path, is_read),
        };
        entries.sort_by_key(|one| one.file.first);
        let first = entries.first().map(|one| &one.file.before[..]);
        let mut cause = None;
        let before = match view {
            None if first? == now.hash => return None,
            None => stored(store, first?),
            Some(view) => {
                if entries.is_empty() {
                    if self.is_formatted(view, now) {
                        return None;
                    }
                    cause = cause_of(store, path, view.at);
                }
                match stored(store, &view.hash) {
                    Content::Unread => first.map_or(Content::Unread, |hash| stored(store, hash)),
                    known => known,
                }
            }
        };
        // Such as a file that is ignored. Nobody can tell what is new in it.
        if entries.is_empty() && (before == Content::Unread || now.content == Content::Unread) {
            return None;
        }
        let mut who: Vec<Who> = Vec::new();
        entries.sort_by_key(|one| -one.file.last);
        for one in &entries {
            let is_it = |who: &Who| {
                who.session == one.peer.session
                    && who.worker == one.peer.worker
                    && who.turn == one.did.turn
            };
            if !who.iter().any(is_it) {
                who.push(self.who(one.peer, one.did, one.file.overlaps));
            }
        }
        let mut news = News {
            is_more: entries
                .first()
                .is_some_and(|one| one.file.after != now.hash),
            path: path.to_owned(),
            before,
            now: now.content.clone(),
            was_known: view.is_some(),
            renamed: None,
            who,
            cause,
        };
        if news.now == Content::None {
            news.renamed = self.new_name(&news, &entries);
        }
        Some(news)
    }

    /// All that somebody did to a file for the task it is on, as far as it is still there.
    pub fn work_on(&self, store: &Store, who: &Who, path: &str) -> Option<Theirs> {
        let mut entries = self.entries(path);
        let one = entries.find(|one| {
            one.peer.session == who.session
                && one.peer.worker == who.worker
                && one.did.turn == who.turn
        })?;
        Some(Theirs {
            path: path.to_owned(),
            before: stored(store, &one.file.before),
            after: Content::read(self.workspace, path),
            renamed: None,
        })
    }

    /// Whether a program of the user, which runs after each edit, has changed the file of
    /// this agent.
    fn is_formatted(&self, view: &View, now: &Now) -> bool {
        const SOON: i64 = 10_000;
        view.how == How::Wrote && now.mtime / 1_000_000 < view.at + SOON
    }

    /// The new name of a file that is gone: one that the same agent made, and which is much
    /// like it.
    fn new_name(&self, news: &News, entries: &[Entry]) -> Option<String> {
        const LEAST: f64 = 0.5;
        const MOST: usize = 20;
        let before = news.before.text()?;
        let made = entries.iter().flat_map(|one| &one.did.files);
        let made = made.filter(|(_, file)| file.before == GONE && file.after != GONE);
        let mut best = None;
        for (path, _) in made.take(MOST) {
            let now = Content::read(self.workspace, path);
            let score = now.text().map_or(0.0, |text| likeness(before, text));
            if score >= LEAST && best.is_none_or(|(most, _)| score > most) {
                best = Some((score, path));
            }
        }
        best.map(|(_, path)| path.clone())
    }

    /// Whether another one has just begun to edit one of these files, see hook.
    pub fn others_edit(store_dir: &str, files: &[String], me: Me, since: i64) -> bool {
        Sessions::load(store_dir).others_edit(files, (me.session, me.worker), since)
    }
}

/// How a file changed that no agent touched: by a merge, or because a step was taken back.
fn cause_of(store: &Store, path: &str, since: i64) -> Option<&'static str> {
    const MOST: usize = 200;
    let newest_first = store.snapshots().iter().rev().take(MOST);
    let mut since = newest_first.take_while(|snapshot| snapshot.timestamp >= since);
    since.find_map(|snapshot| {
        let step = snapshot.step.as_ref()?;
        let is_undo = !step.undoes.is_empty();
        if !is_undo && step.agent != COPY || !has(store, step, path) {
            return None;
        }
        Some(if is_undo {
            "A step was taken back with \"codelapse agent undo\""
        } else {
            "The work of a copy was merged"
        })
    })
}

fn has(store: &Store, step: &Step, path: &str) -> bool {
    [step.before, step.after]
        .iter()
        .any(|root| store.find_file(root, path).is_some())
}
