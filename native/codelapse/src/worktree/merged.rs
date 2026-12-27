//! Whether the work on a branch is in the main branch, however it got there.

use super::Repo;
use anyhow::Result;

/// The branch that work is brought into, here and on the server.
pub struct Main {
    pub name: String,
    /// Full names or commits. Having it in one of them is enough.
    refs: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    /// Every commit is there.
    Merged,
    /// Other commits have the same changes.
    Rebased,
    /// One commit has all the changes.
    Squashed,
    Open,
}

impl State {
    /// How it got there.
    pub fn how(self) -> Option<&'static str> {
        match self {
            State::Merged => Some("merge"),
            State::Rebased => Some("rebase"),
            State::Squashed => Some("squash"),
            State::Open => None,
        }
    }
}

impl Main {
    /// What the server says its main branch is, or else main or master, or else the
    /// branch of the main worktree. None if nothing tells.
    pub fn find(repo: &Repo, main_worktree_branch: &str) -> Option<Main> {
        let args = ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"];
        let on_server = repo.git(&args).run().unwrap_or_default();
        let on_server = on_server.trim();
        let named = on_server.strip_prefix("refs/remotes/origin/");
        let names = named
            .into_iter()
            .chain(["main", "master", main_worktree_branch]);
        for name in names.filter(|name| !name.is_empty()) {
            let refs = [
                format!("refs/heads/{name}"),
                format!("refs/remotes/origin/{name}"),
            ];
            let refs: Vec<String> = refs
                .into_iter()
                .filter(|full| repo.find_ref(full).is_some())
                .collect();
            if !refs.is_empty() {
                return Some(Main {
                    name: name.to_owned(),
                    refs,
                });
            }
        }
        None
    }

    pub fn state(&self, repo: &Repo, commit: &str) -> Result<State> {
        let mut last = Ok(State::Open);
        for main in &self.refs {
            match state(repo, main, commit) {
                Ok(State::Open) => {}
                Ok(found) => return Ok(found),
                Err(err) => last = Err(err),
            }
        }
        last
    }
}

fn state(repo: &Repo, main: &str, commit: &str) -> Result<State> {
    let run = |args: &[&str]| repo.git(args).run().map(|text| text.trim().to_owned());
    let range = format!("{main}..{commit}");
    if run(&["rev-list", "--max-count=1", &range])?.is_empty() {
        return Ok(State::Merged);
    }
    // Every commit has a "-" if the same change is there.
    let is_there =
        |answer: &str| !answer.is_empty() && answer.lines().all(|line| line.starts_with("- "));
    // Merges have no change of their own, and are not in the list of cherry.
    let is_rebased = || -> Result<bool> {
        let merges = run(&["rev-list", "--max-count=1", "--merges", &range])?;
        Ok(merges.is_empty() && is_there(&run(&["cherry", main, commit])?))
    };
    // Would merging it change anything? With conflicts, or an old git, this is not known.
    let main_tree = run(&["rev-parse", "--verify", &format!("{main}^{{tree}}")])?;
    match run(&["merge-tree", "--write-tree", "--no-messages", main, commit]) {
        Ok(merged) if merged != main_tree => return Ok(State::Open),
        Ok(_) if is_rebased()? => return Ok(State::Rebased),
        Ok(_) => return Ok(State::Squashed),
        Err(_) if is_rebased()? => return Ok(State::Rebased),
        Err(_) => {}
    }
    // No common commit means that nothing can be compared.
    let Ok(base) = run(&["merge-base", main, commit]) else {
        return Ok(State::Open);
    };
    let tree = run(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])?;
    // All of the branch as one commit, to look for that change.
    let args = [
        "-c",
        "user.name=CodeLapse",
        "-c",
        "user.email=codelapse@localhost",
        "-c",
        "commit.gpgsign=false",
        "commit-tree",
        &tree,
        "-p",
        &base,
        "-m",
        "All of a branch",
    ];
    let whole = run(&args)?;
    Ok(match is_there(&run(&["cherry", main, &whole])?) {
        true => State::Squashed,
        false => State::Open,
    })
}
