//! The state of every file at the last full save, folder by folder. The file is
//! one block laid out so that it can be used as it is, without building
//! anything from it first:
//!
//! ```text
//! Head, folders, items, names
//! ```

use super::scan::{Folder, Item};
use super::{Hash, Kind, NO_HASH, Store};
use crate::fs::{self, Mode, Prepared, Stat, Sync};
use bytemuck::{Pod, Zeroable};
use std::collections::VecDeque;
use xxhash_rust::xxh3::xxh3_64;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SavedFolder {
    first: u32,
    count: u32,
    pub hash: Hash,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SavedItem {
    pub hash: Hash,
    size: i64,
    mtime: i64,
    ctime: i64,
    inode: u64,
    name_start: u32,
    name_bytes: u16,
    kind: u8,
    /// Other files may have changed again without a trace.
    trusted: u8,
    folder: u32,
    mode: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Head {
    magic: [u8; 8],
    check: u64,
    folders: u64,
    items: u64,
    name_bytes: u64,
}

const HEAD: usize = size_of::<Head>();
const MAGIC: [u8; 8] = *b"CLMANIF1";
const NO_FOLDER: u32 = u32::MAX;

/// A file changed this recently may change again without its time moving, on
/// drives that store coarse times, so it is read again next time.
const SETTLE_TIME: i64 = 2_000_000_000;

#[derive(Default)]
pub struct Manifest {
    data: Vec<u8>,
    folders: usize,
    items: usize,
}

impl Manifest {
    pub fn load(store: &Store) -> Manifest {
        fs::read(&store.path("manifest"))
            .ok()
            .and_then(Manifest::check)
            .unwrap_or_default()
    }

    fn check(data: Vec<u8>) -> Option<Manifest> {
        let (head, body) = data.split_at_checked(HEAD)?;
        let head: Head = bytemuck::pod_read_unaligned(head);
        if head.magic != MAGIC || head.check != xxh3_64(body) {
            return None;
        }
        // The checksum rules out damage. These rule out a file written on
        // purpose to point outside of it.
        let folder_bytes = head.folders.checked_mul(size_of::<SavedFolder>() as u64)?;
        let item_bytes = head.items.checked_mul(size_of::<SavedItem>() as u64)?;
        let total = folder_bytes
            .checked_add(item_bytes)?
            .checked_add(head.name_bytes)?;
        if total != body.len() as u64 {
            return None;
        }
        let manifest = Manifest {
            folders: folder_bytes as usize,
            items: item_bytes as usize,
            data,
        };
        // Also false if the memory is not aligned, which costs only time.
        let folders: &[SavedFolder] =
            bytemuck::try_cast_slice(&manifest.data[HEAD..][..manifest.folders]).ok()?;
        let items: &[SavedItem] =
            bytemuck::try_cast_slice(&manifest.data[HEAD + manifest.folders..][..manifest.items])
                .ok()?;
        let good = folders
            .iter()
            .all(|f| u64::from(f.first) + u64::from(f.count) <= head.items)
            && items.iter().all(|i| {
                u64::from(i.name_start) + u64::from(i.name_bytes) <= head.name_bytes
                    && (i.folder == NO_FOLDER || u64::from(i.folder) < head.folders)
            });
        good.then_some(manifest)
    }

    fn folders(&self) -> &[SavedFolder] {
        match self.data.get(HEAD..HEAD + self.folders) {
            Some(bytes) => bytemuck::cast_slice(bytes),
            None => &[],
        }
    }

    pub fn root(&self) -> Option<&SavedFolder> {
        self.folders().first()
    }

    pub fn items(&self, folder: Option<&SavedFolder>) -> &[SavedItem] {
        let Some(folder) = folder else { return &[] };
        let all: &[SavedItem] =
            bytemuck::cast_slice(&self.data[HEAD + self.folders..][..self.items]);
        &all[folder.first as usize..][..folder.count as usize]
    }

    pub fn name(&self, item: &SavedItem) -> &[u8] {
        &self.data[HEAD + self.folders + self.items..][item.name_start as usize..]
            [..item.name_bytes as usize]
    }

    pub fn folder(&self, item: &SavedItem) -> Option<&SavedFolder> {
        (item.kind == Kind::Dir as u8 && item.folder != NO_FOLDER)
            .then(|| &self.folders()[item.folder as usize])
    }

    /// Writes a new one, which counts once it is put in place. Losing the manifest only
    /// costs time, so a failure is not reported.
    pub fn prepare(
        path: &str,
        tmp_dir: &str,
        root: &Folder,
        settled_before: i64,
        file_count: usize,
    ) -> Option<Prepared> {
        let mut folders = Vec::new();
        let mut items = Vec::with_capacity(file_count + 64);
        let mut names = Vec::with_capacity(file_count * 16);
        let mut queue = VecDeque::from([root]);
        let mut numbered = 1;
        while let Some(folder) = queue.pop_front() {
            let first = items.len() as u32;
            for item in folder.items.iter().filter(|item| !item.gone) {
                let mut number = NO_FOLDER;
                if let Some(child) = &item.child {
                    debug_assert!(child.hash != NO_HASH);
                    number = numbered;
                    numbered += 1;
                    queue.push_back(child);
                }
                items.push(saved(item, names.len() as u32, number, settled_before));
                names.extend_from_slice(item.name.as_bytes());
            }
            let count = items.len() as u32 - first;
            folders.push(SavedFolder {
                first,
                count,
                hash: folder.hash,
            });
        }
        if items.len() >= u32::MAX as usize || names.len() >= u32::MAX as usize {
            return None;
        }
        let mut data = Vec::with_capacity(
            HEAD + size_of_val(&folders[..]) + size_of_val(&items[..]) + names.len(),
        );
        data.resize(HEAD, 0);
        data.extend_from_slice(bytemuck::cast_slice(&folders));
        data.extend_from_slice(bytemuck::cast_slice(&items));
        data.extend_from_slice(&names);
        let head = Head {
            magic: MAGIC,
            check: xxh3_64(&data[HEAD..]),
            folders: folders.len() as u64,
            items: items.len() as u64,
            name_bytes: names.len() as u64,
        };
        data[..HEAD].copy_from_slice(bytemuck::bytes_of(&head));
        Prepared::write(path, &data, tmp_dir, Mode::File, Sync::None).ok()
    }
}

/// Whether the file was last changed long enough before then.
pub fn is_older(stat: &Stat, then: i64) -> bool {
    is_before(stat, settled_before(then))
}

/// A file last changed before this can be told from one that changes after now.
pub fn settled_before(now: i64) -> i64 {
    now - SETTLE_TIME
}

pub fn is_before(stat: &Stat, then: i64) -> bool {
    stat.mtime.max(stat.ctime) < then
}

fn saved(item: &Item, name_start: u32, folder: u32, settled_before: i64) -> SavedItem {
    let Stat {
        size,
        mtime,
        ctime,
        inode,
        mode,
        ..
    } = item.stat;
    SavedItem {
        hash: item.hash,
        size,
        mtime,
        ctime,
        inode,
        name_start,
        name_bytes: item.name.len() as u16,
        kind: item.kind as u8,
        // If it is known, it was trusted before and is still the same.
        trusted: (item.known && !item.kept || item.settled && is_before(&item.stat, settled_before))
            as u8,
        folder,
        mode,
    }
}

impl SavedItem {
    pub fn matches(&self, kind: Kind, stat: &Stat) -> bool {
        self.trusted != 0
            && self.kind == kind as u8
            && self.size == stat.size
            && self.mtime == stat.mtime
            && self.ctime == stat.ctime
            && self.inode == stat.inode
    }
}
