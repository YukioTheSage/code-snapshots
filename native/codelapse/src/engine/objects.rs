//! Keeps every distinct piece of content once, named by its SHA-256.
//!
//! Contents are in packs: files that are never changed after they are written.
//! Each ends in a table of what it holds, sorted by hash, so looking something
//! up needs no index of its own.

use crate::fs::{self, Sync, read_exactly_at, write_all_at};
use crate::path::{base_name, join};
use crate::util::{crash_point, hex};
use anyhow::{Context, Result, anyhow, bail};
use bytemuck::{Pod, Zeroable};
use hashbrown::{HashMap, HashSet};
use ring::digest::{SHA256, digest};
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::ops::Range;
use std::sync::{Mutex, MutexGuard};
use xxhash_rust::xxh3::xxh3_64;

#[cfg(not(target_endian = "little"))]
compile_error!("Packs are read as they are in memory, which needs a little-endian machine");

pub type Hash = [u8; 32];
/// Stands for "none": no content has it.
pub const NO_HASH: Hash = [0; 32];

pub fn sha256(data: &[u8]) -> Hash {
    let mut hash = NO_HASH;
    hash.copy_from_slice(digest(&SHA256, data).as_ref());
    hash
}

/// The first part of a hash, for messages.
fn short(hash: &Hash) -> String {
    hex(&hash[..6])
}

pub fn hash_from_hex(text: &str) -> Option<Hash> {
    let mut hash = NO_HASH;
    if text.len() != hash.len() * 2 {
        return None;
    }
    for (byte, digits) in hash.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
        let digit = |c: u8| char::from(c).to_digit(16);
        *byte = (digit(digits[0])? << 4 | digit(digits[1])?) as u8;
    }
    Some(hash)
}

// ---- Compression ----

const RAW: u8 = 0;
const DEFLATE: u8 = 1;

struct Codec {
    compressor: libdeflater::Compressor,
    decompressor: libdeflater::Decompressor,
    packed: Vec<u8>,
}

thread_local! {
    // Setting these up costs more than packing a small file, so each thread
    // keeps its own.
    static CODEC: RefCell<Codec> = RefCell::new(Codec {
        // Level 0, which is called fastest(), would not compress at all.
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
        let n = self
            .compressor
            .deflate_compress(data, &mut self.packed)
            .ok()?;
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

    /// Keeps the memory of one very large file from being held for ever.
    fn shrink(&mut self) {
        const KEEP: usize = 4 << 20;
        if self.packed.len() > KEEP {
            self.packed = Vec::new();
        }
    }
}

// ---- Packs ----

const PACK_START: &[u8; 8] = b"CLPACK01";
const PACK_END: [u8; 8] = *b"CLPEND01";

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct PackEntry {
    hash: Hash,
    offset: u64,
    stored: u64,
    raw: u64,
    codec: u8,
    unused: [u8; 7],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct PackTail {
    table_offset: u64,
    count: u64,
    table_check: u64,
    magic: [u8; 8],
}

const TAIL_BYTES: u64 = size_of::<PackTail>() as u64;
const ENTRY_BYTES: u64 = size_of::<PackEntry>() as u64;

struct Pack {
    number: u64,
    path: String,
    size: u64,
    file: File,
    /// In order of their hashes.
    entries: Vec<PackEntry>,
    groups: Groups,
}

impl Pack {
    /// Nothing when the pack is damaged. What the table says is checked here,
    /// so it can be relied on later.
    fn load(number: u64, path: String) -> Option<Pack> {
        let file = File::open(&path).ok()?;
        let size = file.metadata().ok()?.len();
        let table_end = size.checked_sub(TAIL_BYTES)?;
        if table_end < PACK_START.len() as u64 {
            return None;
        }
        let mut tail = PackTail::zeroed();
        read_exactly_at(&file, bytemuck::bytes_of_mut(&mut tail), table_end).ok()?;
        let table = table_end.checked_sub(tail.table_offset)?;
        if tail.magic != PACK_END || table % ENTRY_BYTES != 0 || tail.count != table / ENTRY_BYTES {
            return None;
        }
        let mut entries = vec![PackEntry::zeroed(); tail.count as usize];
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut entries);
        read_exactly_at(&file, bytes, tail.table_offset).ok()?;
        let good = xxh3_64(bytes) == tail.table_check
            && entries.iter().all(|entry| {
                entry.offset <= tail.table_offset
                    && entry.stored <= tail.table_offset - entry.offset
                    && entry.codec <= DEFLATE
            });
        good.then(|| Pack {
            number,
            path,
            size,
            file,
            groups: Groups::new(&entries),
            entries,
        })
    }

    fn is_small(&self) -> bool {
        self.size < 1 << 20
    }

    fn find(&self, hash: &Hash) -> Option<&PackEntry> {
        let group = &self.entries[self.groups.range(hash)];
        group.iter().find(|entry| entry.hash == *hash)
    }
}

/// Tells where in a sorted table to look for a hash. Hashes are spread evenly,
/// so with as many groups as entries there is about one in each. A binary
/// search takes several times as long, as most of its steps wait for memory.
struct Groups {
    /// Where each group starts, and at last where the table ends.
    starts: Vec<u32>,
    /// A group is what has the same first bits. This many are not looked at.
    shift: u32,
}

impl Groups {
    fn new(entries: &[PackEntry]) -> Groups {
        let bits = entries.len().max(2).ilog2();
        let mut groups = Groups {
            starts: vec![0; (1 << bits) + 1],
            shift: u64::BITS - bits,
        };
        for (i, entry) in entries.iter().enumerate() {
            let group = groups.of(&entry.hash);
            groups.starts[group + 1] = i as u32 + 1;
        }
        // An empty group starts and ends where the one before it ends.
        let mut end = 0;
        for start in &mut groups.starts {
            end = end.max(*start);
            *start = end;
        }
        groups
    }

    fn of(&self, hash: &Hash) -> usize {
        let first = hash.first_chunk().expect("a hash is longer than this");
        (u64::from_be_bytes(*first) >> self.shift) as usize
    }

    fn range(&self, hash: &Hash) -> Range<usize> {
        let group = self.of(hash);
        self.starts[group] as usize..self.starts[group + 1] as usize
    }
}

// ---- Writing a pack ----

struct OpenPack {
    file: File,
    path: String,
    /// What is not in the file yet. One large write takes far less time than
    /// one for every content.
    unwritten: Vec<u8>,
    /// Where the next content goes.
    offset: u64,
    known: HashMap<Hash, PackEntry>,
}

/// The pack that new content goes into. It gets a file with the first content.
#[derive(Default)]
struct Writer {
    pack: Option<OpenPack>,
    err: Option<String>,
}

impl OpenPack {
    fn create(path: String) -> Result<OpenPack> {
        let mut pack = OpenPack {
            file: OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?,
            path,
            unwritten: Vec::new(),
            offset: 0,
            known: HashMap::new(),
        };
        pack.append(PACK_START)?;
        Ok(pack)
    }

    fn append(&mut self, data: &[u8]) -> Result<()> {
        const ENOUGH: usize = 1 << 20;
        if self.unwritten.len() + data.len() > ENOUGH {
            self.write_out()?;
        }
        if data.len() > ENOUGH {
            write_all_at(&self.file, data, self.offset)?;
        } else {
            self.unwritten.extend_from_slice(data);
        }
        self.offset += data.len() as u64;
        Ok(())
    }

    fn write_out(&mut self) -> Result<()> {
        let start = self.offset - self.unwritten.len() as u64;
        write_all_at(&self.file, &self.unwritten, start)?;
        self.unwritten.clear();
        Ok(())
    }

    fn add(&mut self, hash: Hash, stored: &[u8], raw: u64, codec: u8) -> Result<()> {
        let entry = PackEntry {
            hash,
            offset: self.offset,
            stored: stored.len() as u64,
            raw,
            codec,
            unused: [0; 7],
        };
        self.append(stored)?;
        self.known.insert(hash, entry);
        Ok(())
    }

    /// Adds the table and makes all of it permanent.
    fn close(mut self) -> Result<()> {
        let mut entries: Vec<PackEntry> = self.known.drain().map(|(_, entry)| entry).collect();
        entries.sort_unstable_by_key(|entry| entry.hash);
        let table: &[u8] = bytemuck::cast_slice(&entries);
        let tail = PackTail {
            table_offset: self.offset,
            count: entries.len() as u64,
            table_check: xxh3_64(table),
            magic: PACK_END,
        };
        self.append(table)?;
        self.append(bytemuck::bytes_of(&tail))?;
        self.write_out()?;
        self.file.sync_all()?;
        Ok(())
    }
}

// ---- All of them ----

pub struct Objects {
    /// Where the packs are.
    dir: String,
    tmp_dir: String,
    /// By number, so the newest is last.
    packs: Vec<Pack>,
    /// Packs that cannot be read.
    damaged: Vec<String>,
    writer: Mutex<Writer>,
}

/// Where the packed form of a content is, for those who can use it as it is.
pub struct Stored {
    pub deflated: bool,
    pub bytes: Vec<u8>,
}

impl Objects {
    pub fn new(store_dir: &str) -> Objects {
        Objects {
            dir: join(store_dir, "packs"),
            tmp_dir: join(store_dir, "tmp"),
            packs: Vec::new(),
            damaged: Vec::new(),
            writer: Mutex::default(),
        }
    }

    pub fn load(&mut self) -> Result<()> {
        self.packs.clear();
        self.damaged.clear();
        let entries = match fs::list(&self.dir) {
            Err(fs::Error::NotFound) => Vec::new(),
            other => other.with_context(|| format!("Cannot read {}", self.dir))?,
        };
        for name in entries.into_iter().filter_map(|entry| entry.name.ok()) {
            let Some(number) = pack_number(&name) else {
                continue;
            };
            let path = join(&self.dir, &name);
            match Pack::load(number, path.clone()) {
                Some(pack) => self.packs.push(pack),
                None => self.damaged.push(path),
            }
        }
        self.packs.sort_unstable_by_key(|pack| pack.number);
        Ok(())
    }

    /// Takes over all packs of another store, for one that is empty. They are never
    /// changed, so both can have the same file, and it takes no more room.
    pub fn take_all_of(&mut self, other: &Objects) -> Result<()> {
        for pack in &other.packs {
            let to = join(&self.dir, base_name(&pack.path));
            // Not every drive can give a file two names.
            let linked = match fs::can_move_linked_files(&pack.file) {
                true => std::fs::hard_link(&pack.path, &to),
                false => Err(std::io::ErrorKind::Unsupported.into()),
            };
            linked
                .or_else(|_| std::fs::copy(&pack.path, &to).map(drop))
                .with_context(|| format!("Cannot copy {}", pack.path))?;
        }
        fs::sync_dir(&self.dir)?;
        self.load()
    }

    pub fn damaged(&self) -> &[String] {
        &self.damaged
    }

    /// The space all packs take.
    pub fn total_bytes(&self) -> u64 {
        self.packs.iter().map(|pack| pack.size).sum()
    }

    fn writer(&self) -> MutexGuard<'_, Writer> {
        // A thread that panicked cannot leave a content half listed.
        self.writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// New content is the most asked for: newest pack first.
    fn find(&self, hash: &Hash) -> Option<(usize, &PackEntry)> {
        let mut packs = self.packs.iter().enumerate().rev();
        packs.find_map(|(i, pack)| Some((i, pack.find(hash)?)))
    }

    /// Whether a finished pack has it.
    pub fn is_stored(&self, hash: &Hash) -> bool {
        self.find(hash).is_some()
    }

    pub fn has(&self, hash: &Hash) -> bool {
        self.is_stored(hash)
            || self
                .writer()
                .pack
                .as_ref()
                .is_some_and(|pack| pack.known.contains_key(hash))
    }

    /// The space one content takes, or nothing if no finished pack has it.
    pub fn stored_bytes(&self, hash: &Hash) -> Option<u64> {
        self.find(hash).map(|(_, entry)| entry.stored)
    }

    pub fn get(&self, hash: &Hash) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.get_into(hash, &mut data)?;
        Ok(data)
    }

    /// Reads content into `data`, which can be used again for the next one.
    /// Content is checked against its name every time, so damage on the disk
    /// is reported and never written into the workspace.
    pub fn get_into(&self, hash: &Hash, data: &mut Vec<u8>) -> Result<()> {
        if let Some((i, entry)) = self.find(hash) {
            let pack = &self.packs[i];
            return read_content(&pack.file, entry, data).with_context(|| {
                format!("Stored content {} in {} is damaged", short(hash), pack.path)
            });
        }
        // Put by this command and not in a finished pack yet.
        let mut writer = self.writer();
        let open = writer.pack.as_mut();
        let Some((pack, entry)) = open.and_then(|pack| {
            let entry = *pack.known.get(hash)?;
            Some((pack, entry))
        }) else {
            bail!("Stored content {} is missing", short(hash));
        };
        pack.write_out()?;
        read_content(&pack.file, &entry, data)
            .with_context(|| format!("Stored content {} in {} is damaged", short(hash), pack.path))
    }

    /// The packed form of a content, without checking it.
    pub fn get_stored(&self, hash: &Hash) -> Result<Stored> {
        let Some((i, entry)) = self.find(hash) else {
            bail!("Stored content {} is missing", short(hash));
        };
        let mut bytes = vec![0; entry.stored as usize];
        read_exactly_at(&self.packs[i].file, &mut bytes, entry.offset)
            .with_context(|| format!("{} could not be read", self.packs[i].path))?;
        Ok(Stored {
            deflated: entry.codec == DEFLATE,
            bytes,
        })
    }

    /// Stores content of files. Safe to call from several threads. Errors are
    /// kept and reported by finish and check.
    pub fn put(&self, data: &[u8]) -> Hash {
        let hash = sha256(data);
        if self.has(&hash) {
            return hash;
        }
        CODEC.with_borrow_mut(|codec| {
            let packed = if codec.worth_packing(data) {
                codec.pack(data).filter(|packed| packed.len() < data.len())
            } else {
                None
            };
            match packed {
                Some(packed) => self.write(hash, packed, data.len(), DEFLATE),
                None => self.write(hash, data, data.len(), RAW),
            }
            codec.shrink();
        });
        hash
    }

    /// Stores a folder listing. Listings are mostly hashes, which do not get
    /// smaller.
    pub fn put_listing(&self, data: &[u8]) -> Hash {
        let hash = sha256(data);
        if !self.has(&hash) {
            self.write(hash, data, data.len(), RAW);
        }
        hash
    }

    fn write(&self, hash: Hash, stored: &[u8], raw: usize, codec: u8) {
        let mut writer = self.writer();
        if writer.err.is_some() {
            return;
        }
        let result = match &mut writer.pack {
            Some(pack) if pack.known.contains_key(&hash) => return,
            Some(pack) => pack.add(hash, stored, raw as u64, codec),
            empty => OpenPack::create(fs::temporary_name(&self.tmp_dir))
                .and_then(|pack| empty.insert(pack).add(hash, stored, raw as u64, codec)),
        };
        if let Err(err) = result {
            writer.err = Some(format!("Cannot save the snapshot data: {err:#}"));
        }
    }

    /// Whether everything put so far could be written.
    pub fn check(&self) -> Result<()> {
        match &self.writer().err {
            Some(err) => Err(anyhow!(err.clone())),
            None => Ok(()),
        }
    }

    /// Forgets what was put since the last finish.
    pub fn discard(&mut self) {
        let writer = std::mem::take(&mut *self.writer());
        if let Some(pack) = writer.pack {
            drop(pack.file);
            let _ = fs::remove(&pack.path);
        }
    }

    /// Makes everything put so far permanent. Nothing may refer to a content
    /// before this has returned.
    pub fn finish(&mut self) -> Result<()> {
        if let Err(err) = self.check() {
            self.discard();
            return Err(err);
        }
        let Some(pack) = std::mem::take(&mut *self.writer()).pack else {
            return Ok(());
        };
        let tmp = pack.path.clone();
        let finished = self.finish_pack(pack);
        if finished.is_err() {
            let _ = fs::remove(&tmp);
        }
        finished.context("Cannot save the snapshot data")
    }

    fn finish_pack(&mut self, pack: OpenPack) -> Result<()> {
        let tmp = pack.path.clone();
        pack.close()?;
        crash_point();
        let used = self.packs.iter().map(|pack| pack.number);
        let damaged = self.damaged.iter();
        let damaged = damaged.filter_map(|path| pack_number(base_name(path)));
        let number = used.chain(damaged).max().unwrap_or(0) + 1;
        let path = format!("{}/{number:08}.pack", self.dir);
        fs::rename(&tmp, &path, Sync::Full)?;
        crash_point();
        fs::sync_dir(&self.dir)?;
        let pack = Pack::load(number, path.clone())
            .with_context(|| format!("{path} could not be read back"))?;
        self.packs.push(pack);
        Ok(())
    }

    /// Frees content that is not in live, when that is worth the work.
    pub fn keep_only(&mut self, live: &HashSet<Hash>) -> Result<()> {
        let mut live_bytes = vec![0; self.packs.len()];
        for hash in live {
            let Some((i, entry)) = self.find(hash) else {
                bail!(
                    "Stored content {} is missing, so nothing was removed",
                    short(hash)
                );
            };
            live_bytes[i] += entry.stored + ENTRY_BYTES;
        }
        let many = self.has_many_small();
        let packs = self.packs.iter().zip(&live_bytes);
        let rewrite = packs
            .map(|(pack, live)| live * 2 < pack.size || (many && pack.is_small()))
            .collect();
        self.rewrite(rewrite, |hash| live.contains(hash))
    }

    /// Puts small packs together when there are many. Every save makes one, and
    /// every command opens and searches them all.
    pub fn merge_small(&mut self) -> Result<()> {
        if !self.has_many_small() {
            return Ok(());
        }
        self.rewrite(self.packs.iter().map(Pack::is_small).collect(), |_| true)
    }

    fn has_many_small(&self) -> bool {
        const MANY: usize = 50;
        self.packs.iter().filter(|pack| pack.is_small()).count() > MANY
    }

    /// Moves what is needed of the marked packs into a new one. That is complete
    /// before the old ones go, so stopping at any point loses nothing.
    fn rewrite(&mut self, marked: Vec<bool>, is_needed: impl Fn(&Hash) -> bool) -> Result<()> {
        if !marked.contains(&true) {
            return Ok(());
        }
        let mut stored = Vec::new();
        for (i, pack) in self.packs.iter().enumerate().filter(|(i, _)| marked[*i]) {
            for entry in pack.entries.iter().filter(|entry| is_needed(&entry.hash)) {
                // A newer pack can have it as well.
                if self.find(&entry.hash).is_none_or(|(newest, _)| newest != i) {
                    continue;
                }
                stored.resize(entry.stored as usize, 0);
                read_exactly_at(&pack.file, &mut stored, entry.offset).with_context(|| {
                    format!("{} could not be read, so nothing was removed", pack.path)
                })?;
                self.write(entry.hash, &stored, entry.raw as usize, entry.codec);
            }
        }
        self.finish()?;
        // The new pack is last and has no place in marked.
        let mut marked = marked.into_iter();
        let old = self
            .packs
            .extract_if(.., |_| marked.next().unwrap_or(false));
        // Windows only removes files that are closed.
        let paths: Vec<String> = old.map(|pack| pack.path).collect();
        for path in paths {
            crash_point();
            let _ = fs::remove(&path);
        }
        let _ = fs::sync_dir(&self.dir);
        Ok(())
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        self.discard();
    }
}

fn pack_number(name: &str) -> Option<u64> {
    name.strip_suffix(".pack")?.parse().ok()
}

fn read_content(file: &File, entry: &PackEntry, data: &mut Vec<u8>) -> Result<()> {
    let (stored, raw) = (entry.stored as usize, entry.raw as usize);
    if entry.codec == RAW {
        data.resize(stored, 0);
        read_exactly_at(file, data, entry.offset)?;
    } else {
        // Deflate cannot make anything smaller than this, and a table that
        // says so must not make the program ask for all memory.
        const MOST: usize = 1032;
        if raw / MOST > stored {
            bail!("its size is wrong");
        }
        CODEC.with_borrow_mut(|codec| {
            if codec.packed.len() < stored {
                codec.packed.resize(stored, 0);
            }
            data.resize(raw, 0);
            let packed = &mut codec.packed[..stored];
            read_exactly_at(file, packed, entry.offset)?;
            let n = codec.decompressor.deflate_decompress(packed, data)?;
            data.truncate(n);
            codec.shrink();
            anyhow::Ok(())
        })?;
    }
    if data.len() != raw || sha256(data) != entry.hash {
        bail!("its content is not what it was");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hash_in_a_pack_is_found() {
        let dir = std::env::temp_dir().join(fs::temporary_name("codelapse"));
        for count in [0, 1, 2, 3, 1000] {
            std::fs::create_dir_all(dir.join("tmp")).unwrap();
            std::fs::create_dir_all(dir.join("packs")).unwrap();
            let mut objects = Objects::new(dir.to_str().unwrap());
            let text = |i: usize| format!("content {i}").into_bytes();
            let hashes: Vec<_> = (0..count).map(|i| objects.put(&text(i))).collect();
            objects.finish().unwrap();
            for (i, hash) in hashes.iter().enumerate() {
                assert_eq!(objects.get(hash).unwrap(), text(i));
            }
            for i in count..count + 1000 {
                assert!(!objects.is_stored(&sha256(&text(i))));
            }
            for hash in [NO_HASH, [255; 32]] {
                assert!(!objects.is_stored(&hash));
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn hashes_survive_being_written_as_text() {
        let hash = sha256(b"text");
        assert_eq!(hash_from_hex(&hex(&hash)), Some(hash));
        for bad in ["", "0", &"g".repeat(64), &"é".repeat(32)] {
            assert_eq!(hash_from_hex(bad), None);
        }
    }
}
