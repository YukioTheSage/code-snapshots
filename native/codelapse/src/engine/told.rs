//! What agents in a folder have heard already, so that nobody hears it twice. It has a
//! lock of its own, because the store is free while the others are looked at.

use crate::path::join;
use crate::util::hex;
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};

use super::objects::sha256;

const TOLD: &str = "told";
/// Older ones are forgotten. Then something may be said again, long after.
const MOST: usize = 1000;

/// Nobody else reads or changes the list until this is dropped.
pub struct Told {
    file: File,
    known: Vec<String>,
    is_dirty: bool,
}

impl Told {
    pub fn open(store_dir: &str) -> Result<Told> {
        let path = join(store_dir, TOLD);
        let mut options = OpenOptions::new();
        let options = options.read(true).write(true).create(true).truncate(false);
        let open = || -> std::io::Result<(File, Vec<u8>)> {
            let mut file = options.open(&path)?;
            file.lock()?;
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            Ok((file, data))
        };
        let (file, data) = open().with_context(|| format!("Cannot use {path}"))?;
        // Whatever is damaged is told again.
        let text = String::from_utf8_lossy(&data);
        Ok(Told {
            file,
            known: text.lines().map(str::to_owned).collect(),
            is_dirty: false,
        })
    }

    /// Notes that something is told now. False if it was already.
    pub fn is_new(&mut self, parts: &[&str]) -> bool {
        let name = hex(&sha256(parts.join("\0").as_bytes())[..12]);
        if self.known.contains(&name) {
            return false;
        }
        self.known.push(name);
        self.is_dirty = true;
        true
    }

    /// The same for something of which only the last state counts: whatever is told again
    /// after something else was told is news.
    pub fn is_changed(&mut self, about: &[&str], text: &str) -> bool {
        let hash = |text: &str| hex(&sha256(text.as_bytes())[..12]);
        let start = format!("{} ", hash(&about.join("\0")));
        let line = format!("{start}{}", hash(text));
        if self.known.contains(&line) {
            return false;
        }
        self.known.retain(|known| !known.starts_with(&start));
        self.known.push(line);
        self.is_dirty = true;
        true
    }

    pub fn save(mut self) -> Result<()> {
        if !self.is_dirty {
            return Ok(());
        }
        let old = self.known.len().saturating_sub(MOST);
        let text = self.known[old..].join("\n") + "\n";
        let mut write = || {
            self.file.set_len(0)?;
            self.file.rewind()?;
            self.file.write_all(text.as_bytes())
        };
        write().context("Cannot save what the agent was told")
    }
}
