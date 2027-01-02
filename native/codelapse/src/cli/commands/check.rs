//! Runs the tests, shows their output, and if they fail says what changed since they last
//! passed. It ends as the tests do, so it can stand in front of them in a script. If
//! CodeLapse itself cannot do its part, it says so, and the result of the tests counts.

use crate::cli::call::{Call, Reply};
use crate::engine::Access;
use crate::engine::repair::command::{Tests, tests_of};
use crate::engine::repair::{self, Ended, Exit, Failed, Outcome, Reader};
use crate::util::{random_hex, warn};
use anyhow::{Context, Result};
use serde_json::json;
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

pub fn run(call: &Call) -> Result<Reply> {
    let folder = &call.session.folder;
    let tests = tests_of(&call.args, folder);
    let run = random_hex::<8>();
    let before = begin(call, &run, &tests);
    if let Err(err) = &before {
        warn(format!(
            "Warning: the files were not saved before the tests: {err:#}"
        ));
    }

    let (silent, as_json) = (call.has("silent"), call.has("json"));
    let ran = run_command(folder, &call.args, !silent && !as_json)?;
    let ended = repair::judge(&tests, &ran.text, ran.exit);
    let has_failed = ended.outcome == Outcome::Fail;

    let note = before.and_then(|()| end(call, &run, &ran.text, ended));
    let note = note.unwrap_or_else(|err| {
        warn(format!(
            "Warning: nothing is noted about these tests: {err:#}"
        ));
        None
    });
    if as_json {
        let answer = json!({
            "success": ran.code == 0 && !has_failed,
            "exitCode": ran.code,
            "output": ran.text,
            "note": note,
        });
        println!("{answer}");
    } else if let Some(note) = note.filter(|_| !silent) {
        // Tests often do not end their last line.
        print!("\n{note}");
        let _ = std::io::stdout().flush();
    }
    Ok(Reply {
        // "npm test; true" ends well even if the tests failed.
        code: Some(if ran.code == 0 && has_failed {
            1
        } else {
            ran.code
        }),
        ..Reply::printed()
    })
}

/// Saves the files, and keeps that snapshot until the tests have ended.
fn begin(call: &Call, run: &str, tests: &Tests) -> Result<()> {
    let config = call.config()?;
    let mut store = call.open(Access::Write)?;
    let before = repair::save_state(&mut store, config, "Before the tests")?;
    repair::wait_for(&mut store, config, ("", run), "", tests.clone(), &before.id)
}

/// Notes how the tests ended. Returns what there is to say about it.
fn end(call: &Call, run: &str, output: &str, ended: Ended) -> Result<Option<String>> {
    let config = call.config()?;
    let mut store = call.open(Access::Write)?;
    let started = repair::ended(&store, "", run)?;
    let started = started.context("What was saved before the tests is gone")?;
    let before = &started.before[..];
    match ended.outcome {
        Outcome::Unclear => Ok(None),
        Outcome::Pass => {
            repair::note_pass(&mut store, config, &started.tests, ended, before)?;
            let now = repair::save_state(&mut store, config, "After the tests")?;
            repair::note_during(&store, before, &now)?;
            Ok(None)
        }
        Outcome::Fail => {
            let now = repair::save_state(&mut store, config, "After the tests")?;
            let failed = Failed {
                tests: &started.tests,
                output,
                before,
                now: &now,
                own: None,
                // An agent can run this, and there is no telling which one.
                reader: Reader {
                    session: "",
                    folder: &call.session.folder,
                },
            };
            let note = repair::note_failure(&mut store, config, ended, &failed)?;
            Ok(note.filter(|_| config.agent_alerts))
        }
    }
}

struct Ran {
    text: String,
    exit: Exit,
    code: i32,
}

/// Runs the command. What it prints is shown at once, as tests can take minutes.
fn run_command(folder: &str, args: &[String], is_shown: bool) -> Result<Ran> {
    // A text with spaces is a line for the shell, unless there is such a program.
    let mut command = match args {
        [line] if line.contains(char::is_whitespace) => in_shell(line),
        args => {
            let mut command = Command::new(find_program(&args[0]));
            command.args(&args[1..]);
            command
        }
    };
    let mut child = command
        .current_dir(folder)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Cannot run {}", args[0]))?;
    let (status, out, err) = listen(&mut child, is_shown)?;
    let mut text = String::from_utf8_lossy(&out).into_owned();
    if !text.is_empty() && !text.ends_with('\n') && !err.is_empty() {
        text.push('\n');
    }
    text.push_str(&String::from_utf8_lossy(&err));
    let (exit, code) = ended_with(status);
    Ok(Ran { text, exit, code })
}

/// Waits for the end, and takes what is printed until then.
fn listen(child: &mut Child, is_shown: bool) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    /// The result of the tests is at the end, so of a very long output the start goes.
    const MOST: usize = 4 << 20;
    /// A server that the tests started can hold on to their output for as long as it runs.
    /// What the tests said is there at once, so the wait ends when nothing more comes.
    const PATIENCE: Duration = Duration::from_secs(2);
    const QUIET: Duration = Duration::from_millis(250);
    fn take(
        mut from: impl Read + Send + 'static,
        mut to: Option<impl Write + Send + 'static>,
        is_done: mpsc::Sender<()>,
    ) -> Arc<Mutex<(Vec<u8>, usize)>> {
        // The end of the output, and how much there was in all.
        let all = Arc::new(Mutex::new((Vec::new(), 0)));
        let taken = Arc::clone(&all);
        std::thread::spawn(move || {
            let mut part = vec![0; 16 * 1024];
            while let Ok(len) = from.read(&mut part)
                && len > 0
            {
                if let Some(out) = &mut to {
                    // Whoever listens may have gone. The tests go on.
                    let _ = out.write_all(&part[..len]).and_then(|()| out.flush());
                }
                let (all, count) = &mut *taken.lock().expect("nobody panics with it");
                *count += len;
                all.extend_from_slice(&part[..len]);
                if all.len() > 2 * MOST {
                    let old = all.len() - MOST;
                    all.drain(..old);
                }
            }
            let _ = is_done.send(());
        });
        all
    }
    let (sender, receiver) = mpsc::channel();
    let out = child.stdout.take().context("The output is closed")?;
    let err = child.stderr.take().context("The output is closed")?;
    let out = take(out, is_shown.then(std::io::stdout), sender.clone());
    let err = take(err, is_shown.then(std::io::stderr), sender);
    let status = child.wait().context("The tests did not end")?;
    let count = || [&out, &err].map(|all| all.lock().expect("nobody panics with it").1);
    let (since, mut before, mut open) = (Instant::now(), count(), 2);
    while open > 0 && since.elapsed() < PATIENCE {
        if receiver.recv_timeout(QUIET).is_ok() {
            open -= 1;
            continue;
        }
        let now = count();
        if now == before {
            break;
        }
        before = now;
    }
    let get = |all: Arc<Mutex<(Vec<u8>, usize)>>| {
        std::mem::take(&mut all.lock().expect("nobody panics with it").0)
    };
    Ok((status, get(out), get(err)))
}

#[cfg(unix)]
fn ended_with(status: ExitStatus) -> (Exit, i32) {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => (Exit::Code(code), code),
        // As a shell says it.
        (None, signal) => (Exit::Stopped, 128 + signal.unwrap_or(0)),
    }
}

#[cfg(not(unix))]
fn ended_with(status: ExitStatus) -> (Exit, i32) {
    let code = status.code().unwrap_or(1);
    (Exit::Code(code), code)
}

#[cfg(windows)]
fn in_shell(line: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("cmd");
    // cmd takes the line as it is, and has no use for quotes that are escaped.
    command.raw_arg(format!("/D /S /C \"{line}\""));
    command
}

#[cfg(not(windows))]
fn in_shell(line: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", line]);
    command
}

/// On Windows, npm is "npm.cmd", which is only found by its whole name.
fn find_program(name: &str) -> String {
    let path =
        std::env::var_os("PATH").filter(|_| cfg!(windows) && !name.contains(['/', '\\', '.']));
    let folders = path.iter().flat_map(std::env::split_paths);
    let mut found = folders.flat_map(|folder| {
        let ends = ["exe", "cmd", "bat", "com"];
        ends.map(|end| folder.join(format!("{name}.{end}")))
    });
    let found = found.find(|path| path.is_file());
    found.map_or(name.to_owned(), |path| path.to_string_lossy().into_owned())
}
