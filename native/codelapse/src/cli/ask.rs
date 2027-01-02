//! Commands that the extension answers. A table describes each: which option
//! goes where in the question, and which part of the answer is shown.

use super::api::call_method;
use super::call::{Advice, Call, Reply, split_list};
use super::command::Opt;
use crate::json::{self, get_path, merge, set_path};
use anyhow::{Result, bail};
use serde_json::{Value, json};

pub struct Ask {
    pub method: &'static str,
    /// The question so far, as JSON.
    pub fixed: &'static str,
    /// Where the first argument goes in it, or empty.
    pub arg: &'static str,
    pub fields: &'static [&'static [Field]],
    pub reply: &'static [Part],
    /// For what --snapshot has to be there, or empty.
    pub needs_snapshot: &'static str,
}

impl Ask {
    pub const NOTHING: Ask = Ask {
        method: "",
        fixed: "{}",
        arg: "",
        fields: &[],
        reply: &[],
        needs_snapshot: "",
    };
}

/// An option, and where its value goes in the question.
pub struct Field {
    /// Its default is sent too. Nothing is, when there is none.
    pub opt: Opt,
    kind: FieldKind,
    /// Empty when it is not sent.
    path: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Text,
    Whole,
    Number,
    /// Comma-separated.
    List,
    /// Sends whether it was given.
    Flag,
    /// Named "no-...": sends true unless it was given.
    Unless,
    /// The two ends of a range.
    Low,
    High,
}

impl Field {
    const fn new(
        kind: FieldKind,
        value: &'static str,
        name: &'static str,
        path: &'static str,
        description: &'static str,
    ) -> Field {
        Field {
            opt: Opt::value(name, value, description),
            kind,
            path,
        }
    }

    pub const fn text(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::Text, "text", name, path, description)
    }

    pub const fn list(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::List, "text", name, path, description)
    }

    pub const fn whole(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::Whole, "number", name, path, description)
    }

    pub const fn number(
        name: &'static str,
        path: &'static str,
        description: &'static str,
    ) -> Field {
        Field::new(FieldKind::Number, "number", name, path, description)
    }

    pub const fn low(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::Low, "number", name, path, description)
    }

    pub const fn high(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::High, "number", name, path, description)
    }

    pub const fn flag(name: &'static str, path: &'static str, description: &'static str) -> Field {
        Field::new(FieldKind::Flag, "", name, path, description)
    }

    pub const fn unless(
        name: &'static str,
        path: &'static str,
        description: &'static str,
    ) -> Field {
        Field::new(FieldKind::Unless, "", name, path, description)
    }

    pub const fn short(self, short: &'static str) -> Field {
        Field {
            opt: self.opt.short(short),
            ..self
        }
    }

    pub const fn default(self, default: &'static str) -> Field {
        Field {
            opt: self.opt.default(default),
            ..self
        }
    }
}

/// A name in the shown answer, which can be inside another, and what it holds.
pub struct Part(pub &'static str, pub Source);

pub enum Source {
    /// The first argument.
    Arg,
    /// Something that was sent.
    Sent(&'static str),
    /// Something in the answer, if it is there.
    Answer(&'static str),
    /// The same, with JSON for when it is not there.
    AnswerOr(&'static str, &'static str),
    /// The same, with the whole answer for when it is not there.
    AnswerOrAll(&'static str),
    All,
    /// How many there are in a list of the answer.
    Count(&'static str),
    /// One value of each item in a list of the answer.
    Each(&'static str, &'static str),
    /// The strongest relationship in the answer.
    Strongest,
    /// JSON.
    Fixed(&'static str),
}

fn known_json(text: &str) -> Value {
    serde_json::from_str(text).expect("the tables hold JSON")
}

/// Turns the command line into the question for the extension.
pub fn build_question(call: &Call, ask: &Ask) -> Result<Value> {
    if !ask.needs_snapshot.is_empty() && call.text("snapshot").unwrap_or_default().is_empty() {
        bail!(Advice {
            error: format!("Snapshot ID is required for {}", ask.needs_snapshot),
            suggestions: &["Use --snapshot <id> to specify snapshot"],
        });
    }
    let mut data = json!({});
    if !ask.arg.is_empty() {
        set_path(&mut data, ask.arg, as_sent(call, ask.arg, call.arg(0)));
    }
    if ask.arg == "patternType" {
        let query = format!("Find {} pattern implementations", call.arg(0));
        set_path(&mut data, "query", query.into());
    }
    merge(&mut data, &known_json(ask.fixed));
    for field in ask.fields.iter().copied().flatten() {
        if let Some(value) = field_value(call, field, &data)? {
            set_path(&mut data, field.path, value);
        }
    }
    Ok(data)
}

/// The extension counts paths from the workspace, and the user from the folder they are in.
fn as_sent(call: &Call, name: &str, typed: &str) -> Value {
    match name {
        "filePath" => call.named(typed).into(),
        _ => typed.into(),
    }
}

fn field_value(call: &Call, field: &Field, data: &Value) -> Result<Option<Value>> {
    let name = field.opt.name;
    let text = call.text(name).unwrap_or(field.opt.default);
    let kind = field.kind;
    match kind {
        _ if field.path.is_empty() => return Ok(None),
        FieldKind::Flag => return Ok(Some(call.has(name).into())),
        FieldKind::Unless => return Ok(Some((!call.has(name)).into())),
        _ if text.is_empty() => return Ok(None),
        FieldKind::Text => return Ok(Some(as_sent(call, field.path, text))),
        FieldKind::List => {
            let items = split_list(text);
            if items.is_empty() {
                bail!("Pass at least one value with --{name}.");
            }
            return Ok(Some(items.into()));
        }
        _ => {}
    }
    let is_fine = kind != FieldKind::Whole || text.parse::<i64>().is_ok();
    let number = json::parse(text)
        .ok()
        .filter(|value| value.is_number() && is_fine);
    let Some(number) = number else {
        bail!("Invalid {name} \"{text}\". Use a number.");
    };
    let end = match kind {
        FieldKind::Low => 0,
        FieldKind::High => 1,
        _ => return Ok(Some(number)),
    };
    let mut range = get_path(data, field.path)
        .cloned()
        .unwrap_or_else(|| json!([0, 100]));
    range[end] = number;
    Ok(Some(range))
}

/// The text of an error, which can be an object with a message.
pub fn error_text(answer: &Value) -> &str {
    let error = &answer["error"];
    error
        .as_str()
        .unwrap_or_else(|| json::text(error, "message"))
}

/// An answer can say that the work itself failed.
pub fn check_answer(answer: &Value) -> Result<()> {
    if answer.get("success") != Some(&Value::Bool(false)) {
        return Ok(());
    }
    match error_text(answer) {
        "" => bail!("The extension could not do this"),
        text => bail!("{text}"),
    }
}

pub fn show_answer(call: &Call, ask: &Ask, data: &Value, answer: &Value) -> Reply {
    let mut shown = json!({});
    for Part(name, source) in ask.reply {
        if let Some(value) = source.value(call, data, answer) {
            set_path(&mut shown, name, value);
        }
    }
    let mut reply = Reply::new();
    if let Value::Object(shown) = shown {
        reply.fields.extend(shown);
    }
    reply
}

impl Source {
    fn value(&self, call: &Call, data: &Value, answer: &Value) -> Option<Value> {
        let part = |path: &str| {
            get_path(answer, path)
                .filter(|value| !value.is_null())
                .cloned()
        };
        let list = |path: &str| {
            get_path(answer, path)
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
        };
        match *self {
            Source::Arg => Some(call.arg(0).into()),
            Source::Sent(path) => get_path(data, path).cloned(),
            Source::Answer(path) => part(path),
            Source::AnswerOr(path, default) => part(path).or_else(|| Some(known_json(default))),
            Source::AnswerOrAll(path) => part(path).or_else(|| Some(answer.clone())),
            Source::All => Some(answer.clone()),
            Source::Count(path) => Some(list(path).len().into()),
            Source::Each(path, inner) => {
                let values = list(path)
                    .iter()
                    .map(|item| get_path(item, inner).cloned().unwrap_or_default());
                Some(values.collect())
            }
            Source::Strongest => {
                let strength =
                    |item: &&Value| item.get("strength").and_then(Value::as_f64).unwrap_or(0.0);
                let all = list("dependencies.direct").iter().chain(list("dependents"));
                // The first of those that are equally strong.
                let first = |best, item| {
                    if strength(&item) > strength(&best) {
                        item
                    } else {
                        best
                    }
                };
                Some(all.reduce(first).cloned().unwrap_or_default())
            }
            Source::Fixed(text) => Some(known_json(text)),
        }
    }
}

/// Runs a command that has nothing but its table.
pub fn run(call: &Call) -> Result<Reply> {
    let ask = call.command.ask.expect("the command has a table");
    let data = build_question(call, ask)?;
    let answer = call_method(call.session, ask.method, &data)?.result;
    check_answer(&answer)?;
    Ok(show_answer(call, ask, &data, &answer))
}
