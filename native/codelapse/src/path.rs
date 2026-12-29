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

/// A path with `.` and `..` taken out, without looking at the drive. Windows
/// treats those names as ordinary ones after `\\?\`, so they must be gone
/// before a path is opened that way.
pub fn without_dots(path: &str) -> String {
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let (root, rest) = split_root(&path);
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last() == Some(&"..") || (parts.is_empty() && root.is_empty()) => {
                parts.push("..");
            }
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let joined = parts.join("/");
    match (root.as_str(), joined.as_str()) {
        ("", "") => ".".into(),
        ("", joined) => joined.into(),
        (root, "") => root.trim_end_matches('/').to_owned(),
        (root, joined) if root.ends_with('/') => format!("{root}{joined}"),
        (root, joined) => format!("{root}/{joined}"),
    }
}

fn split_root(path: &str) -> (String, &str) {
    if let Some(rest) = path.strip_prefix("//") {
        let mut bits = rest.splitn(3, '/');
        let server = bits.next().unwrap_or("");
        let share = bits.next().unwrap_or("");
        let rest = bits.next().unwrap_or("");
        (format!("//{server}/{share}"), rest)
    } else if let Some(rest) = path.strip_prefix('/') {
        ("/".into(), rest)
    } else if path.as_bytes().get(1) == Some(&b':') {
        let drive = &path[..2];
        let rest = path.get(2..).unwrap_or("").trim_start_matches('/');
        (format!("{drive}/"), rest)
    } else {
        (String::new(), path)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(without_dots("/w/main/../new"), "/w/new");
        assert_eq!(without_dots("/w/./main/."), "/w/main");
        assert_eq!(without_dots("/w/main/../../x"), "/x");
        assert_eq!(without_dots("a/b/../c"), "a/c");
        assert_eq!(without_dots("../a"), "../a");
        if cfg!(windows) {
            assert_eq!(without_dots(r"C:\w\main\..\new"), "C:/w/new");
            assert_eq!(without_dots("C:/w/main/../new"), "C:/w/new");
            assert_eq!(without_dots("//server/share/a/../b"), "//server/share/b");
        }
    }
}
