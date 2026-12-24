//! The store, in the format of the Odin version: packs with a sorted table at
//! the end, folder listings, and one record per snapshot.

use crate::fs::{self, error_text, join, missing};
use crate::{Config, Res, crash_point, warn};
use bytemuck::{Pod, Zeroable};
use compact_str::CompactString;
use hashbrown::{HashMap, HashSet};
use rustix::fd::OwnedFd;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use xxhash_rust::xxh3::xxh3_64;

#[cfg(not(target_endian = "little"))]
compile_error!("The store is read and written as it is in memory, which needs a little-endian machine");

pub type Hash = [u8; 32];
pub const NO_HASH: Hash = [0; 32];

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[repr(u8)]
pub enum Kind {
    #[default]
    None,
    File,
    Exec,
    Link,
    Dir,
}

impl Kind {
    pub fn from_u8(value: u8) -> Option<Kind> {
        Some(match value {
            1 => Kind::File,
            2 => Kind::Exec,
            3 => Kind::Link,
            4 => Kind::Dir,
            _ => return None,
        })
    }
}

impl Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.serialize_u8(*self as u8)
    }
}

const RAW: u8 = 0;
const DEFLATE: u8 = 1;
const PACK_START: &[u8; 8] = b"CLPACK01";
const PACK_END: [u8; 8] = *b"CLPEND01";
const FORMAT: &str = "1";
const TAIL_BYTES: usize = size_of::<PackTail>();

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct PackEntry {
    hash: Hash,
    offset: u64,
    stored: u64,
    raw: u64,
    codec: u8,
    _pad: [u8; 7],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct PackTail {
    table_offset: u64,
    count: u64,
    table_check: u64,
    magic: [u8; 8],
}

struct Pack {
    number: u64,
    path: String,
    file: OwnedFd,
    entries: Vec<PackEntry>,
}

#[derive(Default)]
struct Writer {
    file: Option<OwnedFd>,
    path: String,
    offset: u64,
    entries: Vec<PackEntry>,
    known: HashSet<Hash>,
    err: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Skipped {
    pub path: String,
    pub reason: String,
    #[serde(skip_serializing_if = "is_false")]
    pub kept: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub id: String,
    pub sequence: i64,
    pub timestamp: i64,
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub git_branch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub git_commit_hash: String,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task_reference: String,
    pub is_favorite: bool,
    pub is_selective: bool,
    pub selected_files: Vec<String>,
    #[serde(rename = "root")]
    pub root_hex: String,
    pub file_count: usize,
    pub total_bytes: i64,
    pub skipped: Vec<Skipped>,
    pub imported: bool,
    pub misread: bool,
    #[serde(skip)]
    pub root: Hash,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Current {
    pub id: String,
    pub sequence: i64,
}

pub struct Store {
    pub workspace: String,
    pub dir: String,
    _lock: OwnedFd,
    packs: Vec<Pack>,
    writer: Mutex<Writer>,
    /// Packs or records that cannot be read.
    pub damaged: Vec<String>,
    pub snapshots: Vec<Snapshot>,
    pub current: Current,
}

#[derive(Clone)]
pub struct TreeEntry {
    pub name: CompactString,
    pub kind: Kind,
    pub hash: Hash,
    pub size: i64,
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        text.push(DIGITS[(b >> 4) as usize] as char);
        text.push(DIGITS[(b & 15) as usize] as char);
    }
    text
}

fn hash_from_hex(text: &str) -> Option<Hash> {
    if text.len() != 64 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = NO_HASH;
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(hash)
}

pub fn sha256(data: &[u8]) -> Hash {
    Sha256::digest(data).into()
}

struct Codec {
    compressor: libdeflater::Compressor,
    decompressor: libdeflater::Decompressor,
    packed: Vec<u8>,
}

thread_local! {
    // Setting these up costs more than packing a small file, so each thread
    // keeps its own.
    static CODEC: RefCell<Codec> = RefCell::new(Codec {
        // Level 1, like the Odin version. fastest() would not compress at all.
        compressor: libdeflater::Compressor::new(libdeflater::CompressionLvl::new(1).unwrap()),
        decompressor: libdeflater::Decompressor::new(),
        packed: Vec::new(),
    });
}

impl Codec {
    fn pack(&mut self, data: &[u8]) -> Option<&[u8]> {
        let bound = self.compressor.deflate_compress_bound(data.len());
        if self.packed.len() < bound {
            self.packed.resize(bound, 0);
        }
        let n = self.compressor.deflate_compress(data, &mut self.packed).ok()?;
        Some(&self.packed[..n])
    }

    /// Photos, archives and the like do not get smaller. A sample shows that
    /// without packing a large file for nothing.
    fn worth_packing(&mut self, data: &[u8]) -> bool {
        const SAMPLE: usize = 64 * 1024;
        if data.len() < 64 {
            return false;
        }
        if data.len() < 8 * SAMPLE {
            return true;
        }
        let middle = data.len() / 2;
        self.pack(&data[middle..middle + SAMPLE])
            .is_some_and(|packed| packed.len() < SAMPLE * 95 / 100)
    }
}

fn read_exactly(file: &OwnedFd, into: &mut [u8], offset: u64) -> bool {
    let mut done = 0;
    while done < into.len() {
        match rustix::io::pread(file, &mut into[done..], offset + done as u64) {
            Ok(0) => return false,
            Ok(n) => done += n,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
    true
}

impl Pack {
    fn load(number: u64, path: String, size: u64) -> Option<Pack> {
        use rustix::fs::{Mode, OFlags};
        let file = rustix::fs::open(&path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).ok()?;
        let table_end = size.checked_sub(TAIL_BYTES as u64)?;
        let mut tail = PackTail::zeroed();
        if table_end < PACK_START.len() as u64
            || !read_exactly(&file, bytemuck::bytes_of_mut(&mut tail), table_end)
        {
            return None;
        }
        let entry_bytes = size_of::<PackEntry>() as u64;
        let table = table_end.checked_sub(tail.table_offset)?;
        if tail.magic != PACK_END || table % entry_bytes != 0 || tail.count != table / entry_bytes {
            return None;
        }
        let mut entries = vec![PackEntry::zeroed(); tail.count as usize];
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut entries);
        if !read_exactly(&file, bytes, tail.table_offset) || xxh3_64(bytes) != tail.table_check {
            return None;
        }
        let good = entries.iter().all(|e| {
            e.offset <= tail.table_offset
                && e.stored <= tail.table_offset - e.offset
                && e.codec <= DEFLATE
        });
        good.then_some(Pack { number, path, file, entries })
    }
}

impl Writer {
    fn write(&mut self, data: &[u8]) {
        let mut rest = data;
        while let (false, None, Some(file)) = (rest.is_empty(), &self.err, &self.file) {
            match rustix::io::pwrite(file, rest, self.offset) {
                Ok(n) if n > 0 => {
                    rest = &rest[n..];
                    self.offset += n as u64;
                }
                Err(rustix::io::Errno::INTR) => {}
                other => self.err = Some(format!("Cannot save the snapshot data: {other:?}")),
            }
        }
    }
}

impl Store {
    pub fn path(&self, name: &str) -> String {
        join(&self.dir, name)
    }

    /// Opens the store for a command that writes, which has it to itself.
    pub fn open(workspace: &str, config: &Config) -> Res<Store> {
        let outer = join(workspace, &config.location);
        let dir = join(&outer, "store");

        // A cloned repository must not be able to point the store elsewhere.
        let mut path = workspace.to_owned();
        for part in dir[workspace.len() + 1..].split('/') {
            path = join(&path, part);
            match fs::lstat(&path) {
                Err(err) if missing(err) => break,
                Err(err) => {
                    return Err(format!("Cannot open the snapshot folder {path}: {}", error_text(err)));
                }
                Ok(stat) if stat.kind != fs::StatKind::Dir => {
                    return Err(format!("Refusing to use {path}: it is not a normal folder"));
                }
                Ok(_) => {}
            }
        }
        let old = fs::list(&outer).unwrap_or_default().into_iter().any(|entry| {
            let is_dir = entry.stat.is_ok_and(|stat| stat.kind == fs::StatKind::Dir);
            is_dir && entry.name.is_ok_and(|n| n.starts_with("snapshot-") || n == "quarantine")
        });
        if old && fs::lstat(&join(&dir, "imported")).is_err() {
            return Err("There are snapshots of an older version. Open them with the Odin program first.".into());
        }
        for name in ["", "packs", "snapshots", "tmp"] {
            fs::make_dirs(&join(&dir, name))
                .map_err(|err| format!("Cannot create the snapshot folder {dir}: {}", error_text(err)))?;
        }
        let lock = lock(&join(&dir, "lock"))?;
        if fs::lstat(&join(&dir, "restore.journal")).is_ok() {
            return Err("An earlier restore was cut short. Run any command of the Odin program to undo it.".into());
        }
        let mut store = Store {
            workspace: workspace.to_owned(),
            dir,
            _lock: lock,
            packs: Vec::new(),
            writer: Mutex::default(),
            damaged: Vec::new(),
            snapshots: Vec::new(),
            current: Current::default(),
        };
        store.load()?;
        Ok(store)
    }

    fn load(&mut self) -> Res<()> {
        let format_path = self.path("format");
        match fs::read(&format_path) {
            Err(err) if missing(err) => {
                fs::write_safely(&format_path, FORMAT.as_bytes(), &self.path("tmp"))
                    .map_err(|err| format!("Cannot write {format_path}: {}", error_text(err)))?;
            }
            Err(err) => return Err(format!("Cannot read {format_path}: {}", error_text(err))),
            Ok(text) if text.trim_ascii() != FORMAT.as_bytes() => {
                return Err("This snapshot store was made by a newer CodeLapse. Update CodeLapse to use it.".into());
            }
            Ok(_) => {}
        }
        if fs::lstat(&self.path("FORMAT")).is_ok() {
            return Err("This comparison needs a drive where upper and lower case names differ".into());
        }
        for entry in fs::list(&self.path("tmp")).unwrap_or_default() {
            if let Ok(name) = entry.name {
                let _ = fs::remove(&format!("{}/tmp/{name}", self.dir));
            }
        }
        self.load_packs()?;
        self.load_snapshots()
    }

    fn load_packs(&mut self) -> Res<()> {
        let dir = self.path("packs");
        let entries = fs::list(&dir).map_err(|err| format!("Cannot read {dir}: {}", error_text(err)))?;
        for entry in entries {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                continue;
            };
            let Some(number) = name.strip_suffix(".pack").and_then(|n| n.parse().ok()) else {
                continue;
            };
            let path = join(&dir, &name);
            match Pack::load(number, path.clone(), stat.size as u64) {
                Some(pack) => self.packs.push(pack),
                None => self.damaged.push(path),
            }
        }
        self.packs.sort_unstable_by_key(|pack| pack.number);
        Ok(())
    }

    fn load_snapshots(&mut self) -> Res<()> {
        let dir = self.path("snapshots");
        let entries = fs::list(&dir).map_err(|err| format!("Cannot read {dir}: {}", error_text(err)))?;
        let mut data = Vec::new();
        for entry in entries {
            let Ok(name) = entry.name else { continue };
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            let path = join(&dir, &name);
            let snapshot = fs::read_into(&path, &mut data)
                .ok()
                .and_then(|_| serde_json::from_slice::<Snapshot>(&data).ok())
                .and_then(|mut snapshot| {
                    snapshot.root = hash_from_hex(&snapshot.root_hex)?;
                    (snapshot.id == id).then_some(snapshot)
                });
            match snapshot {
                Some(snapshot) => self.snapshots.push(snapshot),
                None => self.damaged.push(path),
            }
        }
        self.snapshots
            .sort_unstable_by(|a, b| a.sequence.cmp(&b.sequence).then_with(|| a.id.cmp(&b.id)));
        for path in &self.damaged {
            warn(&format!("Warning: {path} is damaged and was left out"));
        }
        if let Ok(data) = fs::read(&self.path("current")) {
            self.current = serde_json::from_slice(&data).unwrap_or_default();
        }
        Ok(())
    }

    /// New content is the most asked for: newest pack first.
    fn find(&self, hash: &Hash) -> Option<(&Pack, &PackEntry)> {
        self.packs.iter().rev().find_map(|pack| {
            let i = pack.entries.binary_search_by(|entry| entry.hash.cmp(hash)).ok()?;
            Some((pack, &pack.entries[i]))
        })
    }

    pub fn has(&self, hash: &Hash) -> bool {
        self.find(hash).is_some() || self.writer.lock().unwrap().known.contains(hash)
    }

    /// Reads content into `data`, which can be used again for the next one.
    /// Content is checked against its name every time, so damage on the disk
    /// is reported and never written into the workspace.
    pub fn get_into(&self, hash: &Hash, data: &mut Vec<u8>) -> Res<()> {
        let Some((pack, entry)) = self.find(hash) else {
            return Err(format!("Stored content {} is missing", hex(&hash[..6])));
        };
        let (stored, raw) = (entry.stored as usize, entry.raw as usize);
        let good = if entry.codec == RAW {
            data.resize(stored, 0);
            read_exactly(&pack.file, data, entry.offset)
        } else {
            CODEC.with_borrow_mut(|codec| {
                if codec.packed.len() < stored {
                    codec.packed.resize(stored, 0);
                }
                data.resize(raw, 0);
                read_exactly(&pack.file, &mut codec.packed[..stored], entry.offset)
                    && codec
                        .decompressor
                        .deflate_decompress(&codec.packed[..stored], data)
                        .is_ok_and(|n| n == raw)
            })
        };
        if !good || data.len() != raw || sha256(data) != *hash {
            return Err(format!("Stored content {} in {} is damaged", hex(&hash[..6]), pack.path));
        }
        Ok(())
    }

    /// Safe to call from several threads. Errors are kept and reported by
    /// finish_writer.
    pub fn put(&self, data: &[u8], pack: bool) -> Hash {
        let hash = sha256(data);
        if self.has(&hash) {
            return hash;
        }
        CODEC.with_borrow_mut(|codec| {
            let packed = (pack && codec.worth_packing(data))
                .then(|| codec.pack(data))
                .flatten()
                .filter(|packed| packed.len() < data.len());
            match packed {
                Some(packed) => self.write_stored(hash, packed, data.len(), DEFLATE),
                None => self.write_stored(hash, data, data.len(), RAW),
            }
        });
        hash
    }

    fn write_stored(&self, hash: Hash, stored: &[u8], raw: usize, codec: u8) {
        use rustix::fs::{Mode, OFlags};
        let mut writer = self.writer.lock().unwrap();
        if writer.err.is_some() || writer.known.contains(&hash) {
            return;
        }
        if writer.file.is_none() {
            writer.path = format!("{}/tmp/{}", self.dir, fs::random_name());
            let flags = OFlags::RDWR | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC;
            match rustix::fs::open(&writer.path, flags, Mode::from_raw_mode(0o644)) {
                Ok(file) => writer.file = Some(file),
                Err(err) => {
                    writer.err = Some(format!("Cannot write to {}: {}", self.dir, error_text(err)));
                    return;
                }
            }
            writer.offset = 0;
            writer.write(PACK_START);
        }
        let entry = PackEntry {
            hash,
            offset: writer.offset,
            stored: stored.len() as u64,
            raw: raw as u64,
            codec,
            _pad: [0; 7],
        };
        writer.write(stored);
        writer.entries.push(entry);
        writer.known.insert(hash);
    }

    pub fn writer_error(&self) -> Option<String> {
        self.writer.lock().unwrap().err.clone()
    }

    pub fn discard_writer(&mut self) {
        let writer = std::mem::take(self.writer.get_mut().unwrap());
        if writer.file.is_some() {
            let _ = fs::remove(&writer.path);
        }
    }

    /// Makes everything put so far permanent and readable. Nothing may refer
    /// to an object before this has returned.
    pub fn finish_writer(&mut self) -> Res<()> {
        let mut writer = std::mem::take(self.writer.get_mut().unwrap());
        if writer.file.is_none() {
            return writer.err.map_or(Ok(()), Err);
        }
        writer.entries.sort_unstable_by(|a, b| a.hash.cmp(&b.hash));
        let entries = std::mem::take(&mut writer.entries);
        let table: &[u8] = bytemuck::cast_slice(&entries);
        let tail = PackTail {
            table_offset: writer.offset,
            count: entries.len() as u64,
            table_check: xxh3_64(table),
            magic: PACK_END,
        };
        writer.write(table);
        writer.write(bytemuck::bytes_of(&tail));
        if let (None, Some(file)) = (&writer.err, &writer.file) {
            if let Err(err) = rustix::fs::fsync(file) {
                writer.err = Some(format!("Cannot save the snapshot data: {}", error_text(err)));
            }
        }
        if let Some(err) = writer.err {
            let _ = fs::remove(&writer.path);
            return Err(err);
        }
        writer.file = None;
        crash_point();

        let damaged = self.damaged.iter().filter_map(|path| {
            fs::base_name(path).strip_suffix(".pack")?.parse::<u64>().ok()
        });
        let number = self.packs.iter().map(|pack| pack.number).chain(damaged).max().unwrap_or(0) + 1;
        let path = format!("{}/packs/{number:08}.pack", self.dir);
        if let Err(err) = fs::rename(&writer.path, &path) {
            let _ = fs::remove(&writer.path);
            return Err(format!("Cannot save the snapshot data: {}", error_text(err)));
        }
        crash_point();
        fs::sync_dir(&self.path("packs"))
            .map_err(|err| format!("Cannot save the snapshot data: {}", error_text(err)))?;
        match Pack::load(number, path, writer.offset) {
            Some(pack) => self.packs.push(pack),
            None => return Err(format!("The snapshot data in pack {number} could not be read back")),
        }
        Ok(())
    }

    pub fn save_record(&self, snapshot: &Snapshot) -> Res<()> {
        let path = format!("{}/snapshots/{}.json", self.dir, snapshot.id);
        let data = serde_json::to_vec(snapshot).map_err(|err| err.to_string())?;
        fs::write_safely(&path, &data, &self.path("tmp"))
            .map_err(|err| format!("Cannot save the snapshot: {}", error_text(err)))
    }

    pub fn set_current(&mut self, id: &str, sequence: i64) -> Res<()> {
        let current = Current { id: id.to_owned(), sequence };
        let data = serde_json::to_vec(&current).map_err(|err| err.to_string())?;
        fs::write_safely(&self.path("current"), &data, &self.path("tmp"))
            .map_err(|err| format!("Cannot save the current position: {}", error_text(err)))?;
        self.current = current;
        Ok(())
    }

    /// Removes the records of the oldest snapshots above the limit. What only
    /// they used stays in the packs until the Odin program cleans up.
    pub fn prune(&mut self, most: usize, created: &str, protect: &str) -> Res<()> {
        while self.snapshots.len() > most {
            let Some(i) = self
                .snapshots
                .iter()
                .position(|s| !s.is_favorite && s.id != created && s.id != protect)
            else {
                break;
            };
            let id = &self.snapshots[i].id;
            fs::remove(&format!("{}/snapshots/{id}.json", self.dir))
                .map_err(|err| format!("Cannot delete snapshot {id}: {}", error_text(err)))?;
            let _ = fs::sync_dir(&self.path("snapshots"));
            crash_point();
            self.snapshots.remove(i);
        }
        Ok(())
    }

    pub fn find_snapshot(&self, typed: &str) -> Res<Snapshot> {
        if let Some(found) = self.snapshots.iter().find(|s| s.id == typed) {
            return Ok(found.clone());
        }
        let found: Vec<_> = self
            .snapshots
            .iter()
            .filter(|s| !typed.is_empty() && s.id.contains(typed))
            .collect();
        match found[..] {
            [] => Err(format!("Snapshot {typed} not found")),
            [one] => Ok(one.clone()),
            _ => Err(format!("{typed:?} matches {} snapshots. Type more of the ID.", found.len())),
        }
    }

    /// Names are checked again here, so a tampered store cannot make a restore
    /// write outside the workspace.
    pub fn read_tree(&self, hash: &Hash) -> Res<Vec<TreeEntry>> {
        let mut data = Vec::new();
        self.get_into(hash, &mut data)?;
        parse_tree(&data).ok_or_else(|| format!("Stored folder {} is damaged", hex(&hash[..6])))
    }

    pub fn find_entry(&self, root: &Hash, path: &str) -> Option<TreeEntry> {
        let mut found = TreeEntry { name: "".into(), kind: Kind::Dir, hash: *root, size: 0 };
        for part in path.split('/') {
            if found.kind != Kind::Dir {
                return None;
            }
            let mut entries = self.read_tree(&found.hash).ok()?;
            let i = entries.binary_search_by(|entry| entry.name.as_str().cmp(part)).ok()?;
            found = entries.swap_remove(i);
        }
        Some(found)
    }

    /// Calls each(entry) for every file under a folder.
    pub fn each_file(&self, root: &Hash, each: &mut impl FnMut(&TreeEntry)) -> Res<()> {
        for entry in self.read_tree(root)? {
            if entry.kind == Kind::Dir {
                self.each_file(&entry.hash, each)?;
            } else {
                each(&entry);
            }
        }
        Ok(())
    }

    /// Everything that some snapshot uses.
    pub fn reachable(&self) -> Res<HashSet<Hash>> {
        fn mark(store: &Store, hash: Hash, live: &mut HashSet<Hash>) -> Res<()> {
            if !live.insert(hash) {
                return Ok(());
            }
            for entry in store.read_tree(&hash)? {
                if entry.kind == Kind::Dir {
                    mark(store, entry.hash, live)?;
                } else {
                    live.insert(entry.hash);
                }
            }
            Ok(())
        }
        let mut live = HashSet::new();
        for snapshot in &self.snapshots {
            mark(self, snapshot.root, &mut live)?;
        }
        Ok(live)
    }
}

fn lock(path: &str) -> Res<OwnedFd> {
    let file = fs::open_lock(path).map_err(|err| format!("Cannot open {path}: {}", error_text(err)))?;
    let started = Instant::now();
    let mut wait = Duration::from_millis(1);
    while !fs::try_lock(&file) {
        if started.elapsed() > Duration::from_secs(30) {
            return Err("The snapshot store is busy: another CodeLapse command is still running".into());
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_millis(50));
    }
    Ok(file)
}

pub fn encode_tree(entries: &[TreeEntry]) -> Vec<u8> {
    let mut data = Vec::with_capacity(entries.len() * 64);
    for entry in entries {
        data.push(entry.kind as u8);
        data.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        data.extend_from_slice(&entry.size.to_le_bytes());
        data.extend_from_slice(&entry.hash);
        data.extend_from_slice(entry.name.as_bytes());
    }
    data
}

fn parse_tree(mut data: &[u8]) -> Option<Vec<TreeEntry>> {
    let mut list: Vec<TreeEntry> = Vec::with_capacity(data.len() / 60 + 1);
    while !data.is_empty() {
        let (head, rest) = data.split_first_chunk::<43>()?;
        let length = u16::from_le_bytes([head[1], head[2]]) as usize;
        let name = std::str::from_utf8(rest.get(..length)?).ok()?;
        data = &rest[length..];
        let in_order = list.last().is_none_or(|last| last.name.as_str() < name);
        if !fs::valid_name(name) || fs::is_git_name(name) || !in_order {
            return None;
        }
        list.push(TreeEntry {
            name: name.into(),
            kind: Kind::from_u8(head[0])?,
            hash: head[11..].try_into().ok()?,
            size: i64::from_le_bytes(head[3..11].try_into().ok()?),
        });
    }
    Some(list)
}

pub type Map<K, V> = HashMap<K, V>;
pub type Set<K> = HashSet<K>;
