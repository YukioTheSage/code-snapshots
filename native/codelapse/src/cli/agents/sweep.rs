//! Commands that also take away, or take along, what others changed in the same folder.
//!
//! `git stash` and `git reset --hard` know nothing of agents, and neither does `rm`. Only
//! what is plain in the line counts. For whatever is missed, the hook after the command
//! still tells what it took out.

use crate::engine::ignore::matches;
use crate::engine::repair::command::{Ran, commands_in};
use crate::fs;
use crate::path::{base_name, from_system, is_full, is_under, join, parent};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// It takes back what is in no commit.
    Discards,
    /// It stages everything, or puts it in a commit.
    Commits,
    /// It commits what is staged, by whomever: all in a folder share one index.
    Staged,
    /// It moves the whole folder to another branch.
    Switches,
    /// It deletes or replaces files, whatever is in them.
    Replaces,
}

#[derive(PartialEq, Eq, Debug)]
pub struct Sweep {
    /// Such as "git stash".
    pub name: String,
    pub kind: Kind,
    /// Full paths of files and folders. Nothing if it is about all of them.
    pub places: Option<Vec<String>>,
    /// Patterns such as "*.pyc", if it only reaches files with such a name.
    pub only: Vec<String>,
}

impl Sweep {
    /// Whether it does something to this file, given with its full path.
    pub fn reaches(&self, full: &str) -> bool {
        let is_named = self.only.is_empty()
            || self
                .only
                .iter()
                .any(|pattern| matches(pattern, base_name(full), true));
        let mut places = self.places.iter().flatten();
        is_named && (self.places.is_none() || places.any(|place| is_under(full, place)))
    }
}

pub fn sweeps_in(command: &str, folder: &str) -> Vec<Sweep> {
    // Most commands are none of these.
    const NAMES: [&str; 9] = [
        "git", "rm", "mv", "cp", "tee", "unlink", "truncate", "find", ">",
    ];
    if !NAMES.iter().any(|name| command.contains(name)) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for ran in commands_in(command, folder) {
        if !ran.into.is_empty() {
            found.push(Sweep {
                name: format!("{} > {}", ran.words[0], ran.into[0]),
                kind: Kind::Replaces,
                places: Some(places(&ran.into, &ran.folder)),
                only: Vec::new(),
            });
        }
        found.extend(match &ran.words[0][..] {
            "git" => of_git(&ran),
            "find" => of_find(&ran),
            _ => of_files(&ran),
        });
    }
    found
}

/// Full paths of what a command names.
pub fn places(words: &[String], folder: &str) -> Vec<String> {
    let full = |word: &String| {
        let word = from_system(word);
        // "src/*.js" can be anything in src.
        let end = word.find(['*', '?', '[', '{', '$', '`']);
        let word = end.map_or(&word[..], |end| parent(&word[..end]));
        let word = word.strip_prefix(":/").unwrap_or(word);
        let mut place = match is_full(word) {
            true => String::new(),
            false => folder.to_owned(),
        };
        if is_full(word) && !word.starts_with('/') {
            return word.trim_end_matches('/').to_owned();
        }
        for name in word.split('/') {
            match name {
                "" | "." => {}
                ".." => place = parent(&place).to_owned(),
                name if place.is_empty() => place = format!("/{name}"),
                name => place = join(&place, name),
            }
        }
        place
    };
    words.iter().map(full).collect()
}

fn is_option(word: &str) -> bool {
    word.starts_with('-') && word.len() > 1
}

/// Whether a short option is among "-fdx".
fn has_short(words: &[String], letter: char) -> bool {
    let mut short = words
        .iter()
        .filter(|word| is_option(word) && !word.starts_with("--"));
    short.any(|word| word.contains(letter))
}

/// The folder after "-t", as in `mv -t old a b`, and the other words.
fn into_folder(words: &[String]) -> Option<(String, Vec<String>)> {
    let mut rest = Vec::new();
    let mut folder = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.strip_prefix("--target-directory") {
            Some(named) => folder = named.strip_prefix('=').map(str::to_owned),
            // "-at old" and "-told"
            None if is_option(word) && !word.starts_with("--") && word.contains('t') => {
                let (_, named) = word.split_once('t')?;
                folder = match named {
                    "" => words.next().cloned(),
                    named => Some(named.to_owned()),
                };
            }
            None => rest.push(word.clone()),
        }
    }
    folder.map(|folder| (folder, rest))
}

/// `find` with "-delete" or "-exec rm".
fn of_find(ran: &Ran) -> Option<Sweep> {
    let words = &ran.words[1..];
    let is_test = |word: &String| is_option(word) || word == "(" || word == "!";
    let at = words.iter().position(is_test)?;
    let (from, tests) = words.split_at(at);
    let after = |name: &str| {
        let pairs = tests.windows(2).filter(|pair| pair[0] == name);
        pairs.map(|pair| pair[1].clone()).collect::<Vec<_>>()
    };
    let has = |name: &str| tests.iter().any(|word| word == name);
    let runs_rm = ["-exec", "-execdir", "-ok"].iter().any(|exec| {
        after(exec)
            .iter()
            .any(|program| program == "rm" || program == "unlink")
    });
    let is_about_files = !has("-empty") && !after("-type").iter().any(|kind| kind == "d");
    let here = [".".to_owned()];
    let only = if has("!") || has("-not") || has("-o") && has("-path") {
        Vec::new()
    } else {
        [after("-name"), after("-iname")].concat()
    };
    ((has("-delete") || runs_rm) && is_about_files).then(|| Sweep {
        name: "find".into(),
        kind: Kind::Replaces,
        places: Some(places(if at == 0 { &here } else { from }, &ran.folder)),
        only,
    })
}

fn of_files(ran: &Ran) -> Option<Sweep> {
    let name = &ran.words[0];
    let words: Vec<String> = {
        let mut only_files = false;
        let words = ran.words[1..].iter().filter(|word| {
            only_files |= *word == "--";
            *word != "--" && (only_files || !is_option(word))
        });
        words.cloned().collect()
    };
    let named = match &name[..] {
        "rm" | "unlink" => words,
        "mv" | "cp" if into_folder(&ran.words[1..]).is_some() => {
            let (folder, from) = into_folder(&ran.words[1..])?;
            let from = from.into_iter().filter(|word| !is_option(word));
            let from: Vec<String> = from.collect();
            let names = from.iter().filter_map(|from| from.rsplit('/').next());
            let new: Vec<String> = names.map(|name| join(&folder, name)).collect();
            // What is moved is gone from where it was.
            let gone = if name == "mv" { from } else { Vec::new() };
            gone.into_iter().chain(new).collect()
        }
        // What was there is gone, and so is what the new name held.
        "mv" => words,
        "cp" => {
            let to = words.last().filter(|_| words.len() > 1)?;
            let folder = places(std::slice::from_ref(to), &ran.folder).remove(0);
            // Into a folder, each keeps its name.
            if to.ends_with('/') || fs::stat(&folder).is_ok_and(|stat| stat.is_dir()) {
                let from = &words[..words.len() - 1];
                let names = from.iter().filter_map(|from| from.rsplit('/').next());
                names.map(|name| join(&folder, name)).collect()
            } else {
                vec![to.clone()]
            }
        }
        "tee" if !has_short(&ran.words, 'a') && !ran.words.contains(&"--append".into()) => words,
        "truncate" => {
            let mut words = ran.words[1..].iter();
            let mut files = Vec::new();
            while let Some(word) = words.next() {
                match &word[..] {
                    "-s" | "-r" | "--size" | "--reference" => _ = words.next(),
                    word if is_option(word) => {}
                    word => files.push(word.to_owned()),
                }
            }
            files
        }
        _ => return None,
    };
    (!named.is_empty()).then(|| Sweep {
        name: name.clone(),
        kind: Kind::Replaces,
        places: Some(places(&named, &ran.folder)),
        only: Vec::new(),
    })
}

fn of_git(ran: &Ran) -> Option<Sweep> {
    const VALUED: [&str; 5] = ["-C", "-c", "--git-dir", "--work-tree", "--namespace"];
    let mut folder = ran.folder.clone();
    let mut at = 1;
    while let Some(word) = ran.words.get(at).filter(|word| is_option(word)) {
        if word == "-C" {
            let to = ran.words.get(at + 1)?;
            folder = places(std::slice::from_ref(to), &folder).remove(0);
        }
        at += if VALUED.contains(&&word[..]) { 2 } else { 1 };
    }
    let verb = &ran.words.get(at)?[..];
    let rest = &ran.words[at + 1..];
    let has = |names: &[&str]| rest.iter().any(|word| names.contains(&&word[..]));
    let split = rest.iter().position(|word| word == "--");
    let (before, after) = match split {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (rest, &rest[rest.len()..]),
    };
    let plain: Vec<String> = before
        .iter()
        .filter(|word| !is_option(word))
        .cloned()
        .collect();
    let sweep = |what: &str, kind, named: Option<&[String]>| {
        let is_all = |place: &String| *place == folder;
        let places = named.map(|named| places(named, &folder));
        Some(Sweep {
            name: format!("git {what}"),
            kind,
            places: places.filter(|places| !places.iter().any(is_all)),
            only: Vec::new(),
        })
    };
    let exists = |word: &&String| {
        let place = places(std::slice::from_ref(*word), &folder).remove(0);
        place == folder || fs::lstat(&place).is_ok() || word.contains('*')
    };
    match verb {
        "stash" => {
            let is_saved = match rest.first().map(String::as_str) {
                None | Some("push" | "save") => true,
                Some(word) => is_option(word),
            };
            let named = plain.get(1..).unwrap_or_default();
            let named = if !after.is_empty() { after } else { named };
            let is_push = rest.first().is_some_and(|word| word == "push");
            // "-m" takes a word, and "save" a message.
            let has_places = is_push && !named.is_empty() && (split.is_some() || !has(&["-m"]));
            is_saved
                .then(|| sweep(verb, Kind::Discards, has_places.then_some(named)))
                .flatten()
        }
        "reset" if has(&["--hard", "--merge"]) => sweep("reset --hard", Kind::Discards, None),
        "restore" => {
            let is_only_staged = has(&["--staged", "-S"]) && !has(&["--worktree", "-W"]);
            let named = if after.is_empty() { &plain[..] } else { after };
            (!is_only_staged && !named.is_empty())
                .then(|| sweep(verb, Kind::Discards, Some(named)))
                .flatten()
        }
        "checkout" => {
            if has_short(before, 'b') || has_short(before, 'B') || has(&["--orphan"]) {
                return sweep("checkout -b", Kind::Switches, None);
            }
            if !after.is_empty() {
                return sweep(verb, Kind::Discards, Some(after));
            }
            let files: Vec<String> = plain.iter().filter(exists).cloned().collect();
            match (&plain[..], &files[..]) {
                ([], _) => None,
                (_, [_, ..]) => sweep(verb, Kind::Discards, Some(&files)),
                _ if has_short(before, 'f') || has(&["--force"]) => {
                    sweep("checkout -f", Kind::Discards, None)
                }
                _ => sweep(verb, Kind::Switches, None),
            }
        }
        "switch" if !has(&["--help", "-h"]) => {
            let is_forced = has_short(before, 'f') || has(&["--force", "--discard-changes"]);
            let kind = if is_forced {
                Kind::Discards
            } else {
                Kind::Switches
            };
            sweep(verb, kind, None)
        }
        "clean" => {
            let is_real = has_short(before, 'f') || has(&["--force"]);
            let is_trial = has_short(before, 'n') || has(&["--dry-run"]);
            let named = if after.is_empty() { &plain[..] } else { after };
            (is_real && !is_trial)
                .then(|| sweep(verb, Kind::Discards, (!named.is_empty()).then_some(named)))
                .flatten()
        }
        "add" | "stage" => {
            let is_trial = has_short(before, 'n') || has(&["--dry-run"]);
            let named = if after.is_empty() { &plain[..] } else { after };
            if is_trial {
                return None;
            }
            if named.is_empty() {
                let is_all = has(&["-A", "--all", "-u", "--update"]);
                return is_all.then(|| sweep("add", Kind::Commits, None)).flatten();
            }
            // Whoever names files knows what is in them, but not all that is in a folder.
            let is_wide = |word: &&String| {
                let place = places(std::slice::from_ref(*word), &folder).remove(0);
                place == folder
                    || word.contains('*')
                    || fs::stat(&place).is_ok_and(|stat| stat.is_dir())
            };
            let wide: Vec<String> = named.iter().filter(is_wide).cloned().collect();
            (!wide.is_empty())
                .then(|| sweep("add", Kind::Commits, Some(&wide)))
                .flatten()
        }
        "commit" => match Commit::read(rest) {
            commit if commit.is_trial => None,
            commit if commit.is_all => sweep("commit -a", Kind::Commits, None),
            // It takes these files and nothing else that is staged.
            commit if commit.has_files && !commit.is_added => None,
            _ => sweep("commit", Kind::Staged, None),
        },
        "rm" if !has(&["--cached", "--dry-run", "-n"]) => {
            let named = if after.is_empty() { &plain[..] } else { after };
            (!named.is_empty())
                .then(|| sweep("rm", Kind::Replaces, Some(named)))
                .flatten()
        }
        "mv" if !has(&["--dry-run", "-n"]) => sweep("mv", Kind::Replaces, Some(&plain)),
        // These two write files whatever is in them.
        "checkout-index" => {
            let is_forced = has_short(before, 'f') || has(&["--force"]);
            let is_elsewhere = before.iter().any(|word| word.starts_with("--prefix"));
            let is_all = has_short(before, 'a') || has(&["--all"]);
            let named = if after.is_empty() { &plain[..] } else { after };
            (is_forced && !is_elsewhere && (is_all || !named.is_empty()))
                .then(|| sweep(verb, Kind::Discards, (!is_all).then_some(named)))
                .flatten()
        }
        "read-tree" if has(&["--reset"]) && has_short(before, 'u') => {
            sweep("read-tree --reset", Kind::Discards, None)
        }
        // Without this option, these stop if a file has changes that they would lose.
        "rebase" | "pull" | "merge" if has(&["--autostash"]) => {
            sweep(&format!("{verb} --autostash"), Kind::Discards, None)
        }
        "bisect" if has(&["start", "good", "bad", "old", "new", "skip", "reset", "run"]) => {
            sweep(verb, Kind::Switches, None)
        }
        _ => None,
    }
}

/// What `git commit` takes.
#[derive(Default)]
struct Commit {
    is_all: bool,
    /// It names files.
    has_files: bool,
    /// They come on top of what is staged.
    is_added: bool,
    is_trial: bool,
}

impl Commit {
    /// The words after "commit". A message can look like an option, as in -m"add a".
    fn read(words: &[String]) -> Commit {
        const VALUED: [&str; 11] = [
            "--message",
            "--file",
            "--reuse-message",
            "--reedit-message",
            "--template",
            "--author",
            "--date",
            "--fixup",
            "--squash",
            "--cleanup",
            "--trailer",
        ];
        let mut commit = Commit::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--" {
                commit.has_files |= words.next().is_some();
                break;
            }
            if word.starts_with("--") {
                match &word[..] {
                    "--all" => commit.is_all = true,
                    "--include" => commit.is_added = true,
                    "--dry-run" => commit.is_trial = true,
                    // The value is the next word, if there is no "=".
                    name if VALUED.contains(&name) => _ = words.next(),
                    name if name.starts_with("--pathspec-from-file") => {
                        commit.has_files = true;
                        if !name.contains('=') {
                            words.next();
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if !is_option(word) {
                commit.has_files = true;
                continue;
            }
            for (at, letter) in word.char_indices().skip(1) {
                match letter {
                    'a' => commit.is_all = true,
                    'i' => commit.is_added = true,
                    // The rest of the word is the value, or else the next word.
                    'm' | 'F' | 'C' | 'c' | 't' => {
                        if at + 1 == word.len() {
                            words.next();
                        }
                        break;
                    }
                    // Their value can only be in the same word.
                    'S' | 'u' => break,
                    _ => {}
                }
            }
        }
        commit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(line: &str) -> Vec<(String, Kind, Option<Vec<String>>)> {
        let all = sweeps_in(line, "/none/such").into_iter();
        all.map(|one| (one.name, one.kind, one.places)).collect()
    }

    fn all(name: &str, kind: Kind) -> Vec<(String, Kind, Option<Vec<String>>)> {
        vec![(name.into(), kind, None)]
    }

    fn some(name: &str, kind: Kind, places: &[&str]) -> Vec<(String, Kind, Option<Vec<String>>)> {
        let places = places.iter().map(|place| format!("/none/such{place}"));
        vec![(name.into(), kind, Some(places.collect()))]
    }

    #[test]
    fn commands_that_reach_the_work_of_others_are_known() {
        use Kind::*;
        for (line, wanted) in [
            ("git stash", all("git stash", Discards)),
            ("git stash -u", all("git stash", Discards)),
            ("git stash push -m wip", all("git stash", Discards)),
            ("git stash save wip", all("git stash", Discards)),
            (
                "git stash push -- a b/c",
                some("git stash", Discards, &["/a", "/b/c"]),
            ),
            (
                "npm test && git reset --hard HEAD~1",
                all("git reset --hard", Discards),
            ),
            ("git checkout .", all("git checkout", Discards)),
            ("git checkout -- a", some("git checkout", Discards, &["/a"])),
            (
                "git checkout HEAD -- src/",
                some("git checkout", Discards, &["/src"]),
            ),
            (
                "cd src && git restore ../a",
                some("git restore", Discards, &["/a"]),
            ),
            ("git restore .", all("git restore", Discards)),
            ("git clean -fdx", all("git clean", Discards)),
            (
                "git -C src clean -f x",
                some("git clean", Discards, &["/src/x"]),
            ),
            ("git checkout -b mine", all("git checkout -b", Switches)),
            ("git switch -c mine", all("git switch", Switches)),
            ("git checkout main", all("git checkout", Switches)),
            ("git add -A", all("git add", Commits)),
            ("git add .", all("git add", Commits)),
            ("git commit -am 'x'", all("git commit -a", Commits)),
            ("git commit -m x -a", all("git commit -a", Commits)),
            ("git commit -m 'git stash'", all("git commit", Staged)),
            ("git commit -m\"add a\"", all("git commit", Staged)),
            ("git commit --amend --no-edit", all("git commit", Staged)),
            ("git commit -F msg.txt", all("git commit", Staged)),
            ("git commit -m x -i a", all("git commit", Staged)),
            (
                "git commit -Skey --author 'A <a@b>'",
                all("git commit", Staged),
            ),
            ("git rm -r src", some("git rm", Replaces, &["/src"])),
            ("git mv a b", some("git mv", Replaces, &["/a", "/b"])),
            (
                "git checkout-index -af",
                all("git checkout-index", Discards),
            ),
            (
                "git checkout-index -f a",
                some("git checkout-index", Discards, &["/a"]),
            ),
            (
                "git read-tree -u --reset HEAD",
                all("git read-tree --reset", Discards),
            ),
            (
                "git rebase --autostash main",
                all("git rebase --autostash", Discards),
            ),
            ("git bisect start", all("git bisect", Switches)),
            ("bash -c 'git stash'", all("git stash", Discards)),
            ("sudo rm -rf src/old", some("rm", Replaces, &["/src/old"])),
            ("rm src/*.js", some("rm", Replaces, &["/src"])),
            ("mv a b", some("mv", Replaces, &["/a", "/b"])),
            ("cp x a/b", some("cp", Replaces, &["/a/b"])),
            ("cp x y a/", some("cp", Replaces, &["/a/x", "/a/y"])),
            ("cp -t a x b/y", some("cp", Replaces, &["/a/x", "/a/y"])),
            ("mv -t a x", some("mv", Replaces, &["/x", "/a/x"])),
            ("cp --target-directory=a x", some("cp", Replaces, &["/a/x"])),
            (
                "truncate -s 0 a b",
                some("truncate", Replaces, &["/a", "/b"]),
            ),
            ("find src -delete", some("find", Replaces, &["/src"])),
            ("find -name x -exec rm {} +", some("find", Replaces, &[""])),
            ("(cd src && ls); rm a", some("rm", Replaces, &["/a"])),
            (
                "(cd src && (cd b; ls) && rm a); rm b",
                [
                    some("rm", Replaces, &["/src/a"]),
                    some("rm", Replaces, &["/b"]),
                ]
                .concat(),
            ),
            ("echo x | tee a", some("tee", Replaces, &["/a"])),
            (
                "cat > a.js <<'E'\ngit stash\nE\n",
                some("cat > a.js", Replaces, &["/a.js"]),
            ),
        ] {
            assert_eq!(found(line), wanted, "{line}");
        }
    }

    #[test]
    fn find_reaches_only_the_names_it_looks_for() {
        let reaches = |line, path| sweeps_in(line, "/p")[0].reaches(path);
        let line = "find . -name '*.pyc' -o -name x.js -delete";
        assert!(reaches(line, "/p/a/b.pyc") && reaches(line, "/p/x.js"));
        assert!(!reaches(line, "/p/a/b.py") && !reaches(line, "/q/x.js"));
        assert!(reaches("find . ! -name '*.pyc' -delete", "/p/a/b.py"));
    }

    #[test]
    fn others_are_left_alone() {
        for line in [
            "",
            "git status",
            "git stash list",
            "git stash pop",
            "git reset HEAD a",
            "git restore --staged .",
            "git clean -n",
            "git add src/a.js",
            "git commit -m 'git stash' -- a",
            "git commit -qam x --dry-run",
            "git commit -o a -m x",
            "git commit a",
            "git rm --cached a",
            "git checkout-index -a",
            "git checkout-index -af --prefix=/tmp/",
            "git read-tree HEAD",
            "git rebase main",
            "git bisect log",
            "git log > /dev/null 2>&1 | head",
            "echo 'rm a'",
            "echo x >> a",
            "tee -a a",
            "sed -i s/a/b/ a",
            "npm run rm",
            "find . -name a",
            "find . -type d -empty -delete",
        ] {
            let found = found(line);
            let is_none = found.iter().all(|(.., places)| {
                places
                    .as_ref()
                    .is_some_and(|all| all.iter().all(|one| one.starts_with("/dev")))
            });
            assert!(is_none, "{line}: {found:?}");
        }
    }
}
