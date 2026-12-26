//! Answers API calls for as long as the caller wants, one JSON object a line.
//! The extension uses this.

use super::api::{Outcome, call_method};
use super::call::{Call, Reply, Session, is_top_of_drive};
use super::print_out;
use crate::fs;
use crate::json;
use crate::path::{from_system, is_full};
use crate::settings::problems;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::io::BufRead;

pub fn run_serve(call: &Call) -> Result<Reply> {
    let session = open_session(call)?;
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    // The input ends when the caller does.
    while input
        .read_until(b'\n', &mut line)
        .is_ok_and(|count| count > 0)
    {
        let request = String::from_utf8_lossy(&line);
        if !request.trim().is_empty() && !print_out(answer(&session, &request)) {
            break;
        }
        line.clear();
    }
    Ok(Reply::printed())
}

fn open_session(call: &Call) -> Result<Session> {
    let mut session = call.session.clone();
    if let Some(typed) = call.text("workspace") {
        let folder = from_system(typed).trim_end_matches('/').to_owned();
        let is_folder = fs::stat(&folder).is_ok_and(|stat| stat.is_dir());
        if !is_folder || !is_full(&folder) || is_top_of_drive(&folder) {
            bail!("{typed} cannot be the workspace. Give the full path of a folder.");
        }
        session.workspace.clone_from(&folder);
        session.folder = folder;
    }
    if let Some(text) = call.text("settings") {
        let settings = json::parse(text).ok().filter(Value::is_object);
        session.settings = settings.context("What --settings gives is not a JSON object")?;
        if let Some(problem) = problems(&session.settings, None).into_iter().next() {
            bail!(problem);
        }
    }
    Ok(session)
}

fn answer(session: &Session, line: &str) -> Value {
    let request = json::parse(line).map_err(|err| anyhow!("The request is {err}"));
    let id = request
        .as_ref()
        .ok()
        .and_then(|request| request.get("id"))
        .cloned();
    let outcome = request.and_then(|request| {
        let data = request.get("data").filter(|data| !data.is_null()).cloned();
        call_method(
            session,
            json::text(&request, "method"),
            &data.unwrap_or_else(|| json!({})),
        )
    });
    match outcome {
        Ok(Outcome { result, .. }) => json!({ "id": id, "success": true, "result": result }),
        Err(err) => json!({ "id": id, "success": false, "error": format!("{err:#}") }),
    }
}
