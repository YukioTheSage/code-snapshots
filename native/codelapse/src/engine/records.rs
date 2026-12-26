//! All snapshot records in one file, so that a command does not have to open a
//! thousand small ones. The small ones are what counts: one that was changed
//! since is read again, and without this file they all are.
//!
//! ```text
//! magic, checksum of the rest, number of parts, length of each part, parts
//! ```
//!
//! Each part is JSON with some of the records, in the order of their IDs. There are
//! several so that several threads can read them.

use super::Snapshot;
use super::Store;
use super::manifest::is_older;
use crate::fs::{self, Mode, Stat, Sync};
use compact_str::CompactString;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::iter::Peekable;
use std::vec::IntoIter;
use xxhash_rust::xxh3::xxh3_64;

/// Changes when Snapshot does.
const MAGIC: &[u8; 8] = b"CLRECRD3";
/// So many records may be missing before the file is written again.
const MISSING_ALLOWED: usize = 16;
/// Starting a thread takes about as long as reading 30 records.
const IN_PART: usize = 250;
const MOST_PARTS: usize = 8;

type Record = (Stamp, Snapshot);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
struct Stamp(i64, i64, i64, u64);

impl From<&Stat> for Stamp {
    fn from(stat: &Stat) -> Stamp {
        Stamp(stat.size, stat.mtime, stat.ctime, stat.inode)
    }
}

/// What the file held, in the order of the IDs.
pub struct Known(Peekable<IntoIter<Record>>);

impl Known {
    /// Nothing if there is no such file, or if it is damaged.
    pub fn load(path: &str) -> Known {
        let data = fs::read(path).ok();
        let records = data.and_then(|data| read(&data)).unwrap_or_default();
        Known(records.into_iter().peekable())
    }

    /// The record, if its file is still as it was. They must be asked for in the order
    /// of their IDs.
    pub fn take(&mut self, id: &str, stat: &Stat) -> Option<Snapshot> {
        while self.0.next_if(|(_, other)| &other.id[..] < id).is_some() {}
        let (stamp, snapshot) = self.0.next_if(|(_, other)| other.id == id)?;
        (stamp == Stamp::from(stat)).then_some(snapshot)
    }
}

fn read(data: &[u8]) -> Option<Vec<Record>> {
    let body = data.strip_prefix(MAGIC)?;
    let (check, body) = body.split_first_chunk()?;
    if u64::from_le_bytes(*check) != xxh3_64(body) {
        return None;
    }
    let (count, mut rest) = body.split_first_chunk()?;
    let count = u32::from_le_bytes(*count) as usize;
    if count > MOST_PARTS {
        return None;
    }
    let mut lengths = Vec::new();
    for _ in 0..count {
        let (length, after) = rest.split_first_chunk()?;
        lengths.push(u32::from_le_bytes(*length) as usize);
        rest = after;
    }
    let mut parts = Vec::new();
    for length in lengths {
        let (part, after) = rest.split_at_checked(length)?;
        parts.push(part);
        rest = after;
    }
    let parse = |part: &[u8]| serde_json::from_slice::<Vec<Record>>(part).ok();
    let (first, others) = parts.split_first()?;
    std::thread::scope(|scope| {
        let others: Vec<_> = others
            .iter()
            .map(|part| scope.spawn(move || parse(part)))
            .collect();
        let mut records = parse(first)?;
        for other in others {
            records.append(&mut other.join().ok()??);
        }
        Some(records)
    })
}

/// Writes the file again if too much had to be read without it. read holds the
/// records that were not in it. Losing the file only costs time, so a failure is
/// not reported.
pub fn save_if_useful(
    store: &Store,
    stats: &[(CompactString, Stat)],
    read: &[CompactString],
    now: i64,
) {
    if read.len() <= MISSING_ALLOWED {
        return;
    }
    // The others may change again without a trace.
    let settled: HashMap<&str, &Stat> = stats
        .iter()
        .filter(|(_, stat)| is_older(stat, now))
        .map(|(id, stat)| (&id[..], stat))
        .collect();
    let missing = read.iter().filter(|id| settled.contains_key(&id[..]));
    if missing.count() <= MISSING_ALLOWED {
        return;
    }
    let snapshots = store.snapshots().iter();
    let mut all: Vec<(Stamp, &Snapshot)> = snapshots
        .filter_map(|snapshot| Some((Stamp::from(*settled.get(&snapshot.id[..])?), snapshot)))
        .collect();
    all.sort_unstable_by(|a, b| a.1.id.cmp(&b.1.id));
    let in_part = IN_PART.max(all.len().div_ceil(MOST_PARTS));
    let parts: Result<Vec<_>, _> = all.chunks(in_part).map(serde_json::to_vec).collect();
    let Ok(parts) = parts else { return };
    let mut body = (parts.len() as u32).to_le_bytes().to_vec();
    for part in &parts {
        body.extend((part.len() as u32).to_le_bytes());
    }
    body.extend(parts.concat());
    let data = [MAGIC, &xxh3_64(&body).to_le_bytes()[..], &body].concat();
    let tmp = fs::temporary_name(&store.tmp_dir());
    let written = fs::write(&tmp, &data, Mode::File, Sync::None)
        .and_then(|()| fs::rename(&tmp, &store.path("records"), Sync::None));
    if written.is_err() {
        let _ = fs::remove(&tmp);
    }
}
