//! Writes a snapshot as a zip file. The store packs content in the same way
//! zip does, so what is packed already is copied as it is.

use super::objects::Stored;
use super::{Kind, Snapshot, Store, TreeEntry};
use crate::fs::{self, Sync};
use crate::path::parent;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Timelike};
use std::fs::File;
use std::io::{BufWriter, Write};

/// Larger files and more of them need another format, which not every program
/// can read.
const MOST_BYTES: u64 = 0xffff_ffff;
const MOST_FILES: usize = 0xffff;

/// Returns the size of the file.
pub fn write_zip(store: &Store, snapshot: &Snapshot, full: &str) -> Result<u64> {
    let folder = parent(full);
    fs::make_dirs(folder).with_context(|| format!("Cannot create {folder}"))?;
    let tmp = fs::temporary_name(folder);
    let file = File::create_new(&tmp)
        .map_err(fs::Error::from)
        .with_context(|| format!("Cannot write to {folder}"))?;
    let written = Zip::new(file, snapshot.timestamp)
        .write(store, snapshot)
        .and_then(|size| {
            fs::rename(&tmp, full, Sync::Full).with_context(|| format!("Cannot write {full}"))?;
            Ok(size)
        });
    if written.is_err() {
        let _ = fs::remove(&tmp);
    }
    written
}

struct Zip {
    out: BufWriter<File>,
    size: u64,
    /// The list at the end of the file.
    list: Vec<u8>,
    /// The time every file gets, as DOS wrote it.
    time: u16,
    date: u16,
}

impl Zip {
    fn new(file: File, timestamp: i64) -> Zip {
        let moment = DateTime::from_timestamp_millis(timestamp).unwrap_or_default();
        let year = moment.year().clamp(1980, 2107) - 1980;
        Zip {
            out: BufWriter::with_capacity(1 << 20, file),
            size: 0,
            list: Vec::new(),
            time: (moment.hour() << 11 | moment.minute() << 5 | (moment.second() / 2)) as u16,
            date: (year as u32) as u16 * 512 + (moment.month() * 32 + moment.day()) as u16,
        }
    }

    fn put(&mut self, data: &[u8]) -> Result<()> {
        self.out
            .write_all(data)
            .map_err(fs::Error::from)
            .context("Cannot write the zip file")?;
        self.size += data.len() as u64;
        Ok(())
    }

    fn write(mut self, store: &Store, snapshot: &Snapshot) -> Result<u64> {
        let files = store.flatten(&snapshot.root)?;
        let count = files.len();
        if count >= MOST_FILES {
            bail!(TOO_LARGE);
        }
        for (path, entry) in &files {
            let data = store.objects.get(&entry.hash)?;
            let stored = store.objects.get_stored(&entry.hash)?;
            self.add(path, entry, &data, &stored)?;
        }
        let start = self.size;
        let list = std::mem::take(&mut self.list);
        self.put(&list)?;
        let count = (count as u16).to_le_bytes();
        self.put(b"PK\x05\x06\0\0\0\0")?;
        self.put(&count)?;
        self.put(&count)?;
        self.put(&(list.len() as u32).to_le_bytes())?;
        self.put(&(start as u32).to_le_bytes())?;
        self.put(&[0, 0])?;
        self.out
            .flush()
            .map_err(fs::Error::from)
            .context("Cannot write the zip file")?;
        Ok(self.size)
    }

    fn add(&mut self, path: &str, entry: &TreeEntry, data: &[u8], stored: &Stored) -> Result<()> {
        let list_bytes = (self.list.len() + 1024 + path.len()) as u64;
        let bytes = self.size + stored.bytes.len() as u64 + list_bytes;
        if data.len() as u64 >= MOST_BYTES || bytes >= MOST_BYTES || path.len() > 0xffff {
            bail!(TOO_LARGE);
        }
        let mut about = Vec::with_capacity(26);
        for value in [
            20,      // The version of the format it needs.
            1 << 11, // The name is UTF-8.
            if stored.deflated { 8 } else { 0 },
            self.time,
            self.date,
        ] {
            about.extend_from_slice(&u16::to_le_bytes(value));
        }
        for value in [
            crc32fast::hash(data),
            stored.bytes.len() as u32,
            data.len() as u32,
        ] {
            about.extend_from_slice(&value.to_le_bytes());
        }
        about.extend_from_slice(&(path.len() as u16).to_le_bytes());
        about.extend_from_slice(&[0, 0]);

        let mode: u32 = match entry.kind {
            Kind::Exec => 0o100755,
            Kind::Link => 0o120777,
            _ => 0o100644,
        };
        self.list.extend_from_slice(b"PK\x01\x02\x14\x03"); // Made on Unix.
        self.list.extend_from_slice(&about);
        self.list.extend_from_slice(&[0; 6]);
        self.list.extend_from_slice(&(mode << 16).to_le_bytes());
        self.list
            .extend_from_slice(&(self.size as u32).to_le_bytes());
        self.list.extend_from_slice(path.as_bytes());

        self.put(b"PK\x03\x04")?;
        self.put(&about)?;
        self.put(path.as_bytes())?;
        self.put(&stored.bytes)
    }
}

const TOO_LARGE: &str = "This snapshot is too large for a zip file. Use --format json.";
