//! Compares a snapshot with a git commit.
//!
//! git names content by a hash of its own, so nothing has to be read from git
//! to see that a file is the same.

use super::absent::{Absences, Reason};
use super::history::{LineCounts, Status, count_between};
use super::objects::sha256;
use super::tree::FileMap;
use super::{Config, Kind, NO_HASH, Snapshot, Store, TreeEntry};
use crate::git::{Running, git};
use crate::path::is_under;
use crate::util::{hex, start_threads};
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;

pub struct Difference {
    pub path: String,
    /// From the commit to the snapshot.
    pub status: Status,
    /// When they were asked for and the file is text.
    pub lines: Option<LineCounts>,
    old: Blob,
    new: TreeEntry,
    /// The content in git, where that is needed.
    old_data: Vec<u8>,
}

/// A file in the commit.
#[derive(Clone, Default)]
struct Blob {
    is_link: bool,
    id: String,
    size: usize,
}

#[derive(Default)]
struct Commit {
    files: BTreeMap<String, Blob>,
    /// Other repositories inside this one, about which the commit says little.
    modules: Vec<String>,
}

/// Asks git for the files in a commit, which goes on while the store is opened.
pub fn ask_for_files(workspace: &str, commit: &str) -> Running {
    let commit = format!("{commit}^{{commit}}");
    git(workspace, &["ls-tree", "-r", "-l", "-z", &commit]).start()
}

/// Paths are in order.
pub fn compare_with_commit(
    store: &Store,
    config: &Config,
    snapshot: &Snapshot,
    files: Running,
    with_lines: bool,
) -> Result<Vec<Difference>> {
    let commit = Commit::parse(&files.finish()?);
    let files = store.flatten(&snapshot.root)?;
    let mut differences = find_deleted(store, config, snapshot, &files, &commit)?;
    differences.extend(find_changed(store, files, &commit)?);
    differences.sort_unstable_by(|a, b| a.path.cmp(&b.path));

    read_from_git(&store.workspace, &mut differences, with_lines)?;
    differences.retain(|difference| !difference.is_in_lfs());
    if with_lines {
        differences
            .par_iter_mut()
            .for_each(|difference| difference.count_lines(store));
    }
    Ok(differences)
}

impl Commit {
    /// <mode> <type> <id> <size>\t<path>
    fn parse(listing: &str) -> Commit {
        let mut commit = Commit::default();
        for line in listing.split_terminator('\0') {
            let Some((about, path)) = line.split_once('\t') else {
                continue;
            };
            let words: Vec<_> = about.split_whitespace().collect();
            match words[..] {
                [mode, "blob", id, size] => {
                    let blob = Blob {
                        is_link: mode == "120000",
                        id: id.to_owned(),
                        size: size.parse().unwrap_or(0),
                    };
                    commit.files.insert(path.to_owned(), blob);
                }
                _ => commit.modules.push(path.to_owned()),
            }
        }
        commit
    }
}

/// Files that are only in the snapshot, or are different there.
fn find_changed(store: &Store, mut files: FileMap, commit: &Commit) -> Result<Vec<Difference>> {
    files.retain(|path, _| !commit.modules.iter().any(|module| is_under(path, module)));
    start_threads();
    let compare = |(path, new): (String, TreeEntry)| {
        let old = commit.files.get(&path).cloned();
        let status = match &old {
            None => Status::Added,
            Some(old) if is_same(store, old, &new)? => return Ok(None),
            Some(_) => Status::Modified,
        };
        Ok(Some(Difference::new(
            path,
            status,
            old.unwrap_or_default(),
            new,
        )))
    };
    let files: Vec<_> = files.into_iter().collect();
    files
        .into_par_iter()
        .map(compare)
        .filter_map(Result::transpose)
        .collect()
}

fn is_same(store: &Store, old: &Blob, new: &TreeEntry) -> Result<bool> {
    if old.is_link != (new.kind == Kind::Link) || (new.size as usize) < old.size {
        return Ok(false);
    }
    let data = store.objects.get(&new.hash)?;
    if data.len() == old.size {
        return Ok(git_id(&data, old.id.len()) == old.id);
    }
    // Files are often checked out with other line endings than they are
    // committed with.
    let text = without_returns(&data);
    Ok(!old.is_link && text.len() == old.size && git_id(&text, old.id.len()) == old.id)
}

/// Every \r\n as \n.
fn without_returns(data: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(data.len());
    let mut from = 0;
    for at in memchr::memmem::find_iter(data, b"\r\n") {
        text.extend_from_slice(&data[from..at]);
        from = at + 1;
    }
    text.extend_from_slice(&data[from..]);
    text
}

/// The name git gives to content. Repositories with longer names use SHA-256.
fn git_id(data: &[u8], length: usize) -> String {
    let head = format!("blob {}\0", data.len());
    if length == 64 {
        return hex(&sha256(&[head.as_bytes(), data].concat()));
    }
    hex(&Sha1::new().chain_update(head).chain_update(data).finalize())
}

/// Files that are only in the commit. The snapshot has to be able to say that
/// they were gone, and not just that it did not look.
fn find_deleted(
    store: &Store,
    config: &Config,
    snapshot: &Snapshot,
    files: &FileMap,
    commit: &Commit,
) -> Result<Vec<Difference>> {
    let mut absences = Absences::new(store, snapshot);
    let mut deleted = Vec::new();
    for (path, old) in &commit.files {
        if !files.contains_key(path)
            && !is_under(path, &config.location)
            && absences.reason(path)? == Reason::Gone
        {
            deleted.push(Difference::new(
                path.clone(),
                Status::Deleted,
                old.clone(),
                TreeEntry::default(),
            ));
        }
    }
    Ok(deleted)
}

const LFS_START: &[u8] = b"version https://git-lfs.github.com/spec/v1\noid sha256:";
/// Notes that the real file is in LFS are smaller than this.
const LFS_NOTE_BYTES: usize = 1024;

/// Reads all content that is needed from git in one go: everything to count
/// lines, and otherwise only what may be a note of LFS.
fn read_from_git(workspace: &str, differences: &mut [Difference], everything: bool) -> Result<()> {
    let is_wanted = |difference: &&mut Difference| match difference.status {
        Status::Added => false,
        Status::Modified => everything || difference.old.size < LFS_NOTE_BYTES,
        _ => everything,
    };
    let mut wanted: Vec<_> = differences.iter_mut().filter(is_wanted).collect();
    if wanted.is_empty() {
        return Ok(());
    }
    let ids: String = wanted
        .iter()
        .flat_map(|difference| [&difference.old.id, "\n"])
        .collect();
    let args = ["cat-file", "--batch"];
    let answer = git(workspace, &args).input(ids).start().finish_bytes()?;
    let mut rest = answer.as_slice();
    for difference in &mut wanted {
        // <id> blob <size>\n<content>\n
        let end = memchr::memchr(b'\n', rest).filter(|end| !rest[..*end].ends_with(b" missing"));
        let end =
            end.with_context(|| format!("git does not have the content of {}", difference.path))?;
        let after = end + 1 + difference.old.size;
        if rest.len() <= after {
            bail!("git cat-file gave less than it should");
        }
        difference.old_data = rest[end + 1..after].to_vec();
        rest = &rest[after + 1..];
    }
    Ok(())
}

impl Difference {
    fn new(path: String, status: Status, old: Blob, new: TreeEntry) -> Difference {
        Difference {
            path,
            status,
            lines: None,
            old,
            new,
            old_data: Vec::new(),
        }
    }

    /// Whether the commit has a note there that names this very content.
    fn is_in_lfs(&self) -> bool {
        let hash = self.old_data.strip_prefix(LFS_START);
        hash.is_some_and(|hash| hash.starts_with(hex(&self.new.hash).as_bytes()))
    }

    fn count_lines(&mut self, store: &Store) {
        let new = if self.new.hash == NO_HASH {
            Ok(Vec::new())
        } else {
            store.objects.get(&self.new.hash)
        };
        self.lines = new.ok().and_then(|new| count_between(&self.old_data, &new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_gets_the_name_git_gives_it() {
        assert_eq!(
            git_id(b"hello\n", 40),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
        assert_eq!(without_returns(b"\r\na\r\n\rb\r\n"), b"\na\n\rb\n");
    }
}
