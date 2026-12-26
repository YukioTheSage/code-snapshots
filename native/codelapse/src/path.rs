//! Paths are text with forward slashes on every system. Inside a snapshot they
//! start at the workspace; everywhere else they are full paths.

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

/// Whether name can be one part of a path inside a snapshot.
pub fn is_valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\0'])
        && !(cfg!(windows) && name.contains(['\\', ':']))
}

/// Windows opens ".git" under other names too: it drops dots and spaces at the
/// end, and "GIT~1" is the short name.
pub fn is_git_name(name: &str) -> bool {
    if cfg!(windows) {
        let name = name.trim_end_matches(['.', ' ']);
        return name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case("git~1");
    }
    name.eq_ignore_ascii_case(".git")
}

/// Whether a path from a stored file can be used inside the workspace.
pub fn is_safe(path: &str) -> bool {
    path.split('/')
        .all(|part| is_valid_name(part) && !is_git_name(part))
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

    #[test]
    fn a_folder_does_not_hold_its_neighbour() {
        assert!(is_under("a/b", "a") && is_under("a", "a") && is_under("a", ""));
        assert!(!is_under("ab", "a") && !is_under("a", "a/b"));
    }
}
