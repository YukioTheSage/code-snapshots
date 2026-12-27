//! The files that .worktreeinclude names. The project may have no repository, so this
//! does not ask git. It means the same as for worktrees: what is left out of snapshots
//! and matches a pattern comes along.

use crate::engine::ignore::Rules;
use crate::engine::rule_files::RuleFiles;
use crate::engine::{Config, Store};
use crate::fs;
use crate::git::is_linked_worktree;
use crate::path::{is_git_name, is_valid_name, join};
use crate::util::start_threads;
use crate::worktree::INCLUDE_FILE;
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::sync::Arc;

struct Walk<'a> {
    top: &'a str,
    wanted: Arc<Rules>,
    use_gitignore: bool,
    location: &'a str,
}

pub fn listed(store: &Store, config: &Config) -> Result<Vec<String>> {
    let top = &store.workspace;
    let fold_case = store.case_insensitive;
    let text = match fs::read(&join(top, INCLUDE_FILE)) {
        Err(fs::Error::NotFound | fs::Error::IsLink) => return Ok(Vec::new()),
        other => other.with_context(|| format!("Cannot read {INCLUDE_FILE}"))?,
    };
    let files = RuleFiles::find(top, store.project(), fold_case)?;
    let walk = Walk {
        top,
        wanted: Rules::none(fold_case).with("", &text),
        use_gitignore: !files.replace_git,
        location: &config.location,
    };
    start_threads();
    let mut found = walk.folder("", files.on_built_in(fold_case), false, false);
    found.sort_unstable();
    Ok(found)
}

impl Walk<'_> {
    /// is_left_out and is_wanted hold for all that is in the folder.
    fn folder(
        &self,
        path: &str,
        mut rules: Arc<Rules>,
        is_left_out: bool,
        is_wanted: bool,
    ) -> Vec<String> {
        let full = join(self.top, path);
        let entries = fs::list(&full).unwrap_or_default();
        let mut names = entries.iter().map(|entry| entry.name.as_deref());
        if !path.is_empty() && names.any(|name| name == Ok(".git")) && is_linked_worktree(&full) {
            return Vec::new();
        }
        if self.use_gitignore && !is_left_out {
            match fs::read(&join(&full, ".gitignore")) {
                Ok(text) => rules = rules.with(path, &text),
                Err(fs::Error::NotFound | fs::Error::IsLink) => {}
                // Without its rules it is not known what is left out here.
                Err(_) => return Vec::new(),
            }
        }
        let visit = |entry: fs::DirEntry| -> Vec<String> {
            let (Ok(name), Ok(stat)) = (entry.name, entry.stat) else {
                return Vec::new();
            };
            let here = join(path, &name);
            if !is_valid_name(&name)
                || is_git_name(&name)
                || name == ".snapshots"
                || here == self.location
            {
                return Vec::new();
            }
            let is_dir = stat.is_dir();
            let is_left_out = is_left_out || rules.ignores(path, &name, is_dir);
            let is_wanted = is_wanted || self.wanted.ignores(path, &name, is_dir);
            if is_left_out && is_wanted {
                return vec![here];
            }
            // Single files of a package are of no use.
            if !is_dir || name == "node_modules" {
                return Vec::new();
            }
            self.folder(&here, rules.clone(), is_left_out, is_wanted)
        };
        let found = entries.into_par_iter().with_max_len(8).map(visit);
        found.flatten_iter().collect()
    }
}
