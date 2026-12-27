//! What a file will hold after an edit that an agent is about to make. Each program has
//! its own way to say it. Where that is not clear, nothing is said about the file.

use crate::engine::copies::others::Content;
use crate::json;
use serde_json::Value;

/// The new content of a file, by the path that the agent gave.
pub type Edited = (String, Content);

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
    let whole = first(&["content", "file_text", "contents"]);
    let is_creation = matches!(tool, "write" | "writefile" | "create" | "createfile")
        || json::text(input, "command") == "create";
    let text = if let Some(whole) = whole.filter(|_| is_creation) {
        Some(whole.to_owned())
    } else if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut text = all();
        for edit in edits {
            text = text.and_then(|text| replaced(&text, edit));
        }
        text
    } else {
        all().and_then(|text| replaced(&text, input))
    };
    let text = text.map(|text| (path.to_owned(), Content::Text(text)));
    text.into_iter().collect()
}

/// The text with one edit made. Nothing if the old lines are not there, as the edit
/// will fail then.
fn replaced(text: &str, edit: &Value) -> Option<String> {
    let first = |names: [&str; 3]| {
        let mut texts = names.iter().filter_map(|name| edit.get(*name)?.as_str());
        texts.next()
    };
    let old = first(["old_string", "old_str", "oldString"])?;
    let new = first(["new_string", "new_str", "newString"])?;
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
    Some(if json::is_true(edit, "replace_all") {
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
        if let Some(path) = head("*** Add File: ") {
            let text = body.iter().filter_map(|line| line.strip_prefix('+'));
            let text = text.map(|line| format!("{line}\n")).collect();
            found.push((path, Content::Text(text)));
        } else if let Some(path) = head("*** Delete File: ") {
            found.push((path, Content::None));
        } else if let Some(path) = head("*** Update File: ") {
            let text = read(&path);
            let Some(text) = text.text().and_then(|text| with_hunks(text, &body)) else {
                continue;
            };
            if let Some(to) = moved {
                found.push((to, Content::Text(text)));
                found.push((path, Content::None));
            } else {
                found.push((path, Content::Text(text)));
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
            .map(|(path, content)| (path, content.text().map(str::to_owned)))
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
}
