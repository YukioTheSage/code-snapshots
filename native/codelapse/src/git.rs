//! What git knows about the workspace. Git itself is only started where its
//! files cannot answer the question.

use crate::fs;
use crate::path::{base_name, from_system, is_full, join, parent};
use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;

pub struct Repository {
    /// The folder the repository is in.
    pub top: String,
    /// Its .git folder.
    pub git_dir: String,
}

/// The repository the workspace is in, which can be a folder further up.
pub fn find_repository(workspace: &str) -> Option<Repository> {
    let mut dir = workspace;
    loop {
        let path = join(dir, ".git");
        match fs::stat(&path) {
            Ok(stat) if stat.is_dir() => {
                return Some(Repository {
                    top: dir.to_owned(),
                    git_dir: path,
                });
            }
            Ok(stat) if stat.is_file() => {
                // A linked worktree or submodule names the real folder.
                let text = fs::read_text(&path);
                let named = from_system(text.strip_prefix("gitdir: ")?);
                return Some(Repository {
                    top: dir.to_owned(),
                    git_dir: full_path(dir, named),
                });
            }
            _ => {}
        }
        if dir.is_empty() {
            return None;
        }
        dir = parent(dir);
    }
}

fn full_path(base: &str, path: String) -> String {
    if is_full(&path) {
        path
    } else {
        join(base, &path)
    }
}

/// Whether dir is a worktree that belongs to a repository somewhere else. A
/// submodule is not one.
pub fn is_linked_worktree(dir: &str) -> bool {
    let link = join(dir, ".git");
    fs::lstat(&link).is_ok_and(|stat| stat.is_file())
        && fs::read_text(&link)
            .strip_prefix("gitdir: ")
            .is_some_and(|named| base_name(parent(&from_system(named))) == "worktrees")
}

/// Reads the branch and commit straight from the .git folder, so git does not
/// have to be installed or started. Either is empty when there is none.
pub fn read_head(workspace: &str) -> (String, String) {
    let Some(Repository { git_dir, .. }) = find_repository(workspace) else {
        return Default::default();
    };
    let head = fs::read_text(&join(&git_dir, "HEAD"));
    let Some(name) = head.strip_prefix("ref: ") else {
        return if is_commit(&head) {
            ("HEAD".into(), head)
        } else {
            Default::default()
        };
    };
    let branch = name.strip_prefix("refs/heads/").unwrap_or(name).to_owned();
    let commit = read_ref(&shared_dir(git_dir), name);
    (branch, commit.unwrap_or_default())
}

/// The commit that a full name such as "refs/heads/main" stands for.
pub fn read_ref(common: &str, name: &str) -> Option<String> {
    let commit = fs::read_text(&join(common, name));
    if is_commit(&commit) {
        return Some(commit);
    }
    let packed = fs::read_text(&join(common, "packed-refs"));
    packed
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(commit, of)| *of == name && is_commit(commit))
        .map(|(commit, _)| commit.to_owned())
}

/// HEAD went from one commit to another, or stayed there and the files were reset.
#[derive(PartialEq, Eq, Debug)]
pub struct Move {
    pub from: String,
    pub to: String,
    /// In ms, at the latest. Git only notes seconds.
    time: i64,
    /// Where it ends in the log.
    ends_at: u64,
    /// Such as "reset: moving to HEAD~1".
    what: String,
}

impl Move {
    /// <from> <to> <name> <<mail>> <time> <zone>\t<what>
    fn parse(line: &str) -> Option<Move> {
        let (about, what) = line.split_once('\t').unwrap_or((line, ""));
        let mut words = about.split(' ');
        let (from, to) = (words.next()?, words.next()?);
        let seconds: i64 = words.rev().nth(1)?.parse().ok()?;
        (is_commit(from) && is_commit(to)).then(|| Move {
            from: from.to_owned(),
            to: to.to_owned(),
            time: seconds * 1000 + 999,
            ends_at: 0,
            what: what.to_owned(),
        })
    }

    /// Whether files can have gone back to how they were. A commit, a merge or a pull
    /// brings what somebody did.
    pub fn goes_back(&self) -> bool {
        let verb = self.what.split([':', ' ']).next().unwrap_or_default();
        match verb {
            // "branch: Reset to" is from a checkout that moves the branch.
            "reset" | "checkout" | "revert" | "rebase" | "branch" => true,
            "pull" => ["(start)", "(pick)", "(finish)"]
                .iter()
                .any(|part| self.what.contains(part)),
            _ => false,
        }
    }

    pub fn is_reset(&self) -> bool {
        self.what.starts_with("reset:")
    }
}

/// Where HEAD was of late, oldest first, as far as git has noted it. Git does so unless it
/// was told not to.
pub struct MovesOfHead {
    moves: Vec<Move>,
    /// When files were reset last, in ms, as far as that is known besides.
    reset_at: Option<i64>,
}

fn log_of_head(workspace: &str) -> Option<String> {
    let repository = find_repository(workspace)?;
    Some(join(&repository.git_dir, "logs/HEAD"))
}

/// How much git has noted of HEAD so far, in bytes.
pub fn size_of_log(workspace: &str) -> u64 {
    let log = log_of_head(workspace).and_then(|log| fs::stat(&log).ok());
    log.map_or(0, |stat| stat.size as u64)
}

impl MovesOfHead {
    pub fn read(workspace: &str) -> MovesOfHead {
        const MOST: usize = 500;
        let Some(log) = log_of_head(workspace) else {
            return MovesOfHead {
                moves: Vec::new(),
                reset_at: None,
            };
        };
        let data = fs::read(&log).unwrap_or_default();
        let mut end = data.len();
        let mut moves = Vec::new();
        for line in data.rsplit(|c| *c == b'\n').take(MOST) {
            if let Some(step) = Move::parse(&String::from_utf8_lossy(line)) {
                moves.push(Move {
                    ends_at: end as u64 + 1,
                    ..step
                });
            }
            end = end.saturating_sub(line.len() + 1);
        }
        moves.reverse();
        // A reset without a branch that stays at its commit is not in the log. Like any
        // other, and like a merge, it writes this file.
        let reset = fs::stat(&join(parent(parent(&log)), "ORIG_HEAD")).ok();
        let reset_at = reset.map(|reset| reset.mtime / 1_000_000);
        let is_merge = |time: &i64| {
            let mut near = moves
                .iter()
                .filter(|step| (step.time - 1999..=step.time + 1000).contains(time));
            let verbs = ["rebase", "merge", "pull"];
            near.any(|step| verbs.iter().any(|verb| step.what.starts_with(verb)))
        };
        MovesOfHead {
            reset_at: reset_at.filter(|time| !is_merge(time)),
            moves,
        }
    }

    pub fn is_reset_since(&self, time: i64) -> bool {
        self.reset_at.is_some_and(|reset| reset >= time)
    }

    /// Those after a time, in ms, at which the log had this size. Git drops old entries
    /// from the start of the log at times, and then only the time counts.
    pub fn since(&self, time: i64, size: u64) -> &[Move] {
        let by_time = self.moves.partition_point(|step| step.time < time);
        let by_size = self.moves.partition_point(|step| step.ends_at <= size);
        let (before, after) = self.moves.split_at(by_size);
        let is_right = |step: &Move| step.time - 999 <= time;
        let fits = before.last().is_some_and(|last| last.ends_at == size);
        if fits && before.iter().all(is_right) {
            return after;
        }
        &self.moves[by_time..]
    }
}

/// The folder that linked worktrees share.
fn shared_dir(git_dir: String) -> String {
    match fs::read_text(&join(&git_dir, "commondir")) {
        text if text.is_empty() => git_dir,
        text => full_path(&git_dir, from_system(&text)),
    }
}

/// The .git folder with everything that is not about one worktree.
pub fn common_dir(workspace: &str) -> Option<String> {
    find_repository(workspace).map(|repository| shared_dir(repository.git_dir))
}

/// The branches in order, read like read_head. Git is asked only if it keeps
/// them in another way.
pub fn list_branches(workspace: &str) -> Result<Vec<String>> {
    let dir = common_dir(workspace).context("Not a Git repository")?;
    let mut found = BTreeSet::new();
    if fs::exists(&join(&dir, "reftable"))
        || add_branches(&join(&dir, "refs/heads"), "", &mut found).is_err()
    {
        let args = ["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"];
        let answer = git(workspace, &args).run()?;
        return Ok(answer.lines().map(str::to_owned).collect());
    }
    let packed = fs::read_text(&join(&dir, "packed-refs"));
    let packed = packed
        .lines()
        .filter_map(|line| line.split_once(" refs/heads/"));
    found.extend(packed.map(|(_, name)| name.to_owned()));
    Ok(found.into_iter().collect())
}

fn add_branches(dir: &str, base: &str, found: &mut BTreeSet<String>) -> Result<()> {
    for entry in fs::list(dir)? {
        let Ok(name) = entry.name else {
            bail!("a name that is not text");
        };
        let (path, branch) = (join(dir, &name), join(base, &name));
        if entry.stat?.is_dir() {
            add_branches(&path, &branch, found)?;
        } else if !name.ends_with(".lock") {
            found.insert(branch);
        }
    }
    Ok(())
}

pub fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// The workspace seen from the top of the repository: "" or "sub/folder/".
pub fn prefix(workspace: &str) -> Result<String> {
    let repository = find_repository(workspace).context("Not a Git repository")?;
    Ok(match workspace.strip_prefix(&repository.top) {
        Some("") | None => String::new(),
        Some(rest) => format!("{}/", rest.trim_start_matches('/')),
    })
}

pub fn check_branch_name(name: &str) -> Result<()> {
    let is_good = |c: char| c.is_ascii_alphanumeric() || "._/-".contains(c);
    if name.is_empty() || name.starts_with('-') || !name.chars().all(is_good) {
        bail!(
            "Invalid branch name \"{name}\". Only alphanumeric characters, dots, slashes, hyphens, and underscores are allowed."
        );
    }
    Ok(())
}

// ---- Running git ----

/// Only from PATH and never from the workspace, which may hold a git.exe that
/// somebody else put there.
fn find_git() -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let list = std::env::var_os("PATH")?;
    std::env::split_paths(&list)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
}

/// What only reads, and runs nothing but filters.
const ONLY_READS: &[&str] = &[
    "cat-file",
    "check-ignore",
    "config",
    "diff-index",
    "for-each-ref",
    "ls-files",
    "ls-tree",
    "remote",
    "rev-parse",
    "status",
];

/// Git for Windows has a small git.exe in PATH that starts the real one, and
/// starting a program is slow there. This is the real one, with the folders
/// that the small one adds to PATH.
fn behind_launcher(git: &Path) -> Option<(PathBuf, OsString)> {
    if !cfg!(windows) || !git.parent()?.ends_with("cmd") {
        return None;
    }
    let top = git.parent()?.parent()?;
    let mut folders = ["ucrt64", "mingw64", "clangarm64"]
        .iter()
        .map(|system| top.join(system).join("bin"));
    let bin = folders.find(|bin| bin.join("git.exe").is_file())?;
    let known = std::env::var_os("PATH").unwrap_or_default();
    let list = [bin.clone(), top.join("usr").join("bin")]
        .into_iter()
        .chain(std::env::split_paths(&known));
    Some((bin.join("git.exe"), std::env::join_paths(list).ok()?))
}

/// One run of git.
#[derive(Default)]
pub struct Git<'a> {
    folder: &'a str,
    args: &'a [&'a str],
    input: Option<String>,
    env: &'a [(&'a str, &'a str)],
    only_folder: bool,
}

/// What git tells the programs it starts, such as hooks, about where they are.
pub const PLACE: [&str; 7] = [
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_WORK_TREE",
];

/// A git that is still working.
pub struct Running(JoinHandle<Result<Vec<u8>>>);

pub fn git<'a>(folder: &'a str, args: &'a [&'a str]) -> Git<'a> {
    Git {
        folder,
        args,
        ..Git::default()
    }
}

impl<'a> Git<'a> {
    pub fn input(mut self, input: String) -> Self {
        self.input = Some(input);
        self
    }

    pub fn env(mut self, env: &'a [(&'a str, &'a str)]) -> Self {
        self.env = env;
        self
    }

    /// Only the folder says which repository is meant, also when this program
    /// was started by a hook of another one.
    pub fn only_folder(mut self) -> Self {
        self.only_folder = true;
        self
    }

    /// Waits for the answer. Bytes that are not text come back as U+FFFD.
    pub fn run(self) -> Result<String> {
        self.start().finish()
    }

    /// Does not wait, so that several questions can be asked at once.
    pub fn start(self) -> Running {
        // Settings for this one command come first.
        let mut words = self
            .args
            .iter()
            .filter(|arg| !arg.contains('=') && **arg != "-c");
        let name = words.next().unwrap_or(&"").to_string();
        let git = find_git().unwrap_or_default();
        let real = ONLY_READS
            .contains(&self.args[0])
            .then(|| behind_launcher(&git))
            .flatten();
        let mut command = match real {
            Some((real, path)) => {
                let mut command = Command::new(real);
                command.env("PATH", path);
                command
            }
            None => Command::new(git),
        };
        if self.only_folder {
            PLACE.iter().for_each(|name| {
                command.env_remove(name);
            });
        }
        command
            .args(self.args)
            .current_dir(if self.folder.is_empty() {
                "/"
            } else {
                self.folder
            })
            // Looking at a repository must not lock it.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .envs(self.env.iter().copied())
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let input = self.input;
        Running(std::thread::spawn(move || answer(&name, command, input)))
    }
}

impl Running {
    pub fn finish(self) -> Result<String> {
        self.finish_bytes().map(into_text)
    }

    pub fn finish_bytes(self) -> Result<Vec<u8>> {
        self.0
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }
}

fn answer(name: &str, mut command: Command, input: Option<String>) -> Result<Vec<u8>> {
    if command.get_program().is_empty() {
        bail!("git is not available: it is not in PATH");
    }
    let mut child = command.spawn().context("git is not available")?;
    let output = std::thread::scope(|scope| {
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            // git may stop reading early, which it then explains itself.
            scope.spawn(move || std::io::Write::write_all(&mut stdin, input.as_bytes()));
        }
        child.wait_with_output()
    });
    let output = output.with_context(|| format!("git {name}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let (error, answer) = (into_text(output.stderr), into_text(output.stdout));
    let reasons = [error.trim(), answer.trim(), "no reason given"];
    let reason = reasons
        .iter()
        .find(|reason| !reason.is_empty())
        .unwrap_or(&"");
    bail!("git {name} failed: {reason}");
}

fn into_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

// ---- What git says about the workspace ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Conflicted,
    Untracked,
}

#[derive(PartialEq, Debug)]
pub struct Change {
    pub path: String,
    /// Where a renamed or copied file came from.
    pub from: Option<String>,
    pub kind: ChangeKind,
    pub staged: bool,
}

#[derive(Default)]
pub struct Status {
    pub branch: String,
    /// Empty before the first commit.
    pub commit: String,
    pub upstream: String,
    pub changes: Vec<Change>,
}

pub const STATUS_ARGS: &[&str] = &["status", "--porcelain=v2", "--branch", "-z"];

impl ChangeKind {
    pub fn text(self) -> &'static str {
        match self {
            ChangeKind::Modified => "modified",
            ChangeKind::Added => "added",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Copied => "copied",
            ChangeKind::Conflicted => "conflicted",
            ChangeKind::Untracked => "untracked",
        }
    }
}

impl Status {
    /// Reads the answer to STATUS_ARGS.
    pub fn parse(text: &str) -> Status {
        let mut status = Status::default();
        let mut items = text.split('\0');
        while let Some(item) = items.next() {
            if let Some(header) = item.strip_prefix("# ") {
                match header.split_once(' ') {
                    Some(("branch.head", "(detached)")) => status.branch = "HEAD".into(),
                    Some(("branch.head", value)) => status.branch = value.into(),
                    Some(("branch.oid", value)) if is_commit(value) => status.commit = value.into(),
                    Some(("branch.upstream", value)) => status.upstream = value.into(),
                    _ => {}
                }
                continue;
            }
            let Some((mark, rest)) = item.split_once(' ') else {
                continue;
            };
            let letters = rest.get(..2).unwrap_or_default();
            // The path is the last of a number of words, and can hold spaces.
            let path = |words: usize| {
                rest.splitn(words, ' ')
                    .last()
                    .unwrap_or_default()
                    .to_owned()
            };
            let is_staged = !letters.starts_with('.');
            status.changes.push(match mark {
                "1" => Change {
                    path: path(8),
                    from: None,
                    kind: if letters.contains('D') {
                        ChangeKind::Deleted
                    } else if letters.contains('A') {
                        ChangeKind::Added
                    } else {
                        ChangeKind::Modified
                    },
                    staged: is_staged,
                },
                "2" => Change {
                    path: path(9),
                    from: items.next().map(str::to_owned),
                    kind: if letters.contains('R') {
                        ChangeKind::Renamed
                    } else {
                        ChangeKind::Copied
                    },
                    staged: is_staged,
                },
                "u" => Change {
                    path: path(10),
                    from: None,
                    kind: ChangeKind::Conflicted,
                    staged: true,
                },
                "?" => Change {
                    path: path(1),
                    from: None,
                    kind: ChangeKind::Untracked,
                    staged: false,
                },
                _ => continue,
            });
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_of_head_is_understood() {
        let (one, two) = ("1".repeat(40), "2".repeat(40));
        let parse = |what: &str| {
            let line = format!("{one} {two} A B <a@b> 1700000000 +0100{what}");
            Move::parse(&line).unwrap()
        };
        let reset = parse("\treset: moving to HEAD~1");
        assert_eq!((&reset.from, &reset.to), (&one, &two));
        assert_eq!(reset.time, 1_700_000_000_999);
        assert!(reset.goes_back() && reset.is_reset());
        for (what, goes_back) in [
            ("\tcheckout: moving from main to old", true),
            ("\trevert: Revert \"x\"", true),
            ("\tbranch: Reset to HEAD~2", true),
            ("\trebase (start): checkout HEAD~2", true),
            ("\tpull --rebase (start): checkout 1", true),
            ("\tpull: Fast-forward", false),
            ("\tcommit: reset the page", false),
            ("\tcommit (amend): x", false),
            ("\tmerge x: Fast-forward", false),
            ("", false),
        ] {
            assert_eq!(parse(what).goes_back(), goes_back, "{what}");
        }
        assert_eq!(Move::parse("half a line"), None);
    }

    #[test]
    fn status_is_understood() {
        let text = "# branch.oid (initial)\0# branch.head main\0\
            1 .M N... 100644 100644 100644 aa bb a file.txt\0\
            1 AD N... 100644 100644 100644 aa bb gone\0\
            2 R. N... 100644 100644 100644 aa bb R100 new name\0old name\0\
            u UU N... 1 2 3 4 a b c both\0? some folder/\0";
        let status = Status::parse(text);
        assert_eq!((&*status.branch, &*status.commit), ("main", ""));
        let seen: Vec<_> = status
            .changes
            .iter()
            .map(|c| (&*c.path, c.from.as_deref(), c.kind.text(), c.staged))
            .collect();
        assert_eq!(
            seen,
            [
                ("a file.txt", None, "modified", false),
                ("gone", None, "deleted", true),
                ("new name", Some("old name"), "renamed", true),
                ("both", None, "conflicted", true),
                ("some folder/", None, "untracked", false),
            ]
        );
    }
}
