//! All snapshot records in one file, so that a command does not have to open a
//! thousand small ones. The small ones are what counts: one that was changed
//! since is read again, and without this file they all are.

use super::manifest::is_older;
use super::{Snapshot, Store};
use crate::fs::{self, Mode, Stat, Sync};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use xxhash_rust::xxh3::xxh3_64;

/// Changes when Snapshot does.
const MAGIC: &[u8; 8] = b"CLRECRD1";
/// So many records may be missing before the file is written again.
const MISSING_ALLOWED: usize = 16;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
struct Stamp(i64, i64, i64, u64);

impl From<&Stat> for Stamp {
    fn from(stat: &Stat) -> Stamp {
        Stamp(stat.size, stat.mtime, stat.ctime, stat.inode)
    }
}

/// What the file held.
#[derive(Default)]
pub struct Known(HashMap<String, (Stamp, Snapshot)>);

impl Known {
    pub fn load(store: &Store) -> Known {
        let read = |data: Vec<u8>| {
            let body = data.strip_prefix(MAGIC)?;
            let (check, body) = body.split_first_chunk()?;
            if u64::from_le_bytes(*check) != xxh3_64(body) {
                return None;
            }
            let all: Vec<(Stamp, Snapshot)> = serde_json::from_slice(body).ok()?;
            let by_id = |entry: (Stamp, Snapshot)| (entry.1.id.clone(), entry);
            Some(Known(all.into_iter().map(by_id).collect()))
        };
        let data = fs::read(&store.path("records")).ok();
        data.and_then(read).unwrap_or_default()
    }

    /// The record, if its file is still as it was.
    pub fn take(&mut self, id: &str, stat: &Stat) -> Option<Snapshot> {
        let (stamp, snapshot) = self.0.remove(id)?;
        (stamp == Stamp::from(stat)).then_some(snapshot)
    }
}

/// Writes the file again if too much had to be read without it. read holds the
/// records that were not in it. Losing the file only costs time, so a failure is
/// not reported.
pub fn save_if_useful(store: &Store, stats: &HashMap<String, Stat>, read: &[String], now: i64) {
    // The others may change again without a trace.
    let is_settled = |id: &String| stats.get(id).is_some_and(|stat| is_older(stat, now));
    if read.iter().filter(|id| is_settled(id)).count() <= MISSING_ALLOWED {
        return;
    }
    let settled = store.snapshots().iter().filter(|s| is_settled(&s.id));
    let all: Vec<(Stamp, &Snapshot)> = settled.map(|s| (Stamp::from(&stats[&s.id]), s)).collect();
    let Ok(body) = serde_json::to_vec(&all) else {
        return;
    };
    let data = [MAGIC, &xxh3_64(&body).to_le_bytes()[..], &body].concat();
    let tmp = fs::temporary_name(&store.tmp_dir());
    let written = fs::write(&tmp, &data, Mode::File, Sync::None)
        .and_then(|()| fs::rename(&tmp, &store.path("records"), Sync::None));
    if written.is_err() {
        let _ = fs::remove(&tmp);
    }
}
