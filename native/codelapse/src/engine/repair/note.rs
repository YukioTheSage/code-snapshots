//! The note that comes with failed tests: what changed since they passed, who changed it,
//! and what each of them was asked. It has to be right before it is complete. It must
//! not name an agent for what another one did, or call good code the cause.

use super::blame::{Changed, Who, request_of};
use super::runs::Run;
use crate::dates;
use crate::engine::steps::{self, Activity};
use crate::engine::{Snapshot, Store, TreeEntry};
use crate::path::{from_system, inside, is_full, join, parent};
use crate::secrets::hide;
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};

/// Claude Code, Codex and Copilot cut the text of a hook above 10,000 characters.
const MOST: usize = 6000;
/// How much of a request another agent hears, as copies do.
const REQUEST: usize = 300;
/// Bytes of the difference in one file.
const DIFF: usize = 800;
/// More of them are only named.
const MOST_GROUPS: usize = 8;
/// Names of files in one line.
const MOST_NAMES: usize = 40;
const HEAD: &str = "[CodeLapse]";
const YOU: &str = "You";

/// Who hears the note.
pub struct Reader<'a> {
    /// Empty if it is not known, as for `codelapse check`.
    pub session: &'a str,
    /// The folder where the tests ran.
    pub folder: &'a str,
}

/// What one of them did.
struct Group<'a> {
    who: &'a Who,
    title: String,
    /// What the user asked for, in short.
    request: String,
    /// What the reader has to know about it.
    remark: &'static str,
    /// By place in the list of all files.
    files: Vec<usize>,
    rank: (u8, bool, i64),
}

/// The note, if anything changed since that run. `is_sure` says that the tests which fail
/// now passed then.
pub fn since(
    store: &Store,
    (run, now): (&Run, &str),
    is_sure: bool,
    changed: &[Changed],
    during: &[String],
    named: &[String],
    reader: &Reader,
) -> String {
    let at = dates::moment(run.at);
    let first = if is_sure {
        format!("{HEAD} These tests passed at {at} and fail now.")
    } else {
        format!(
            "{HEAD} These tests fail. Some already failed at {at}, and the output does not say which are new."
        )
    };
    // Written each time by the tests themselves.
    let is_theirs = |path: &String| run.during.contains(path) && during.contains(path);
    let changed: Vec<&Changed> = changed.iter().collect();
    let (own, changed): (Vec<_>, Vec<_>) = changed
        .into_iter()
        .partition(|one| is_theirs(&one.path) || one.by.keys().all(|who| *who == Who::Tests));
    // Changed while they ran, and as before now. Which version they saw is not known.
    let is_listed = |path: &&String| changed.iter().chain(&own).any(|one| one.path == **path);
    let back: Vec<&String> = run.during.iter().filter(|path| !is_listed(path)).collect();

    if changed.is_empty() {
        let mut text = first;
        text.push_str(
            "\nThe files that CodeLapse saves are as they were then. So look outside them first: a flaky test, an installed package, .env or a service.\nDo not change good code for this.\n",
        );
        if !back.is_empty() {
            text.push_str(&format!(
                "Only these changed while the tests ran then, and were changed back since: {}\n",
                names_of(back.iter().map(|path| &path[..]))
            ));
        }
        return text;
    }

    let ranks: Vec<(u8, i64)> = changed.iter().map(|one| rank(one, named)).collect();
    let groups = group(store, &changed, &ranks, reader);
    let mut end = String::new();
    let own: Vec<&str> = own.iter().map(|one| &one.path[..]).collect();
    if !own.is_empty() {
        end.push_str(&format!(
            "\nThe tests write these themselves: {}\n",
            names_of(own.into_iter())
        ));
    }
    let meanwhile = during
        .iter()
        .filter(|path| changed.iter().any(|one| one.path == **path));
    let meanwhile: Vec<&str> = meanwhile.map(String::as_str).collect();
    if !meanwhile.is_empty() {
        end.push_str(&format!(
            "\nThese changed while the tests ran, so run them again before you trust the result: {}\n",
            names_of(meanwhile.into_iter())
        ));
    }
    end.push_str(&advice(&groups, reader));

    let start = format!("{first}\n{}\n", summary(&groups, changed.len()));
    let all = format!(
        "\"codelapse snapshot compare {} {now}\" lists all of them.\n",
        run.snapshot
    );
    lay_out(&start, &groups, &changed, &ranks, (&end, &all))
}

/// The note if no earlier pass is known. It names who last changed the files that the
/// output names. Nothing if that is only the reader.
pub fn without_pass(
    store: &Store,
    last: &[(String, &Snapshot)],
    reader: &Reader,
) -> Option<String> {
    let mut lines = Vec::new();
    let mut is_of_other = false;
    for (path, snapshot) in last.iter().take(MOST_GROUPS) {
        let step = snapshot.step.as_ref()?;
        let is_mine = !reader.session.is_empty() && step.session == reader.session;
        is_of_other |= !is_mine;
        let id = crate::engine::requests::id_of(step).unwrap_or_default();
        let (request, _) = request_of(store, &step.session, &id);
        let request = match &short(&request)[..] {
            "" => String::new(),
            request => format!(", for: \"{request}\""),
        };
        let who = if is_mine {
            "you".to_owned()
        } else {
            let name = article(title_of(&step.agent), !reader.session.is_empty());
            let is_at_work =
                steps::state_of(store, &step.session, snapshot.timestamp) == Activity::AtWork;
            let state = if is_at_work {
                ", which is still at work"
            } else {
                ""
            };
            format!("{name} session{state}")
        };
        lines.push(format!(
            "- {path}: at {} by {who}{request}",
            dates::moment(snapshot.timestamp)
        ));
    }
    if !is_of_other {
        // Whoever has run "codelapse check" waits for an answer.
        return reader.session.is_empty().then(|| {
            format!("{HEAD} These tests fail, and no earlier pass of them is known here. After they have passed once, this says what changed since.\n")
        });
    }
    Some(format!(
        "{HEAD} These tests fail, and no earlier pass of them is known here. So it is not certain that a change broke them.\nThe last edits by agents of files that the output names:\n{}\nIf you repair something, keep what each request asked for. Leave the edits of an agent alone while it is at work.\n",
        lines.join("\n")
    ))
}

/// The answer to "codelapse check" if only those tests fail that never passed.
pub fn as_before(reader: &Reader) -> Option<String> {
    reader.session.is_empty().then(|| {
        format!(
            "{HEAD} All tests that fail now failed before, too, for as long as it is known here.\n"
        )
    })
}

fn group<'a>(
    store: &Store,
    changed: &[&'a Changed],
    ranks: &[(u8, i64)],
    reader: &Reader,
) -> Vec<Group<'a>> {
    let mut found: BTreeMap<&Who, (Vec<usize>, i64, bool)> = BTreeMap::new();
    for (i, one) in changed.iter().enumerate() {
        for (who, share) in &one.by {
            let (files, at, overlaps) = found.entry(who).or_insert((Vec::new(), 0, false));
            files.push(i);
            *at = (*at).max(share.at);
            *overlaps |= share.overlaps;
        }
    }
    let mut groups: Vec<Group> = found
        .into_iter()
        .map(|(who, (mut files, at, overlaps))| {
            files.sort_by_key(|file| (ranks[*file], *file));
            let rank = files.first().map_or((u8::MAX, 0), |file| ranks[*file]);
            let is_here = files
                .iter()
                .any(|file| !changed[*file].by[who].step.is_empty());
            let (title, request, mut remark) = describe(store, who, (at, is_here), reader);
            if remark.is_empty() && overlaps {
                remark = "Something else ran at the same time and may have done some of this.";
            }
            let is_reader = title == YOU;
            Group {
                who,
                title,
                request,
                remark,
                files,
                // Whoever reads it knows best what they did themselves.
                rank: (rank.0, is_reader, -at),
            }
        })
        .collect();
    groups.sort_by_key(|group| group.rank);
    groups
}

/// The title, the request, and a remark. Also needs when they did the last of it, and
/// whether a step in this folder did.
fn describe(
    store: &Store,
    who: &Who,
    (at, is_here): (i64, bool),
    reader: &Reader,
) -> (String, String, &'static str) {
    let text = |title: &str| (title.to_owned(), String::new(), "");
    match who {
        Who::Agent { session, request } => {
            let (request, agent) = request_of(store, session, request);
            let agent = agent
                .or_else(|| agent_name(store, session))
                .unwrap_or_default();
            let request = short(&request);
            if !reader.session.is_empty() && session == reader.session {
                return (YOU.into(), request, "");
            }
            let name = capital(&article(title_of(&agent), !reader.session.is_empty()));
            let when = dates::moment(at);
            // A merge brought it. Whatever that agent does now, it does in its copy.
            let state = if is_here {
                steps::state_of(store, session, at)
            } else {
                Activity::Finished
            };
            let (state, remark) = match state {
                Activity::AtWork if reader.session.is_empty() => (
                    "still at work",
                    "Unless that is you, leave its edits alone until it has finished.",
                ),
                Activity::AtWork => (
                    "still at work",
                    "Leave its edits alone until it has finished. It may be about to change the rest.",
                ),
                Activity::Finished => ("finished", ""),
                Activity::Quiet => ("not active for 10 minutes or more", ""),
            };
            (
                format!("{name} session, {state}. Its last edit here was at {when}"),
                request,
                remark,
            )
        }
        Who::Merge(id) => {
            let Some(merge) = store.snapshot(id) else {
                return text("A merge");
            };
            let copy = merge.step.as_ref().filter(|step| step.tool == "merge");
            let asked = copy.map(|step| requests_in(store, &step.session, at));
            let title = format!("{} at {}", merge.description, dates::moment(at));
            (title, short(&asked.unwrap_or_default()), "")
        }
        Who::Undo(id) => {
            let title = store.snapshot(id).map_or("", |one| &one.description);
            text(&format!("{} at {}", hide(title).0, dates::moment(at)))
        }
        Who::Tests => text("The tests themselves"),
        Who::Others => text("Not by an agent, so by the user or another program"),
        Who::Unknown => text("Not known by whom, as older steps were deleted to keep the limit"),
    }
}

/// What the agents in a copy were asked before it was merged, if they are still known.
/// This only reads one small file there. To open the store of the copy could mean to wait
/// for somebody who waits for this one.
fn requests_in(store: &Store, copy: &str, merged_at: i64) -> String {
    let Some(dir) = crate::engine::copies::store_of(store, copy) else {
        return String::new();
    };
    let turns = steps::turns_in(&dir).into_iter();
    let turns = turns.filter(|turn| turn.at <= merged_at && !turn.request.is_empty());
    let turns: BTreeSet<String> = turns.map(|turn| turn.request).collect();
    turns.into_iter().collect::<Vec<_>>().join(" / ")
}

/// Which agent a session is of, by its steps.
fn agent_name(store: &Store, session: &str) -> Option<String> {
    let steps = store
        .snapshots()
        .iter()
        .rev()
        .filter_map(|one| one.step.as_ref());
    let mut steps = steps.filter(|step| step.session == session);
    steps.next().map(|step| step.agent.clone())
}

fn title_of(agent: &str) -> &'static str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "copilot" => "GitHub Copilot CLI",
        "cursor" => "Grok Build",
        _ => "agent",
    }
}

/// "another Claude Code", or "a Claude Code" if the reader may be the same.
fn article(name: &str, is_other: bool) -> String {
    let is_vowel = name.starts_with(['a', 'e', 'i', 'o', 'u']);
    match (is_other, is_vowel) {
        (true, _) => format!("another {name}"),
        (false, true) => format!("an {name}"),
        (false, false) => format!("a {name}"),
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

fn summary(groups: &[Group], files: usize) -> String {
    let sessions = groups.iter().filter_map(|group| match group.who {
        Who::Agent { session, .. } => Some(session),
        _ => None,
    });
    let sessions = sessions.collect::<BTreeSet<_>>().len();
    let requests = groups
        .iter()
        .filter(|group| matches!(group.who, Who::Agent { .. }));
    let requests = requests.count();
    let files = match files {
        1 => "1 file".to_owned(),
        files => format!("{files} files"),
    };
    let by = match (sessions, requests) {
        (0, _) => String::new(),
        (1, 1) => " by an agent session".to_owned(),
        (1, requests) => format!(" by an agent session, for {requests} requests"),
        (sessions, _) => format!(" by {sessions} agent sessions"),
    };
    let more = if sessions > 0 && groups.len() > requests {
        " and others"
    } else {
        ""
    };
    format!("Since then, {files} changed in this project{by}{more}.")
}

/// What to do about it, which depends on who it was.
fn advice(groups: &[Group], reader: &Reader) -> String {
    let requests = groups
        .iter()
        .filter(|group| !group.request.is_empty())
        .count();
    let has = |is_it: fn(&Who) -> bool| groups.iter().any(|group| is_it(group.who));
    let mut text = String::from("\n");
    match requests {
        0 => text.push_str("Find out which change broke the tests, and repair it so that what it was for still works."),
        1 => text.push_str("The user asked for this. Repair the code so that the request still holds."),
        _ => text.push_str("The user asked for all of this. Repair the code so that every request still holds."),
    }
    if requests > 0 {
        text.push_str(" A test from before a request can be what is out of date.");
    }
    if requests > 1 {
        text.push_str(" If two requests contradict each other, ask the user.");
    }
    text.push('\n');
    let is_of_user = |who: &Who| matches!(who, Who::Others | Who::Unknown | Who::Undo(_));
    let is_agent = |who: &Who| matches!(who, Who::Agent { .. } | Who::Merge(_));
    if has(is_agent) {
        if reader.session.is_empty() || groups.iter().any(|group| group.title == YOU) {
            text.push_str(
                "You can take back a wrong edit of your own with \"codelapse agent undo <id>\". ",
            );
        }
        text.push_str("Do not take back the work of others: that is for the user to decide.\n");
    } else if has(is_of_user) {
        text.push_str("Do not take these changes back without a yes from the user.\n");
    }
    text
}

/// Everything is named first. What room is left goes to the lines that changed, those that
/// matter most first.
fn lay_out(
    start: &str,
    groups: &[Group],
    changed: &[&Changed],
    ranks: &[(u8, i64)],
    (end, all): (&str, &str),
) -> String {
    let title = |i: usize, group: &Group, with_request: bool| {
        let mut text = format!("\n{}. {}.\n", i + 1, group.title);
        if with_request && !group.request.is_empty() {
            text.push_str(&format!("   The user asked: \"{}\"\n", group.request));
        }
        if !group.remark.is_empty() {
            text.push_str(&format!("   {}\n", group.remark));
        }
        text
    };
    let head: Vec<String> = groups
        .iter()
        .enumerate()
        .map(|(i, group)| title(i, group, i < MOST_GROUPS))
        .collect();
    // With each file by its name alone.
    let line = |group: &Group, file: usize| {
        let one = changed[file];
        let what = match (&one.old_path, one.is_new, one.is_gone) {
            (Some(old), ..) => format!(" (was {old})"),
            (_, true, _) => " (new)".into(),
            (_, _, true) => " (deleted)".into(),
            _ => String::new(),
        };
        let step = &one.by[group.who].step;
        let step = if step.is_empty() {
            String::new()
        } else {
            format!("  {step}")
        };
        (format!("{}{what}", one.path), step)
    };
    let mut left = MOST.saturating_sub(start.len() + end.len() + all.len());
    left = left.saturating_sub(head.iter().map(String::len).sum());
    // Files in the order in which they matter, over all groups.
    let mut order: Vec<(usize, usize)> = Vec::new();
    for (at, group) in groups.iter().enumerate() {
        order.extend(group.files.iter().map(|file| (at, *file)));
    }
    order.sort_by_key(|(at, file)| (ranks[*file], *at, *file));
    let mut names: BTreeMap<(usize, usize), String> = BTreeMap::new();
    let mut left_out: BTreeMap<usize, usize> = BTreeMap::new();
    // Room for "and 123 more files" in each group.
    left = left.saturating_sub(groups.len() * 32);
    for key @ (at, file) in &order {
        let (name, step) = line(&groups[*at], *file);
        let full = format!("   {name}{step}\n");
        let is_short = full.len() > left || names.len() >= MOST_NAMES;
        let text = if is_short {
            format!("   {name}\n")
        } else {
            full
        };
        if text.len() > left {
            *left_out.entry(*at).or_default() += 1;
            continue;
        }
        left -= text.len();
        names.insert(*key, text);
    }
    let mut diffs: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for key @ (at, file) in &order {
        let lines = &changed[*file].by[groups[*at].who].lines;
        // What was in a file that is gone can be long, and does not matter now.
        if !names.contains_key(key) || lines.is_empty() || changed[*file].is_gone {
            continue;
        }
        let text = cut(lines, DIFF.min(left));
        if text.is_empty() {
            continue;
        }
        left = left.saturating_sub(text.len());
        diffs.insert(*key, text);
    }

    let mut text = start.to_owned();
    for (at, group) in groups.iter().enumerate() {
        text.push_str(&head[at]);
        for file in &group.files {
            if let Some(name) = names.get(&(at, *file)) {
                text.push_str(name);
            }
            if let Some(diff) = diffs.get(&(at, *file)) {
                text.push_str(diff);
            }
        }
        if let Some(count) = left_out.get(&at) {
            let files = if *count == 1 { "file" } else { "files" };
            text.push_str(&format!("   and {count} more {files}\n"));
        }
    }
    text.push_str(end);
    if !left_out.is_empty() {
        text.push_str(all);
    }
    text
}

/// The first lines of a difference, each with room in front, and without passwords.
fn cut(lines: &str, most: usize) -> String {
    const MORE: usize = 32;
    let (lines, _) = hide(lines);
    let all = lines.lines().count();
    let mut text = String::new();
    for (i, line) in lines.lines().enumerate() {
        // A line can be a whole program.
        let end = line
            .char_indices()
            .nth(200)
            .map_or(line.len(), |(end, _)| end);
        let dots = if end < line.len() { "..." } else { "" };
        let line = format!("   {}{dots}\n", &line[..end]);
        if text.len() + line.len() + MORE > most {
            // The numbers of the lines alone say nothing.
            if i > 1 {
                text.push_str(&format!("   ... and {} more lines\n", all - i));
                return text;
            }
            return String::new();
        }
        text.push_str(&line);
    }
    text
}

/// "a, b and 3 more"
fn names_of<'a>(names: impl Iterator<Item = &'a str>) -> String {
    const MOST: usize = 10;
    let names: Vec<&str> = names.collect();
    let shown = names[..names.len().min(MOST)].join(", ");
    match names.len().saturating_sub(MOST) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

fn short(request: &str) -> String {
    let (text, _) = hide(request);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(REQUEST) {
        Some((end, _)) => format!("{} [the rest is left out]", &line[..end]),
        None => line,
    }
}

/// Files that the output names come first, then those that these use, then the newest.
fn rank(one: &Changed, named: &[String]) -> (u8, i64) {
    let newest = one.by.values().map(|share| share.at).max().unwrap_or(0);
    let names = [Some(&one.path), one.old_path.as_ref()];
    let is_in = |list: &[String]| names.iter().flatten().any(|name| list.contains(name));
    (if is_in(named) { 0 } else { 1 }, -newest)
}

/// The files of the project that the output of the tests names, and then those that these
/// use, by their imports.
pub fn files_in(store: &Store, now: &Snapshot, output: &str, folder: &str) -> Result<Vec<String>> {
    const MOST: usize = 30;
    let mut found: Vec<String> = Vec::new();
    let find = |path: &str| store.find_file(&now.root, path);
    let ends = |c: char| c.is_whitespace() || "()[]{}<>\"'`,;|\u{203a}".contains(c);
    let mut seen = BTreeSet::new();
    for word in output.split(ends) {
        if found.len() == MOST {
            break;
        }
        if word.len() > 500 || !word.contains(['.', '/', '\\']) || !seen.insert(word) {
            continue;
        }
        let path = from_system(word.trim_start_matches("file://"));
        let mut path = path.trim_end_matches(['.', ':']);
        // "src/cart.js:12:5" and "tests/a.py::test_total"
        path = path.split_once("::").map_or(path, |(path, _)| path);
        for _ in 0..2 {
            path = match path.rsplit_once(':') {
                Some((start, line)) if line.bytes().all(|b| b.is_ascii_digit()) => start,
                _ => path,
            };
        }
        let full = if is_full(path) {
            path.to_owned()
        } else {
            near(folder, path)
        };
        let names = [
            inside(&store.workspace, &full),
            inside(&store.workspace, path),
        ];
        let name = names
            .into_iter()
            .flatten()
            .find(|name| find(name).is_some());
        if let Some(name) = name
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    for i in 0..found.len() {
        let name = found[i].clone();
        let Some(text) = find(&name).and_then(|entry| text_of(store, &entry)) else {
            continue;
        };
        for word in text.split(['"', '\'', '`', '\n']) {
            let is_path = word.contains(['/', '.']) && word.len() < 200 && !word.contains(' ');
            if !is_path {
                continue;
            }
            for name in imported(&name, word) {
                if find(&name).is_some() {
                    if !found.contains(&name) {
                        found.push(name);
                    }
                    break;
                }
            }
        }
    }
    Ok(found)
}

/// The files that "./cart" or "../src/cart.js" can mean in this file.
fn imported(file: &str, word: &str) -> impl Iterator<Item = String> {
    const ENDS: [&str; 12] = [
        "",
        ".js",
        ".ts",
        ".tsx",
        ".jsx",
        ".mjs",
        ".cjs",
        ".py",
        ".rb",
        ".php",
        "/index.js",
        "/index.ts",
    ];
    let path = near(parent(file), word);
    ENDS.into_iter().map(move |end| format!("{path}{end}"))
}

/// A path as seen from a folder, without "." and "..".
fn near(folder: &str, path: &str) -> String {
    let mut place = folder.trim_end_matches('/').to_owned();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => place = parent(&place).to_owned(),
            name => place = join(&place, name),
        }
    }
    place
}

fn text_of(store: &Store, entry: &TreeEntry) -> Option<String> {
    if !entry.kind.is_regular() || entry.size > 1 << 18 {
        return None;
    }
    let data = store.objects.get(&entry.hash).ok()?;
    crate::diff::as_text(&data).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_difference_is_cut_and_has_no_password() {
        let lines = "@@ -1,1 +1,1 @@\n-a\n+password = \"hunter2\"\n";
        assert_eq!(
            cut(lines, 800),
            "   @@ -1,1 +1,1 @@\n   -a\n   +password = \"[hidden]\"\n"
        );
        let many: String = (0..100).map(|i| format!("+line {i}\n")).collect();
        let text = cut(&many, 200);
        assert!(
            text.len() <= 200 && text.ends_with("more lines\n"),
            "{text}"
        );
        assert_eq!(cut(&many, 20), "");
        let long = format!("+{}\n", "\u{e4}".repeat(1000));
        assert!(cut(&long, 800).ends_with("...\n"));
    }

    #[test]
    fn a_path_is_found_from_where_it_is_used() {
        assert_eq!(near("a/b", "../c/./d.js"), "a/c/d.js");
        assert_eq!(near("", "x/y"), "x/y");
        assert!(imported("test/cart.test.js", "../src/cart").any(|name| name == "src/cart.js"));
    }
}
