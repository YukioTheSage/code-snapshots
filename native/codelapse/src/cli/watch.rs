//! Prints a line whenever the snapshots change.

use super::call::{Call, Reply, split_list};
use super::print_out;
use crate::fs;
use crate::json;
use crate::path::join;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// How often to look.
const PAUSE: Duration = Duration::from_millis(250);

/// The snapshots at one moment.
#[derive(PartialEq)]
struct Seen {
    /// When each record was last written.
    written: BTreeMap<String, i64>,
    current: Option<String>,
}

impl Seen {
    /// The lock is not taken: a watcher must never hold up anybody else.
    /// Records only ever appear, change and disappear whole.
    fn now(store: &str) -> Seen {
        let mut written = BTreeMap::new();
        for entry in fs::list(&join(store, "snapshots")).unwrap_or_default() {
            if let (Ok(name), Ok(stat)) = (entry.name, entry.stat)
                && let Some(id) = name.strip_suffix(".json")
            {
                written.insert(id.to_owned(), stat.mtime);
            }
        }
        let current = json::parse(&fs::read_text(&join(store, "current"))).unwrap_or_default();
        let current = Some(json::text(&current, "id")).filter(|id| !id.is_empty());
        Seen {
            written,
            current: current.map(str::to_owned),
        }
    }

    /// What happened since before.
    fn event(&self, before: &Seen) -> Value {
        let ids = |seen: &Seen, is_told: &dyn Fn(&str, i64) -> bool| -> Vec<String> {
            let told = seen.written.iter().filter(|(id, time)| is_told(id, **time));
            told.map(|(id, _)| id.clone()).collect()
        };
        let data = json!({
            "created": ids(self, &|id, _| !before.written.contains_key(id)),
            "deleted": ids(before, &|id, _| !self.written.contains_key(id)),
            "edited": ids(self, &|id, time| before.written.get(id).is_some_and(|old| *old != time)),
            "current": self.current,
        });
        json!({ "type": "event", "event": { "type": "snapshots", "data": data } })
    }
}

pub fn run_watch(call: &Call) -> Result<Reply> {
    let events = split_list(call.text("events").unwrap_or_default());
    if let Some(name) = events.iter().find(|name| *name != "snapshots") {
        bail!("Cannot watch \"{name}\". Only \"snapshots\" can be watched.");
    }
    let store = join(&join(call.workspace(), &call.config()?.location), "store");
    let mut before = Seen::now(&store);
    loop {
        std::thread::sleep(PAUSE);
        let now = Seen::now(&store);
        if now != before && !print_out(now.event(&before)) {
            return Ok(Reply::printed());
        }
        before = now;
    }
}
