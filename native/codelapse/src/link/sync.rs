//! Keeps the computers of a link up to date with each other: tells the server what is new
//! here, and gets what is new elsewhere.

use super::common::{Difference, Peer, commits_of, differing, find_bases};
use super::crypt::Keys;
use super::log::Own;
use super::news::{self, News};
use super::server::is_device;
use super::state::{Item, LARGEST, State, Version, decode, key};
use super::wire::{Client, Put};
use super::{Link, patient};
use crate::engine::bring::Unsettled;
use crate::engine::objects::sha256;
use crate::engine::{Access, Config, Hash, Store, steps};
use crate::fs;
use crate::git::read_head;
use crate::path::join;
use crate::util::{hex, now_ms};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const SENT: &str = "sent";
/// Files with two versions, from a conflict that nobody has settled yet.
pub const OPEN: &str = "open";
/// Not more content than this is sent for one computer.
const MOST_BYTES: i64 = 100 * 1024 * 1024;
/// A list of files or a state is never larger.
const LONGEST_LIST: usize = 256 * 1024 * 1024;
/// The versions of so many files are sent even if all have the same. Another computer may
/// change one of them next, and then it does not have to wait for them.
const ALWAYS_TOLD: usize = 100;
/// In seconds. More says nothing else, and the server can say anything.
const LONG_AGO: i64 = 10 * 365 * 24 * 60 * 60;
const LOCK_PATIENCE: Duration = Duration::from_secs(20);

/// What this computer told the server last.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Sent {
    number: u64,
    /// Says whether there is anything new.
    print: String,
    listing: String,
}

/// What is known of another computer.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Known {
    number: u64,
    state: Option<State>,
    /// Why its state cannot be used.
    #[serde(skip_serializing_if = "String::is_empty")]
    problem: String,
}

pub struct Worker {
    pub link: Link,
    config: Config,
    keys: Keys,
    client: Client,
    /// Held while something is sent.
    sending: Mutex<()>,
    /// The numbers of the states that the server has, if it has said so. They can be older
    /// than what is known here, if it lost something.
    there: Mutex<HashMap<String, u64>>,
    /// The last look, and what it went by, if nothing was missing.
    seen: Mutex<Option<(String, Arc<Look>)>>,
}

/// How this folder stands to the others.
struct Look {
    /// Nothing while a file here has two versions.
    state: Option<State>,
    /// Content that others have and this computer still needs.
    wants: Vec<Hash>,
    listing: Hash,
}

impl Worker {
    pub fn new(link: Link, config: &Config) -> Result<Worker> {
        let settings = &link.settings;
        Ok(Worker {
            keys: link.keys()?,
            client: Client::new(&settings.server, &settings.permit, &settings.device),
            config: patient(config, LOCK_PATIENCE),
            link,
            sending: Mutex::default(),
            there: Mutex::default(),
            seen: Mutex::default(),
        })
    }

    /// Gets and sends everything once.
    pub fn once(&self) -> Result<()> {
        let result = (|| {
            self.receive(Duration::ZERO)?;
            self.send()
        })();
        self.link.note_contact(&result);
        result
    }

    // ---- Looking ----

    /// Works out again what the others have that is not here, without the network.
    pub fn refresh(&self) -> Result<()> {
        self.look().map(drop)
    }

    /// Looks only if something changed since the last time. With many files that is most
    /// of the work.
    fn look_if_new(&self) -> Result<Arc<Look>> {
        let seen = lock(&self.seen).clone();
        match seen {
            Some((print, look)) if print == self.print_of_project() + &self.print_of_notes() => {
                Ok(look)
            }
            _ => self.look(),
        }
    }

    fn look(&self) -> Result<Arc<Look>> {
        let link = &self.link;
        let _held = link.hold(LOCK_PATIENCE)?;
        // Whatever comes after this is seen the next time.
        let print = self.print_of_project();
        let ahead = self.link.ahead();
        let commits = commits_of(&link.settings.project);
        let peers = load_peers(link);
        // An agent that saves something waits as long as this is open.
        let store = Store::open(&link.settings.project, &self.config, Access::Read)?;
        let own = Own::load(link, &store)?;

        let mut state = State::new(&link.settings.name);
        if let Some(task) = steps::last_task(&store.path("")) {
            state.is_at_work = task.is_at_work;
            if !link.settings.hides_requests {
                state.request = task.request;
            }
        }
        let mut keeps: HashSet<Hash> = own.hashes().collect();
        let mut wants = Vec::new();
        let mut all_news = Vec::new();
        let has_others = peers.len() > 1;
        for peer in peers {
            let mut found = differing(&own.list, &peer);
            let versions = |path: &str| own.versions(path, ahead);
            find_bases(link, &mut found, &peer, versions, &commits)?;
            let mut left = MOST_BYTES;
            for one in &found {
                let base = one.base.item();
                let items = [base, one.mine, one.theirs].into_iter().flatten();
                keeps.extend(items.map(|item| item.hash));
                if one.mine.is_some() && (one.is_changed_here() || key(&base) == key(&one.mine)) {
                    // A file that is damaged in the store stops only itself.
                    let _ = own.keep_content(link, &store, &one.path);
                }
                let sends = one
                    .mine
                    .filter(|item| one.is_changed_here() && item.size <= left);
                if let Some(item) = sends.filter(|item| link.has_blob(&item.hash)) {
                    left -= item.size;
                    state.offer(&item.hash);
                }
                let gets = one
                    .theirs
                    .filter(|item| one.is_changed_there() && item.size <= LARGEST);
                if let Some(item) = gets
                    && peer.state.offers(&item.hash)
                    && !link.has_blob(&item.hash)
                {
                    wants.push(item.hash);
                }
                let versions = own.versions(&one.path, ahead);
                // Nobody else ever had a file as it would have been without something. And
                // whoever gets work of a third one from here can need that for a merge with
                // the third one, who may have more by then.
                let without = |all: &[Version]| -> Vec<Item> {
                    let all = all.iter().filter(|version| version.is_without);
                    all.filter_map(|version| version.item).collect()
                };
                let mut offers = without(&one.parted_at);
                let mut needs = offers.clone();
                if has_others {
                    offers.extend(newest_of_each(&versions));
                    needs.extend(newest_of_each(&peer.versions(&one.path)));
                }
                for item in offers {
                    if link.has_blob(&item.hash) && item.size <= left {
                        left -= item.size;
                        state.offer(&item.hash);
                    }
                }
                for item in needs {
                    keeps.insert(item.hash);
                    if peer.state.offers(&item.hash) && !link.has_blob(&item.hash) {
                        wants.push(item.hash);
                    }
                }
                keeps.extend(
                    one.parted_at
                        .iter()
                        .filter_map(|last| Some(last.item?.hash)),
                );
                state.versions.insert(one.path.clone(), versions);
            }
            keeps.extend(peer.state.listing().into_iter().chain(peer.state.commits()));
            all_news.push(News::new(&peer, &found));
        }
        drop(store);
        for path in own.newest(ALWAYS_TOLD) {
            let versions = state.versions.entry(path.clone());
            versions.or_insert_with(|| own.versions(path, ahead));
        }
        news::save(link, &all_news)?;

        let sent: Sent = link.read(SENT).unwrap_or_default();
        let before = crate::engine::objects::hash_from_hex(&sent.listing);
        let before = before.and_then(|hash| Some((hash, decode(&link.blob(&hash)?).ok()?)));
        if let Some(list) = state.set_files(&own.list, before) {
            link.put_blob(&sha256(&list), &list)?;
        }
        if !commits.is_empty() {
            let text = commits.join("\n").into_bytes();
            let hash = sha256(&text);
            link.put_blob(&hash, &text)?;
            state.set_commits(Some(hash));
        }
        keeps.extend(state.needs());
        let names: HashSet<String> = keeps.iter().map(|hash| hex(hash)).collect();
        link.keep_blobs(|name| names.contains(name));
        let is_open = !still_open(link).is_empty();
        let look = Arc::new(Look {
            listing: state.listing().context("There is no list of files")?,
            state: (!is_open).then_some(state),
            wants,
        });
        let is_whole = look.state.is_some() && look.wants.is_empty();
        // Nobody else can have changed the notes, as the link is held.
        *lock(&self.seen) = is_whole.then(|| (print + &self.print_of_notes(), look.clone()));
        Ok(look)
    }

    // ---- Sending ----

    /// Tells the server what is new here, if anything is.
    pub fn send(&self) -> Result<()> {
        let _sending = lock(&self.sending);
        let look = self.look_if_new()?;
        let Some(state) = &look.state else {
            return Ok(());
        };
        let data = serde_json::to_vec(state)?;
        let print = hex(&sha256(&data));
        let link = &self.link;
        let sent: Sent = link.read(SENT).unwrap_or_default();
        if sent.print == print {
            return Ok(());
        }
        let needs = state.needs();
        let mut number = sent.number.saturating_add(1);
        for _ in 0..5 {
            let about = about(&link.settings.device, number);
            let sealed = self.keys.seal(&about, &data);
            match self.client.put_state(&self.keys, number, &needs, &sealed)? {
                Put::Done => {
                    if !link.is_there() {
                        // It was left meanwhile.
                        return Ok(());
                    }
                    lock(&self.there).insert(link.settings.device.clone(), number);
                    return link.note(
                        SENT,
                        &Sent {
                            number,
                            print,
                            listing: hex(&look.listing),
                        },
                    );
                }
                Put::Old(there) => number = there.max(number).saturating_add(1),
                Put::Lacks(lacks) => {
                    for hash in lacks {
                        let Some(content) = link.blob(&hash) else {
                            // Another command has moved on. There is something newer.
                            return self.forget_print();
                        };
                        self.client.put_blob(&self.keys, &hash, &content)?;
                    }
                }
            }
        }
        bail!("The server did not take what is new here")
    }

    /// Everything is sent again the next time.
    fn forget_print(&self) -> Result<()> {
        *lock(&self.seen) = None;
        let sent: Sent = self.link.read(SENT).unwrap_or_default();
        let sent = Sent {
            print: String::new(),
            ..sent
        };
        self.link.note(SENT, &sent)
    }

    // ---- Receiving ----

    /// Gets what is new elsewhere. If nothing is, the server waits for so long.
    pub fn receive(&self, wait: Duration) -> Result<()> {
        let link = &self.link;
        let known = load_known(link);
        let sent: Sent = link.read(SENT).unwrap_or_default();
        let mut numbers: Vec<(String, u64)> = known
            .iter()
            .map(|(device, known)| (device.clone(), known.number))
            .collect();
        if sent.number > 0 {
            numbers.push((link.settings.device.clone(), sent.number));
        }
        // It would answer at once, again and again, to whoever knows more than it does.
        let there = lock(&self.there).clone();
        if !there.is_empty() {
            numbers.retain_mut(|(device, number)| {
                let last = there.get(device);
                *number = last.map_or(*number, |last| (*number).min(*last));
                last.is_some()
            });
        }
        let asked = Instant::now();
        let answer = self.client.states(&self.keys, &numbers, wait)?;
        let mut gone: HashSet<&String> = known.iter().map(|(device, _)| device).collect();
        let mut seen = news::Seen::new();
        let mut is_known_there = false;
        for found in &answer.devices {
            if !is_device(&found.device) {
                // A file gets this name, and the server could lead it anywhere.
                continue;
            }
            if found.device == link.settings.device {
                is_known_there = found.number >= sent.number;
                continue;
            }
            gone.remove(&found.device);
            if let Some(quiet) = found.quiet {
                seen.insert(
                    found.device.clone(),
                    now_ms() - quiet.clamp(0, LONG_AGO) * 1000,
                );
            }
            let had = known.iter().find(|(device, _)| *device == found.device);
            let had = had.map_or(0, |(_, known)| known.number);
            if found.number < had {
                // It lost something, and the other computer will send it again.
                continue;
            }
            if let Some(sealed) = found.state() {
                self.take_in(&found.device, found.number, &sealed)?;
            }
        }
        *lock(&self.there) = answer
            .devices
            .iter()
            .map(|found| (found.device.clone(), found.number))
            .collect();
        if !link.is_there() {
            return Ok(());
        }
        // A long wait says nothing about the clocks.
        if asked.elapsed() < Duration::from_secs(2) {
            link.note_ahead(answer.now - now_ms())?;
        }
        for device in gone {
            let _ = fs::remove(&link.path(&format!("peers/{device}")));
        }
        for (device, at) in news::seen(link) {
            // The server was started again and has not heard of it since.
            if answer.devices.iter().any(|found| found.device == device) {
                seen.entry(device).or_insert(at);
            }
        }
        news::save_seen(link, &seen)?;
        if sent.number > 0 && !is_known_there {
            self.forget_print()?;
        }
        for _ in 0..3 {
            let look = self.look()?;
            let mut has_new = false;
            for hash in &look.wants {
                if let Some(data) = self.client.blob(&self.keys, hash, LARGEST as usize)? {
                    let _held = link.hold(LOCK_PATIENCE)?;
                    link.put_blob(hash, &data)?;
                    has_new = true;
                }
            }
            if !has_new {
                break;
            }
        }
        Ok(())
    }

    fn take_in(&self, device: &str, number: u64, sealed: &[u8]) -> Result<()> {
        let read = || -> Result<State> {
            let data = self
                .keys
                .open(&about(device, number), sealed, LONGEST_LIST)?;
            State::read(&data)
        };
        let known = match read() {
            Ok(state) => {
                for hash in [state.listing(), state.commits()].into_iter().flatten() {
                    if !self.link.has_blob(&hash) {
                        let data = self.client.blob(&self.keys, &hash, LONGEST_LIST)?;
                        let data = data.context("There is something newer by now. Try again")?;
                        self.link.put_blob(&hash, &data)?;
                    }
                }
                Known {
                    number,
                    state: Some(state),
                    problem: String::new(),
                }
            }
            Err(err) => Known {
                number,
                state: None,
                problem: format!("{err:#}"),
            },
        };
        let _held = self.link.hold(LOCK_PATIENCE)?;
        self.link.note(&format!("peers/{device}"), &known)
    }

    // ---- In the background ----

    /// Goes on until the link is left. If only_while_used is set, it also ends when
    /// nothing has happened in the project for long; the next step of an agent starts it
    /// again.
    pub fn run(self, only_while_used: bool) -> Result<()> {
        const PAUSE: Duration = Duration::from_millis(300);
        const UNUSED: Duration = Duration::from_secs(2 * 60 * 60);
        const FIRST_REST: Duration = Duration::from_secs(1);
        const LONGEST_REST: Duration = Duration::from_secs(60);
        let Some(_running) = self.link.start_running()? else {
            bail!("It runs already");
        };
        let worker = Arc::new(self);
        let listener = worker.clone();
        // It is most of the time waiting for the server, and ends with the program.
        std::thread::spawn(move || listener.listen());
        let mut before = worker.print();
        let mut last_used = Instant::now();
        let mut is_due = false;
        // After a failure. The other thread sends too, as soon as the server is back.
        let mut rest = FIRST_REST;
        let mut rests_until = Instant::now();
        loop {
            std::thread::sleep(PAUSE);
            if !worker.link.is_there() || only_while_used && last_used.elapsed() > UNUSED {
                return Ok(());
            }
            let now = worker.print();
            if now != before {
                last_used = Instant::now();
                before = now;
                is_due = true;
            }
            if !is_due || Instant::now() < rests_until {
                continue;
            }
            match worker.send() {
                Ok(()) => (is_due, rest) = (false, FIRST_REST),
                Err(err) => {
                    worker.link.note_contact(&Err(err));
                    rests_until = Instant::now() + rest;
                    rest = (rest * 2).min(LONGEST_REST);
                }
            }
        }
    }

    fn listen(&self) {
        const LONGEST: Duration = Duration::from_secs(60);
        let mut pause = Duration::from_secs(1);
        // The first answer tells at once whether all is well.
        let mut wait = Duration::ZERO;
        while self.link.is_there() {
            let started = Instant::now();
            let result = self.receive(wait).and_then(|()| self.send());
            if !self.link.is_there() {
                return;
            }
            self.link.note_contact(&result);
            if result.is_ok() {
                wait = Duration::from_secs(25);
                pause = Duration::from_secs(1);
                // Never more often than this, whatever the server says.
                std::thread::sleep(Duration::from_millis(100).saturating_sub(started.elapsed()));
            } else {
                wait = Duration::ZERO;
                std::thread::sleep(pause);
                pause = (pause * 2).min(LONGEST);
            }
        }
    }

    /// Changes whenever there may be something to send.
    fn print(&self) -> String {
        self.print_of_project() + &print_of(vec![self.link.path("log")])
    }

    fn print_of_project(&self) -> String {
        let project = &self.link.settings.project;
        let store = join(&join(project, &self.config.location), "store");
        read_head(project).1 + &print_of(vec![join(&store, "current"), join(&store, "agents")])
    }

    /// The same for what is noted of the link, also by a look itself.
    fn print_of_notes(&self) -> String {
        let peers = fs::list(&self.link.path("peers")).unwrap_or_default();
        let peers = peers.into_iter().filter_map(|entry| entry.name.ok());
        let mut names: Vec<_> = peers.map(|name| format!("peers/{name}")).collect();
        names.sort_unstable();
        names.extend(["log".into(), OPEN.into()]);
        print_of(names.iter().map(|name| self.link.path(name)).collect())
    }

    /// Tells the server that this computer has left.
    pub fn leave(&self) -> Result<()> {
        let sent: Sent = self.link.read(SENT).unwrap_or_default();
        // Something may be on its way still.
        self.client
            .leave(&self.keys, sent.number.saturating_add(1000))
    }
}

fn print_of(files: Vec<String>) -> String {
    let print = files.into_iter().map(|path| {
        let stat = fs::lstat(&path).unwrap_or_default();
        format!(" {} {} {}", stat.mtime, stat.size, stat.inode)
    });
    print.collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// The last version by each computer, without those that nobody ever had like this.
fn newest_of_each(versions: &[Version]) -> impl Iterator<Item = Item> {
    let mut newest = BTreeMap::new();
    for version in versions.iter().filter(|version| !version.is_without) {
        newest.insert(&version.by, version);
    }
    newest.into_values().filter_map(|version| version.item)
}

/// What a state is sealed for, so that the server cannot show an old one as new or as
/// that of another computer.
fn about(device: &str, number: u64) -> String {
    format!("state {device} {number}")
}

fn load_known(link: &Link) -> Vec<(String, Known)> {
    let there = fs::list(&link.path("peers"))
        .unwrap_or_default()
        .into_iter();
    let known = there.filter_map(|entry| {
        let device = entry.name.ok()?.to_string();
        if !is_device(&device) {
            return None;
        }
        let known = link.read(&format!("peers/{device}"))?;
        Some((device, known))
    });
    let mut known: Vec<_> = known.collect();
    known.sort_by(|a: &(String, Known), b| a.0.cmp(&b.0));
    known
}

/// The others, as far as their files are known.
pub fn load_peers(link: &Link) -> Vec<Peer> {
    let known = load_known(link).into_iter();
    let peers = known.filter_map(|(device, known)| {
        let state = known.state?;
        let list = decode(&link.blob(&state.listing()?)?).ok()?;
        let commits = state.commits().and_then(|hash| link.blob(&hash));
        let commits = String::from_utf8(commits.unwrap_or_default()).ok()?;
        Some(Peer {
            device,
            files: state.files(list),
            commits: commits.lines().map(str::to_owned).collect(),
            state,
        })
    });
    peers.collect()
}

/// Computers whose state cannot be used, and why.
pub fn problems(link: &Link) -> Vec<String> {
    let known = load_known(link).into_iter();
    known
        .map(|(_, known)| known.problem)
        .filter(|problem| !problem.is_empty())
        .collect()
}

/// The files that still have two versions.
pub fn still_open(link: &Link) -> Vec<Unsettled> {
    let mut open: Vec<Unsettled> = link.read(OPEN).unwrap_or_default();
    open.retain(|one| one.is_open(&link.settings.project));
    open
}

/// What differs from one computer, for a take. The link has to be held.
pub fn differences(link: &Link, own: &Own, peer: &Peer) -> Result<Vec<Difference>> {
    let ahead = link.ahead();
    let mut found = differing(&own.list, peer);
    let commits = commits_of(&link.settings.project);
    let versions = |path: &str| own.versions(path, ahead);
    find_bases(link, &mut found, peer, versions, &commits)?;
    Ok(found)
}

/// The peer that somebody means.
pub fn find_peer(peers: Vec<Peer>, name: &str) -> Result<Peer> {
    let names: Vec<String> = peers.iter().map(|peer| peer.state.name.clone()).collect();
    let is_meant = |peer: &Peer| name.is_empty() || peer.state.name.eq_ignore_ascii_case(name);
    let mut meant = peers.into_iter().filter(is_meant);
    match (meant.next(), meant.next()) {
        (Some(peer), None) => Ok(peer),
        (Some(_), Some(_)) => bail!(
            "Name the computer to take from. There are: {}",
            names.join(", ")
        ),
        _ if names.is_empty() => Err(anyhow!("No other computer has joined this link yet")),
        _ => bail!(
            "There is no computer {name} in this link. There are: {}",
            names.join(", ")
        ),
    }
}
