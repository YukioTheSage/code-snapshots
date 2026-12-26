//! Finds files that git tracks and snapshots leave out. Git goes on with a file
//! that a rule in .gitignore names, once it is tracked. A snapshot goes by the
//! rules alone, so such a file is in none, which nobody would notice.

use super::ignore::OWN_FILES;
use super::scan::{Options, scan};
use super::{Config, Store};
use crate::fs;
use crate::git::{find_repository, git};
use crate::path::{base_name, is_under, join};
use anyhow::Result;

/// Empty without a repository. CodeLapse's own files do not count.
pub fn find_left_out(store: &Store, config: &Config) -> Result<Vec<String>> {
    if find_repository(&store.workspace).is_none() {
        return Ok(Vec::new());
    }
    let asked = git(&store.workspace, &["ls-files", "-z"]).start();
    let scan = scan(store, config, Options::default())?;
    let tracked = asked.finish()?;
    let is_own = |path: &str| {
        is_under(path, &config.location)
            || OWN_FILES
                .iter()
                .any(|own| base_name(own) == base_name(path) && path.ends_with(own))
    };
    // A folder here is another repository.
    let is_file =
        |path: &str| fs::lstat(&join(&store.workspace, path)).is_ok_and(|stat| !stat.is_dir());
    let left_out = tracked
        .split_terminator('\0')
        .filter(|path| !scan.root.has(path) && !is_own(path) && is_file(path));
    Ok(left_out.map(str::to_owned).collect())
}
