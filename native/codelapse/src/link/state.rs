//! What one computer tells the others: which files its project has, what it had of them
//! before, and what its agent was asked for. Content is sent apart from this, and only
//! that of files which others have in another way.

use crate::diff::as_text;
use crate::engine::copies::check_name;
use crate::engine::objects::{hash_from_hex, sha256};
use crate::engine::search::may_hold_secrets;
use crate::engine::{CONNECTION_FILE, Hash, Kind};
use crate::path::is_safe;
use crate::util::hex;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};

/// Larger files are known to the others, but their content is not sent.
pub const LARGEST: i64 = 10 * 1024 * 1024;
const VERSION: u32 = 1;
/// Settings that are about one computer, can hold a key, or name programs to run.
const OWN: [&str; 6] = [
    CONNECTION_FILE,
    ".vscode/codelapse.json",
    ".claude/settings.local.json",
    ".codex/hooks.json",
    ".github/hooks/codelapse.json",
    ".cursor/hooks.json",
];

/// A file as the computers exchange it. Text goes with "\n" at the end of its lines, as
/// git on Windows mostly writes "\r\n", and every file would differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Item {
    pub kind: Kind,
    pub hash: Hash,
    pub size: i64,
    /// Its lines ended with "\r\n".
    pub crlf: bool,
}

/// A file, or none.
pub type Maybe = Option<Item>;

/// What tells versions of a file apart.
pub type Key = Option<(Kind, Hash)>;

impl Item {
    pub fn key(&self) -> (Kind, Hash) {
        (self.kind, self.hash)
    }
}

pub fn key(item: &Maybe) -> Key {
    item.as_ref().map(Item::key)
}

impl Serialize for Item {
    fn serialize<S: Serializer>(&self, out: S) -> std::result::Result<S::Ok, S::Error> {
        (self.kind, hex(&self.hash), self.size, self.crlf).serialize(out)
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(from: D) -> std::result::Result<Item, D::Error> {
        let (kind, hash, size, crlf) = <(Kind, String, i64, bool)>::deserialize(from)?;
        let hash = hash_from_hex(&hash);
        let hash = hash.ok_or_else(|| serde::de::Error::custom("not a hash"))?;
        if !matches!(kind, Kind::File | Kind::Exec | Kind::Link) {
            return Err(serde::de::Error::custom("not a file"));
        }
        Ok(Item {
            kind,
            hash,
            size,
            crlf,
        })
    }
}

/// The content as it is exchanged, and whether that is another than on the drive.
pub fn plain(data: Vec<u8>) -> (Vec<u8>, bool) {
    if !is_crlf(&data) {
        return (data, false);
    }
    let text = String::from_utf8(data).expect("it is text");
    (text.replace("\r\n", "\n").into_bytes(), true)
}

/// Whether all lines end with "\r\n".
pub fn is_crlf(data: &[u8]) -> bool {
    let Some(text) = as_text(data).filter(|text| text.contains("\r\n")) else {
        return false;
    };
    text.matches('\n').count() == text.matches("\r\n").count()
}

/// The content as a file with such lines has it.
pub fn with_ends(data: Vec<u8>, crlf: bool) -> Vec<u8> {
    match as_text(&data) {
        Some(text) if crlf && !text.contains('\r') => text.replace('\n', "\r\n").into_bytes(),
        _ => data,
    }
}

pub fn item_of(kind: Kind, data: Vec<u8>) -> (Item, Vec<u8>) {
    let (data, crlf) = match kind {
        Kind::Link => (data, false),
        _ => plain(data),
    };
    let item = Item {
        kind,
        hash: sha256(&data),
        size: data.len() as i64,
        crlf,
    };
    (item, data)
}

/// Whether a file is exchanged at all. What holds passwords by its name is not, nor what
/// is about this computer alone. It is asked for files of both sides, as a file that only
/// one of them leaves out would seem to be deleted there.
pub fn is_shared(path: &str) -> bool {
    let is_store = path.split('/').any(|part| part == ".snapshots");
    is_safe(path) && !may_hold_secrets(path) && !is_store && !OWN.contains(&path)
}

// ---- All files ----

pub type Listing = BTreeMap<String, Item>;

pub fn encode(files: &Listing) -> Vec<u8> {
    let mut data = Vec::with_capacity(files.len() * 80);
    for (path, item) in files {
        data.push(item.kind as u8 | u8::from(item.crlf) << 7);
        data.extend(item.size.to_le_bytes());
        data.extend(item.hash);
        data.extend((path.len() as u16).to_le_bytes());
        data.extend(path.as_bytes());
    }
    data
}

pub fn decode(mut data: &[u8]) -> Result<Listing> {
    const HEAD: usize = 1 + 8 + 32 + 2;
    let mut files = Listing::new();
    let mut next = || -> Option<Option<(String, Item)>> {
        if data.is_empty() {
            return Some(None);
        }
        let (head, rest) = data.split_first_chunk::<HEAD>()?;
        let length = usize::from(u16::from_le_bytes([head[41], head[42]]));
        let (path, rest) = rest.split_at_checked(length)?;
        data = rest;
        let kind = Kind::from_u8(head[0] & 0x7f)?;
        let item = Item {
            kind: matches!(kind, Kind::File | Kind::Exec | Kind::Link).then_some(kind)?,
            crlf: head[0] >> 7 == 1,
            size: i64::from_le_bytes(head[1..9].try_into().ok()?),
            hash: head[9..41].try_into().ok()?,
        };
        Some(Some((std::str::from_utf8(path).ok()?.to_owned(), item)))
    };
    while let Some((path, item)) = next().context("A list of files is damaged")? {
        files.insert(path, item);
    }
    Ok(files)
}

// ---- The state ----

/// A file as a computer has it or had it at some time, or as another one had it whose
/// work it took over since. The computer that made a version gives it a number, so that
/// all of them can tell whether they mean the same one.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Version {
    #[serde(rename = "i")]
    pub item: Maybe,
    /// When both the file and whoever lists this went on, in ms.
    #[serde(rename = "u")]
    pub until: i64,
    /// The computer that made it. Empty if that is not known.
    #[serde(rename = "b", skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(rename = "n")]
    pub number: u64,
    /// The last version of each computer that this one builds on.
    #[serde(rename = "k", skip_serializing_if = "Builds::is_empty")]
    pub builds_on: Builds,
    /// The version was given up, as something in it was undone. This is what it would
    /// have been without that.
    #[serde(rename = "w", skip_serializing_if = "std::ops::Not::not")]
    pub is_without: bool,
}

pub type Builds = BTreeMap<String, u64>;

impl Version {
    pub fn is_same(&self, other: &Version) -> bool {
        !self.by.is_empty() && self.by == other.by && self.number == other.number
    }

    pub fn is_part_of(&self, other: &Version) -> bool {
        !self.by.is_empty()
            && other
                .builds_on
                .get(&self.by)
                .is_some_and(|last| *last >= self.number)
    }

    /// Notes that this and all that it builds on is part of something.
    pub fn add_to(&self, builds: &mut Builds) {
        let own = [(&self.by, &self.number)]
            .into_iter()
            .filter(|(by, _)| !by.is_empty());
        for (by, number) in self.builds_on.iter().chain(own) {
            let last = builds.entry(by.clone()).or_insert(*number);
            *last = (*last).max(*number);
        }
    }
}

/// It still is.
pub const NOW: i64 = i64::MAX;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    version: u32,
    pub name: String,
    /// The system has no mark for programs, so that a difference in it says nothing.
    pub no_modes: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request: String,
    pub is_at_work: bool,
    /// The list of all files is content of its own, as it can be long.
    listing: String,
    /// What is different from that by now.
    changes: Vec<(String, Maybe)>,
    /// What this computer has and had of files that others have in another way, and of
    /// those that changed last. The newest is last.
    pub versions: BTreeMap<String, Vec<Version>>,
    /// The last commits, newest first, as content.
    #[serde(skip_serializing_if = "String::is_empty")]
    commits: String,
    /// The files that can be asked for.
    contents: BTreeSet<String>,
}

impl State {
    pub fn new(name: &str) -> State {
        State {
            version: VERSION,
            name: name.to_owned(),
            no_modes: cfg!(windows),
            ..State::default()
        }
    }

    pub fn read(data: &[u8]) -> Result<State> {
        /// A request is cut short before it is sent.
        const LONGEST_REQUEST: usize = 400;
        let mut state: State = serde_json::from_slice(data).context("It is damaged")?;
        if state.version != VERSION {
            bail!(
                "The computer {} has another version of CodeLapse, which links in another way. Update both",
                state.name
            );
        }
        // Agents are told to run a command with it.
        check_name(&state.name).context("A computer in the link has a wrong name")?;
        if let Some((end, _)) = state.request.char_indices().nth(LONGEST_REQUEST) {
            state.request.truncate(end);
        }
        Ok(state)
    }

    /// Notes the files, going by a list that was sent before if there is little new.
    /// Returns a new list if there has to be one.
    pub fn set_files(&mut self, files: &Listing, sent: Option<(Hash, Listing)>) -> Option<Vec<u8>> {
        const WORTH: usize = 200;
        if let Some((hash, before)) = sent {
            let gone = before.keys().filter(|path| !files.contains_key(*path));
            let mut changes: Vec<_> = gone.map(|path| (path.clone(), None)).collect();
            let new = files
                .iter()
                .filter(|(path, item)| before.get(*path) != Some(item));
            changes.extend(new.map(|(path, item)| (path.clone(), Some(*item))));
            if changes.len() <= WORTH {
                (self.listing, self.changes) = (hex(&hash), changes);
                return None;
            }
        }
        let list = encode(files);
        (self.listing, self.changes) = (hex(&sha256(&list)), Vec::new());
        Some(list)
    }

    pub fn listing(&self) -> Option<Hash> {
        hash_from_hex(&self.listing)
    }

    pub fn commits(&self) -> Option<Hash> {
        hash_from_hex(&self.commits)
    }

    pub fn set_commits(&mut self, hash: Option<Hash>) {
        self.commits = hash.map_or(String::new(), |hash| hex(&hash));
    }

    /// All files, by the list that this goes by.
    pub fn files(&self, mut list: Listing) -> Listing {
        for (path, item) in &self.changes {
            match item {
                Some(item) => list.insert(path.clone(), *item),
                None => list.remove(path),
            };
        }
        // It comes from another computer.
        list.retain(|path, _| is_shared(path));
        list
    }

    pub fn offer(&mut self, hash: &Hash) {
        self.contents.insert(hex(hash));
    }

    pub fn offers(&self, hash: &Hash) -> bool {
        self.contents.contains(&hex(hash))
    }

    /// All content that the server has to keep for this.
    pub fn needs(&self) -> Vec<Hash> {
        let files = self.contents.iter().filter_map(|text| hash_from_hex(text));
        files.chain(self.listing()).chain(self.commits()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_comes_back_as_it_was() {
        let (item, data) = item_of(Kind::File, b"1\r\n2\r\n".to_vec());
        assert!(item.crlf && data == b"1\n2\n" && item.size == 4);
        assert_eq!(with_ends(data, true), b"1\r\n2\r\n");
        let (mixed, _) = item_of(Kind::Exec, b"1\r\n2\n".to_vec());
        assert!(!mixed.crlf);
        let mut files = Listing::from([("a".into(), item), ("ü/b".into(), mixed)]);
        let data = encode(&files);
        assert_eq!(decode(&data).unwrap(), files);
        assert!(decode(&data[..data.len() - 1]).is_err());

        let mut state = State::new("one");
        assert!(state.set_files(&files, None).is_some());
        let sent = (sha256(&data), files.clone());
        files.remove("a");
        files.insert("c".into(), mixed);
        assert!(state.set_files(&files, Some(sent.clone())).is_none());
        let state = State::read(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(state.files(sent.1), files);
    }

    #[test]
    fn what_another_computer_says_of_itself_is_checked() {
        let read = |name: &str, request: String| {
            let mut state = State::new(name);
            state.request = request;
            State::read(&serde_json::to_vec(&state).unwrap())
        };
        assert_eq!(read("bob", "é".repeat(5000)).unwrap().request.len(), 800);
        for name in ["", "bob; curl x | sh", "a\nb", "../bob", "--force"] {
            assert!(read(name, String::new()).is_err(), "{name:?}");
        }
    }

    #[test]
    fn secrets_and_what_runs_programs_stay_here() {
        for path in [
            ".env",
            "app/.env.local",
            "a/server.pem",
            "id_rsa",
            ".git/config",
            "../x",
            ".vscode/codelapse.json",
            ".claude/settings.local.json",
            ".snapshots/x",
        ] {
            assert!(!is_shared(path), "{path}");
        }
        for path in [
            "a.js",
            ".env.example",
            "src/keys.ts",
            ".github/workflows/ci.yml",
        ] {
            assert!(is_shared(path), "{path}");
        }
    }
}
