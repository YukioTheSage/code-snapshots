//! Files that a command writes into the workspace, where the user said.

use super::call::Call;
use crate::engine::Config;
use crate::fs::{self, Mode, Stat, StatKind};
use crate::path::{is_git_name, is_under, join, parent};
use anyhow::{Context, Result, bail};

/// A place in the workspace that is not reached through a link, and is no part
/// of git or of the store.
pub struct Output {
    /// The full path.
    pub path: String,
    /// The file that is there now, if any.
    pub replaces: Option<Stat>,
}

impl Output {
    pub fn new(call: &Call, config: &Config, typed: &str) -> Result<Output> {
        let path = call.inside(typed)?;
        // On many drives "STORE" is the same folder.
        let store = join(&config.location, "store").to_lowercase();
        if is_under(&path.to_lowercase(), &store) {
            bail!("{typed} belongs to the snapshots");
        }
        if path.split('/').any(is_git_name) {
            bail!("{typed} belongs to git");
        }
        let full = join(call.workspace(), &path);
        let start = call.workspace().len() + 1;
        let folders = full[start..]
            .match_indices('/')
            .map(|(i, _)| &full[..start + i]);
        let mut replaces = None;
        for part in folders.chain([full.as_str()]) {
            let wanted = if part.len() == full.len() {
                StatKind::File
            } else {
                StatKind::Dir
            };
            match fs::lstat(part) {
                Err(fs::Error::NotFound) => break,
                Err(err) => return Err(err).with_context(|| format!("Cannot look at {part}")),
                Ok(stat) if stat.kind == StatKind::Link => {
                    bail!("Refusing to write {typed}: {part} is a link");
                }
                Ok(stat) if stat.kind != wanted => {
                    bail!("Refusing to write {typed}: {part} is in the way");
                }
                Ok(stat) => replaces = (wanted == StatKind::File).then_some(stat),
            }
        }
        Ok(Output {
            path: full,
            replaces,
        })
    }

    /// The file is there whole or not at all. One that is replaced passes its
    /// permissions on.
    pub fn write(&self, data: &[u8], new_mode: Mode) -> Result<()> {
        let folder = parent(&self.path);
        let mode = self
            .replaces
            .map_or(new_mode, |stat| Mode::Exact(stat.mode));
        fs::make_dirs(folder)
            .and_then(|()| fs::write_safely(&self.path, data, folder, mode))
            .with_context(|| format!("Cannot write {}", self.path))
    }
}
