//! How what one folder changed goes together with what another one did. This says what
//! an agent has to know before it writes something that a merge will not like.

use super::copies::others::{Content, Theirs};
use super::names::{Touch, Touched, added, can_mean, touched};
use super::objects::sha256;
use crate::diff::{Edit, LineDiff, merge};
use crate::util::hex;
use std::cell::OnceCell;
use std::collections::BTreeSet;

/// How the two versions of a file stand to each other.
#[derive(PartialEq, Eq, Debug)]
pub enum Standing {
    /// Everything that is new there is here as well.
    Same,
    /// The other one has something new, which goes together with this one.
    News,
    /// Both changed the same. These changes of the other one do not fit, by name.
    Clash(Vec<String>),
}

/// Compares a file as it is here, or would be, with the version of the other folder.
pub fn standing(theirs: &Theirs, mine: &Content) -> Standing {
    if *mine == theirs.after || *mine == theirs.before {
        return if *mine == theirs.after {
            Standing::Same
        } else {
            Standing::News
        };
    }
    let whole = || Standing::Clash(vec![name_of(&["whole", &theirs.path])]);
    let empty = Content::Text(String::new());
    let before = match &theirs.before {
        Content::None => &empty,
        before => before,
    };
    let texts = (before.text(), theirs.after.text(), mine.text());
    let (Some(before), Some(after), Some(mine)) = texts else {
        return whole();
    };
    if let Some(merged) = merge(before, mine, after) {
        return if merged == mine {
            Standing::Same
        } else {
            Standing::News
        };
    }
    let clashing = changes(before, after)
        .into_iter()
        .filter(|(_, alone)| merge(before, mine, alone).is_none())
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    if clashing.is_empty() {
        whole()
    } else {
        Standing::Clash(clashing)
    }
}

fn name_of(parts: &[&str]) -> String {
    hex(&sha256(parts.join("\0").as_bytes())[..8])
}

/// Every single change between two texts: a name for it, and the old text with only
/// that one made.
fn changes(before: &str, after: &str) -> Vec<(String, String)> {
    const MOST: usize = 100;
    let diff = LineDiff::new(before, after, false);
    let hunks = diff.hunks(0);
    let (old, new): (Vec<&str>, Vec<&str>) = (
        before.split_inclusive('\n').collect(),
        after.split_inclusive('\n').collect(),
    );
    let made = hunks.iter().take(MOST).map(|hunk| {
        let (from, to) = (
            old[hunk.old.clone()].concat(),
            new[hunk.new.clone()].concat(),
        );
        let alone = [
            &old[..hunk.old.start].concat(),
            &to,
            &old[hunk.old.end..].concat(),
        ];
        (name_of(&[&from, &to]), alone.map(String::as_str).concat())
    });
    made.collect()
}

/// Names what the other folder did to a file, so that nobody hears it twice.
pub fn print_of(theirs: &Theirs) -> String {
    let text = |content: &Content| content.text().unwrap_or("-").to_owned();
    let new_name = theirs.renamed.clone().unwrap_or_default();
    let diff = changes(&text(&theirs.before), &text(&theirs.after));
    let names: Vec<&str> = diff.iter().map(|(name, _)| &name[..]).collect();
    name_of(&[&new_name, &names.concat()])
}

fn is_prose(path: &str) -> bool {
    let end = path.rsplit_once('.').map_or("", |(_, end)| end);
    let kinds = ["adoc", "markdown", "md", "rst", "txt"];
    kinds.iter().any(|kind| end.eq_ignore_ascii_case(kind))
}

/// A name that one side uses now, and the other one changed.
pub struct Use {
    pub name: String,
    /// It is gone or defined in another way, and not only something inside it.
    pub is_certain: bool,
}

/// A change of a file, by whoever. What has to be found out about it is kept, as it is
/// compared with many others.
pub struct Change<'a> {
    path: &'a str,
    /// Nothing if there is no text to compare.
    texts: Option<(&'a str, &'a str)>,
    touched: OnceCell<Touched<'a>>,
    added: OnceCell<BTreeSet<&'a str>>,
}

impl<'a> Change<'a> {
    pub fn new(path: &'a str, before: &'a Content, after: &'a Content) -> Change<'a> {
        let text = |content: &'a Content| match content {
            Content::None => Some(""),
            other => other.text(),
        };
        Change {
            path,
            texts: text(before).zip(text(after)),
            touched: OnceCell::new(),
            added: OnceCell::new(),
        }
    }

    pub fn of(theirs: &'a Theirs) -> Change<'a> {
        Change::new(&theirs.path, &theirs.before, &theirs.after)
    }

    pub fn path(&self) -> &'a str {
        self.path
    }

    /// Whether it begins to use any name at all.
    pub fn adds_names(&self) -> bool {
        !is_prose(self.path) && !self.added().is_empty()
    }

    pub fn touched(&self) -> &Touched<'a> {
        let find = || {
            self.texts
                .map_or_else(Touched::new, |(old, new)| touched(old, new))
        };
        self.touched.get_or_init(find)
    }

    fn added(&self) -> &BTreeSet<&'a str> {
        let find = || {
            self.texts
                .map_or_else(BTreeSet::new, |(old, new)| added(old, new))
        };
        self.added.get_or_init(find)
    }

    /// What this one begins to use of what another one changed.
    pub fn uses(&self, other: &Change) -> Vec<Use> {
        let (Some((_, text)), Some((old, _))) = (self.texts, other.texts) else {
            return Vec::new();
        };
        // "prompt" in a list of changes is a word and not a use.
        if is_prose(self.path) {
            return Vec::new();
        }
        // To look for a few names is much faster than to compare the texts.
        if let Some(touched) = other.touched.get()
            && !touched.keys().any(|name| text.contains(name))
        {
            return Vec::new();
        }
        let can_mean = can_mean(self.path, text, other.path);
        let names = self.added().iter().copied();
        let names: Vec<&str> = names
            .filter(|name| old.contains(name) && can_mean(name))
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let touched = other.touched();
        let used = names.into_iter().filter_map(|name| {
            Some(Use {
                name: name.to_owned(),
                is_certain: *touched.get(name)? == Touch::Itself,
            })
        });
        used.collect()
    }
}

/// The changed lines with a few around them, and at most so many bytes.
pub fn show_changes(before: &str, after: &str, most: usize) -> String {
    const AROUND: usize = 2;
    let diff = LineDiff::new(before, after, false);
    let mut out = String::new();
    let mut left_out = 0;
    for hunk in diff.hunks(AROUND) {
        let mut lines = vec![hunk.header()];
        diff.lines(&hunk, |edit, text, _| {
            let mark = match edit {
                Edit::Same => ' ',
                Edit::Delete => '-',
                Edit::Insert => '+',
            };
            lines.push(format!("{mark}{}", text.trim_end_matches('\r')));
        });
        for line in lines {
            if left_out > 0 || out.len() + line.len() > most {
                left_out += 1;
            } else {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    if left_out > 0 {
        out.push_str(&format!("... and {left_out} more lines\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Content {
        Content::Text(text.into())
    }

    fn file(before: Content, after: Content) -> Theirs {
        Theirs {
            path: "a.js".into(),
            before,
            after,
            renamed: None,
        }
    }

    #[test]
    fn only_the_same_lines_clash() {
        let base = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let theirs = file(
            text(base),
            text(&base.replace('2', "two").replace('8', "eight")),
        );
        let with = |mine: &str| standing(&theirs, &text(mine));
        assert_eq!(with(base), Standing::News);
        assert_eq!(with(&base.replace('5', "five")), Standing::News);
        assert_eq!(with(theirs.after.text().unwrap()), Standing::Same);
        let more = theirs.after.text().unwrap().replace('5', "five");
        assert_eq!(with(&more), Standing::Same);

        let Standing::Clash(first) = with(&base.replace('2', "zwei")) else {
            panic!("it is a clash");
        };
        assert_eq!(first.len(), 1);
        // More changes elsewhere are not another clash.
        let after = theirs.after.text().unwrap().replace('5', "five");
        let theirs = file(text(base), text(&after));
        let again = standing(
            &theirs,
            &text(&base.replace('2', "zwei").replace('8', "acht")),
        );
        let Standing::Clash(both) = again else {
            panic!("it is a clash");
        };
        assert!(both.len() == 2 && both.contains(&first[0]));
    }

    #[test]
    fn files_that_are_new_or_gone_clash_too() {
        let clashes = |theirs: &Theirs, mine| matches!(standing(theirs, &mine), Standing::Clash(_));
        let gone = file(text("1\n"), Content::None);
        assert!(clashes(&gone, text("2\n")));
        assert_eq!(standing(&gone, &text("1\n")), Standing::News);
        assert_eq!(standing(&gone, &Content::None), Standing::Same);
        let new = file(Content::None, text("1\n"));
        assert!(clashes(&new, text("2\n")));
        assert_eq!(standing(&new, &Content::None), Standing::News);
        let changed = file(text("1\n"), text("2\n"));
        assert!(clashes(&changed, Content::None));
        assert!(clashes(&changed, Content::Unread));
    }

    #[test]
    fn long_changes_are_cut_short() {
        let old: String = (0..100).map(|i| format!("{i}\n")).collect();
        let shown = show_changes(&old, "new\n", 60);
        assert!(
            shown.len() < 120 && shown.ends_with("more lines\n"),
            "{shown}"
        );
        assert_eq!(show_changes("1\n", "2\n", 60), "@@ -1,1 +1,1 @@\n-1\n+2\n");
    }

    #[test]
    fn a_use_counts_only_if_it_is_new_and_meant() {
        let before = "export function getUser() {\n  return 1;\n}\nexport function slug() {}\n";
        let after = "export function fetchUser() {\n  return 1;\n}\n";
        let users = file(text(before), text(after));
        let used = |path, before: &str, after: &str| {
            let (before, after) = (text(before), text(after));
            let change = Change::new(path, &before, &after);
            let used = |known: bool| {
                let users = Change {
                    path: "src/users.js",
                    ..Change::of(&users)
                };
                if known {
                    users.touched();
                }
                let used = change.uses(&users).into_iter();
                used.map(|one| one.name).collect::<Vec<_>>()
            };
            // What is known already only makes it faster.
            assert_eq!(used(true), used(false));
            used(false)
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
            Vec::<String>::new()
        );
        // Without an import, only a name that nobody else would use.
        assert_eq!(used("src/a.js", "", "getUser(slug());\n"), ["getUser"]);
        assert_eq!(
            used("src/a.py", "", "getUser(slug())\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            used("src/a.js", "", "function getUser() {}\ngetUser();\n"),
            Vec::<String>::new()
        );
    }
}
