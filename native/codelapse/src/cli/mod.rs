//! The command line. A command returns its answer, which is printed here as
//! one line of JSON.

mod agents;
mod api;
mod args;
mod ask;
mod call;
mod channel;
mod command;
mod commands;
mod extension;
mod help;
mod output;
mod serve;
mod show;
mod watch;

use crate::util::{be_silent, warn};
use anyhow::{Error, Result};
use args::{Parsed, Request, parse};
use call::{Advice, Call, Reply, Session};
use serde_json::{Value, json};
use std::fmt::Display;
use std::io::{IsTerminal, Write};
use std::time::Instant;

/// Builds that are given to people name their version.
pub const VERSION: &str = match option_env!("CODELAPSE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// Returns what the program ends with, which is 0 if all went well.
pub fn run(args: Vec<String>) -> i32 {
    let code = |is_good: bool| i32::from(!is_good);
    let request = match parse(args) {
        Ok(Parsed::Run(request)) => request,
        Ok(Parsed::Print { text, ok }) => return code(print_out(text) && ok),
        Err(err) => {
            eprintln!("error: {err}");
            return code(false);
        }
    };
    if request.silent {
        be_silent();
    }
    let started = Instant::now();
    let command = request.command;
    let (silent, verbose) = (request.silent, request.verbose);
    let result = carry_out(request);
    if verbose {
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        warn(format!("{} took {ms:.1} ms", command.name));
    }
    match result {
        Ok(reply) if reply.printed => reply.code.unwrap_or(code(!reply.failed)),
        Ok(reply) => {
            let words = reply
                .words
                .filter(|_| !silent && std::io::stdout().is_terminal());
            let is_told = silent
                || match words {
                    Some(words) => print_out(words),
                    None => print_out(Value::Object(reply.fields)),
                };
            code(is_told && !reply.failed)
        }
        Err(err) => {
            if !silent {
                print_out(failure(&err, command.suggestions));
            }
            code(false)
        }
    }
}

fn carry_out(request: Request) -> Result<Reply> {
    let mut session = Session::here(request.timeout)?;
    // The steps are where the hooks were set up, which can be further up.
    if matches!(
        request.command.name,
        "agent steps" | "agent undo" | "agent remove" | "check"
    ) && let Some(project) = agents::project_of(&session.folder)
    {
        session.workspace = project;
    }
    let mut call = Call::new(request.command, &session);
    call.args = request.args;
    call.options = request.options;
    (call.command.run)(&call)
}

fn failure(err: &Error, suggestions: &[&str]) -> Value {
    let advice = err.downcast_ref::<Advice>();
    let suggestions = advice.map_or(suggestions, |advice| advice.suggestions);
    let mut answer = json!({ "success": false, "error": format!("{err:#}") });
    if !suggestions.is_empty() {
        answer["suggestions"] = suggestions.into();
    }
    answer
}

/// Prints a line at once. It fails when nobody listens any more.
fn print_out(line: impl Display) -> bool {
    let line = format!("{line}\n");
    let mut out = std::io::stdout().lock();
    out.write_all(line.as_bytes())
        .and_then(|()| out.flush())
        .is_ok()
}
