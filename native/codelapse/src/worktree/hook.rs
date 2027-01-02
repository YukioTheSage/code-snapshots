//! The hook that git runs when it fills a new worktree itself.

use super::{Repo, Settings};
use crate::fs;
use crate::git::git;
use crate::path::join;
use anyhow::Result;

const NAME: &str = "post-checkout";

/// Returns a warning if it failed. Starting git to find out that there is no
/// hook would take longer than all else.
pub fn run(repo: &Repo, settings: &Settings, path: &str, commit: &str) -> Option<String> {
    let has = |wanted: &str| settings.all().any(|(name, _)| name.starts_with(wanted));
    let has_folder = has("core.hookspath");
    // The settings can name programs to run, which git has to find.
    let has_commands = has("hook.");
    let file = join(&repo.common, &format!("hooks/{NAME}"));
    if !has_folder && !has_commands && !fs::exists(&file) {
        return None;
    }
    let nothing = "0".repeat(commit.len());
    let what = [nothing.as_str(), commit, "1"];
    let done = if cfg!(windows) || has_commands {
        let args = ["hook", "run", "--ignore-missing", NAME, "--"];
        let args = [&args[..], &what].concat();
        git(path, &args).only_folder().run().map(drop)
    } else {
        run_file(repo, path, has_folder, file, &what)
    };
    let err = done.err()?;
    Some(format!("The {NAME} hook failed: {err:#}"))
}

/// "git hook run" sets GIT_DIR in a worktree, and "git worktree add" does not.
/// With it, a hook that goes to another folder and uses git there, as npm does
/// for some packages, changes the wrong repository.
#[cfg(unix)]
fn run_file(
    repo: &Repo,
    path: &str,
    has_folder: bool,
    mut file: String,
    what: &[&str],
) -> Result<()> {
    use anyhow::{Context, bail};
    use std::process::{Command, Stdio};
    const NO_FORMAT: i32 = 8;
    if has_folder {
        let name = format!("hooks/{NAME}");
        let args = ["rev-parse", "--git-path", &name];
        let found = git(path, &args).only_folder().run()?;
        let found = found.trim_end_matches('\n');
        file = if crate::path::is_full(found) {
            found.to_owned()
        } else {
            join(path, found)
        };
    }
    // Git passes over one that is not a program.
    if !fs::stat(&file).is_ok_and(|stat| stat.is_file() && stat.mode & 0o111 != 0) {
        return Ok(());
    }
    // Not a pipe: a server that the hook starts would keep it open.
    let said = fs::temporary_name(&repo.home);
    let result = (|| {
        let output = std::fs::File::create(&said).context("Cannot keep what it says")?;
        let start = |mut command: Command| -> std::io::Result<_> {
            for name in crate::git::PLACE {
                command.env_remove(name);
            }
            command
                .args(what)
                .current_dir(path)
                .stdin(Stdio::null())
                .stdout(output.try_clone()?)
                .stderr(output.try_clone()?)
                .status()
        };
        let status = match start(Command::new(&file)) {
            // It has no line that names the shell.
            Err(err) if err.raw_os_error() == Some(NO_FORMAT) => {
                let mut shell = Command::new("/bin/sh");
                shell.arg(&file);
                start(shell)
            }
            other => other,
        };
        let status = status.with_context(|| format!("Cannot start {file}"))?;
        if !status.success() {
            match fs::read_text(&said) {
                text if text.is_empty() => bail!("{status}"),
                text => bail!("{text}"),
            }
        }
        Ok(())
    })();
    let _ = fs::remove(&said);
    result
}

#[cfg(windows)]
fn run_file(_: &Repo, _: &str, _: bool, _: String, _: &[&str]) -> Result<()> {
    Ok(())
}
