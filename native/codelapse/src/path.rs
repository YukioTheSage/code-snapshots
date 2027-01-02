//! Paths are text with forward slashes on every system. Inside a snapshot they
//! start at the workspace; everywhere else they are full paths.

use crate::proved::{self, Name};

pub fn join(a: &str, b: &str) -> String {
    if a.is_empty() || b.is_empty() {
        return [a, b].concat();
    }
    [a, "/", b].concat()
}

/// The folder a path is in, or nothing for a name alone.
pub fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

pub fn base_name(path: &str) -> &str {
    path.rfind('/').map_or(path, |i| &path[i + 1..])
}

/// Whether path is dir itself or something inside it. The empty dir is the top.
pub fn is_under(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn is_full(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

/// A path as Windows understands it, without "." and "..": it goes by the text alone, so
/// "link/../new" is next to the link. A path that begins with "\\\\?\\" may not have any.
/// Other systems go to where the link leads first, so there the path stays as it is.
pub fn without_dots(path: &str) -> String {
    match cfg!(windows) {
        true => take_out_dots(&from_system(path)),
        false => path.to_owned(),
    }
}

/// Nothing is above the top of a drive, or of a folder that another computer shares.
fn take_out_dots(path: &str) -> String {
    if !path.split('/').any(|part| matches!(part, "." | "..")) {
        return path.to_owned();
    }
    let end = top_of(path);
    let (top, rest) = path.split_at(end);
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if top.is_empty() && parts.last().is_none_or(|last| *last == "..") => {
                parts.push("..");
            }
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    match (top, parts.join("/")) {
        ("", rest) if rest.is_empty() => ".".into(),
        // The top of a drive is "C:/". Without its slash it is something else.
        (top, rest) if top.is_empty() || top.ends_with('/') || rest.is_empty() => {
            format!("{top}{rest}")
        }
        (top, rest) => format!("{top}/{rest}"),
    }
}

/// How much of a path is the top: "C:/", "//server/share" or "/". Nothing if the path
/// begins at some folder.
fn top_of(path: &str) -> usize {
    if let Some(share) = path.strip_prefix("//") {
        let mut slashes = share.match_indices('/').map(|(at, _)| at + 2);
        return slashes.nth(1).unwrap_or(path.len());
    }
    let drive = if path.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    drive + usize::from(path[drive..].starts_with('/'))
}

/// How a path ends, read one byte after the other. The rules are proved, and so is what
/// this loop makes of them: change it only together with proofs/paths.
fn read(path: &str, windows: bool) -> Name {
    path.bytes().fold(Name::Start, |name, byte| {
        proved::read(name, proved::byte(byte, windows), windows)
    })
}

/// Whether name can be one part of a path inside a snapshot. On Windows a name of dots
/// and spaces cannot: they are dropped, so that it means another folder.
pub fn is_valid_name(name: &str) -> bool {
    !name.contains('/')
        && !matches!(
            read(name, cfg!(windows)),
            Name::Start | Name::Dot | Name::Dots | Name::Bad
        )
}

/// Windows opens ".git" under other names too: it drops dots and spaces at the
/// end, and "GIT~1" is the short name.
pub fn is_git_name(name: &str) -> bool {
    matches!(read(name, cfg!(windows)), Name::Git)
}

/// Whether a path from a stored file can be used inside the workspace.
pub fn is_safe(path: &str) -> bool {
    proved::can_end(read(path, cfg!(windows)))
}

/// The same for the name of one file or folder.
pub fn is_safe_name(name: &str) -> bool {
    !name.contains('/') && is_safe(name)
}

/// From the way the system writes a path to the way this program does.
pub fn from_system(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

/// A full path the way the system writes it.
pub fn shown(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    }
}

/// Turns a path typed by the user into the form used inside snapshots, and
/// refuses anything outside the workspace.
pub fn inside(workspace: &str, typed: &str) -> Option<String> {
    let typed = from_system(typed);
    let mut rest = typed.as_str();
    if is_full(rest) {
        rest = rest.strip_prefix(workspace)?.strip_prefix('/')?;
    }
    let mut parts = Vec::new();
    for part in rest.split('/') {
        if matches!(part, "" | ".") {
            continue;
        }
        if !is_valid_name(part) {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The same for a path that starts at a folder of the workspace, where ".." may come first.
pub fn inside_from(workspace: &str, folder: &str, typed: &str) -> Option<String> {
    let typed = from_system(typed);
    if is_full(&typed) {
        return inside(workspace, &typed);
    }
    let mut folder = folder.strip_prefix(workspace)?.trim_start_matches('/');
    let mut rest = typed.as_str();
    loop {
        let (part, after) = rest.split_once('/').unwrap_or((rest, ""));
        match part {
            "" if after.is_empty() => break,
            "" | "." => {}
            ".." if folder.is_empty() => return None,
            ".." => folder = parent(folder),
            _ => break,
        }
        rest = after;
    }
    inside(workspace, &join(folder, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_paths_start_at_the_folder_of_the_command() {
        let from = |folder, typed| inside_from("/w", folder, typed);
        for (folder, typed, wanted) in [
            ("/w", "a", "a"),
            ("/w/s/t", "a", "s/t/a"),
            ("/w/s/t", "./../a//b", "s/a/b"),
            ("/w/s/t", "../../a", "a"),
            ("/w/s/t", ".", "s/t"),
            ("/w/s/t", "..", "s"),
            ("/w/s/t", "/w/a", "a"),
        ] {
            assert_eq!(from(folder, typed).as_deref(), Some(wanted), "{typed:?}");
        }
        for outside in ["../..", "../../../a", "../../../w/a", "a/../b", "/x"] {
            assert_eq!(from("/w/s/t", outside), None, "{outside:?}");
        }
        assert_eq!(from("/w", "../w/a"), None);
    }

    #[test]
    fn typed_paths_stay_inside_the_workspace() {
        assert_eq!(inside("/w", "a//./b/").as_deref(), Some("a/b"));
        assert_eq!(inside("/w", "/w/a").as_deref(), Some("a"));
        for outside in [
            "",
            ".",
            "/w",
            "/wide/a",
            "../a",
            "a/../../b",
            "/etc/x",
            "a\0",
        ] {
            assert_eq!(inside("/w", outside), None, "{outside:?}");
        }
    }

    #[test]
    fn git_is_known_by_all_its_names() {
        assert!(is_git_name(".git") && is_git_name(".GIT") && !is_git_name(".github"));
        for name in ["GIT~1", ".git.", ".git "] {
            assert_eq!(is_git_name(name), cfg!(windows), "{name:?}");
        }
    }

    /// The rule as it is said in words, for one name.
    fn is_usable(name: &str, windows: bool) -> bool {
        let shown = if windows {
            name.trim_end_matches(['.', ' '])
        } else {
            name
        };
        let is_git =
            shown.eq_ignore_ascii_case(".git") || windows && shown.eq_ignore_ascii_case("git~1");
        let is_other = windows && (shown.is_empty() || name.contains(['\\', ':']));
        !matches!(name, "" | "." | "..") && !name.contains('\0') && !is_git && !is_other
    }

    #[test]
    fn reading_byte_by_byte_finds_what_the_words_say() {
        let parts = [
            "", ".", " ", "/", "\\", ":", "\0", "a", "é", ".git", "GIT~1", "g", "i", "t", "~", "1",
        ];
        let mut paths = vec![String::new()];
        for _ in 0..4 {
            let longer = |path: &String| parts.map(|part| [path, part].concat());
            paths = paths.iter().flat_map(longer).collect();
        }
        for windows in [false, true] {
            for path in &paths {
                let expected = path.split('/').all(|name| is_usable(name, windows));
                let answer = proved::can_end(read(path, windows));
                assert_eq!(answer, expected, "{path:?}, windows: {windows}");
            }
        }
    }

    #[test]
    fn a_folder_does_not_hold_its_neighbour() {
        assert!(is_under("a/b", "a") && is_under("a", "a") && is_under("a", ""));
        assert!(!is_under("ab", "a") && !is_under("a", "a/b"));
    }

    #[test]
    fn dots_are_taken_out_of_a_path() {
        for (path, wanted) in [
            ("C:/w/main/../new", "C:/w/new"),
            ("C:/w/./main/.", "C:/w/main"),
            ("C:/w/main/../../x", "C:/x"),
            ("C:/w//a..b/.c/..d", "C:/w//a..b/.c/..d"),
            // What is at the top of a drive keeps its slash.
            ("C:/", "C:/"),
            ("C:/w/..", "C:/"),
            ("C:/..", "C:/"),
            ("C:/../../x", "C:/x"),
            ("/", "/"),
            ("/w/..", "/"),
            ("//server/share/a/../b", "//server/share/b"),
            ("//server/share/../..", "//server/share"),
            ("a/b/../c", "a/c"),
            ("a/../..", ".."),
            ("../../a", "../../a"),
            ("a/..", "."),
            (".", "."),
            ("", ""),
        ] {
            assert_eq!(take_out_dots(path), wanted, "{path}");
        }
        // Only Windows goes by the text. Elsewhere a link on the way counts.
        let typed = without_dots("/w/link/../new");
        assert_eq!(typed == "/w/new", cfg!(windows), "{typed}");
    }
}
