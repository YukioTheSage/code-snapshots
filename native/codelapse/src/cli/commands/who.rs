//! Who wrote which lines, in words for people at a terminal. Programs get the same as JSON.

use crate::cli::agents;
use crate::dates;
use crate::json::{self, Object};
use crate::util::now_ms;
use serde_json::Value;
use std::collections::HashMap;

/// A file can be long, so its lines are only shown if somebody named a few of them.
const MOST_SHOWN: usize = 30;
/// Characters of a request or an answer.
const LONGEST: usize = 300;

/// The same as the answer of `why`. `lines` are those that were asked for, or empty for all.
pub fn in_words(answer: &Object, lines: &[&str]) -> String {
    let answer = Value::from(answer.clone());
    let parts = json::list(&answer, "parts");
    let file = plain(json::text(&answer, "file"));
    if parts.is_empty() {
        return format!("{file} is empty.");
    }
    let requests = in_order(parts, json::list(&answer, "requests"));
    let asked = Asked::of(&requests);
    let first = number(&parts[0], "startLine");
    let is_shown = !lines.is_empty() && lines.len() <= MOST_SHOWN;
    let mut out = vec![file, String::new()];
    for part in parts {
        let (start, end) = (number(part, "startLine"), number(part, "endLine"));
        let place = match start == end {
            true => format!("Line {start}"),
            false => format!("Lines {start} to {end}"),
        };
        out.push(format!("{place}: {}", asked.who(part)));
        if is_shown {
            let code = lines.iter().enumerate();
            let code = code.skip(start - first).take(end + 1 - start);
            out.extend(code.map(|(i, line)| format!("  {:>4} | {}", first + i, plain(line))));
        }
    }
    for (i, request) in requests.iter().enumerate() {
        let name = title_of(json::text(request, "agent"));
        let at = when(integer(request, "timestamp"));
        out.push(String::new());
        out.push(format!("Request {}, to {name} {at}:", i + 1));
        out.push(format!("  {}", in_short(json::text(request, "request"))));
        let said = in_short(json::text(request, "answer"));
        if !said.is_empty() {
            out.push(format!("  It answered: {said}"));
        }
        out.push(format!(
            "  To take back all that was done for it: codelapse agent undo {}",
            plain(json::text(request, "id"))
        ));
    }
    if parts
        .iter()
        .any(|part| json::text(part, "by") == "agent" && !is_certain(part))
    {
        out.push(String::new());
        out.push(
            "\"Probably\" means that several agents were at work at that moment, so it can be from another one."
                .into(),
        );
    }
    let note = json::text(&answer, "note");
    if !note.is_empty() {
        out.extend([String::new(), plain(note)]);
    }
    out.join("\n")
}

/// The requests as the lines need them, so that the first one is that of the first line.
fn in_order<'a>(parts: &[Value], requests: &'a [Value]) -> Vec<&'a Value> {
    let place = |request: &Value| {
        let id = json::text(request, "id");
        let mut ids = parts.iter().map(|part| json::text(part, "requestId"));
        ids.position(|other| other == id).unwrap_or(parts.len())
    };
    let mut requests: Vec<&Value> = requests.iter().collect();
    requests.sort_by_key(|request| place(request));
    requests
}

/// Requests by their ID, with the number that each has in the answer.
struct Asked<'a>(HashMap<&'a str, usize>);

impl Asked<'_> {
    fn of<'a>(requests: &[&'a Value]) -> Asked<'a> {
        let ids = requests.iter().enumerate();
        Asked(ids.map(|(i, one)| (json::text(one, "id"), i + 1)).collect())
    }

    fn who(&self, part: &Value) -> String {
        let at = when(integer(part, "timestamp"));
        match json::text(part, "by") {
            "agent" => {
                let name = title_of(json::text(part, "agent"));
                let sure = if is_certain(part) { "" } else { "probably " };
                // Two sessions of one program have the same name.
                let which = match self.0.get(json::text(part, "requestId")) {
                    Some(number) => format!(", for request {number}"),
                    None => match json::text(part, "session") {
                        "" => String::new(),
                        session => {
                            let start: String = session.chars().take(8).collect();
                            format!(", in its session {}", plain(&start))
                        }
                    },
                };
                format!("{sure}{name} wrote this {at}{which}")
            }
            "copy" => format!(
                "came with a merge {at}: {}",
                plain(json::text(part, "description"))
            ),
            "other" if is_certain(part) => {
                format!(
                    "not written in a step of an agent, so by you or another program, before {}",
                    at_time(part)
                )
            }
            "other" => format!(
                "it is not known who wrote this, before {}. It can be from you or from an agent",
                at_time(part)
            ),
            "older" => format!("already in the oldest snapshot, from {}", at_time(part)),
            _ => "in no snapshot yet, so it is not known who wrote this".into(),
        }
    }
}

fn is_certain(part: &Value) -> bool {
    part.get("isCertain") != Some(&false.into())
}

fn title_of(agent: &str) -> String {
    agents::find(agent).map_or_else(|| plain(agent), |agent| agent.title.to_owned())
}

fn integer(value: &Value, name: &str) -> i64 {
    value.get(name).and_then(Value::as_i64).unwrap_or_default()
}

fn number(value: &Value, name: &str) -> usize {
    usize::try_from(integer(value, name)).unwrap_or_default()
}

fn at_time(part: &Value) -> String {
    dates::moment(integer(part, "timestamp"))
}

/// "at 14:02, 3 minutes ago"
fn when(ms: i64) -> String {
    let moment = dates::moment(ms);
    let word = if moment.contains(' ') { "on" } else { "at" };
    format!("{word} {moment}, {} ago", dates::length(now_ms() - ms))
}

fn in_short(text: &str) -> String {
    let line = plain(&text.split_whitespace().collect::<Vec<_>>().join(" "));
    match line.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

/// Text that somebody else wrote must not move the cursor or change what is on the screen.
fn plain(text: &str) -> String {
    let is_hidden = |c: char| {
        c.is_control() && c != '\t'
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().filter(|c| !is_hidden(*c)).collect()
}
