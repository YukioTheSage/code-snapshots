//! Differences stored by older versions, made and read back with the jsdiff
//! library. They are correct, but reading them back was not always: a missing
//! newline at the end of a file, or a form feed in it, could come back wrong.
//! The next difference was then made against that wrong text. So there are two
//! ways to read one here: what the file really held, and what the older
//! version took it for.

/// Gives the text the difference was made from. It has to fit exactly: every
/// line it mentions must be where it says. Lines end at "\n" only, as they did
/// when it was made. The "\ No newline" notes can be in the wrong place. Only
/// one after the last line can be relied on, and one is enough.
pub fn apply(base: &str, patch: &str) -> Option<String> {
    let mut out = String::with_capacity(base.len() + patch.len());
    let mut old = base.split_inclusive('\n');
    let mut lines = patch.split_inclusive('\n').peekable();
    let mut at = 1;
    let mut cut_newline = false;
    while let Some(line) = lines.next() {
        let Some(mut numbers) = line.strip_prefix("@@ -") else {
            continue;
        };
        let (mut start, mut old_count) = read_range(&mut numbers)?;
        numbers = numbers.strip_prefix(" +")?;
        let (_, mut new_count) = read_range(&mut numbers)?;
        if old_count == 0 {
            start += 1;
        }
        if start < at {
            return None;
        }
        while at < start {
            out.push_str(old.next()?);
            at += 1;
        }
        let mut last = 0;
        while old_count > 0 || new_count > 0 {
            let line = lines.next()?;
            let mark = line.as_bytes()[0];
            match mark {
                b' ' | b'-' | b'\n' => {
                    let body = if mark == b'\n' { line } else { &line[1..] };
                    let own = old.next()?;
                    if without_end(own) != without_end(body) {
                        return None;
                    }
                    at += 1;
                    old_count -= 1;
                    if mark != b'-' {
                        new_count -= 1;
                        out.push_str(own);
                    }
                }
                b'+' => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(without_end(&line[1..]));
                    out.push('\n');
                    new_count -= 1;
                }
                b'\\' => continue,
                _ => return None,
            }
            last = mark;
        }
        if old_count < 0 || new_count < 0 {
            return None;
        }
        cut_newline = last == b'+' && lines.peek().is_some_and(|line| line.starts_with('\\'));
    }
    out.extend(old);
    if cut_newline && out.ends_with('\n') {
        out.pop();
    }
    Some(out)
}

fn without_end(line: &str) -> &str {
    line.strip_suffix('\n').unwrap_or(line)
}

/// Whether the older version may have read this back wrong.
pub fn may_be_misread(base: &str, patch: &str) -> bool {
    const ENDS: [char; 4] = ['\r', '\u{b}', '\u{c}', '\u{85}'];
    patch.contains("\n\\") || base.contains(ENDS) || patch.contains(ENDS)
}

struct Hunk<'a> {
    old_start: isize,
    old_lines: isize,
    new_lines: isize,
    /// With what ends each line.
    lines: Vec<(&'a str, &'a str)>,
    offset: isize,
}

impl Hunk<'_> {
    fn fits(&self, lines: &[&str], mut at: isize) -> bool {
        for (line, _) in &self.lines {
            if matches!(line.as_bytes().first(), None | Some(b' ' | b'-')) {
                let own = usize::try_from(at).ok().and_then(|at| lines.get(at));
                if own != Some(&line.get(1..).unwrap_or_default()) {
                    return false;
                }
                at += 1;
            }
        }
        true
    }

    /// How far from its place it fits, trying the nearest first.
    fn find(&self, lines: &[&str], first: isize, offset: isize) -> Option<isize> {
        let last = lines.len() as isize - self.old_lines;
        let start = offset + self.old_start - 1;
        if self.fits(lines, start) {
            return Some(0);
        }
        // It has lines to compare, so it cannot fit after the end of the text.
        for away in (start - lines.len() as isize).max(1).. {
            let after = start + away <= last;
            let before = start - away >= first;
            if after && self.fits(lines, start + away) {
                return Some(away);
            }
            if before && self.fits(lines, start - away) {
                return Some(-away);
            }
            if !after && !before {
                break;
            }
        }
        None
    }
}

/// Follows applyPatch and parsePatch of jsdiff 5.2 step by step, mistakes
/// included. Nothing where they gave no text.
pub fn apply_as_before(base: &str, patch: &str) -> Option<String> {
    let mut hunks = read_hunks(patch)?;
    let (mut lines, mut ends) = split(base);

    let (mut first, mut offset) = (0, 0);
    for hunk in &mut hunks {
        offset += hunk.find(&lines, first, offset)?;
        hunk.offset = offset;
        first = offset + hunk.old_start + hunk.old_lines;
    }

    let (mut cut_newline, mut add_newline) = (false, false);
    let mut grown = 0;
    for hunk in &hunks {
        let mut at = hunk.old_start + hunk.offset + grown - 1;
        grown += hunk.new_lines - hunk.old_lines;
        let mut before = "";
        for &(line, end) in &hunk.lines {
            match line.as_bytes().first() {
                None | Some(b' ') => at += 1,
                Some(b'-') => {
                    remove(&mut lines, at);
                    remove(&mut ends, at);
                }
                Some(b'+') => {
                    let spot = place(at, lines.len());
                    lines.insert(spot, &line[1..]);
                    let spot = place(at, ends.len());
                    ends.insert(spot, end);
                    at += 1;
                }
                Some(b'\\') => {
                    cut_newline |= before.starts_with('+');
                    add_newline |= before.starts_with('-');
                }
                _ => {}
            }
            before = line;
        }
    }
    if cut_newline {
        while lines.last() == Some(&"") {
            lines.pop();
            ends.pop();
        }
        if lines.is_empty() {
            return None;
        }
    } else if add_newline {
        lines.push("");
        ends.push("\n");
    }
    let mut out = String::with_capacity(base.len() + patch.len());
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        if i + 1 < lines.len() {
            out.push_str(ends.get(i).unwrap_or(&"undefined"));
        }
    }
    Some(out)
}

/// As in Array.splice, a place below 0 counts from the end.
fn place(at: isize, length: usize) -> usize {
    match usize::try_from(at) {
        Ok(at) => at.min(length),
        Err(_) => length.saturating_sub(at.unsigned_abs()),
    }
}

fn remove(list: &mut Vec<&str>, at: isize) {
    let spot = place(at, list.len());
    if spot < list.len() {
        list.remove(spot);
    }
}

/// The lines and what ends each, which is one less.
fn split(text: &str) -> (Vec<&str>, Vec<&str>) {
    let bytes = text.as_bytes();
    let (mut lines, mut ends) = (Vec::new(), Vec::new());
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        let next = bytes.get(i + 1);
        let width = match bytes[i] {
            b'\n' | 0x0b | 0x0c => 1,
            b'\r' if next == Some(&b'\n') => 2,
            b'\r' => 1,
            0xc2 if next == Some(&0x85) => 2,
            _ => 0,
        };
        if width > 0 {
            lines.push(&text[start..i]);
            ends.push(&text[i..i + width]);
            start = i + width;
        }
        i += width.max(1);
    }
    lines.push(&text[start..]);
    (lines, ends)
}

fn read_hunks(patch: &str) -> Option<Vec<Hunk<'_>>> {
    fn starts_with(line: &str, words: &[&str]) -> bool {
        words.iter().any(|word| {
            line.strip_prefix(word)
                .is_some_and(|rest| rest.starts_with([' ', '\t']))
        })
    }
    let (lines, ends) = split(patch);
    let mut hunks = Vec::new();
    let mut i = 0;
    while i < lines.len() && !starts_with(lines[i], &["---", "+++", "@@"]) {
        i += 1;
    }
    for _ in 0..2 {
        if i < lines.len() && starts_with(lines[i], &["---", "+++"]) {
            i += 1;
        }
    }
    while i < lines.len() && !starts_with(lines[i], &["Index:", "diff", "---", "+++"]) {
        if !lines[i].starts_with("@@") {
            i += 1;
            continue;
        }
        let mut numbers = lines[i].strip_prefix("@@ -").unwrap_or(lines[i]);
        let (mut old_start, mut old_lines) = read_range(&mut numbers)?;
        numbers = numbers.strip_prefix(" +").unwrap_or(numbers);
        let (_, mut new_lines) = read_range(&mut numbers)?;
        if old_lines == 0 {
            old_start += 1;
        }
        i += 1;
        let mut body = Vec::new();
        let (mut added, mut removed) = (0, 0);
        while i < lines.len() {
            let line = lines[i];
            let is_header = line.starts_with("--- ")
                && lines
                    .get(i + 1)
                    .is_some_and(|line| line.starts_with("+++ "))
                && lines.get(i + 2).is_some_and(|line| line.starts_with("@@"));
            if is_header {
                break;
            }
            match line.as_bytes().first() {
                Some(b'+') => added += 1,
                Some(b'-') => removed += 1,
                Some(b' ') => (added, removed) = (added + 1, removed + 1),
                Some(b'\\') => {}
                None if i + 1 < lines.len() => (added, removed) = (added + 1, removed + 1),
                _ => break,
            }
            body.push((line, *ends.get(i).unwrap_or(&"\n")));
            i += 1;
        }
        if added == 0 && new_lines == 1 {
            new_lines = 0;
        }
        if removed == 0 && old_lines == 1 {
            old_lines = 0;
        }
        hunks.push(Hunk {
            old_start,
            old_lines,
            new_lines,
            lines: body,
            offset: 0,
        });
    }
    Some(hunks)
}

/// "12,3", or "12" for one line.
fn read_range(text: &mut &str) -> Option<(isize, isize)> {
    fn read_number(text: &mut &str) -> Option<isize> {
        let end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        // More digits than any file has lines, and then sums cannot overflow.
        let number = text[..end].parse().ok().filter(|_| end < 16)?;
        *text = &text[end..];
        Some(number)
    }
    let start = read_number(text)?;
    let count = match text.strip_prefix(',') {
        Some(rest) => {
            *text = rest;
            read_number(text)?
        }
        None => 1,
    };
    Some((start, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_difference_gives_the_new_text() {
        let patch = "@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n";
        assert_eq!(apply("a\nb\nc\nd\n", patch).unwrap(), "a\nB\nc\nd\n");
        assert_eq!(
            apply_as_before("a\nb\nc\nd\n", patch).unwrap(),
            "a\nB\nc\nd\n"
        );
        assert_eq!(apply("a\nx\nc\n", patch), None);
    }

    #[test]
    fn a_note_about_the_last_newline_counts() {
        let patch = "@@ -1,1 +1,1 @@\n-a\n+b\n\\ No newline at end of file\n";
        assert_eq!(apply("a\n", patch).unwrap(), "b");
    }

    #[test]
    fn nonsense_is_refused_without_a_crash() {
        for patch in [
            "@@ -9,9 +1 @@\n",
            "@@ -1,2 +",
            "@@ -99999999999999999999 +1 @@\n x\n",
            "@@ -1,5 +1,5 @@\n é",
        ] {
            assert_eq!(apply("a\n", patch), None, "{patch:?}");
            let _ = apply_as_before("a\n", patch);
        }
    }
}
