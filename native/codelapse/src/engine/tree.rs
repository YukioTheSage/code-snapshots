//! Folder listings: the names, kinds and hashes of what is in a folder. They
//! are stored like any other content, so two equal folders have the same hash.

use super::Snapshot;
use super::objects::{Hash, NO_HASH};
use super::restore::FileState;
use super::store::Store;
use crate::path::{is_git_name, is_valid_name, join};
use crate::util::{hex, start_threads};
use anyhow::{Context, Result};
use compact_str::CompactString;
use hashbrown::{HashMap, HashSet};
use rayon::prelude::*;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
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
            0 => Kind::None,
            1 => Kind::File,
            2 => Kind::Exec,
            3 => Kind::Link,
            4 => Kind::Dir,
            _ => return None,
        })
    }

    /// A file that is not a link.
    pub fn is_regular(self) -> bool {
        matches!(self, Kind::File | Kind::Exec)
    }

    /// Whether two files are of the same kind. In an old snapshot a program
    /// looks like any other file.
    pub fn same(self, other: Kind, imported: bool) -> bool {
        self == other || (imported && self.is_regular() && other.is_regular())
    }
}

impl Serialize for Kind {
    fn serialize<S: Serializer>(&self, out: S) -> std::result::Result<S::Ok, S::Error> {
        out.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(from: D) -> std::result::Result<Kind, D::Error> {
        Kind::from_u8(u8::deserialize(from)?)
            .ok_or_else(|| serde::de::Error::custom("unknown kind of file"))
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct TreeEntry {
    pub name: CompactString,
    pub kind: Kind,
    pub hash: Hash,
    pub size: i64,
}

/// All files under a folder by path, in order.
pub type FileMap = BTreeMap<String, TreeEntry>;

pub fn encode(entries: &[TreeEntry]) -> Vec<u8> {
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

/// Names are checked again here, so a tampered store cannot make a restore
/// write outside the workspace.
fn decode(mut data: &[u8]) -> Option<Vec<TreeEntry>> {
    const HEAD: usize = 1 + 2 + 8 + 32;
    let mut list: Vec<TreeEntry> = Vec::with_capacity(data.len() / 60 + 1);
    while !data.is_empty() {
        let (head, rest) = data.split_first_chunk::<HEAD>()?;
        let length = usize::from(u16::from_le_bytes([head[1], head[2]]));
        let (name, rest) = rest.split_at_checked(length)?;
        let name = std::str::from_utf8(name).ok()?;
        data = rest;
        let kind = Kind::from_u8(head[0]).filter(|kind| *kind != Kind::None)?;
        let in_order = list.last().is_none_or(|last| last.name.as_str() < name);
        if !is_valid_name(name) || is_git_name(name) || !in_order {
            return None;
        }
        list.push(TreeEntry {
            name: name.into(),
            kind,
            size: i64::from_le_bytes(head[3..11].try_into().ok()?),
            hash: head[11..].try_into().ok()?,
        });
    }
    Some(list)
}

fn position(entries: &[TreeEntry], name: &str) -> Option<usize> {
    let found = entries.binary_search_by(|entry| entry.name.as_str().cmp(name));
    found.ok()
}

/// Goes down from the root to what is at path. look finds a name in a folder.
fn find_with(
    root: &Hash,
    path: &str,
    mut look: impl FnMut(&Hash, &str) -> Option<TreeEntry>,
) -> Option<TreeEntry> {
    let mut found = TreeEntry {
        name: CompactString::default(),
        kind: Kind::Dir,
        hash: *root,
        size: 0,
    };
    for part in path.split('/') {
        if found.kind != Kind::Dir {
            return None;
        }
        found = look(&found.hash, part)?;
    }
    Some(found)
}

/// Finds files in many listings that are much alike, and reads each folder only once.
pub struct Finder<'a> {
    store: &'a Store,
    /// Nothing for a folder that cannot be read.
    seen: RefCell<HashMap<Hash, Option<Vec<TreeEntry>>>>,
    /// How many entries these have together.
    size: Cell<usize>,
}

impl<'a> Finder<'a> {
    pub fn new(store: &'a Store) -> Finder<'a> {
        Finder {
            store,
            seen: RefCell::default(),
            size: Cell::new(0),
        }
    }

    pub fn find_file(&self, root: &Hash, path: &str) -> Option<TreeEntry> {
        /// About 20 MB.
        const MOST: usize = 200_000;
        let mut seen = self.seen.borrow_mut();
        let found = find_with(root, path, |folder, name| {
            if self.size.get() > MOST {
                seen.clear();
                self.size.set(0);
            }
            let entries = seen.entry(*folder).or_insert_with(|| {
                let entries = self.store.read_tree(folder).ok()?;
                self.size.set(self.size.get() + entries.len());
                Some(entries)
            });
            let entries = entries.as_ref()?;
            Some(entries[position(entries, name)?].clone())
        });
        found.filter(|entry| entry.kind != Kind::Dir)
    }
}

impl Store {
    pub fn read_tree(&self, hash: &Hash) -> Result<Vec<TreeEntry>> {
        decode(&self.objects.get(hash)?)
            .with_context(|| format!("Stored folder {} is damaged", hex(&hash[..6])))
    }

    /// The file or folder at path, or nothing if there is none or the way to
    /// it cannot be read.
    pub fn find_entry(&self, root: &Hash, path: &str) -> Option<TreeEntry> {
        find_with(root, path, |folder, name| {
            let mut entries = self.read_tree(folder).ok()?;
            let at = position(&entries, name)?;
            Some(entries.swap_remove(at))
        })
    }

    /// Like find_entry, for files only.
    pub fn find_file(&self, root: &Hash, path: &str) -> Option<TreeEntry> {
        self.find_entry(root, path)
            .filter(|entry| entry.kind != Kind::Dir)
    }

    pub fn flatten(&self, root: &Hash) -> Result<FileMap> {
        let mut files = FileMap::new();
        self.each_file(root, "", &mut |path, entry| {
            files.insert(path, entry);
        })?;
        Ok(files)
    }

    /// Calls each(path, entry) for every file under a folder.
    pub fn each_file(
        &self,
        root: &Hash,
        base: &str,
        each: &mut impl FnMut(String, TreeEntry),
    ) -> Result<()> {
        for entry in self.read_tree(root)? {
            let path = join(base, &entry.name);
            if entry.kind == Kind::Dir {
                self.each_file(&entry.hash, &path, each)?;
            } else {
                each(path, entry);
            }
        }
        Ok(())
    }

    /// Everything that some snapshot uses.
    pub fn reachable(&self) -> Result<HashSet<Hash>> {
        self.reachable_without(|_| false)
    }

    /// Whether each of these files is in some snapshot, at the same path and of the same
    /// kind.
    pub fn has_all_in_place<'a>(
        &self,
        mut files: impl Iterator<Item = (&'a str, &'a FileState)>,
    ) -> bool {
        let finder = Finder::new(self);
        // Mostly the last snapshot has them all.
        let snapshots = self.snapshots().iter().rev();
        let mut seen = HashSet::new();
        let roots: Vec<Hash> = snapshots
            .map(|snapshot| snapshot.root)
            .filter(|root| seen.insert(*root))
            .collect();
        files.all(|(path, file)| {
            let found = |root| finder.find_file(root, path);
            let is_it = |found: TreeEntry| found.hash == file.hash && found.kind == file.kind;
            roots.iter().any(|root| found(root).is_some_and(is_it))
        })
    }

    /// Stores a listing with these files alone.
    pub fn put_files(&self, files: &FileMap) -> Hash {
        fn put(store: &Store, files: &[(&str, &TreeEntry)]) -> Hash {
            let mut folders: BTreeMap<&str, Vec<(&str, &TreeEntry)>> = BTreeMap::new();
            let mut entries = Vec::new();
            for (path, entry) in files {
                match path.split_once('/') {
                    Some((folder, rest)) => folders.entry(folder).or_default().push((rest, entry)),
                    None => entries.push(TreeEntry {
                        name: (*path).into(),
                        ..(*entry).clone()
                    }),
                }
            }
            entries.extend(folders.iter().map(|(name, files)| TreeEntry {
                name: (*name).into(),
                kind: Kind::Dir,
                hash: put(store, files),
                size: 0,
            }));
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            store.objects.put_listing(&encode(&entries))
        }
        let files: Vec<_> = files.iter().map(|(path, file)| (&path[..], file)).collect();
        put(self, &files)
    }

    pub fn reachable_without(&self, is_gone: impl Fn(&Snapshot) -> bool) -> Result<HashSet<Hash>> {
        let snapshots = || {
            self.snapshots()
                .iter()
                .filter(|snapshot| !is_gone(snapshot))
        };
        let mut others = super::copies::needed(self)?;
        others.extend(&self.also_needed);
        let roots = snapshots().flat_map(Snapshot::roots).chain(others);
        let (mut live, files) = self.all_under(roots, Err)?;
        live.extend(files);
        live.extend(snapshots().filter_map(Snapshot::rules));
        Ok(live)
    }

    /// The hashes of all folders and of all files under some folders. What many
    /// of them share is read once. damaged decides whether to go on without a
    /// folder.
    pub fn all_under(
        &self,
        roots: impl Iterator<Item = Hash>,
        mut damaged: impl FnMut(anyhow::Error) -> Result<()>,
    ) -> Result<(HashSet<Hash>, HashSet<Hash>)> {
        let mut folders = HashSet::new();
        let mut files = HashSet::new();
        let mut level: Vec<Hash> = roots.filter(|root| folders.insert(*root)).collect();
        while !level.is_empty() {
            let read = |hash: &Hash| self.read_tree(hash);
            let trees: Vec<_> = if level.len() < WORTH_SHARING {
                level.iter().map(read).collect()
            } else {
                start_threads();
                level.par_iter().map(read).collect()
            };
            level.clear();
            for tree in trees {
                let entries = match tree {
                    Ok(entries) => entries,
                    Err(err) => {
                        damaged(err)?;
                        continue;
                    }
                };
                for entry in entries {
                    if entry.kind != Kind::Dir {
                        files.insert(entry.hash);
                    } else if folders.insert(entry.hash) {
                        level.push(entry.hash);
                    }
                }
            }
        }
        Ok((folders, files))
    }
}

/// Starting threads for fewer folders than this takes longer than reading them.
const WORTH_SHARING: usize = 64;

impl Default for TreeEntry {
    fn default() -> TreeEntry {
        TreeEntry {
            name: CompactString::default(),
            kind: Kind::None,
            hash: NO_HASH,
            size: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: Kind) -> TreeEntry {
        TreeEntry {
            name: name.into(),
            kind,
            hash: [7; 32],
            size: 9,
        }
    }

    #[test]
    fn a_listing_comes_back_as_it_was() {
        let list = [
            entry("a", Kind::File),
            entry("b", Kind::Dir),
            entry("ü", Kind::Link),
        ];
        assert_eq!(decode(&encode(&list)).unwrap(), list);
    }

    #[test]
    fn a_tampered_listing_is_refused() {
        for name in ["..", ".", "", "a/b", ".git", ".GIT", "a\0"] {
            assert_eq!(
                decode(&encode(&[entry(name, Kind::File)])),
                None,
                "{name:?}"
            );
        }
        let twice = [entry("a", Kind::File), entry("a", Kind::File)];
        assert_eq!(decode(&encode(&twice)), None);
        assert_eq!(decode(&encode(&[entry("a", Kind::None)])), None);
        let good = encode(&[entry("name", Kind::File)]);
        assert_eq!(decode(&good[..good.len() - 1]), None);
    }
}
