//! Which names a change of a file is about: the functions, types and values that are
//! gone or changed, and those that use them. It reads the lines of a text without
//! knowing the language, so it can miss some and name others for nothing. Nothing may
//! depend on it that has to be right.

use crate::diff::{Edit, LineDiff};
use crate::path::{base_name, parent};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Function,
    /// A class, a module and such, whose parts have names of their own.
    Container,
    Value,
}

#[derive(Debug)]
struct Definition<'a> {
    name: &'a str,
    kind: Kind,
    lines: Range<usize>,
}

/// How a change touches a name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Touch {
    /// Something inside it is another now, or something that it uses.
    Inside,
    /// It is gone, or the line that defines it is another.
    Itself,
}

pub type Touched<'a> = BTreeMap<&'a str, Touch>;

fn is_in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| is_in_word(c) && !c.is_numeric())
}

/// The words of a text that can be names.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !is_in_word(c))
        .filter(|word| is_name(word))
}

fn first_word(text: &str) -> &str {
    let end = text.find(|c: char| !is_in_word(c));
    &text[..end.unwrap_or(text.len())]
}

/// What a line defines, if it does.
fn defined(line: &str) -> Option<(&str, Kind)> {
    const BEFORE: [&str; 25] = [
        "abstract",
        "async",
        "crate",
        "data",
        "declare",
        "default",
        "export",
        "extern",
        "final",
        "global",
        "inline",
        "internal",
        "local",
        "open",
        "override",
        "private",
        "protected",
        "pub",
        "public",
        "readonly",
        "sealed",
        "static",
        "suspend",
        "unsafe",
        "virtual",
    ];
    const FUNCTIONS: [&str; 6] = ["def", "fn", "fun", "func", "function", "proc"];
    const CONTAINERS: [&str; 12] = [
        "class",
        "enum",
        "impl",
        "interface",
        "mod",
        "module",
        "namespace",
        "object",
        "record",
        "struct",
        "trait",
        "type",
    ];
    const VALUES: [&str; 4] = ["const", "let", "val", "var"];
    const NEVER: [&str; 20] = [
        "assert", "await", "case", "catch", "do", "elif", "else", "except", "for", "foreach", "if",
        "import", "match", "new", "return", "super", "switch", "try", "while", "with",
    ];

    let mut rest = line.trim_start();
    if let Some(name) = rest.strip_prefix("#define ") {
        return Some((first_word(name.trim_start()), Kind::Value));
    }
    loop {
        let word = first_word(rest);
        let after = &rest[word.len()..];
        if !BEFORE.contains(&word) || !after.starts_with([' ', '(', '\t']) {
            break;
        }
        // "pub(crate)"
        let after = match after.strip_prefix('(').and_then(|inner| inner.find(')')) {
            Some(end) => &after[end + 2..],
            None => after,
        };
        rest = after.trim_start();
    }
    let holds_function = |text: &str| {
        let text = text.trim_start();
        text.contains("=>") || text.starts_with("function") || text.starts_with("lambda")
    };
    let word = first_word(rest);
    let next = rest[word.len()..].trim_start_matches(['*', ' ', '\t']);
    let named = |text: &'_ str| {
        let name = first_word(text).len();
        is_name(&text[..name]).then_some(name)
    };
    if FUNCTIONS.contains(&word) {
        // Go puts what the function belongs to in front.
        let next = match next.strip_prefix('(').and_then(|inner| inner.find(')')) {
            Some(end) => next[end + 2..].trim_start(),
            None => next,
        };
        return named(next).map(|end| (&next[..end], Kind::Function));
    }
    let is_value = VALUES.contains(&word);
    if CONTAINERS.contains(&word) || is_value {
        let next = next.strip_prefix("mut ").unwrap_or(next);
        // "const fn name"
        if let Some(rest) = next.strip_prefix("fn ").filter(|_| is_value) {
            return named(rest).map(|end| (&rest[..end], Kind::Function));
        }
        if let Some(end) = named(next) {
            let value = next[end..].split_once('=').map_or("", |(_, value)| value);
            let kind = match is_value {
                false => Kind::Container,
                true if holds_function(value) => Kind::Function,
                true => Kind::Value,
            };
            return Some((&next[..end], kind));
        }
    }
    if NEVER.contains(&word) {
        return None;
    }
    // "price: 3", "\"price\": 3" and "price = 3"
    let bare = rest.trim_start_matches(['"', '\'']);
    let name = first_word(bare);
    let after = bare[name.len()..].trim_start_matches(['"', '\'']);
    let after = after.trim_start();
    let is_set = (after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>"))
        || (after.starts_with(':') && !after.starts_with("::"));
    if is_name(name) && is_set {
        let is_function = holds_function(&after[1..]);
        let kind = if is_function {
            Kind::Function
        } else {
            Kind::Value
        };
        return Some((name, kind));
    }
    // "int price(int count) {" and "price(count) {"
    let end = rest.trim_end();
    if let Some((head, _)) = rest.split_once('(').filter(|_| end.ends_with('{')) {
        let head = head.trim_end();
        let name = head.rsplit(|c: char| !is_in_word(c)).next()?;
        let is_plain = !head.contains(['=', '.', ')', '"', '\'']);
        let has_never = words(head).any(|word| NEVER.contains(&word));
        if is_name(name) && is_plain && !has_never {
            return Some((name, Kind::Function));
        }
    }
    None
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn definitions(text: &str) -> Vec<Definition<'_>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        let Some((name, kind)) = defined(line).filter(|(name, _)| !name.is_empty()) else {
            continue;
        };
        // It goes on for as long as the lines stand further in.
        let mut end = start + 1;
        for (i, next) in lines.iter().enumerate().skip(start + 1) {
            let bare = next.trim_start();
            if bare.is_empty() || indent(next) > indent(line) {
                continue;
            }
            if indent(next) == indent(line) && bare.starts_with(['}', ')', ']']) {
                end = i + 1;
                // ") {" goes on.
                if bare.trim_end().ends_with(['{', '(', '[']) {
                    continue;
                }
            } else if indent(next) == indent(line) && bare.starts_with('{') {
                continue;
            } else {
                end = i;
            }
            break;
        }
        if end == start + 1 && lines[start + 1..].iter().all(|next| indent(next) > 0) {
            end = lines.len();
        }
        while end > start + 1 && lines[end - 1].trim().is_empty() {
            end -= 1;
        }
        found.push(Definition {
            name,
            kind,
            lines: start..end,
        });
    }
    found
}

/// What a line belongs to: the outermost function around it, as what is inside one
/// cannot be used elsewhere, or else what is nearest to it.
fn owner<'a, 'b>(all: &'b [Definition<'a>], line: usize) -> Option<&'b Definition<'a>> {
    let around = || all.iter().filter(|one| one.lines.contains(&line));
    let mut functions = around().filter(|one| one.kind == Kind::Function);
    functions.next().or_else(|| around().next_back())
}

fn is_comment(line: &str) -> bool {
    let line = line.trim();
    line.is_empty()
        || ["//", "/*", "*", "# ", "--", "<!--"]
            .iter()
            .any(|start| line.starts_with(start))
}

/// The names in a file that a change of it touches. New ones are not among them.
pub fn touched<'a>(before: &'a str, after: &'a str) -> Touched<'a> {
    let (old, new) = (definitions(before), definitions(after));
    let known: BTreeSet<&str> = old.iter().map(|one| one.name).collect();
    let left: BTreeSet<&str> = new.iter().map(|one| one.name).collect();
    let mut touched = Touched::new();
    let touch = |touched: &mut Touched<'a>, name: &'a str, how: Touch| {
        let now = touched.entry(name).or_insert(how);
        *now = how.max(*now);
    };
    for name in known.difference(&left) {
        touch(&mut touched, name, Touch::Itself);
    }
    let diff = LineDiff::new(before, after, true);
    let (old_lines, new_lines): (Vec<_>, Vec<_>) =
        (before.lines().collect(), after.lines().collect());
    for hunk in diff.hunks(0) {
        let sides = [(&old, &old_lines, hunk.old), (&new, &new_lines, hunk.new)];
        for (all, lines, changed) in sides {
            for line in
                changed.filter(|line| lines.get(*line).is_some_and(|text| !is_comment(text)))
            {
                let Some(owner) = owner(all, line).filter(|one| known.contains(one.name)) else {
                    continue;
                };
                let how = if owner.lines.start == line {
                    Touch::Itself
                } else {
                    Touch::Inside
                };
                touch(&mut touched, owner.name, how);
            }
        }
    }
    // Whatever uses one of them may do something else now.
    let mut uses: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (i, line) in new_lines.iter().enumerate() {
        if let Some(owner) = owner(&new, i).filter(|one| known.contains(one.name)) {
            uses.entry(owner.name).or_default().extend(words(line));
        }
    }
    loop {
        let more: Vec<&str> = uses
            .iter()
            .filter(|(name, _)| !touched.contains_key(*name))
            .filter(|(_, words)| words.iter().any(|word| touched.contains_key(word)))
            .map(|(name, _)| *name)
            .collect();
        if more.is_empty() {
            return touched;
        }
        for name in more {
            touch(&mut touched, name, Touch::Inside);
        }
    }
}

/// Which of the touched names, from the file at of, a change of another file begins to
/// use.
pub fn newly_used<'a>(
    touched: &Touched<'a>,
    of: &str,
    path: &str,
    before: &str,
    after: &str,
) -> Vec<(&'a str, Touch)> {
    /// A name that is shorter is likely to be used for other things too.
    const LONG: usize = 6;
    if touched.is_empty() {
        return Vec::new();
    }
    let diff = LineDiff::new(before, after, true);
    let (mut added, mut removed) = (BTreeSet::new(), BTreeSet::new());
    let mut texts = Vec::new();
    for hunk in diff.hunks(0) {
        diff.lines(&hunk, |edit, line, _| texts.push((edit, line.to_owned())));
    }
    for (edit, line) in &texts {
        match edit {
            Edit::Insert if !is_comment(line) => added.extend(words(line)),
            Edit::Delete => removed.extend(words(line)),
            _ => {}
        }
    }
    let own: BTreeSet<&str> = definitions(after).iter().map(|one| one.name).collect();
    let ending = |path: &str| {
        base_name(path)
            .rsplit_once('.')
            .map(|(_, end)| end.to_owned())
    };
    let names_file = names_file(after, of);
    let is_meant = |name: &str| {
        !own.contains(name) && (names_file || name.len() >= LONG && ending(path) == ending(of))
    };
    let used = touched.iter();
    used.filter(|(name, _)| added.contains(*name) && !removed.contains(*name))
        .filter(|(name, _)| is_meant(name))
        .map(|(name, how)| (*name, *how))
        .collect()
}

/// Whether a text names a file, as an import does.
fn names_file(text: &str, path: &str) -> bool {
    const PLAIN: [&str; 5] = ["index", "mod", "main", "lib", "__init__"];
    let name = base_name(path);
    let mut stem = name.split('.').next().unwrap_or(name);
    if PLAIN.contains(&stem) && !parent(path).is_empty() {
        stem = base_name(parent(path));
    }
    if stem.is_empty() {
        return false;
    }
    let is_apart = |c: Option<char>| c.is_none_or(|c| !is_in_word(c) && c != '-');
    text.match_indices(stem).any(|(at, _)| {
        is_apart(text[..at].chars().next_back()) && is_apart(text[at + stem.len()..].chars().next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(before: &str, after: &str) -> Vec<(String, bool)> {
        let touched = touched(before, after);
        let all = touched.iter();
        all.map(|(name, how)| ((*name).to_owned(), *how == Touch::Itself))
            .collect()
    }

    fn itself(name: &str) -> (String, bool) {
        (name.to_owned(), true)
    }

    fn inside(name: &str) -> (String, bool) {
        (name.to_owned(), false)
    }

    #[test]
    fn lines_that_define_something_are_known() {
        let kind = |line| defined(line);
        for (line, name) in [
            ("export async function getUser(id) {", "getUser"),
            ("pub(crate) const fn size(&self) -> usize {", "size"),
            ("func (s *Store) Open(name string) error {", "Open"),
            ("    def total(self, items):", "total"),
            ("const slug = (text) => text.trim();", "slug"),
            ("  static int price(int count) {", "price"),
            ("  render() {", "render"),
        ] {
            assert_eq!(kind(line), Some((name, Kind::Function)), "{line}");
        }
        for (line, name) in [
            ("PRICE = 3", "PRICE"),
            ("  \"price\": 3,", "price"),
            ("export const prices = {", "prices"),
            ("#define LIMIT 4", "LIMIT"),
            ("let mut count = 0;", "count"),
        ] {
            assert_eq!(kind(line), Some((name, Kind::Value)), "{line}");
        }
        assert_eq!(kind("pub struct Store {"), Some(("Store", Kind::Container)));
        for line in [
            "if (a) {",
            "return price(3)",
            "getUser(3);",
            "} else {",
            "",
            "a == b",
            "}",
        ] {
            assert_eq!(kind(line), None, "{line}");
        }
    }

    #[test]
    fn only_what_a_change_is_about_is_named() {
        let text = "const prices = {\n  tea: 3,\n};\n\nexport function price(name) {\n  return prices[name];\n}\n\nexport function title(name) {\n  let text = name;\n  return text;\n}\n";
        let change = |from: &str, to: &str| names(text, &text.replace(from, to));
        assert_eq!(
            change("return text", "return text.trim()"),
            [inside("title")]
        );
        assert_eq!(
            change("price(name)", "price(name, count)"),
            [itself("price")]
        );
        assert_eq!(change("title", "heading"), [itself("title")]);
        // The value, and through it the function that uses it.
        assert_eq!(
            change("prices = {", "prices = { all: 1,"),
            [inside("price"), itself("prices")]
        );
        assert_eq!(change("tea: 3", "tea: 300"), [itself("tea")]);
        // New ones, comments and spaces are nothing that anybody relies on.
        assert_eq!(
            names(
                text,
                &format!("{text}\nexport function other() {{\n  return 1;\n}}\n")
            ),
            []
        );
        assert_eq!(change("  return text", "  // why\n    return  text"), []);
    }

    #[test]
    fn a_new_method_does_not_touch_its_class() {
        let class = "class Cart:\n    def total(self):\n        return 1\n";
        let more = format!("{class}\n    def count(self):\n        return 2\n");
        assert_eq!(names(class, &more), []);
        assert_eq!(
            names(class, &class.replace("return 1", "return 3")),
            [inside("total")]
        );
    }

    #[test]
    fn a_use_counts_only_if_it_is_new_and_meant() {
        let before = "export function getUser() {\n  return 1;\n}\nexport function slug() {}\n";
        let touched = touched(before, "export function fetchUser() {\n  return 1;\n}\n");
        let used = |path, before: &str, after: &str| {
            let used = newly_used(&touched, "src/users.js", path, before, after);
            used.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let import = "import { getUser, slug } from './users.js';\n";
        assert_eq!(
            used("src/a.js", "", &format!("{import}slug();\n")),
            ["getUser", "slug"]
        );
        assert_eq!(
            used("src/a.js", import, &format!("{import}slug();\n")),
            ["slug"]
        );
        // It was used before, so whoever changed it had to look here.
        assert_eq!(
            used("src/a.js", "getUser(1);\n", "getUser(2);\n"),
            Vec::<&str>::new()
        );
        // Without an import, only a name that nobody else would use.
        assert_eq!(used("src/a.js", "", "getUser(slug());\n"), ["getUser"]);
        assert_eq!(
            used("src/a.py", "", "getUser(slug())\n"),
            Vec::<&str>::new()
        );
        assert_eq!(
            used("src/a.js", "", "function getUser() {}\ngetUser();\n"),
            Vec::<&str>::new()
        );
    }
}
