//! Reads JSON that people or older versions wrote. Keys keep their order and
//! numbers their spelling, so a file can be written back with only one thing
//! changed.

use crate::fs;
use anyhow::{Context, Result, anyhow};
use base64::Engine;
use serde_json::Value;

pub type Object = serde_json::Map<String, Value>;

pub fn parse(text: &str) -> Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str(text)
        // JavaScript writes half a character this way, which stands for
        // nothing and which text cannot hold.
        .or_else(|err| match replace_halves(text) {
            Some(text) => serde_json::from_str(&text),
            None => Err(err),
        })
        .map_err(|err| anyhow!("not valid JSON at line {}", err.line()))
}

/// Reads a JSON file that somebody named, whose errors use that name.
pub fn read_file(path: &str, typed: &str) -> Result<Value> {
    let data = fs::read(path).with_context(|| format!("Cannot read {typed}"))?;
    parse(&String::from_utf8_lossy(&data)).map_err(|err| anyhow!("{typed} is {err}"))
}

/// The text with every \u escape that is half of a pair, and has no other half
/// next to it, written as U+FFFD. Nothing if there are none.
fn replace_halves(text: &str) -> Option<String> {
    fn unit(text: &str) -> Option<u32> {
        let digits = text.strip_prefix("\\u")?.get(..4)?;
        u32::from_str_radix(digits, 16).ok()
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut found = false;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let mut width = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
        match unit(rest) {
            Some(0xd800..=0xdbff) if matches!(unit(&rest[6..]), Some(0xdc00..=0xdfff)) => {
                width = 12
            }
            Some(0xd800..=0xdfff) => {
                found = true;
                out.push_str("\\ufffd");
                rest = &rest[6..];
                continue;
            }
            Some(_) => width = 6,
            None => {}
        }
        out.push_str(&rest[..width]);
        rest = &rest[width..];
    }
    out.push_str(rest);
    found.then_some(out)
}

/// The text stored under name, or an empty one.
pub fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

pub fn is_true(value: &Value, name: &str) -> bool {
    value.get(name) == Some(&Value::Bool(true))
}

pub fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    let list = value.get(name).and_then(Value::as_array);
    list.map_or(&[], Vec::as_slice)
}

/// A value inside other values: "git.addCommitInfo".
pub fn get_path<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.')
        .try_fold(value, |value, part| value.get(part))
}

/// Puts a value inside others, which are made when they are missing.
pub fn set_path(value: &mut Value, key: &str, item: Value) {
    let mut place = value;
    for part in key.split('.') {
        if !place.is_object() {
            *place = Value::Object(Object::new());
        }
        place = &mut place[part];
    }
    *place = item;
}

/// Also removes a group that has nothing left in it.
pub fn remove_path(value: &mut Value, key: &str) {
    let Value::Object(object) = value else {
        return;
    };
    let Some((name, rest)) = key.split_once('.') else {
        object.shift_remove(key);
        return;
    };
    if let Some(inner) = object.get_mut(name) {
        remove_path(inner, rest);
        if inner.as_object().is_some_and(Object::is_empty) {
            object.shift_remove(name);
        }
    }
}

/// Puts over on top of base. Groups are merged; everything else is replaced.
pub fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (name, item) in over {
                merge(base.entry(name).or_insert(Value::Null), item);
            }
        }
        (base, over) => *base = over.clone(),
    }
}

/// A number as it was written, a text as it is, and the rest as JSON.
pub fn as_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// The layout of JSON.stringify(value, null, 2), for files.
pub fn pretty(value: &Value) -> Vec<u8> {
    let mut text = format!("{value:#}");
    text.push('\n');
    text.into_bytes()
}

/// Adds the content of a file: as it is when it is text, and otherwise as
/// base64 with a note that says so.
pub fn add_content(object: &mut Object, name: &str, data: Vec<u8>) {
    match String::from_utf8(data) {
        Ok(text) => {
            object.insert(name.into(), text.into());
        }
        Err(err) => {
            let text = base64::prelude::BASE64_STANDARD.encode(err.as_bytes());
            object.insert(name.into(), text.into());
            object.insert("encoding".into(), "base64".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_character_does_not_spoil_the_rest() {
        let text = r#"{"a":"x\ud83d\ude00\ud83d!\\ud83d\ude00","b":1.50}"#;
        let value = parse(text).unwrap();
        assert_eq!(value["a"], "x\u{1f600}\u{fffd}!\\ud83d\u{fffd}");
        assert_eq!(value["b"].to_string(), "1.50");
    }

    #[test]
    fn errors_name_the_line() {
        for (text, line) in [("{\n\"a\": 1,\n}", 3), ("", 1), ("{} x", 1), ("[1\n", 2)] {
            let err = parse(text).unwrap_err().to_string();
            assert_eq!(err, format!("not valid JSON at line {line}"), "{text:?}");
        }
    }
}
