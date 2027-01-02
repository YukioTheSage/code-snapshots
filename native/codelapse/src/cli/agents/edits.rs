//! What a file will hold after an edit that an agent is about to make. Each program has
//! its own way to say it. Where that is not clear, nothing is said about the file.

use crate::engine::copies::others::Content;
use crate::json;
use serde_json::Value;

/// What an edit does to a file, by the path that the agent gave.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Edited {
    pub path: String,
    /// Nothing if the text to replace is not there, as the edit will fail then.
    pub after: Option<Content>,
    /// The text that the agent expects in the file. Empty if it writes all of it.
    pub expected: String,
}

/// Works out the edits of a tool, with its name in small letters and without "_". read
/// gets the content of a file by the path that the agent gave.
pub fn edited(tool: &str, input: &Value, read: &dyn Fn(&str) -> Content) -> Vec<Edited> {
    if let Some(patch) = patch_in(input) {
        return patched(patch, read);
    }
    let first = |names: &[&str]| {
        let mut texts = names.iter().filter_map(|name| input.get(*name)?.as_str());
        texts.next()
    };
    let Some(path) = first(&["file_path", "filePath", "path", "target_file"]) else {
        return Vec::new();
    };
    let all = || match read(path) {
        Content::None => Some(String::new()),
        Content::Text(text) => Some(text),
        Content::Unread => None,
    };
    let mut expected = String::new();
    let whole = first(&["content", "file_text", "contents"]);
    let is_creation = matches!(tool, "write" | "writefile" | "create" | "createfile")
        || json::text(input, "command") == "create";
    let after = if let Some(whole) = whole.filter(|_| is_creation) {
        Some(whole.to_owned())
    } else {
        let edits = match input.get("edits").and_then(Value::as_array) {
            Some(edits) => edits.iter().collect(),
            None => vec![input],
        };
        let Some(mut text) = all() else {
            return Vec::new();
        };
        let mut fits = true;
        for edit in edits {
            // Else it is not known what this does.
            let Some(change) = change_in(edit) else {
                return Vec::new();
            };
            expected.push_str(change.0);
            expected.push('\n');
            match replaced(&text, change, json::is_true(edit, "replace_all")) {
                Some(new) => text = new,
                None => fits = false,
            }
        }
        fits.then_some(text)
    };
    vec![Edited {
        path: path.to_owned(),
        after: after.map(Content::Text),
        expected,
    }]
}

/// Whether the file has what the tool was to put there. Nothing if that is not clear.
pub fn is_made(tool: &str, input: &Value, path: &str, text: &str) -> Option<bool> {
    let text = text.replace("\r\n", "\n");
    let has = |new: &str| text.contains(new.replace("\r\n", "\n").trim());
    let is_there = |change: Option<(&str, &str)>| {
        let (old, new) = change?;
        // Something that was deleted leaves nothing to look for.
        (!new.trim().is_empty() && new.trim() != old.trim()).then(|| has(new))
    };
    if let Some(patch) = patch_in(input) {
        let mut is_here = false;
        let mut lines = patch.lines().filter(|line| {
            if let Some((_, name)) = line
                .strip_prefix("*** ")
                .and_then(|head| head.split_once(": "))
            {
                is_here = name.trim() == path;
                return false;
            }
            is_here && line.starts_with('+') && !line[1..].trim().is_empty()
        });
        let mut found = None;
        let is_all = lines.all(|line| {
            found = Some(());
            has(&line[1..])
        });
        return found.map(|()| is_all);
    }
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut all = edits
            .iter()
            .filter_map(|edit| is_there(change_in(edit)))
            .peekable();
        return all.peek().is_some().then(|| all.all(|made| made));
    }
    if matches!(tool, "write" | "writefile" | "create" | "createfile") {
        const LEAST: f64 = 0.5;
        let names = ["content", "file_text", "contents"];
        let whole = names
            .iter()
            .find_map(|name| input.get(*name)?.as_str())?
            .replace("\r\n", "\n");
        return Some(crate::diff::likeness(&whole, &text) >= LEAST);
    }
    is_there(change_in(input))
}

/// The old text of an edit and the new one.
fn change_in(edit: &Value) -> Option<(&str, &str)> {
    let first = |names: [&str; 3]| {
        let mut texts = names.iter().filter_map(|name| edit.get(*name)?.as_str());
        texts.next()
    };
    let old = first(["old_string", "old_str", "oldString"])?;
    let new = first(["new_string", "new_str", "newString"])?;
    Some((old, new))
}

/// The text with one edit made. Nothing if the old lines are not there, as the edit
/// will fail then.
fn replaced(text: &str, (old, new): (&str, &str), is_all: bool) -> Option<String> {
    if old.is_empty() {
        return text.is_empty().then(|| new.to_owned());
    }
    // Agents see and write files without "\r".
    let (mut old, mut new) = (old.to_owned(), new.to_owned());
    if !text.contains(&old) && text.contains("\r\n") {
        (old, new) = (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"));
    }
    if !text.contains(&old) {
        return None;
    }
    Some(if is_all {
        text.replace(&old, &new)
    } else {
        text.replacen(&old, &new, 1)
    })
}

const BEGIN: &str = "*** Begin Patch";

fn patch_in(input: &Value) -> Option<&str> {
    let texts: Vec<&str> = match input {
        Value::String(text) => vec![text],
        Value::Object(fields) => fields.values().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    texts.into_iter().find(|text| text.contains(BEGIN))
}

/// The files that a patch in the way of Codex changes.
fn patched(patch: &str, read: &dyn Fn(&str) -> Content) -> Vec<Edited> {
    let mut found: Vec<Edited> = Vec::new();
    let mut lines = patch
        .lines()
        .skip_while(|line| line.trim() != BEGIN)
        .peekable();
    lines.next();
    while let Some(line) = lines.next() {
        let mut body = Vec::new();
        let head = |name: &str| Some(line.strip_prefix(name)?.trim().to_owned());
        let mut moved = None;
        while let Some(line) = lines.next_if(|line| {
            !line.starts_with("*** ")
                || line.starts_with("*** Move to: ")
                || line.trim() == "*** End of File"
        }) {
            match line.strip_prefix("*** Move to: ") {
                Some(path) => moved = Some(path.trim().to_owned()),
                None => body.push(line),
            }
        }
        let expected = || {
            let old = body.iter().filter(|line| line.starts_with([' ', '-']));
            old.map(|line| format!("{}\n", &line[1..])).collect()
        };
        let mut add = |path: String, after: Option<Content>, expected: String| {
            found.push(Edited {
                path,
                after,
                expected,
            });
        };
        if let Some(path) = head("*** Add File: ") {
            let text = body.iter().filter_map(|line| line.strip_prefix('+'));
            let text = text.map(|line| format!("{line}\n")).collect();
            add(path, Some(Content::Text(text)), String::new());
        } else if let Some(path) = head("*** Delete File: ") {
            add(path, Some(Content::None), String::new());
        } else if let Some(path) = head("*** Update File: ") {
            let text = match read(&path) {
                Content::Unread => continue,
                Content::None => None,
                Content::Text(text) => with_hunks(&text, &body),
            };
            let after = text.map(Content::Text);
            if let Some(to) = moved.filter(|_| after.is_some()) {
                add(to, after, expected());
                add(path, Some(Content::None), expected());
            } else {
                add(path, after, expected());
            }
        }
    }
    found
}

fn with_hunks(text: &str, body: &[&str]) -> Option<String> {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut at = 0;
    for part in body.split(|line| line.starts_with("@@") || line.starts_with("*** End")) {
        // An empty line is one that did not change, with its space cut off.
        let of = |other: char| {
            let kept = part.iter().filter(move |line| !line.starts_with(other));
            kept.map(|line| line.get(1..).unwrap_or_default())
        };
        let (old, new): (Vec<_>, Vec<_>) = (of('+').collect(), of('-').collect());
        if part.is_empty() {
            continue;
        }
        let is_there = |start: usize, plain: bool| {
            let mut pairs = lines[start..].iter().zip(&old);
            lines.len() - start >= old.len()
                && pairs.all(|(a, b)| a == b || plain && a.trim() == b.trim())
        };
        let find = |plain| (at..=lines.len()).find(|start| is_there(*start, plain));
        let start = match old.is_empty() {
            true => lines.len(),
            false => find(false).or_else(|| find(true))?,
        };
        out.extend(&lines[at..start]);
        out.extend(new);
        at = start + old.len();
    }
    out.extend(&lines[at..]);
    let mut text = out.join(end);
    if !text.is_empty() {
        text.push_str(end);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn after(tool: &str, input: Value) -> Vec<(String, Option<String>)> {
        let read = |path: &str| match path {
            "a" => Content::Text("1\n2\n3\n2\n".into()),
            "win" => Content::Text("1\r\n2\r\n".into()),
            _ => Content::None,
        };
        let edited = edited(tool, &input, &read).into_iter();
        edited
            .filter_map(|one| Some((one.path, one.after?.text().map(str::to_owned))))
            .collect()
    }

    fn is(path: &str, text: &str) -> Vec<(String, Option<String>)> {
        vec![(path.into(), Some(text.into()))]
    }

    #[test]
    fn every_program_says_it_in_its_own_way() {
        let edit = json!({ "file_path": "a", "old_string": "2", "new_string": "two" });
        assert_eq!(after("edit", edit), is("a", "1\ntwo\n3\n2\n"));
        let all =
            json!({ "file_path": "a", "old_string": "2", "new_string": "x", "replace_all": true });
        assert_eq!(after("edit", all), is("a", "1\nx\n3\nx\n"));
        let many = json!({ "file_path": "a", "edits": [
            { "old_string": "1", "new_string": "one" }, { "old_string": "one\n2", "new_string": "12" },
        ] });
        assert_eq!(after("multiedit", many), is("a", "12\n3\n2\n"));
        let write = json!({ "file_path": "new", "content": "x\n" });
        assert_eq!(after("write", write), is("new", "x\n"));
        let copilot = json!({ "path": "a", "old_str": "3", "new_str": "three" });
        assert_eq!(after("edit", copilot), is("a", "1\n2\nthree\n2\n"));
        let create = json!({ "path": "new", "file_text": "x\n" });
        assert_eq!(after("create", create), is("new", "x\n"));
        let windows = json!({ "file_path": "win", "old_string": "1\n2", "new_string": "1\nb" });
        assert_eq!(after("edit", windows), is("win", "1\r\nb\r\n"));
        // It will fail, so there is nothing to say.
        let none = json!({ "file_path": "a", "old_string": "9", "new_string": "x" });
        assert_eq!(after("edit", none), []);
        assert_eq!(after("edit", json!({ "file_path": "a" })), []);
    }

    #[test]
    fn a_patch_is_understood() {
        let patch = "*** Begin Patch\n*** Update File: a\n@@\n 1\n-2\n+two\n 3\n@@\n-2\n+last\n*** Add File: b\n+x\n+y\n*** Delete File: c\n*** End Patch";
        let mut wanted = is("a", "1\ntwo\n3\nlast\n");
        wanted.extend(is("b", "x\ny\n"));
        wanted.push(("c".into(), None));
        assert_eq!(after("applypatch", json!({ "command": patch })), wanted);
        assert_eq!(after("applypatch", patch.into()), wanted);
        let moved =
            "*** Begin Patch\n*** Update File: a\n*** Move to: d\n@@\n-3\n+three\n*** End Patch";
        let mut wanted = is("d", "1\n2\nthree\n2\n");
        wanted.push(("a".into(), None));
        assert_eq!(after("applypatch", json!({ "input": moved })), wanted);
        let wrong = "*** Begin Patch\n*** Update File: a\n@@\n-9\n+x\n*** End Patch";
        assert_eq!(after("applypatch", json!({ "input": wrong })), []);
    }

    #[test]
    fn it_is_known_whether_an_edit_was_made() {
        let made = |tool, input: Value| is_made(tool, &input, "a", "1\r\ntwo\r\n3\r\n");
        let edit = |new: &str| json!({ "file_path": "a", "old_string": "2", "new_string": new });
        assert_eq!(made("edit", edit("1\ntwo")), Some(true));
        assert_eq!(made("edit", edit("zwei")), Some(false));
        assert_eq!(made("edit", edit("")), None);
        assert_eq!(made("edit", json!({ "file_path": "a" })), None);
        let many = |new: &str| json!({ "edits": [edit("two"), edit(new)] });
        assert_eq!(made("multiedit", many("3")), Some(true));
        assert_eq!(made("multiedit", many("4")), Some(false));
        let write = |text: &str| json!({ "file_path": "a", "content": text });
        assert_eq!(made("write", write("1\n2\n3\n")), Some(true));
        assert_eq!(made("write", write("x\ny\nz\n")), Some(false));
        let patch = |line: &str| {
            json!(format!(
                "*** Begin Patch\n*** Update File: b\n+none\n*** Update File: a\n@@\n-2\n+{line}\n*** End Patch"
            ))
        };
        assert_eq!(made("applypatch", patch("two")), Some(true));
        assert_eq!(made("applypatch", patch("zwei")), Some(false));
        assert_eq!(made("applypatch", patch("")), None);
    }

    #[test]
    fn an_edit_that_does_not_fit_is_known_too() {
        let read = |_: &str| Content::Text("1\n2\n".into());
        let edit = json!({ "file_path": "a", "old_string": "9", "new_string": "x" });
        let found = edited("edit", &edit, &read);
        assert_eq!(
            (found[0].after.clone(), &found[0].expected[..]),
            (None, "9\n")
        );
        // It does not say what it does.
        assert_eq!(edited("edit", &json!({ "file_path": "a" }), &read), []);
    }
}
