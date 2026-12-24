//! Several questions for the extension at once, read from a JSON file.

use crate::cli::ask::check_answer;
use crate::cli::call::{Call, Reply};
use crate::cli::command::Opt;
use crate::cli::extension;
use crate::json::{self, Object, get_path, merge};
use anyhow::{Result, bail};
use serde_json::{Value, json};

pub struct Batch {
    pub method: &'static str,
    /// What the list is called in the question.
    pub list: &'static str,
    /// What an item is called that has no id: "query-0".
    pub id: &'static str,
    /// What an item is given unless it says otherwise, as JSON.
    pub defaults: &'static str,
    /// Numbers in the answer that are shown apart.
    pub counts: &'static [&'static str],
    pub concurrency: usize,
}

pub const ADVICE: &[&str] = &[
    "Check that the file holds a list of objects",
    "Check the path of the file",
];

pub const fn options(concurrency: &'static str) -> [Opt; 2] {
    [
        Opt::flag("no-parallel", "One after the other"),
        Opt::value("concurrency", "number", "How many at once").default(concurrency),
    ]
}

impl Batch {
    pub fn run(&self, call: &Call) -> Result<Reply> {
        let typed = call.arg(0);
        let Value::Array(list) = json::read_file(&call.session.typed_path(typed), typed)? else {
            bail!("{typed} must hold a list of objects");
        };
        let defaults: Value = serde_json::from_str(self.defaults)?;
        let mut items = Vec::with_capacity(list.len());
        for (i, given) in list.iter().enumerate() {
            if !given.is_object() {
                bail!("Item {i} of {typed} must be an object");
            }
            let mut item = json!({ "id": format!("{}-{i}", self.id) });
            merge(&mut item, &defaults);
            merge(&mut item, given);
            items.push(item);
        }
        let data = json!({
            self.list: items,
            "parallel": !call.has("no-parallel"),
            "maxConcurrency": call.number("concurrency", 1)?.unwrap_or(self.concurrency),
        });
        let answer = extension::ask(call.session, self.method, data)?;
        if let Err(err) = check_answer(&answer) {
            // Part of it may have worked, so the answer is shown as well.
            let mut reply = Reply::new()
                .with("batchResults", answer)
                .with("error", format!("{err:#}"));
            reply.fail();
            return Ok(reply);
        }
        let mut summary = Object::new();
        for path in self.counts {
            let name = path.rsplit('.').next().unwrap_or(path);
            summary.insert(
                name.into(),
                get_path(&answer, path).cloned().unwrap_or(0.into()),
            );
        }
        Ok(Reply::new()
            .with("batchResults", answer)
            .with("summary", summary))
    }
}
