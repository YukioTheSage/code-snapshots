//! The rules of .gitignore files, as git applies them: the last matching rule
//! wins, rules in deeper folders win over rules further up, and nothing inside
//! an ignored folder can be brought back.

use crate::path::join;
use memchr::memmem;
use std::borrow::Cow;
use std::sync::Arc;

struct Rule {
    /// In lower case when names that differ only in case are the same.
    pattern: Box<[u8]>,
    negated: bool,
    dir_only: bool,
    /// Matches the path from the rule's own folder, not just a name.
    anchored: bool,
    /// The name that every match has, if an anchored pattern ends in a plain one.
    last: Option<Box<[u8]>>,
    shape: Shape,
}

/// Most patterns are plain names or have one star at an end. Those are
/// compared directly.
enum Shape {
    /// Trying one out takes long, so what every match contains is looked for first.
    Wild(Option<Box<memmem::Finder<'static>>>),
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
    /// For a file further up than the workspace: the way from its folder down to
    /// the workspace. base is empty then.
    above: String,
    rules: Vec<Rule>,
    /// Whether names that differ only in case are the same.
    fold_case: bool,
}

/// These hold settings of CodeLapse, so a restore must not change them.
pub const OWN_FILES: [&str; 2] = [".snapshotignore", ".vscode/codelapse.json"];

/// Lowest priority, so a project can bring any of these back with "!".
/// "files restore" names its copies like app.ts.backup-2026-01-31T10-00-00-000Z.
const BUILT_IN: &str = "node_modules
venv
.venv
.snapshotignore
.vscode/codelapse.json
**/.vscode/codelapse.json
*.backup-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T*
*.codelapse-tmp*
";

const WILDCARDS: [char; 4] = ['*', '?', '[', '\\'];

fn parse(text: &[u8], fold_case: bool) -> Vec<Rule> {
    let text = String::from_utf8_lossy(text);
    let lines = text.strip_prefix('\u{feff}').unwrap_or(&text).split('\n');
    lines
        .filter_map(|line| parse_rule(line, fold_case))
        .collect()
}

fn parse_rule(line: &str, fold_case: bool) -> Option<Rule> {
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
    // A set such as [A-Z] would change its meaning in lower case, so wild_match
    // sees to that itself.
    let folded = line.to_lowercase();
    let line = if fold_case && !line.contains('[') {
        &folded
    } else {
        line
    };
    let (shape, pattern) = simplify(line, anchored, fold_case);
    let last = pattern.rsplit('/').next().unwrap_or(pattern);
    let has_plain_end = anchored && !last.contains(WILDCARDS) && !pattern.contains(['[', '\\']);
    Some(Rule {
        last: has_plain_end.then(|| last.as_bytes().into()),
        pattern: pattern.as_bytes().into(),
        negated,
        dir_only,
        anchored,
        shape,
    })
}

/// The longest text that is in everything a pattern matches. What comes after a set
/// or a backslash is not looked at.
fn needed(pattern: &str, fold_case: bool) -> Option<Box<memmem::Finder<'static>>> {
    let plain = pattern.split(['[', '\\']).next().unwrap_or_default();
    // "**/" also matches no folder at all, and then its slash is not there.
    let parts = plain.split(['*', '?']).map(|part| part.trim_matches('/'));
    let longest = parts.max_by_key(|part| part.len())?;
    let mut text = longest.as_bytes().to_vec();
    if fold_case {
        text.make_ascii_lowercase();
    }
    let finder = || Box::new(memmem::Finder::new(&text).into_owned());
    (!text.is_empty()).then(finder)
}

fn simplify(pattern: &str, anchored: bool, fold_case: bool) -> (Shape, &str) {
    if !pattern.contains(WILDCARDS) {
        return (Shape::Exact, pattern);
    }
    let inner = pattern.strip_prefix('*').unwrap_or(pattern);
    let core = inner.strip_suffix('*').unwrap_or(inner);
    if anchored || core.contains(WILDCARDS) {
        return (Shape::Wild(needed(pattern, fold_case)), pattern);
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
    pub fn built_in(fold_case: bool) -> Arc<Rules> {
        Arc::new(Rules {
            up: None,
            base: String::new(),
            above: String::new(),
            rules: parse(BUILT_IN.as_bytes(), fold_case),
            fold_case,
        })
    }

    pub fn none(fold_case: bool) -> Arc<Rules> {
        Arc::new(Rules {
            up: None,
            base: String::new(),
            above: String::new(),
            rules: Vec::new(),
            fold_case,
        })
    }

    /// These rules with those of a file in the folder base on top.
    pub fn with(self: &Arc<Rules>, base: &str, text: &[u8]) -> Arc<Rules> {
        Arc::new(Rules {
            up: Some(self.clone()),
            base: base.to_owned(),
            above: String::new(),
            rules: parse(text, self.fold_case),
            fold_case: self.fold_case,
        })
    }

    /// These rules with those of a file further up than the workspace on top.
    pub fn with_above(self: &Arc<Rules>, above: &str, text: &[u8]) -> Arc<Rules> {
        Arc::new(Rules {
            up: Some(self.clone()),
            base: String::new(),
            above: if self.fold_case {
                above.to_lowercase()
            } else {
                above.to_owned()
            },
            rules: parse(text, self.fold_case),
            fold_case: self.fold_case,
        })
    }

    pub fn ignores(&self, folder: &str, name: &str, is_dir: bool) -> bool {
        if self.fold_case {
            self.find(&folder.to_lowercase(), &name.to_lowercase(), is_dir)
        } else {
            self.find(folder, name, is_dir)
        }
    }

    fn find(&self, folder: &str, name: &str, is_dir: bool) -> bool {
        let mut path = None;
        let mut next = Some(self);
        while let Some(set) = next {
            let mut longer = None;
            for rule in set.rules.iter().rev() {
                if rule.dir_only && !is_dir {
                    continue;
                }
                if rule
                    .last
                    .as_ref()
                    .is_some_and(|last| **last != *name.as_bytes())
                {
                    continue;
                }
                let subject = if rule.anchored {
                    let path = path.get_or_insert_with(|| join(folder, name));
                    if set.above.is_empty() {
                        below(path, &set.base, set.fold_case)
                    } else {
                        let longer = longer.get_or_insert_with(|| join(&set.above, path));
                        longer.as_bytes()
                    }
                } else {
                    name.as_bytes()
                };
                if rule.matches(subject, set.fold_case) {
                    return !rule.negated;
                }
            }
            next = set.up.as_deref();
        }
        false
    }
}

/// The rest of a path under base.
fn below<'a>(path: &'a str, base: &str, fold_case: bool) -> &'a [u8] {
    // A letter can take more bytes in lower case.
    let base = if fold_case {
        Cow::from(base.to_lowercase())
    } else {
        base.into()
    };
    let start = if base.is_empty() { 0 } else { base.len() + 1 };
    path.as_bytes().get(start..).unwrap_or_default()
}

impl Rule {
    fn matches(&self, subject: &[u8], fold_case: bool) -> bool {
        match &self.shape {
            Shape::Exact => *self.pattern == *subject,
            Shape::Starts => subject.starts_with(&self.pattern),
            Shape::Ends => subject.ends_with(&self.pattern),
            Shape::Contains(finder) => finder.find(subject).is_some(),
            Shape::Wild(needed) => {
                let is_possible = |needed: &memmem::Finder| needed.find(subject).is_some();
                needed.as_deref().is_none_or(is_possible)
                    && wild_match(&self.pattern, subject, fold_case) == Match::Yes
            }
        }
    }
}

/// Whether one pattern matches a whole text, for trying patterns out.
pub fn matches(pattern: &str, text: &str, fold_case: bool) -> bool {
    wild_match(pattern.as_bytes(), text.as_bytes(), fold_case) == Match::Yes
}

fn fold(c: u8, fold_case: bool) -> u8 {
    if fold_case { c.to_ascii_lowercase() } else { c }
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
fn wild_match(pattern: &[u8], text: &[u8], fold_case: bool) -> Match {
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
                            && wild_match(&pattern[p + 2..], &text[t..], fold_case) == Match::Yes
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
                    match wild_match(rest, &text[t..], fold_case) {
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
            b'[' => match match_set(pattern, p, text[t], fold_case) {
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
                let wanted = pattern.get(p).map(|&c| fold(c, fold_case));
                if wanted != Some(fold(text[t], fold_case)) {
                    return Match::No;
                }
            }
            _ if fold(pc, fold_case) != fold(text[t], fold_case) => return Match::No,
            _ => {}
        }
        t += 1;
        p += 1;
    }
    if t == text.len() {
        Match::Yes
    } else {
        Match::No
    }
}

/// Matches one "[...]" set starting at start and returns where it ends, or
/// None if it is not a valid set.
fn match_set(pattern: &[u8], start: usize, c: u8, fold_case: bool) -> Option<(usize, bool)> {
    let c = fold(c, fold_case);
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
                matches |= match_class(&rest[..close], c, fold_case)?;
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
        let set = low..=high;
        matches |= set.contains(&c) || (fold_case && set.contains(&c.to_ascii_uppercase()));
        i += 1;
    }
}

fn match_class(name: &[u8], c: u8, fold_case: bool) -> Option<bool> {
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
        b"upper" => c.is_ascii_uppercase() || (fold_case && c.is_ascii_lowercase()),
        b"xdigit" => c.is_ascii_hexdigit(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_stars_do_not_take_for_ever() {
        let pattern = "a*".repeat(40) + "b";
        assert!(!matches(&pattern, &"a".repeat(200), false));
    }

    #[test]
    fn case_only_matters_where_the_drive_says_so() {
        for (rule, name) in [
            ("Build", "bUILD"),
            ("*.LOG", "a.log"),
            ("[A-C]x", "bX"),
            ("Ü", "ü"),
        ] {
            let ignores = |fold_case| {
                let rules = Rules::built_in(fold_case).with("Sub", rule.as_bytes());
                rules.ignores("Sub", name, false)
            };
            assert!(ignores(true), "{rule}");
            assert!(!ignores(false), "{rule}");
        }
        let rules = Rules::built_in(true).with("SUB", b"/Dir/*.txt");
        assert!(rules.ignores("sub/dir", "A.TXT", false));
    }

    #[test]
    fn a_shortcut_finds_what_trying_the_pattern_out_finds() {
        let mut state = 1u32;
        let mut pick = |parts: &[&'static str]| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            parts[(state >> 16) as usize % parts.len()]
        };
        let parts = [
            "a", "b", "A", "/", "/", "*", "**", "**/", "/**/", "?", "[ab]", "\\a",
        ];
        let mut found = 0;
        for _ in 0..50_000 {
            let line: String = (0..5).map(|_| pick(&parts)).collect();
            let folder = pick(&["", "a", "b/a", "a/b"]);
            let name = pick(&["a", "b", "ab", "ba", "A"]);
            for fold_case in [false, true] {
                let Some(rule) = parse_rule(&line, fold_case) else {
                    continue;
                };
                let folded = |text: &str| match fold_case {
                    true => text.to_lowercase(),
                    false => text.to_owned(),
                };
                let subject = match rule.anchored {
                    true => folded(&join(folder, name)),
                    false => folded(name),
                };
                let pattern = line.strip_suffix('/').unwrap_or(&line);
                let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
                let expected = matches(&folded(pattern), &subject, fold_case);
                let rules = Rules::none(fold_case).with("", line.as_bytes());
                assert_eq!(
                    rules.ignores(folder, name, true),
                    expected,
                    "{line} {subject}"
                );
                found += usize::from(expected);
            }
        }
        assert!(found > 2_000);
    }
}
