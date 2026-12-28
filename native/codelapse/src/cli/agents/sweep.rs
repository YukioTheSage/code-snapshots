//! Commands that also take away, or take along, what others changed in the same folder.
//!
//! `git stash` and `git reset --hard` know nothing of agents, and neither does `rm`. Only
//! what is plain in the line counts. For whatever is missed, the hook after the command
//! still tells what it took out.

use crate::engine::repair::command::{Ran, commands_in};
use crate::fs;
use crate::path::{from_system, is_full, join, parent};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// It takes back what is in no commit.
    Discards,
    /// It puts everything in a commit.
    Commits,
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
}

pub fn sweeps_in(command: &str, folder: &str) -> Vec<Sweep> {
    // Most commands are none of these.
    const NAMES: [&str; 7] = ["git", "rm", "mv", "cp", "tee", "unlink", ">"];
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
            });
        }
        found.extend(match &ran.words[0][..] {
            "git" => of_git(&ran),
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
        _ => return None,
    };
    (!named.is_empty()).then(|| Sweep {
        name: name.clone(),
        kind: Kind::Replaces,
        places: Some(places(&named, &ran.folder)),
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
            let is_all = has(&["-A", "--all", "-u", "--update"]) && named.is_empty();
            let added = sweep("add", Kind::Commits, (!is_all).then_some(named))?;
            // Whoever names files knows what is in them.
            (!is_trial && added.places.is_none()).then_some(added)
        }
        "commit" if has_short(before, 'a') || has(&["--all"]) => {
            // "--amend" is no "-a", and "-m" can stand before it.
            sweep("commit -a", Kind::Commits, None)
        }
        _ => None,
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
            ("bash -c 'git stash'", all("git stash", Discards)),
            ("sudo rm -rf src/old", some("rm", Replaces, &["/src/old"])),
            ("rm src/*.js", some("rm", Replaces, &["/src"])),
            ("mv a b", some("mv", Replaces, &["/a", "/b"])),
            ("cp x a/b", some("cp", Replaces, &["/a/b"])),
            ("cp x y a/", some("cp", Replaces, &["/a/x", "/a/y"])),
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
            "git commit -m 'git stash'",
            "git commit --amend --no-edit",
            "git log > /dev/null 2>&1 | head",
            "echo 'rm a'",
            "echo x >> a",
            "tee -a a",
            "sed -i s/a/b/ a",
            "npm run rm",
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
