//! The server that computers meet on. It keeps the newest state of each computer and the
//! content that these states need, all of it encrypted, and forgets the rest.
//!
//! A link is a room here. Its name is a public key, and every request is signed with the
//! private one, so nothing has to be registered and nothing here is worth stealing. Who
//! may make rooms is decided by a permit, which only whoever has the key of the server
//! can make.
//!
//! ```text
//! GET    /v1/states?known=<device>:<number>,...&wait=<seconds>
//! PUT    /v1/state?number=<n>     names of the content it needs, and the state
//! DELETE /v1/state?number=<n>     the computer leaves
//! PUT    /v1/blob?name=<name>
//! GET    /v1/blob?name=<name>
//! GET    /                        says what this is
//! ```
//!
//! States have numbers that only go up, so an old request that somebody recorded and
//! sends again changes nothing.

use super::crypt::{is_permitted, is_signed};
use crate::engine::Hash;
use crate::engine::objects::{hash_from_hex, sha256};
use crate::fs::{self, Mode};
use crate::path::join;
use crate::util::{hex, now_ms, random_hex};
use anyhow::{Context, Result};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const LARGEST_BODY: usize = 64 * 1024 * 1024;
const LARGEST_HEAD: usize = 16 * 1024;
/// How long an answer can take that waits for news. Proxies often give up after 30.
pub const ANSWER_WAITS: Duration = Duration::from_secs(25);
/// Somebody who says nothing for so long is gone.
const PATIENCE: Duration = Duration::from_secs(30);
/// Each takes a thread, and those that wait for news do little else.
const MOST_CONNECTIONS: usize = 2000;
/// Content that no state needs is kept for so long, as the state that does may be on
/// its way.
const KEPT: Duration = Duration::from_secs(60 * 60);
const MOST_DEVICES: usize = 50;

pub struct Server {
    dir: String,
    key: String,
    /// So many bytes for each room.
    most: u64,
    rooms: Mutex<HashMap<String, Arc<Room>>>,
    connections: AtomicUsize,
}

struct Room {
    dir: String,
    inner: Mutex<Inner>,
    news: Condvar,
}

struct Inner {
    devices: BTreeMap<String, Device>,
    bytes: u64,
    tidied: Instant,
}

/// What is kept of a computer. One that left keeps its number.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Device {
    number: u64,
    needs: Vec<String>,
    /// There is no state of it, as it left or as the file got lost.
    is_gone: bool,
    /// It said so itself, so it does not come back. Whoever joins again is a new one.
    has_left: bool,
    #[serde(skip)]
    seen: Option<Instant>,
}

struct Request {
    method: String,
    place: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Answer(u16, Vec<u8>);

/// What a request has to be signed for.
pub fn to_sign(method: &str, place: &str, device: &str, body: &Hash) -> String {
    format!("codelapse {method} {place} {device} {}", hex(body))
}

impl Server {
    /// Opens the folder of a server, or makes a new one.
    pub fn open(dir: &str, most: u64) -> Result<Server> {
        super::make_private(dir)?;
        for name in ["rooms", "tmp"] {
            fs::make_dirs(&join(dir, name)).with_context(|| format!("Cannot write in {dir}"))?;
        }
        // What was being written when the server was stopped.
        let tmp = join(dir, "tmp");
        for entry in fs::list(&tmp).unwrap_or_default() {
            if let Ok(name) = entry.name {
                let _ = fs::remove(&join(&tmp, &name));
            }
        }
        let path = join(dir, "key");
        let mut key = fs::read_text(&path);
        if key.is_empty() {
            key = random_hex::<16>();
            let mode = if cfg!(unix) {
                Mode::Exact(0o600)
            } else {
                Mode::File
            };
            fs::write_safely(&path, key.as_bytes(), &join(dir, "tmp"), mode)
                .with_context(|| format!("Cannot write {path}"))?;
        }
        Ok(Server {
            dir: dir.to_owned(),
            key,
            most,
            rooms: Mutex::default(),
            connections: AtomicUsize::new(0),
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// Answers until the program is stopped.
    pub fn run(self, listener: &TcpListener) -> Result<()> {
        let server = Arc::new(self);
        loop {
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(_) => {
                    // Too many open files, or whoever asked is gone again.
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };
            let count = server.connections.fetch_add(1, Ordering::SeqCst);
            let guest = server.clone();
            let work = move || {
                if count < MOST_CONNECTIONS {
                    // A connection that breaks is the other side's concern.
                    let _ = guest.serve(&stream);
                }
                guest.connections.fetch_sub(1, Ordering::SeqCst);
            };
            let thread = std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(work);
            if thread.is_err() {
                server.connections.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    fn serve(&self, stream: &TcpStream) -> std::io::Result<()> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let mut left = Vec::new();
        while let Some((request, stays)) = self.read(stream, &mut left)? {
            let answer = match request {
                Ok(request) => self.answer(&request),
                Err(answer) => answer,
            };
            write_answer(stream, &answer, stays)?;
            if !stays {
                break;
            }
        }
        Ok(())
    }

    /// Reads one request. The body is only read from those who may be here, as anybody
    /// could fill the memory otherwise. Also returns whether the connection can go on.
    fn read(
        &self,
        mut stream: &TcpStream,
        left: &mut Vec<u8>,
    ) -> std::io::Result<Option<(std::result::Result<Request, Answer>, bool)>> {
        let refuse = |status, why: &str| Ok(Some((Err(told(status, why)), false)));
        let mut chunk = [0; 16 * 1024];
        // Whoever sends it byte by byte would keep the place of somebody else.
        let mut began = (!left.is_empty()).then(Instant::now);
        let (request, head, length, expects) = loop {
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut parsed = httparse::Request::new(&mut headers);
            match parsed.parse(left) {
                Err(_) => return refuse(400, "This is not HTTP"),
                Ok(httparse::Status::Complete(head)) => {
                    let headers = parsed.headers.iter();
                    let headers: HashMap<String, String> = headers
                        .map(|header| {
                            let value = String::from_utf8_lossy(header.value).into_owned();
                            (header.name.to_ascii_lowercase(), value)
                        })
                        .collect();
                    if headers.contains_key("transfer-encoding") {
                        return refuse(411, "Say how long the body is");
                    }
                    let length = headers
                        .get("content-length")
                        .map(|text| text.trim().parse());
                    let Ok(length) = length.unwrap_or(Ok(0)) else {
                        return refuse(400, "This is not HTTP");
                    };
                    let expects = headers.contains_key("expect");
                    let request = Request {
                        method: parsed.method.unwrap_or_default().to_owned(),
                        place: parsed.path.unwrap_or_default().to_owned(),
                        headers,
                        body: Vec::new(),
                    };
                    break (request, head, length, expects);
                }
                Ok(httparse::Status::Partial) if left.len() > LARGEST_HEAD => {
                    return refuse(431, "The head is too long");
                }
                Ok(httparse::Status::Partial) => {}
            }
            if began.is_some_and(|began| began.elapsed() > PATIENCE) {
                return Err(ErrorKind::TimedOut.into());
            }
            match stream.read(&mut chunk) {
                Ok(0) => return Ok(None),
                Ok(count) => {
                    began.get_or_insert_with(Instant::now);
                    left.extend(&chunk[..count]);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        };
        let mut request = request;
        let length: usize = length;
        if length > LARGEST_BODY {
            return refuse(413, "It is too large");
        }
        if length > 0 && !self.may_be_here(&request) {
            return refuse(403, NO_PERMIT);
        }
        if expects {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let rest = left.split_off(head);
        let mut body = std::mem::replace(left, rest);
        body.clear();
        // Whatever comes slowly must not take for ever either.
        let started = Instant::now();
        let enough = Duration::from_secs(60 + length as u64 / 10_000);
        while left.len() < length {
            if started.elapsed() > enough {
                return Err(ErrorKind::TimedOut.into());
            }
            match stream.read(&mut chunk) {
                Ok(0) => return Ok(None),
                Ok(count) => left.extend(&chunk[..count]),
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        let rest = left.split_off(length);
        request.body = std::mem::replace(left, rest);
        let closes = request.header("connection").eq_ignore_ascii_case("close");
        Ok(Some((Ok(request), !closes)))
    }

    fn may_be_here(&self, request: &Request) -> bool {
        let room = request.header("x-codelapse-room");
        hash_from_hex(room).is_some()
            && is_permitted(&self.key, room, request.header("x-codelapse-permit"))
    }

    fn answer(&self, request: &Request) -> Answer {
        let (path, query) = request
            .place
            .split_once('?')
            .unwrap_or((&request.place, ""));
        if path == "/" {
            return told(200, "This is a CodeLapse server. It works.");
        }
        if !self.may_be_here(request) {
            return told(403, NO_PERMIT);
        }
        let (room, device) = (
            request.header("x-codelapse-room"),
            request.header("x-codelapse-device"),
        );
        let message = to_sign(
            &request.method,
            &request.place,
            device,
            &sha256(&request.body),
        );
        if !is_signed(room, message.as_bytes(), request.header("x-codelapse-sign")) {
            return told(403, "The request is not signed by this link");
        }
        if !is_device(device) {
            return told(400, "The computer has no right name");
        }
        let room = match self.room(room) {
            Ok(room) => room,
            Err(err) => return told(500, &format!("{err:#}")),
        };
        let value = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs
                .find(|(key, _)| *key == name)
                .map_or("", |(_, value)| value)
        };
        let number = value("number").parse::<u64>().unwrap_or(0);
        let name = value("name");
        let answer = match (&request.method[..], path) {
            ("GET", "/v1/states") => {
                let wait = Duration::from_secs(value("wait").parse().unwrap_or(0));
                room.states(device, value("known"), wait.min(ANSWER_WAITS))
            }
            ("PUT", "/v1/state") if number > 0 => {
                room.put_state(self, device, number, &request.body)
            }
            ("DELETE", "/v1/state") if number > 0 => room.leave(self, device, number),
            ("PUT", "/v1/blob") if is_name(name, 64) => room.put_blob(self, name, &request.body),
            ("GET", "/v1/blob") if is_name(name, 64) => room.blob(name),
            _ => {
                return told(
                    400,
                    "This server does not know that request. Update both sides",
                );
            }
        };
        answer.unwrap_or_else(|err| {
            eprintln!("{err:#}");
            let is_full = matches!(err.downcast_ref(), Some(fs::Error::Full));
            told(if is_full { 507 } else { 500 }, &format!("{err:#}"))
        })
    }

    fn room(&self, name: &str) -> Result<Arc<Room>> {
        let mut rooms = lock(&self.rooms);
        if let Some(room) = rooms.get(name) {
            return Ok(room.clone());
        }
        let dir = join(&self.dir, &format!("rooms/{name}"));
        for part in ["states", "blobs"] {
            fs::make_dirs(&join(&dir, part)).with_context(|| format!("Cannot create {dir}"))?;
        }
        let mut devices = BTreeMap::new();
        let mut bytes = 0;
        for entry in fs::list(&join(&dir, "states"))? {
            let name = entry.name.unwrap_or_default();
            bytes += entry.stat.map_or(0, |stat| stat.size as u64);
            if let Some(device) = name.strip_suffix(".json")
                && let Ok(data) = fs::read(&join(&dir, &format!("states/{name}")))
                && let Ok(mut found) = serde_json::from_slice::<Device>(&data)
            {
                // Without its state nobody would get an answer. It is sent again.
                let state = join(&dir, &format!("states/{device}-{}", found.number));
                found.is_gone |= !fs::exists(&state);
                devices.insert(device.to_owned(), found);
            }
        }
        for entry in fs::list(&join(&dir, "blobs"))? {
            bytes += entry.stat.map_or(0, |stat| stat.size as u64);
        }
        let room = Arc::new(Room {
            dir,
            inner: Mutex::new(Inner {
                devices,
                bytes,
                tidied: Instant::now(),
            }),
            news: Condvar::new(),
        });
        rooms.insert(name.to_owned(), room.clone());
        Ok(room)
    }

    fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        fs::write_safely(path, data, &join(&self.dir, "tmp"), Mode::File)
            .with_context(|| format!("Cannot write {path}"))
    }
}

const NO_PERMIT: &str =
    "This server is not for this link. Ask whoever runs it for its address with the key";

impl Request {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }
}

impl Room {
    fn blob_path(&self, name: &str) -> String {
        join(&self.dir, &format!("blobs/{name}"))
    }

    /// The file with a state. Each has a name of its own, so that the record always
    /// goes with the right one.
    fn state_path(&self, device: &str, number: u64) -> String {
        join(&self.dir, &format!("states/{device}-{number}"))
    }

    fn record_path(&self, device: &str) -> String {
        join(&self.dir, &format!("states/{device}.json"))
    }

    fn states(&self, device: &str, known: &str, wait: Duration) -> Result<Answer> {
        let known: HashMap<&str, u64> = known
            .split(',')
            .filter_map(|pair| pair.split_once(':'))
            .filter_map(|(device, number)| Some((device, number.parse().ok()?)))
            .collect();
        let until = Instant::now() + wait;
        let mut inner = lock(&self.inner);
        loop {
            if let Some(own) = inner.devices.get_mut(device) {
                own.seen = Some(Instant::now());
            }
            let there: Vec<_> = inner
                .devices
                .iter()
                .filter(|(_, one)| !one.is_gone)
                .collect();
            // What it sent itself is no news, but it has to know if that is lost.
            let own = inner.devices.get(device).filter(|own| !own.is_gone);
            let own = own.map_or(0, |own| own.number);
            let lost_own = known.get(device).is_some_and(|known| *known > own);
            let others = || there.iter().filter(|(name, _)| *name != device);
            let has_news = lost_own
                || others().count() != known.keys().filter(|name| **name != device).count()
                || others().any(|(name, one)| known.get(&name[..]) != Some(&one.number));
            let now = Instant::now();
            if !has_news && now < until {
                let rest = until - now;
                inner = match self.news.wait_timeout(inner, rest) {
                    Ok((inner, _)) => inner,
                    Err(broken) => broken.into_inner().0,
                };
                continue;
            }
            let mut found = Vec::new();
            for (name, one) in there {
                let mut item = json!({
                    "device": name,
                    "number": one.number,
                    "quiet": one.seen.map(|seen| seen.elapsed().as_secs()),
                });
                if known.get(&name[..]) != Some(&one.number) && name != device {
                    let path = self.state_path(name, one.number);
                    let state = fs::read(&path).with_context(|| format!("Cannot read {path}"))?;
                    item["state"] = BASE64_STANDARD.encode(state).into();
                }
                found.push(item);
            }
            return Ok(Answer(
                200,
                serde_json::to_vec(&json!({ "now": now_ms(), "devices": found }))?,
            ));
        }
    }

    fn put_state(&self, server: &Server, device: &str, number: u64, body: &[u8]) -> Result<Answer> {
        let Some((needs, state)) = split_needs(body) else {
            return Ok(told(400, "The state is damaged"));
        };
        let mut inner = lock(&self.inner);
        let old = inner.devices.get(device).cloned();
        if old.as_ref().is_some_and(|old| old.has_left) {
            // Its program in the background was still sending.
            return Ok(told(403, "This computer has left the link"));
        }
        if let Some(old) = &old
            && old.number >= number
        {
            return Ok(Answer(
                410,
                serde_json::to_vec(&json!({ "number": old.number }))?,
            ));
        }
        if old.is_none() && inner.devices.len() >= MOST_DEVICES {
            return Ok(told(507, "There are too many computers in this link"));
        }
        let mut lacks = needs.clone();
        lacks.retain(|name| !fs::exists(&self.blob_path(name)));
        if !lacks.is_empty() {
            return Ok(Answer(409, serde_json::to_vec(&json!({ "lacks": lacks }))?));
        }
        if inner.bytes + state.len() as u64 > server.most {
            self.tidy(&mut inner, Duration::ZERO);
        }
        if inner.bytes + state.len() as u64 > server.most {
            return Ok(told(507, NO_ROOM));
        }
        server.write(&self.state_path(device, number), state)?;
        inner.bytes += state.len() as u64;
        let new = Device {
            number,
            needs,
            is_gone: false,
            has_left: false,
            seen: Some(Instant::now()),
        };
        self.record(server, &mut inner, device, new)?;
        Ok(Answer(200, b"{}".to_vec()))
    }

    fn leave(&self, server: &Server, device: &str, number: u64) -> Result<Answer> {
        let mut inner = lock(&self.inner);
        let Some(old) = inner.devices.get(device) else {
            return Ok(Answer(200, b"{}".to_vec()));
        };
        if old.has_left {
            return Ok(Answer(200, b"{}".to_vec()));
        }
        if old.number >= number {
            return Ok(Answer(
                410,
                serde_json::to_vec(&json!({ "number": old.number }))?,
            ));
        }
        let gone = Device {
            number,
            is_gone: true,
            has_left: true,
            ..Device::default()
        };
        self.record(server, &mut inner, device, gone)?;
        self.tidy(&mut inner, Duration::ZERO);
        Ok(Answer(200, b"{}".to_vec()))
    }

    fn record(&self, server: &Server, inner: &mut Inner, device: &str, new: Device) -> Result<()> {
        server.write(&self.record_path(device), &serde_json::to_vec(&new)?)?;
        let old = inner.devices.insert(device.to_owned(), new);
        if let Some(old) = old.filter(|old| !old.is_gone) {
            let path = self.state_path(device, old.number);
            let size = fs::lstat(&path).map_or(0, |stat| stat.size as u64);
            if fs::remove(&path).is_ok() {
                inner.bytes = inner.bytes.saturating_sub(size);
            }
        }
        self.news.notify_all();
        if inner.tidied.elapsed() > KEPT / 4 {
            self.tidy(inner, KEPT);
        }
        Ok(())
    }

    /// Deletes what no state needs, if it is older than this.
    fn tidy(&self, inner: &mut Inner, age: Duration) {
        // Counted anew, as something can have been written twice or not at all.
        let sizes = |name: &str| {
            let files = fs::list(&join(&self.dir, name)).unwrap_or_default();
            let sizes = files.into_iter().filter_map(|entry| entry.stat.ok());
            sizes.map(|stat| stat.size as u64).sum::<u64>()
        };
        inner.tidied = Instant::now();
        let needed: HashSet<&String> = inner.devices.values().flat_map(|one| &one.needs).collect();
        let oldest = now_ms() - age.as_millis() as i64;
        for entry in fs::list(&join(&self.dir, "blobs")).unwrap_or_default() {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                continue;
            };
            let is_old = age.is_zero() || stat.mtime / 1_000_000 < oldest;
            let name = name.to_string();
            if is_old && !needed.contains(&name) {
                let _ = fs::remove(&self.blob_path(&name));
            }
        }
        inner.bytes = sizes("states") + sizes("blobs");
    }

    fn put_blob(&self, server: &Server, name: &str, data: &[u8]) -> Result<Answer> {
        let path = self.blob_path(name);
        if fs::exists(&path) {
            return Ok(Answer(200, b"{}".to_vec()));
        }
        {
            let mut inner = lock(&self.inner);
            if inner.bytes + data.len() as u64 > server.most {
                self.tidy(&mut inner, KEPT);
            }
            if inner.bytes + data.len() as u64 > server.most {
                return Ok(told(507, NO_ROOM));
            }
            inner.bytes += data.len() as u64;
        }
        // Others can go on while this is written.
        if let Err(err) = server.write(&path, data) {
            let mut inner = lock(&self.inner);
            inner.bytes = inner.bytes.saturating_sub(data.len() as u64);
            return Err(err);
        }
        Ok(Answer(200, b"{}".to_vec()))
    }

    fn blob(&self, name: &str) -> Result<Answer> {
        match fs::read(&self.blob_path(name)) {
            Ok(data) => Ok(Answer(200, data)),
            Err(fs::Error::NotFound) => Ok(told(404, "It is not here any more")),
            Err(err) => Err(err).context("Cannot read it"),
        }
    }
}

const NO_ROOM: &str = "There is no room left for this link on the server";

fn split_needs(body: &[u8]) -> Option<(Vec<String>, &[u8])> {
    let (count, rest) = body.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    let (names, state) = rest.split_at_checked(count.checked_mul(32)?)?;
    Some((names.chunks(32).map(hex).collect(), state))
}

/// Whether a computer can be called this on the server.
pub fn is_device(name: &str) -> bool {
    is_name(name, 32)
}

/// Whether this is so many hexadecimal digits, as files get this name.
fn is_name(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// A thread that panicked ends the program, so the lock is never left broken.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn told(status: u16, text: &str) -> Answer {
    Answer(status, format!("{text}\n").into_bytes())
}

fn write_answer(mut stream: &TcpStream, answer: &Answer, stays: bool) -> std::io::Result<()> {
    let Answer(status, body) = answer;
    let head = format!(
        "HTTP/1.1 {status} -\r\nx-codelapse: 1\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: {}\r\n\r\n",
        body.len(),
        if stays { "keep-alive" } else { "close" }
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
