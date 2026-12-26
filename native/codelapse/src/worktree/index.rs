//! Git's list of the files in a worktree, .git/index, with what each looked
//! like when git last saw it. A new worktree gets the list of the old one,
//! with the state of its own files, so git does not have to read them.
//!
//! The format is described in git's Documentation/gitformat-index. Whatever is
//! not known here is left to git.

use crate::fs::{self, GitStat, Mode, Sync};
use crate::util::hex;
use anyhow::Result;
use memchr::memchr;
use sha1::{Digest, Sha1};

const HASH: usize = 20;
const HEADER: usize = 12;
/// The part of an entry before its name.
const FIXED: usize = 62;
/// Merge conflicts, and files git was told not to look at.
const SPECIAL: u16 = 0xf000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    File,
    Program,
    Link,
    Submodule,
}

pub struct Entry {
    /// Where it is in the data.
    at: usize,
    name_len: usize,
    pub kind: EntryKind,
    pub stat: GitStat,
}

pub struct Index {
    data: Vec<u8>,
    pub entries: Vec<Entry>,
    /// Where the last entry ends.
    end: usize,
    /// The hashes of folders, which save git from working them out.
    folders: std::ops::Range<usize>,
    /// When it was written.
    written: [u32; 2],
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

impl Index {
    /// None if there is none, or if it has anything that is not known here.
    pub fn read(path: &str) -> Option<Index> {
        let mut data = Vec::new();
        let written = fs::read_into(path, &mut data).ok()?.mtime;
        let written = [
            (written / 1_000_000_000) as u32,
            (written % 1_000_000_000) as u32,
        ];
        Index::parse(data, written)
    }

    fn parse(data: Vec<u8>, written: [u32; 2]) -> Option<Index> {
        let end = data.len().checked_sub(HASH)?;
        if !data.starts_with(b"DIRC") || !matches!(number(&data, 4)?, 2 | 3) {
            return None;
        }
        let count = number(&data, 8)? as usize;
        let mut entries = Vec::with_capacity(count.min(end / FIXED));
        let mut at = HEADER;
        for _ in 0..count {
            let name = data.get(at + FIXED..end)?;
            let flags = u16::from_be_bytes([data[at + 60], data[at + 61]]);
            let name_len = memchr(0, name)?;
            if flags & SPECIAL != 0 || std::str::from_utf8(&name[..name_len]).is_err() {
                return None;
            }
            let field = |i: usize| number(&data, at + 4 * i);
            entries.push(Entry {
                at,
                name_len,
                kind: match field(6)? {
                    0o100644 => EntryKind::File,
                    0o100755 => EntryKind::Program,
                    0o120000 => EntryKind::Link,
                    0o160000 => EntryKind::Submodule,
                    _ => return None,
                },
                stat: GitStat {
                    ctime: [field(0)?, field(1)?],
                    mtime: [field(2)?, field(3)?],
                    device: field(4)?,
                    inode: field(5)?,
                    uid: field(7)?,
                    gid: field(8)?,
                    size: field(9)?,
                },
            });
            // At least one zero, up to a multiple of eight.
            at += (FIXED + name_len + 8) & !7;
        }
        let mut index = Index {
            entries,
            end: at,
            folders: 0..0,
            written,
            data,
        };
        while at < end {
            let size = number(&index.data, at + 4)? as usize;
            let next = at + 8 + size;
            if next > end {
                return None;
            }
            match &index.data[at..at + 4] {
                b"TREE" => index.folders = at..next,
                // Those in small letters change what the entries mean.
                kind if kind[0].is_ascii_lowercase() => return None,
                _ => {}
            }
            at = next;
        }
        (at == end).then_some(index)
    }

    pub fn path(&self, entry: &Entry) -> &str {
        let start = entry.at + FIXED;
        // It was checked when it was read.
        std::str::from_utf8(&self.data[start..start + entry.name_len]).unwrap_or_default()
    }

    /// The hash of the whole tree, if git has worked it out since the last
    /// change to the list.
    pub fn tree(&self) -> Option<String> {
        // A name that ends in a zero, "<files> <folders>\n", and the hash.
        let top = self.data[self.folders.clone()]
            .get(8..)?
            .strip_prefix(b"\0")?;
        let line = memchr(b'\n', top)?;
        // It starts with a minus when the hash is not known.
        let is_known = top[0].is_ascii_digit();
        let hash = top.get(line + 1..line + 1 + HASH)?;
        is_known.then(|| hex(hash))
    }

    /// Whether an edit after the list was written is sure to show in the state
    /// of the file. This is the rule git has.
    pub fn is_settled(&self, entry: &Entry) -> bool {
        entry.stat.mtime < self.written
    }

    /// Writes the list for a copy. Files without a state are looked at by git.
    pub fn write(mut self, path: &str, copied: &[(usize, GitStat)]) -> Result<()> {
        let mut stats = vec![GitStat::default(); self.entries.len()];
        for &(i, stat) in copied {
            stats[i] = stat;
        }
        for (entry, stat) in self.entries.iter().zip(&stats) {
            let mut put = |field: usize, value: u32| {
                let at = entry.at + 4 * field;
                self.data[at..at + 4].copy_from_slice(&value.to_be_bytes());
            };
            put(0, stat.ctime[0]);
            put(1, stat.ctime[1]);
            put(2, stat.mtime[0]);
            put(3, stat.mtime[1]);
            put(4, stat.device);
            put(5, stat.inode);
            put(7, stat.uid);
            put(8, stat.gid);
            put(9, stat.size);
        }
        let folders = self.folders.clone();
        let length = folders.len();
        self.data.copy_within(folders, self.end);
        self.data.truncate(self.end + length);
        let hash = Sha1::digest(&self.data);
        self.data.extend_from_slice(&hash);
        Ok(fs::write(path, &self.data, Mode::File, Sync::None)?)
    }
}

/// The paths in the answer to "git diff-index --raw -z".
pub fn read_differences(answer: &[u8]) -> Option<Vec<&str>> {
    let mut items = answer.split(|&byte| byte == 0);
    let mut paths = Vec::new();
    while let Some(change) = items.next().filter(|change| !change.is_empty()) {
        if !change.starts_with(b":") {
            return None;
        }
        paths.push(std::str::from_utf8(items.next()?).ok()?);
    }
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_cut_short_anywhere_is_refused() {
        let mut data = b"DIRC\0\0\0\x02\0\0\0\x01".to_vec();
        data.extend([0; 24]);
        data.extend(0o100644u32.to_be_bytes());
        data.extend([0; 32]);
        data.extend([0, 5]);
        data.extend(b"a.txt\0\0\0\0\0");
        data.truncate(12 + 72);
        data.extend([0; HASH]);
        let whole = Index::parse(data.clone(), [1, 0]).unwrap();
        assert_eq!(whole.path(&whole.entries[0]), "a.txt");
        assert!(whole.is_settled(&whole.entries[0]));
        for len in 0..data.len() {
            assert!(
                Index::parse(data[..len].to_vec(), [1, 0]).is_none(),
                "{len}"
            );
        }
    }

    #[test]
    fn differences_are_understood() {
        let answer = b":100644 100644 aa bb M\0a b\0:000000 100644 aa bb A\0c\0";
        assert_eq!(read_differences(answer).unwrap(), ["a b", "c"]);
        assert_eq!(read_differences(b"").unwrap(), [""; 0]);
        assert!(read_differences(b"what\0").is_none());
    }
}
