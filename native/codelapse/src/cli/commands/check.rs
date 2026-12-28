//! Run the tests, show their output, and if they fail say what changed since
//! they last passed.

use crate::cli::call::{Call, Reply};
use crate::engine::Access;
use crate::engine::repair::{self, Outcome, Seen};
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};

pub fn run(call: &Call) -> Result<Reply> {
    if call.args.is_empty() {
        bail!("missing required argument 'command'");
    }
    let command = fingerprint_text(&call.args);
    let config = call.config()?;
    let mut store = call.open(Access::Write)?;
    let before = repair::state_id(&mut store, config, "Before the tests")?;
    drop(store);

    let output = run_command(call.workspace(), &call.args)?;
    let silent = call.has("silent");
    let as_json = call.has("json");
    if !silent && !as_json {
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(output.text.as_bytes())
            .context("Cannot show the output of the tests")?;
        if !output.text.ends_with('\n') && !output.text.is_empty() {
            stdout.write_all(b"\n").ok();
        }
    }

    let mut store = call.open(Access::Write)?;
    let during = repair::changed_since(&mut store, config, &before)?;
    let outcome = repair::judge(&command, &output.text, output.code != 0, Some(output.code));
    let seen = Seen {
        output: &output.text,
        session: "",
        during: &during,
    };
    let note = if config.agent_alerts {
        repair::after_named(&mut store, config, &command, &output.text, outcome, &seen)?
    } else {
        // Still remember a pass, so turning the notes back on has a baseline.
        if outcome == Outcome::Pass && during.is_empty() && !repair::output_failed(&output.text) {
            repair::remember(&mut store, config, &command, &output.text)?;
        }
        None
    };
    if !silent {
        if as_json {
            let answer = json!({
                "success": outcome != Outcome::Fail && output.code == 0,
                "output": output.text,
                "note": note,
            });
            println!("{answer}");
        } else if let Some(note) = &note {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(note.as_bytes()).ok();
            if !note.ends_with('\n') {
                stdout.write_all(b"\n").ok();
            }
        }
    }
    let mut reply = Reply::printed();
    if outcome == Outcome::Fail || output.code != 0 {
        reply.failed = true;
    }
    Ok(reply)
}

fn fingerprint_text(args: &[String]) -> String {
    args.join(" ")
}

struct Ran {
    text: String,
    code: i32,
}

/// On Windows, `npm` is `npm.cmd`. The arguments stay separate, so quoting is kept.
fn runnable(name: &str) -> String {
    if !cfg!(windows) || name.contains(['/', '\\', '.']) {
        return name.to_owned();
    }
    let Ok(path) = std::env::var("PATH") else {
        return name.to_owned();
    };
    for dir in std::env::split_paths(&path) {
        for ext in ["exe", "cmd", "bat", "com"] {
            let candidate = dir.join(format!("{name}.{ext}"));
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    name.to_owned()
}

fn needs_shell(args: &[String]) -> bool {
    args.len() == 1 && repair::follows(&args[0]) || args.len() == 1 && args[0].contains(' ')
}

fn run_command(folder: &str, args: &[String]) -> Result<Ran> {
    let child = if needs_shell(args) {
        let command = args.join(" ");
        if cfg!(windows) {
            Command::new("cmd")
                .args(["/C", &command])
                .current_dir(folder)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        } else {
            Command::new("sh")
                .args(["-c", &command])
                .current_dir(folder)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        }
    } else {
        Command::new(runnable(&args[0]))
            .args(&args[1..])
            .current_dir(folder)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    }
    .with_context(|| format!("Cannot run {}", args.join(" ")))?;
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
