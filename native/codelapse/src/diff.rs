//! Differences between two texts, line by line.

use hashbrown::HashMap;
use std::borrow::Cow;
use std::fmt::Write;
use std::ops::Range;

/// Unchanged lines around a change in a unified diff.
const CONTEXT: usize = 4;
/// Past this many changed lines the middle is shown as replaced as a whole.
const MAX_STEPS: usize = 2000;

/// The text in data, unless it holds something else.
pub fn as_text(data: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(data).ok()?;
    (!text.contains('\0')).then_some(text)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    Same,
    Delete,
    Insert,
}

pub struct LineDiff<'a> {
    old: Vec<Line<'a>>,
    new: Vec<Line<'a>>,
    pub edits: Vec<Edit>,
}

#[derive(PartialEq)]
struct Line<'a> {
    text: Cow<'a, str>,
    /// The last line can lack its line break. It then differs from one that
    /// has it.
    is_open: bool,
}

fn split(text: &str) -> Vec<Line<'_>> {
    text.split_inclusive('\n')
        .map(|line| {
            let text = line.strip_suffix('\n');
            Line {
                is_open: text.is_none(),
                text: text.unwrap_or(line).into(),
            }
        })
        .collect()
}

/// The same lines with every run of spaces as one, and no matter how they end.
fn squeeze(lines: &[Line]) -> Vec<Line<'static>> {
    let squeeze = |line: &Line| Line {
        text: line
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .into(),
        is_open: false,
    };
    lines.iter().map(squeeze).collect()
}

/// How many lines were added and removed.
pub fn count(old: &str, new: &str) -> (usize, usize) {
    let diff = LineDiff::new(old, new, false);
    (diff.count(Edit::Insert), diff.count(Edit::Delete))
}

/// Changes that are close together, with the lines around them. Lines count
/// from 0.
pub struct Hunk {
    pub edits: Range<usize>,
    pub old: Range<usize>,
    pub new: Range<usize>,
}

impl Hunk {
    /// Line numbers as diff prints them: from 1, or the line before an empty
    /// side.
    pub fn starts(&self) -> (usize, usize) {
        let start = |side: &Range<usize>| side.start + usize::from(!side.is_empty());
        (start(&self.old), start(&self.new))
    }

    pub fn header(&self) -> String {
        let (old, new) = self.starts();
        format!("@@ -{old},{} +{new},{} @@", self.old.len(), self.new.len())
    }
}

impl<'a> LineDiff<'a> {
    pub fn new(old: &'a str, new: &'a str, ignore_whitespace: bool) -> LineDiff<'a> {
        let (old, new) = (split(old), split(new));
        let edits = if ignore_whitespace {
            compare(&squeeze(&old), &squeeze(&new))
        } else {
            compare(&old, &new)
        };
        LineDiff { old, new, edits }
    }

    pub fn count(&self, kind: Edit) -> usize {
        self.edits.iter().filter(|edit| **edit == kind).count()
    }

    /// For each line of the new text, which one it was in the old text. Nothing for the
    /// lines that were added.
    pub fn origins(&self) -> Vec<Option<usize>> {
        let mut origins = Vec::with_capacity(self.new.len());
        let mut old = 0;
        for edit in &self.edits {
            match edit {
                Edit::Same => origins.push(Some(old)),
                Edit::Insert => origins.push(None),
                Edit::Delete => {}
            }
            old += usize::from(*edit != Edit::Insert);
        }
        origins
    }

    /// The changes, with this many unchanged lines around them.
    pub fn hunks(&self, around: usize) -> Vec<Hunk> {
        let mut hunks = Vec::new();
        // Where the next hunk can begin.
        let (mut at, mut old, mut new) = (0, 0, 0);
        while let Some(skip) = self.edits[at..].iter().position(|edit| *edit != Edit::Same) {
            let first = at + skip;
            let lead = skip.min(around);
            // A hunk ends at a run of unchanged lines too long to bridge.
            let (mut end, mut same) = (first, 0);
            for (i, edit) in self.edits.iter().enumerate().skip(first) {
                if *edit != Edit::Same {
                    (end, same) = (i + 1, 0);
                    continue;
                }
                same += 1;
                if same > around * 2 {
                    break;
                }
            }
            let edits = first - lead..self.edits.len().min(end + around);
            let count = |kind| {
                self.edits[edits.clone()]
                    .iter()
                    .filter(|edit| **edit != kind)
                    .count()
            };
            let (old_start, new_start) = (old + skip - lead, new + skip - lead);
            old = old_start + count(Edit::Insert);
            new = new_start + count(Edit::Delete);
            at = edits.end;
            hunks.push(Hunk {
                edits,
                old: old_start..old,
                new: new_start..new,
            });
        }
        hunks
    }

    /// Calls each(edit, line, is_open) for the lines of a hunk.
    pub fn lines(&self, hunk: &Hunk, mut each: impl FnMut(Edit, &str, bool)) {
        let (mut old, mut new) = (hunk.old.start, hunk.new.start);
        for &edit in &self.edits[hunk.edits.clone()] {
            let line = if edit == Edit::Delete {
                &self.old[old]
            } else {
                &self.new[new]
            };
            old += usize::from(edit != Edit::Insert);
            new += usize::from(edit != Edit::Delete);
            each(edit, &line.text, line.is_open);
        }
    }
}

/// Lines of the old text, and the lines that took their place.
struct Region {
    old: Range<usize>,
    new: Range<usize>,
}

impl LineDiff<'_> {
    fn regions(&self) -> Vec<Region> {
        let hunks = self.hunks(0).into_iter();
        hunks
            .map(|Hunk { old, new, .. }| Region { old, new })
            .collect()
    }
}

/// A part of two texts that were put together.
enum Part<'x, 'a> {
    /// Both agree on it, or only one of them changed it.
    One(&'x [Line<'a>]),
    /// Both changed it, in different ways.
    Both(&'x [Line<'a>], &'x [Line<'a>]),
}

/// Where a side is in its changes.
struct Side {
    regions: std::iter::Peekable<std::vec::IntoIter<Region>>,
    /// How far its lines are behind those of the old text, so far.
    shift: isize,
}

impl Side {
    fn new(diff: &LineDiff) -> Side {
        Side {
            regions: diff.regions().into_iter().peekable(),
            shift: 0,
        }
    }

    /// Its line that stands where this one of the old text does.
    fn place(&self, old: usize) -> usize {
        old.saturating_add_signed(self.shift)
    }

    /// Goes past the next change if it is one of these lines, or right next to
    /// them. Returns where it ends in the old text.
    fn pass(&mut self, end: usize) -> Option<usize> {
        let region = self.regions.next_if(|region| region.old.start <= end)?;
        self.shift = region.new.end as isize - region.old.end as isize;
        Some(region.old.end)
    }
}

fn parts<'x, 'a>(a: &'x LineDiff<'a>, b: &'x LineDiff<'a>) -> Vec<Part<'x, 'a>> {
    let mut parts = Vec::new();
    let mut at = 0;
    let (mut side_a, mut side_b) = (Side::new(a), Side::new(b));
    loop {
        let next = [side_a.regions.peek(), side_b.regions.peek()];
        let starts = next.into_iter().flatten().map(|region| region.old.start);
        let Some(start) = starts.min() else { break };
        let from = (side_a.place(start), side_b.place(start));
        let (mut end, mut by_a, mut by_b) = (start, false, false);
        // What one side changed can reach into what the other did.
        loop {
            if let Some(further) = side_a.pass(end) {
                (end, by_a) = (end.max(further), true);
            } else if let Some(further) = side_b.pass(end) {
                (end, by_b) = (end.max(further), true);
            } else {
                break;
            }
        }
        let of_a = &a.new[from.0..side_a.place(end)];
        let of_b = &b.new[from.1..side_b.place(end)];
        parts.push(Part::One(&a.old[at..start]));
        match (by_a, by_b) {
            (true, true) => {
                let same = |pair: &(&Line, &Line)| pair.0 == pair.1;
                let head = of_a.iter().zip(of_b).take_while(same).count();
                let (rest_a, rest_b) = (&of_a[head..], &of_b[head..]);
                let tail = rest_a.iter().rev().zip(rest_b.iter().rev());
                let tail = tail.take_while(same).count();
                let (in_a, in_b) = (rest_a.len() - tail, rest_b.len() - tail);
                parts.push(Part::One(&of_a[..head]));
                if in_a + in_b > 0 {
                    parts.push(Part::Both(&rest_a[..in_a], &rest_b[..in_b]));
                }
                parts.push(Part::One(&rest_a[in_a..]));
            }
            (true, _) => parts.push(Part::One(of_a)),
            _ => parts.push(Part::One(of_b)),
        }
        at = end;
    }
    parts.push(Part::One(&a.old[at..]));
    parts
}

/// Puts two changes of the same text together. Nothing if both changed the same
/// lines, or lines right next to each other, in different ways: which of them
/// counts is not for a program to say.
pub fn merge(base: &str, a: &str, b: &str) -> Option<String> {
    merged(base, a, b, false)
}

/// The same, but where both changed the same lines it takes the first version.
pub fn merge_or_first(base: &str, a: &str, b: &str) -> String {
    merged(base, a, b, true).unwrap_or_else(|| a.to_owned())
}

fn merged(base: &str, a: &str, b: &str, first_wins: bool) -> Option<String> {
    let (a, b) = (LineDiff::new(base, a, false), LineDiff::new(base, b, false));
    let mut lines: Vec<&Line> = Vec::new();
    for part in parts(&a, &b) {
        match part {
            Part::One(same) => lines.extend(same),
            Part::Both(first, _) if first_wins => lines.extend(first),
            Part::Both(..) => return None,
        }
    }
    let last = lines.len().saturating_sub(1);
    let mut out = String::with_capacity(base.len());
    for (i, line) in lines.into_iter().enumerate() {
        out.push_str(&line.text);
        if !line.is_open {
            out.push('\n');
        } else if i != last {
            return None;
        }
    }
    Some(out)
}

/// Like merge, but where both changed the same lines it keeps both versions, one
/// after the other, between lines that name them.
pub fn merge_with_both(base: &str, a: &str, b: &str, names: [&str; 2]) -> String {
    let end = if a.contains("\r\n") { "\r\n" } else { "\n" };
    let (a, b) = (LineDiff::new(base, a, false), LineDiff::new(base, b, false));
    let mut out = String::with_capacity(base.len());
    let add = |out: &mut String, lines: &[Line]| {
        for line in lines {
            // Something can come after a last line that had no line break.
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(end);
            }
            out.push_str(&line.text);
            if !line.is_open {
                out.push('\n');
            }
        }
    };
    let mark = |out: &mut String, text: String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(end);
        }
        out.push_str(&text);
        out.push_str(end);
    };
    for part in parts(&a, &b) {
        match part {
            Part::One(same) => add(&mut out, same),
            Part::Both(of_a, of_b) => {
                mark(&mut out, format!("{BOTH_START} {}", names[0]));
                add(&mut out, of_a);
                mark(&mut out, "=======".into());
                add(&mut out, of_b);
                mark(&mut out, format!("{BOTH_END} {}", names[1]));
            }
        }
    }
    out
}

/// The lines around two versions, as git writes them. Editors know them.
pub const BOTH_START: &str = "<<<<<<<";
pub const BOTH_END: &str = ">>>>>>>";

/// Takes the version of one side wherever merge_with_both left two. Nothing if the lines
/// around them are not as it wrote them, so that it is not clear what belongs where.
pub fn take_side(text: &str, names: [&str; 2], first: bool) -> Option<String> {
    let start = format!("{BOTH_START} {}", names[0]);
    let end = format!("{BOTH_END} {}", names[1]);
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    // Outside, or in the first or the second version.
    let mut place = 0;
    for line in text.split_inclusive('\n') {
        let mark = line.trim_end();
        let next = match place {
            0 if mark == start => 1,
            1 if mark == "=======" => 2,
            2 if mark == end => 0,
            _ if mark == start || mark == end || place != 0 && mark == "=======" => return None,
            _ => {
                if place == 0 || first == (place == 1) {
                    out.push_str(line);
                }
                continue;
            }
        };
        found = true;
        place = next;
    }
    (found && place == 0).then_some(out)
}

/// How much of two texts is the same, from 0 to 1, going by whole lines in any order.
pub fn likeness(a: &str, b: &str) -> f64 {
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 0.0;
    }
    let mut lines: HashMap<&str, usize> = HashMap::new();
    for line in a.lines() {
        *lines.entry(line).or_default() += 1;
    }
    let mut same = 0;
    for line in b.lines() {
        if let Some(left) = lines.get_mut(line).filter(|left| **left > 0) {
            *left -= 1;
            same += line.len() + 1;
        }
    }
    (same as f64 / longest as f64).min(1.0)
}

/// In the layout of today's CLI.
pub fn unified(path: &str, old: &str, new: &str) -> String {
    let diff = LineDiff::new(old, new, false);
    let mut out = format!(
        "Index: {path}\n===================================================================\n--- {path}\n+++ {path}\n"
    );
    for hunk in diff.hunks(CONTEXT) {
        let _ = writeln!(out, "{}", hunk.header());
        diff.lines(&hunk, |edit, text, is_open| {
            out.push(match edit {
                Edit::Same => ' ',
                Edit::Delete => '-',
                Edit::Insert => '+',
            });
            out.push_str(text);
            out.push('\n');
            if is_open {
                out.push_str("\\ No newline at end of file\n");
            }
        });
    }
    out
}

/// Myers' algorithm on what is left after the common start and end.
fn compare(a: &[Line], b: &[Line]) -> Vec<Edit> {
    let start = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[start..], &b[start..]);
    let tail = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&a[..a.len() - tail], &b[..b.len() - tail]);

    let mut edits = vec![Edit::Same; start];
    match shortest_path(a, b) {
        Some(middle) => edits.extend(middle),
        None => {
            edits.resize(edits.len() + a.len(), Edit::Delete);
            edits.resize(edits.len() + b.len(), Edit::Insert);
        }
    }
    edits.resize(edits.len() + tail, Edit::Same);
    edits
}

/// Nothing if it takes too many steps.
fn shortest_path(a: &[Line], b: &[Line]) -> Option<Vec<Edit>> {
    let limit = (a.len() + b.len()).min(MAX_STEPS);
    // How far each diagonal k = x - y has come, at place(k), and the same after
    // every step.
    let place = |k: isize| (limit as isize + 1 + k) as usize;
    let mut reach = vec![0; 2 * limit + 3];
    let mut trace: Vec<Vec<usize>> = Vec::new();
    let mut solved = None;
    'search: for d in 0..=limit as isize {
        for k in (-d..=d).step_by(2) {
            let (left, right) = (reach[place(k - 1)], reach[place(k + 1)]);
            let mut x = if k == -d || (k != d && left < right) {
                right
            } else {
                left + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < a.len() && y < b.len() && a[x] == b[y] {
                (x, y) = (x + 1, y + 1);
            }
            reach[place(k)] = x;
            if x >= a.len() && y >= b.len() {
                solved = Some(d);
                break 'search;
            }
        }
        trace.push(reach[place(-d)..=place(d)].to_vec());
    }

    // Back from the end to the start.
    let mut edits = Vec::new();
    let (mut x, mut y) = (a.len(), b.len());
    for d in (1..=solved?).rev() {
        let before = &trace[d as usize - 1];
        let reached = |k: isize| usize::try_from(k + d - 1).ok().and_then(|i| before.get(i));
        let k = x as isize - y as isize;
        let is_insert = k == -d || (k != d && reached(k - 1) < reached(k + 1));
        let from_k = if is_insert { k + 1 } else { k - 1 };
        let from_x = *reached(from_k).expect("the way here started somewhere");
        let same = x - from_x - usize::from(!is_insert);
        edits.resize(edits.len() + same, Edit::Same);
        edits.push(if is_insert {
            Edit::Insert
        } else {
            Edit::Delete
        });
        x = from_x;
        y = (from_x as isize - from_k) as usize;
    }
    edits.resize(edits.len() + x, Edit::Same);
    edits.reverse();
    Some(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_different_places_are_put_together() {
        let base = "1\n2\n3\n4\n5\n6\n7";
        let merged = |a, b| merge(base, a, b);
        assert_eq!(
            merged("1\nA\n2\n3\n4\n5\n6\n7", "1\n2\n3\n4\nB\n6\n7").as_deref(),
            Some("1\nA\n2\n3\n4\nB\n6\n7")
        );
        // The end without a line break counts as a change of the last line.
        assert_eq!(
            merged("2\n3\n4\n5\n6\n7", "1\n2\n3\n4\n5\n6\n7\n").as_deref(),
            Some("2\n3\n4\n5\n6\n7\n")
        );
        assert_eq!(merged(base, base).as_deref(), Some(base));
        let same = "1\n2\nX\n4\n5\n6\n7";
        assert_eq!(merged(same, same).as_deref(), Some(same));
    }

    #[test]
    fn changes_of_the_same_lines_are_not_put_together() {
        let base = "1\n2\n3\n4\n";
        for (a, b) in [
            ("1\nA\n3\n4\n", "1\nB\n3\n4\n"),
            ("1\nA\n3\n4\n", "1\n2\nB\n4\n"),
            ("1\nA\n3\n4\n", "1\n3\n4\n"),
            ("1\n2\n3\n4\nA\n", "1\n2\n3\n4\nB\n"),
            ("", "1\nB\n3\n4\n"),
        ] {
            assert_eq!(merge(base, a, b), None, "{a:?} and {b:?}");
            assert_eq!(merge(base, b, a), None, "{b:?} and {a:?}");
        }
    }

    #[test]
    fn both_versions_are_kept_where_two_changes_meet() {
        let both = |base, a, b| merge_with_both(base, a, b, ["mine", "theirs"]);
        assert_eq!(
            both(
                "1\n2\n3\n4\n5\n6\n",
                "0\n1\n2\nA\n4\n5\n6\n",
                "1\n2\nB\n4\n5\n"
            ),
            "0\n1\n2\n<<<<<<< mine\nA\n=======\nB\n>>>>>>> theirs\n4\n5\n"
        );
        // Without a line break at the end, and with those of Windows.
        assert_eq!(
            both("a\r\nb", "a\r\nc", "a\r\nd"),
            "a\r\n<<<<<<< mine\r\nc\r\n=======\r\nd\r\n>>>>>>> theirs\r\n"
        );
        // Lines that both added are there once.
        assert_eq!(
            both("", "x\n1\ny\n", "x\n2\ny\n"),
            "x\n<<<<<<< mine\n1\n=======\n2\n>>>>>>> theirs\ny\n"
        );
        // One change of many lines can meet several small ones.
        assert_eq!(
            both("1\n2\n3\n4\n5\n", "A\n5\n", "1\nB\n3\nC\n5\n"),
            "<<<<<<< mine\nA\n=======\n1\nB\n3\nC\n>>>>>>> theirs\n5\n"
        );
    }

    #[test]
    fn one_of_two_versions_can_be_taken() {
        let names = ["mine", "theirs"];
        for (base, a, b) in [
            ("1\n2\n3\n4\n5\n", "A\n2\n3\n4\nX\n", "B\n2\n3\n4\nY\n"),
            ("a\r\nb\r\n", "a\r\nc\r\n", "a\r\nd\r\n"),
            ("1\n2\n", "1\n", "1\nB\n"),
        ] {
            let both = merge_with_both(base, a, b, names);
            assert_eq!(take_side(&both, names, true).as_deref(), Some(a));
            assert_eq!(take_side(&both, names, false).as_deref(), Some(b));
        }
        // What only one side changed stays, whichever version is taken.
        let both = merge_with_both("1\n2\n3\n4\n", "A\n2\n3\n4\n", "B\n2\n3\nZ\n", names);
        assert_eq!(
            take_side(&both, names, true).as_deref(),
            Some("A\n2\n3\nZ\n")
        );
        for unclear in [
            "no marks\n",
            "<<<<<<< mine\na\n",
            "<<<<<<< mine\na\n=======\nb\n=======\nc\n>>>>>>> theirs\n",
            "a\n=======\nb\n>>>>>>> theirs\n",
        ] {
            assert_eq!(take_side(unclear, names, true), None, "{unclear:?}");
        }
    }

    #[test]
    fn likeness_goes_by_lines() {
        assert_eq!(likeness("a\nb\n", "b\na\n"), 1.0);
        assert_eq!(likeness("a\nb\n", "c\nd\n"), 0.0);
        assert_eq!(likeness("a\nb\nc\nd\n", "a\nb\nx\ny\n"), 0.5);
        assert_eq!(likeness("", ""), 0.0);
    }

    #[test]
    fn a_merge_with_an_unchanged_side_is_the_other_side() {
        let mut state = 7u32;
        let mut text = |lines: usize| {
            let mut line = || {
                state = state.wrapping_mul(1103515245).wrapping_add(12345);
                ["a\n", "b\n", "c\n", "\n"][(state >> 16) as usize % 4]
            };
            (0..lines).map(|_| line()).collect::<String>()
        };
        for i in 0..200 {
            let (old, new) = (text(i % 13), text(i % 11));
            assert_eq!(merge(&old, &new, &old).as_deref(), Some(&new[..]));
            assert_eq!(merge(&old, &old, &new).as_deref(), Some(&new[..]));
        }
    }

    /// Follows the edits and returns what they turn old into.
    fn apply(old: &str, new: &str) -> String {
        let diff = LineDiff::new(old, new, false);
        let mut out = String::new();
        let (mut x, mut y) = (0, 0);
        for edit in &diff.edits {
            let line = match edit {
                Edit::Delete => {
                    x += 1;
                    continue;
                }
                Edit::Same => {
                    x += 1;
                    y += 1;
                    &diff.old[x - 1]
                }
                Edit::Insert => {
                    y += 1;
                    &diff.new[y - 1]
                }
            };
            out.push_str(&line.text);
            if !line.is_open {
                out.push('\n');
            }
        }
        assert_eq!((x, y), (diff.old.len(), diff.new.len()));
        out
    }

    #[test]
    fn edits_lead_from_the_old_text_to_the_new_one() {
        let texts = [
            "",
            "a\n",
            "a",
            "a\nb\nc\n",
            "b\na\nc",
            "\n\n",
            "x\ny\na\nb\nq\nc\nz\n",
            "a\nb\nc",
        ];
        for old in texts {
            for new in texts {
                assert_eq!(apply(old, new), new, "{old:?}");
            }
        }
        let long = |step: usize| {
            (0..9000)
                .map(|i| format!("{}\n", i * step))
                .collect::<String>()
        };
        assert_eq!(apply(&long(1), &long(3)), long(3));
    }

    #[test]
    fn a_unified_diff_has_the_known_layout() {
        let old: String = (1..=30).map(|i| format!("{i}\n")).collect();
        let new = old.replace("\n5\n", "\nfive\n").replace("30\n", "30");
        let diff = unified("f", &old, &new);
        let lines: Vec<_> = diff.lines().collect();
        assert_eq!(lines[4], "@@ -1,9 +1,9 @@");
        assert_eq!(lines[14], " 9");
        assert_eq!(lines[15], "@@ -26,5 +26,5 @@");
        assert_eq!(lines[20..], ["-30", "+30", "\\ No newline at end of file"]);
        assert!(unified("f", "", "a\n").contains("@@ -0,0 +1,1 @@"));
    }

    #[test]
    fn spaces_can_be_ignored() {
        let diff = LineDiff::new("a  b\nc\n", "a b\n c", true);
        assert_eq!(diff.edits, [Edit::Same, Edit::Same]);
    }
}
