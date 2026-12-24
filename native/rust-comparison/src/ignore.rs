//! The rules of .gitignore files, the same way the Odin version applies them:
//! the last matching rule wins, rules in deeper folders win over rules further
//! up, and nothing inside an ignored folder can be brought back.

use crate::fs::join;
use memchr::memmem;
use std::sync::Arc;

struct Rule {
    pattern: Box<[u8]>,
    negated: bool,
    dir_only: bool,
    /// Matches the path from the rule's own folder, not just a name.
    anchored: bool,
    shape: Shape,
}

/// Most patterns are plain names or have one star at an end. Those are
/// compared directly.
enum Shape {
    Wild,
    Exact,
    Starts,
    Ends,
    Contains(Box<memmem::Finder<'static>>),
}

/// The rules of one folder. up leads to the folder above and, last, to the
/// built-in rules.
pub struct Rules {
    up: Option<Arc<Rules>>,
    base: String,
    rules: Vec<Rule>,
}

/// Lowest priority, so a project can bring any of these back with "!".
const BUILT_IN: &str = "node_modules
venv
.venv
.snapshotignore
.vscode/codelapse.json
**/.vscode/codelapse.json
*.backup-*
*.codelapse-tmp*
";

const WILDCARDS: [char; 4] = ['*', '?', '[', '\\'];

pub fn built_in() -> Arc<Rules> {
    parse(None, "", BUILT_IN.as_bytes())
}

pub fn parse(up: Option<Arc<Rules>>, base: &str, text: &[u8]) -> Arc<Rules> {
    let text = String::from_utf8_lossy(text);
    let rules = text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .split('\n')
        .filter_map(parse_rule)
        .collect();
    Arc::new(Rules { up, base: base.to_owned(), rules })
}

fn parse_rule(line: &str) -> Option<Rule> {
    let mut line = line.strip_suffix('\r').unwrap_or(line);
    if line.starts_with('#') {
        return None;
    }
    // Spaces at the end count only when written as "\ ".
    while let Some(shorter) = line.strip_suffix(' ') {
        let slashes = shorter.len() - shorter.trim_end_matches('\\').len();
        if slashes % 2 == 1 {
            break;
        }
        line = shorter;
    }
    let negated = line.starts_with('!');
    line = &line[negated as usize..];
    let dir_only = line.ends_with('/');
    line = &line[..line.len() - dir_only as usize];
    if line.is_empty() {
        return None;
    }
    let anchored = line.contains('/');
    line = line.strip_prefix('/').unwrap_or(line);
    let (shape, pattern) = simplify(line, anchored);
    Some(Rule { pattern: pattern.as_bytes().into(), negated, dir_only, anchored, shape })
}

fn simplify(pattern: &str, anchored: bool) -> (Shape, &str) {
    if !pattern.contains(WILDCARDS) {
        return (Shape::Exact, pattern);
    }
    let inner = pattern.strip_prefix('*').unwrap_or(pattern);
    let core = inner.strip_suffix('*').unwrap_or(inner);
    if anchored || core.contains(WILDCARDS) {
        return (Shape::Wild, pattern);
    }
    match (inner.len() < pattern.len(), core.len() < inner.len()) {
        (true, true) => {
            let finder = memmem::Finder::new(core.as_bytes()).into_owned();
            (Shape::Contains(Box::new(finder)), core)
        }
        (true, false) => (Shape::Ends, core),
        _ => (Shape::Starts, core),
    }
}

impl Rules {
    pub fn ignores(&self, folder: &str, name: &str, is_dir: bool) -> bool {
        let mut path = None;
        let mut next = Some(self);
        while let Some(set) = next {
            for rule in set.rules.iter().rev() {
                if rule.dir_only && !is_dir {
                    continue;
                }
                let subject = if rule.anchored {
                    let path = path.get_or_insert_with(|| join(folder, name)).as_bytes();
                    if set.base.is_empty() { path } else { &path[set.base.len() + 1..] }
                } else {
                    name.as_bytes()
                };
                let matches = match &rule.shape {
                    Shape::Exact => *rule.pattern == *subject,
                    Shape::Starts => subject.starts_with(&rule.pattern),
                    Shape::Ends => subject.ends_with(&rule.pattern),
                    Shape::Contains(finder) => finder.find(subject).is_some(),
                    Shape::Wild => wild_match(&rule.pattern, subject) == Match::Yes,
                };
                if matches {
                    return !rule.negated;
                }
            }
            next = set.up.as_deref();
        }
        false
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Match {
    Yes,
    No,
    /// No longer text can match either, so callers stop trying. This keeps
    /// patterns with many stars from taking exponential time.
    GiveUp,
    GiveUpToDoubleStar,
}

/// Works byte by byte, like git.
fn wild_match(pattern: &[u8], text: &[u8]) -> Match {
    let (mut p, mut t) = (0, 0);
    while p < pattern.len() {
        let pc = pattern[p];
        if t >= text.len() && pc != b'*' {
            return Match::GiveUp;
        }
        match pc {
            b'?' if text[t] == b'/' => return Match::No,
            b'?' => {}
            b'*' => {
                let start = p;
                while pattern.get(p + 1) == Some(&b'*') {
                    p += 1;
                }
                let mut crosses_folders = false;
                if p > start {
                    let before = start == 0 || pattern[start - 1] == b'/';
                    let after = matches!(pattern.get(p + 1), None | Some(b'/'));
                    if before && after {
                        crosses_folders = true;
                        // "**/" also matches no folder at all.
                        if p + 1 < pattern.len()
                            && wild_match(&pattern[p + 2..], &text[t..]) == Match::Yes
                        {
                            return Match::Yes;
                        }
                    }
                }
                let rest = &pattern[p + 1..];
                if rest.is_empty() {
                    return if !crosses_folders && text[t..].contains(&b'/') {
                        Match::GiveUpToDoubleStar
                    } else {
                        Match::Yes
                    };
                }
                loop {
                    match wild_match(rest, &text[t..]) {
                        Match::No => {}
                        Match::GiveUpToDoubleStar if crosses_folders => {}
                        result => return result,
                    }
                    if t >= text.len() {
                        return Match::GiveUp;
                    }
                    if !crosses_folders && text[t] == b'/' {
                        return Match::GiveUpToDoubleStar;
                    }
                    t += 1;
                }
            }
            b'[' => match match_set(pattern, p, text[t]) {
                None => return Match::GiveUp,
                Some((end, matches)) => {
                    if !matches || text[t] == b'/' {
                        return Match::No;
                    }
                    p = end;
                }
            },
            b'\\' => {
                p += 1;
                if pattern.get(p) != Some(&text[t]) {
                    return Match::No;
                }
            }
            _ if pc != text[t] => return Match::No,
            _ => {}
        }
        t += 1;
        p += 1;
    }
    if t == text.len() { Match::Yes } else { Match::No }
}

/// Matches one "[...]" set starting at start and returns where it ends, or
/// None if it is not a valid set.
fn match_set(pattern: &[u8], start: usize, c: u8) -> Option<(usize, bool)> {
    let mut i = start + 1;
    let negated = matches!(pattern.get(i), Some(b'!' | b'^'));
    i += negated as usize;
    let mut matches = false;
    let mut first = true;
    loop {
        let mut low = *pattern.get(i)?;
        if low == b']' && !first {
            return Some((i, matches != negated));
        }
        first = false;
        if low == b'[' && pattern.get(i + 1) == Some(&b':') {
            let rest = &pattern[i + 2..];
            if let Some(close) = memmem::find(rest, b":]") {
                matches |= match_class(&rest[..close], c)?;
                i += close + 4;
                continue;
            }
        }
        if low == b'\\' {
            i += 1;
            low = *pattern.get(i)?;
        }
        let mut high = low;
        if pattern.get(i + 1) == Some(&b'-') && pattern.get(i + 2).is_some_and(|&c| c != b']') {
            i += 2;
            high = pattern[i];
            if high == b'\\' {
                i += 1;
                high = *pattern.get(i)?;
            }
        }
        matches |= (low..=high).contains(&c);
        i += 1;
    }
}

fn match_class(name: &[u8], c: u8) -> Option<bool> {
    Some(match name {
        b"alnum" => c.is_ascii_alphanumeric(),
        b"alpha" => c.is_ascii_alphabetic(),
        b"blank" => c == b' ' || c == b'\t',
        b"cntrl" => c.is_ascii_control(),
        b"digit" => c.is_ascii_digit(),
        b"graph" => c.is_ascii_graphic(),
        b"lower" => c.is_ascii_lowercase(),
        b"print" => c.is_ascii_graphic() || c == b' ',
        b"punct" => c.is_ascii_punctuation(),
        b"space" => c == b' ' || (9..=13).contains(&c),
        b"upper" => c.is_ascii_uppercase(),
        b"xdigit" => c.is_ascii_hexdigit(),
        _ => return None,
    })
}
