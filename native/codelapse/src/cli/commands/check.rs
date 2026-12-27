//! Run the tests, show their output, and if they fail say what changed since
//! they last passed.

use crate::cli::call::{Call, Reply};
use crate::engine::Access;
use crate::engine::repair::{self, Outcome, Seen};
use anyhow::{Context, Result, bail};
use std::io::Write;
use std::process::{Command, Stdio};

pub fn run(call: &Call) -> Result<Reply> {
    if call.args.is_empty() {
        bail!("missing required argument 'command'");
    }
    let command = call.args.join(" ");
    let config = call.config()?;
    let mut store = call.open(Access::Write)?;
    let before = repair::state_id(&mut store, config, "Before the tests")?;
    drop(store);

    let output = run_command(call.workspace(), &command)?;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(output.text.as_bytes())
        .context("Cannot show the output of the tests")?;
    if !output.text.ends_with('\n') && !output.text.is_empty() {
        stdout.write_all(b"\n").ok();
    }

    let mut store = call.open(Access::Write)?;
    let during = repair::changed_since(&mut store, config, &before)?;
    let outcome = repair::judge(&command, &output.text, output.code != 0, Some(output.code));
    let seen = Seen {
        output: &output.text,
        session: "",
        during: &during,
    };
    // A pipe can hide the exit code. Then only the result line counts.
    let outcome = if outcome == Outcome::Unclear && !repair::is_piped(&command) {
        if output.code == 0 {
            Outcome::Pass
        } else {
            Outcome::Fail
        }
    } else {
        outcome
    };
    if let Some(note) =
        repair::after_named(&mut store, config, &command, &output.text, outcome, &seen)?
    {
        stdout.write_all(note.as_bytes()).ok();
        if !note.ends_with('\n') {
            stdout.write_all(b"\n").ok();
        }
    }
    let mut reply = Reply::printed();
    if outcome == Outcome::Fail || output.code != 0 {
        reply.failed = true;
    }
    Ok(reply)
}

struct Ran {
    text: String,
    code: i32,
}

fn run_command(folder: &str, command: &str) -> Result<Ran> {
    let child = if cfg!(windows) {
        Command::new("cmd")
            .args(["/C", command])
            .current_dir(folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    } else {
        Command::new("sh")
            .args(["-c", command])
            .current_dir(folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    }
    .with_context(|| format!("Cannot run {command}"))?;
    let out = child
        .wait_with_output()
        .context("The tests did not finish")?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    Ok(Ran {
        text,
        code: out.status.code().unwrap_or(1),
    })
}
