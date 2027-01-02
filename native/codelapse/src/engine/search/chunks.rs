//! Cuts a file into the pieces that searches find: a function, a few small
//! ones, or a part of a large one. This goes by indentation and empty lines, so
//! it works for every language, and an edit only changes the pieces near it.

use super::words::each_name;

/// Bytes. A piece of code this large is about one thing.
const LARGEST: usize = 1500;
/// Smaller neighbours are put together up to this size.
const WANTED: usize = 1000;

/// Lines from 0, end not included.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

struct Line<'a> {
    text: &'a str,
    indent: usize,
    is_blank: bool,
    /// Ends something, so it belongs to what is above it.
    closes: bool,
    /// A comment or an attribute, which belongs to what is below it.
    leads: bool,
}

impl Line<'_> {
    fn new(text: &str) -> Line<'_> {
        let inner = text.trim_start();
        let indent = text[..text.len() - inner.len()]
            .bytes()
            .map(|b| if b == b'\t' { 4 } else { 1 })
            .sum();
        const CLOSERS: [&str; 8] = [
            "end", "else", "elif", "elsif", "except", "finally", "catch", "rescue",
        ];
        const LEADS: [&str; 7] = ["//", "/*", "*", "#", "--", "@", "\"\"\""];
        let word = inner
            .find(|c: char| !c.is_ascii_alphabetic())
            .map_or(inner.trim_end(), |end| &inner[..end]);
        Line {
            text,
            indent,
            is_blank: inner.trim_end().is_empty(),
            closes: inner.starts_with(['}', ')', ']']) || CLOSERS.contains(&word),
            leads: LEADS.iter().any(|lead| inner.starts_with(lead)),
        }
    }
}

pub struct Pieces<'a> {
    lines: Vec<Line<'a>>,
    pub spans: Vec<Span>,
}

pub fn split(text: &str) -> Pieces<'_> {
    let lines: Vec<_> = text.split_inclusive('\n').map(Line::new).collect();
    let mut pieces = Pieces {
        spans: Vec::new(),
        lines,
    };
    let all = Span {
        start: 0,
        end: pieces.lines.len(),
    };
    let mut spans = Vec::new();
    pieces.cut(all, 0, &mut spans);
    spans.retain(|span| {
        pieces.lines[span.start..span.end]
            .iter()
            .any(|line| !line.is_blank)
    });
    pieces.spans = spans;
    pieces
}

impl<'a> Pieces<'a> {
    fn size(&self, span: Span) -> usize {
        self.lines[span.start..span.end]
            .iter()
            .map(|line| line.text.len())
            .sum()
    }

    pub fn lines(&self, span: Span) -> impl Iterator<Item = &'a str> {
        self.lines[span.start..span.end]
            .iter()
            .map(|line| line.text)
    }

    fn cut(&self, span: Span, depth: usize, found: &mut Vec<Span>) {
        const DEEPEST: usize = 40;
        if self.size(span) <= LARGEST || span.end - span.start < 2 {
            found.push(span);
            return;
        }
        let starts = self.starts(span);
        if starts.is_empty() || depth > DEEPEST {
            self.cut_by_size(span, found);
            return;
        }
        let mut open: Option<(Span, usize)> = None;
        let ends = starts.iter().copied().skip(1).chain([span.end]);
        for (start, end) in starts.iter().copied().zip(ends) {
            let part = Span { start, end };
            let size = self.size(part);
            if let Some((last, last_size)) = &mut open
                && *last_size + size <= WANTED
            {
                last.end = end;
                *last_size += size;
                continue;
            }
            found.extend(open.take().map(|(span, _)| span));
            if size <= LARGEST {
                open = Some((part, size));
            } else {
                self.cut(part, depth + 1, found);
            }
        }
        found.extend(open.map(|(span, _)| span));
    }

    /// The first line, and those where something new starts, as far out as there
    /// are any. Empty when there is only the first line.
    fn starts(&self, span: Span) -> Vec<usize> {
        let inside = || span.start + 1..span.end;
        let can_start = |i: usize| {
            let (line, before) = (&self.lines[i], &self.lines[i - 1]);
            !line.is_blank
                && !line.closes
                && (before.is_blank
                    || (!before.leads && (before.closes || before.indent > line.indent)))
        };
        let Some(outer) = inside()
            .filter(|i| can_start(*i))
            .map(|i| self.lines[i].indent)
            .min()
        else {
            return Vec::new();
        };
        let mut starts = vec![span.start];
        starts.extend(inside().filter(|i| can_start(*i) && self.lines[*i].indent == outer));
        starts
    }

    fn cut_by_size(&self, span: Span, found: &mut Vec<Span>) {
        let mut start = span.start;
        let mut size = 0;
        for (i, line) in (span.start..).zip(&self.lines[span.start..span.end]) {
            let more = line.text.len();
            if size > 0 && size + more > WANTED {
                found.push(Span { start, end: i });
                (start, size) = (i, 0);
            }
            size += more;
        }
        found.push(Span {
            start,
            end: span.end,
        });
    }

    /// The first lines of what a piece is in, such as its class: the lines
    /// above it with less and less indentation.
    pub fn around(&self, span: Span) -> Vec<&'a str> {
        const FARTHEST: usize = 3000;
        const MOST: usize = 4;
        let first = self.lines[span.start..span.end]
            .iter()
            .find(|line| !line.is_blank);
        let mut indent = first.map_or(0, |line| line.indent);
        let mut around = Vec::new();
        for line in self.lines[..span.start].iter().rev().take(FARTHEST) {
            if indent == 0 || around.len() == MOST {
                break;
            }
            if !line.is_blank && line.indent < indent {
                indent = line.indent;
                if !line.closes && !line.leads {
                    around.push(line.text);
                }
            }
        }
        around
    }
}

/// Calls each for the names that a line of code defines, as far as that can be
/// told without knowing the language.
pub fn each_definition<'a>(line: &'a str, mut each: impl FnMut(&'a str)) {
    const KEYWORDS: [&str; 30] = [
        "class",
        "module",
        "defmodule",
        "def",
        "defp",
        "defmacro",
        "interface",
        "struct",
        "enum",
        "trait",
        "type",
        "func",
        "function",
        "object",
        "fn",
        "fun",
        "package",
        "namespace",
        "protocol",
        "record",
        "typedef",
        "union",
        "impl",
        "const",
        "let",
        "var",
        "val",
        "macro",
        "data",
        "newtype",
    ];
    /// Followed by brackets, but no function.
    const CONTROL: [&str; 14] = [
        "if", "for", "while", "switch", "catch", "return", "match", "with", "elif", "until",
        "unless", "foreach", "using", "lock",
    ];
    const WORDS: usize = 7;
    let line = line.trim();
    if line.len() > 300 || Line::new(line).leads && !line.starts_with("#define") {
        return;
    }
    // What is in quotes or after the first bracket defines nothing.
    let body = line
        .strip_prefix("func (")
        .and_then(|rest| rest.split_once(')'));
    if let Some((_, rest)) = body {
        let mut first = true;
        each_name(rest, |name| {
            if std::mem::take(&mut first) {
                each(name);
            }
        });
        return;
    }
    let head = &line[..line.find(['(', '"', '\'', '=', '{']).unwrap_or(line.len())];
    let mut last = "";
    let mut count = 0;
    let mut found = false;
    each_name(head, |name| {
        count += 1;
        let is_keyword = KEYWORDS.contains(&name);
        if count <= WORDS && !is_keyword && KEYWORDS.contains(&last) {
            each(name);
            found = true;
        }
        last = name;
    });
    // "public int size() {" and "render() {"
    let opens = line.ends_with('{') || line.ends_with(") =>");
    let is_call = line[head.len()..].starts_with('(');
    if !found && opens && is_call && head.ends_with(last) && !last.is_empty() {
        let mut first = "";
        each_name(head, |name| {
            if first.is_empty() {
                first = name;
            }
        });
        if !CONTROL.contains(&last) && !CONTROL.contains(&first) && !head.contains('.') {
            each(last);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Vec<Span> {
        split(text).spans
    }

    fn function(name: &str, lines: usize) -> String {
        let body = "    let something = other_thing(name);\n".repeat(lines);
        format!("/// Says what it does.\nfn {name}() {{\n{body}}}\n\n")
    }

    #[test]
    fn functions_stay_whole_and_edits_stay_local() {
        let before = [function("a", 20), function("b", 30), function("c", 25)].concat();
        let spans = cut(&before);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[1].start, 24);
        // One more line in the first moves the others, and leaves them alone.
        let after = [function("a", 21), function("b", 30), function("c", 25)].concat();
        let moved = cut(&after);
        assert_eq!(moved[1].start, 25);
        assert_eq!(moved[2].end - moved[2].start, spans[2].end - spans[2].start);
    }

    #[test]
    fn small_ones_go_together_and_large_ones_apart() {
        let small = (0..4).map(|i| function(&format!("f{i}"), 2));
        assert_eq!(cut(&small.collect::<String>()).len(), 1);
        let methods: String = (0..5)
            .map(|i| {
                format!(
                    "    def m{i}(self):\n{}\n",
                    "        self.work(1, 2, 3)\n".repeat(30)
                )
            })
            .collect();
        let class = format!("class Big:\n{methods}");
        let pieces = split(&class);
        assert!(pieces.spans.len() >= 5);
        let last = *pieces.spans.last().unwrap();
        assert_eq!(pieces.around(last), ["class Big:\n"]);
    }

    #[test]
    fn every_line_is_in_one_piece() {
        for text in [
            "",
            "\n",
            "x",
            "x\n\n\n",
            &"word\n".repeat(2000),
            &"  }\n".repeat(900),
        ] {
            let mut next = 0;
            for span in split(text).spans {
                assert!(span.start >= next && span.end > span.start);
                next = span.end;
            }
            assert!(next <= text.split_inclusive('\n').count());
        }
    }

    #[test]
    fn definitions_are_told_from_uses() {
        let names = |line| {
            let mut names = Vec::new();
            each_definition(line, |name| names.push(name));
            names
        };
        assert_eq!(
            names("export async function loadAll(a: string) {"),
            ["loadAll"]
        );
        assert_eq!(names("pub struct Store<'a> {"), ["Store"]);
        assert_eq!(
            names("func (s *Server) Listen(port int) error {"),
            ["Listen"]
        );
        assert_eq!(names("    public static int size(List a) {"), ["size"]);
        assert_eq!(names("  async render() {"), ["render"]);
        assert_eq!(names("const limit = 5;"), ["limit"]);
        for line in [
            "if (ready) {",
            "} else if (x) {",
            "list.forEach((x) => {",
            "// class of",
            "return new Map() {",
        ] {
            assert_eq!(names(line), [""; 0], "{line}");
        }
    }
}
