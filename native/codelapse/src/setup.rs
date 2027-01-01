//! What a new worktree or copy needs besides its files: a port of its own, and
//! a command that is run in it, such as "npm install".
//!
//! The command is kept in the home folder of the user, by the path of the project. It
//! is never read from the project: after a clone, a stranger could run anything.

use crate::fs::{self, Mode};
use crate::git::{self, PLACE};
use crate::packages::{Given, Instead, is_npm_same, npm_install};
use crate::path::{base_name, join, parent};
use crate::util::home;
use crate::worktree::real_path;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, IsTerminal};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use xxhash_rust::xxh3::xxh3_64;

/// What this program knows about a worktree or copy. For a worktree it is with what git
/// keeps about it, and for a copy in its store.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Note {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// When its files were complete, in nanoseconds. Nobody edited what is older.
    pub filled: i64,
}

impl Note {
    const FILE: &str = "codelapse.json";

    pub fn read(dir: &str) -> Note {
        let data = fs::read(&join(dir, Self::FILE)).unwrap_or_default();
        serde_json::from_slice(&data).unwrap_or_default()
    }

    /// Without it, the folder can be used all the same.
    pub fn write(&self, dir: &str) {
        let text = serde_json::to_vec(self).unwrap_or_default();
        let _ = fs::write_soon(&join(dir, Self::FILE), &text, dir, Mode::File);
    }

    /// Notes that all files are there now. The time is the one that a file gets which is
    /// written now, as the clock of the computer is a little ahead of that.
    pub fn complete(port: Option<u16>, dir: &str) {
        let mut note = Note { port, filled: 0 };
        note.write(dir);
        if let Ok(stat) = fs::lstat(&join(dir, Self::FILE)) {
            note.filled = stat.mtime;
            note.write(dir);
        }
    }
}

// ---- Ports ----

/// An app often has several parts, so each folder gets this many in a row.
pub const PORTS: u16 = 10;
/// Few programs use these, and no system gives them out by itself.
const FIRST_PORT: u16 = 20_000;
const GROUPS: u16 = 1000;

/// The first of the ports for a folder. The same folder gets the same ones if they are
/// free, and other projects mostly begin elsewhere.
pub fn pick_port(folder: &str, taken: &HashSet<u16>) -> Option<u16> {
    let start = (xxh3_64(folder.as_bytes()) % u64::from(GROUPS)) as u16;
    let groups = (0..GROUPS).map(|i| FIRST_PORT + (start + i) % GROUPS * PORTS);
    let mut free = groups.filter(|port| !taken.contains(port));
    free.find(|port| is_free(*port))
}

/// Whether nothing on this computer listens at any of them. Nothing is sent anywhere.
pub fn is_free(port: u16) -> bool {
    let is_used = |result: std::io::Result<TcpListener>| {
        result.is_err_and(|err| err.kind() == ErrorKind::AddrInUse)
    };
    (port..port + PORTS).all(|port| {
        !is_used(TcpListener::bind((Ipv4Addr::LOCALHOST, port)))
            && !is_used(TcpListener::bind((Ipv6Addr::LOCALHOST, port)))
            && !is_taken_for_all(port)
    })
}

/// Windows and macOS let a program listen at a port of this computer that another one has
/// for all addresses. Trying to get it for all addresses too would show that, but then the
/// firewall asks the user about CodeLapse.
#[cfg(windows)]
fn is_taken_for_all(port: u16) -> bool {
    !crate::fs::is_port_all_ours(port)
}

/// On macOS asking takes no time. Windows would wait for seconds.
#[cfg(not(windows))]
fn is_taken_for_all(port: u16) -> bool {
    cfg!(target_os = "macos")
        && std::net::TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(50),
        )
        .is_ok()
}

// ---- The command ----

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    /// By the path of the project.
    commands: BTreeMap<String, String>,
}

fn saved_path() -> Result<String> {
    let folder = match std::env::var("CODELAPSE_HOME") {
        Ok(folder) if !folder.is_empty() => crate::path::from_system(&folder),
        _ => join(
            &home().context("Cannot find your home folder")?,
            ".codelapse",
        ),
    };
    Ok(join(&folder, "setup.json"))
}

fn load() -> Result<Saved> {
    let path = saved_path()?;
    match fs::read(&path) {
        Err(fs::Error::NotFound) => Ok(Saved::default()),
        Err(err) => Err(err).with_context(|| format!("Cannot read {path}")),
        Ok(data) => serde_json::from_slice(&data).with_context(|| format!("{path} is damaged")),
    }
}

/// The project that a folder belongs to. All worktrees of a repository are one.
pub fn project_of(folder: &str) -> Result<String> {
    let real = real_path(folder)?;
    let is_top = git::find_repository(&real).is_some_and(|found| found.top == real);
    let common = is_top.then(|| git::common_dir(&real)).flatten();
    let Some(common) = common.and_then(|common| real_path(&common).ok()) else {
        return Ok(real);
    };
    Ok(match base_name(&common) {
        ".git" => parent(&common).to_owned(),
        _ => common,
    })
}

pub fn command_of(project: &str) -> Result<Option<String>> {
    Ok(load()?.commands.remove(project))
}

/// Without a command there is none any more.
pub fn set_command(project: &str, command: Option<&str>) -> Result<()> {
    let mut saved = load()?;
    match command {
        Some(command) => saved
            .commands
            .insert(project.to_owned(), command.to_owned()),
        None => saved.commands.remove(project),
    };
    let path = saved_path()?;
    let folder = parent(&path);
    let is_new = !fs::exists(folder);
    fs::make_dirs(folder).with_context(|| format!("Cannot create {folder}"))?;
    if is_new {
        let _ = fs::set_mode(folder, 0o700);
    }
    // It can hold a password for a server with packages.
    fs::write_safely(
        &path,
        &crate::json::pretty(&json!(saved)),
        folder,
        Mode::Exact(0o600),
    )
    .with_context(|| format!("Cannot write {path}"))
}

// ---- Running it ----

/// How the last run went, the lock of one that is at work, and what it said.
const STATE: &str = "codelapse-setup";
const LOCK: &str = "codelapse-setup.lock";
const LOG: &str = "codelapse-setup.log";
/// Without somebody who watches, a command that waits for ever is stopped.
const LIMIT: Duration = Duration::from_secs(15 * 60);

pub struct Place<'a> {
    pub folder: &'a str,
    /// Where notes about it are kept, which is no part of the project.
    pub notes: &'a str,
    pub project: &'a str,
    pub port: Option<u16>,
}

fn lock(notes: &str) -> Result<Option<File>> {
    let path = join(notes, LOCK);
    let mut options = OpenOptions::new();
    let file = options.read(true).write(true).create(true).truncate(false);
    let file = file
        .open(&path)
        .with_context(|| format!("Cannot open {path}"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err).with_context(|| format!("Cannot lock {path}")),
    }
}

pub fn is_running(notes: &str) -> bool {
    fs::exists(&join(notes, LOCK)) && matches!(lock(notes), Ok(None))
}

/// "running", "unfinished" if it was stopped, "done" or "failed". Nothing if it never ran.
pub fn state(notes: &str) -> Option<String> {
    let state = fs::read_text(&join(notes, STATE));
    match &*state {
        "" => None,
        "running" if !is_running(notes) => Some("unfinished".into()),
        _ => Some(state),
    }
}

/// Runs the command, and says how it went. A failure is no error: the folder can be used.
/// given is what was copied into the folder, and from which one. An installation that has nothing to do is then left out.
pub fn run(place: &Place, command: &str, given: Option<(&Given, &str)>) -> Result<Value> {
    let Some(_lock) = lock(place.notes)? else {
        bail!("A setup command is running in {} already", place.folder);
    };
    let note = |state: &str| {
        let path = join(place.notes, STATE);
        fs::write_soon(&path, state.as_bytes(), place.notes, Mode::File)
            .with_context(|| format!("Cannot write {path}"))
    };
    note("running")?;
    let started = Instant::now();
    let is_watched = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let log = join(place.notes, LOG);
    let mut has_log = false;
    let mut run = |line: &str| {
        // All of them together have the time that one has.
        let left = (!is_watched).then(|| limit().saturating_sub(started.elapsed()));
        let child = start(
            place,
            line,
            is_watched,
            &log,
            std::mem::replace(&mut has_log, true),
        );
        child.and_then(|child| wait(child, left).context("Cannot wait for the setup command"))
    };
    let mut answer = json!({ "command": command, "ok": false });
    let mut install = None;
    let ended = match given.and_then(|(given, from)| {
        let first = npm_install(command)?;
        Some((first, given.npm_state(from, place.folder)?, from))
    }) {
        None => run(command),
        Some((first, state, from)) => {
            let instead = first.instead(&state);
            let is_done = match &instead {
                None => false,
                Some(Instead::Nothing) => true,
                Some(Instead::Run(line)) => {
                    let is_ok = matches!(run(line), Ok(Ended::By(status)) if status.success());
                    is_ok && is_npm_same(from, place.folder) == Some(true)
                }
            };
            install = Some(match instead {
                Some(Instead::Nothing) => "none",
                Some(_) if is_done => "difference",
                _ => "all",
            });
            match first.rest {
                Some(rest) if is_done => run(rest),
                None if is_done => Ok(Ended::By(Default::default())),
                _ => run(command),
            }
        }
    };
    if let Some(install) = install {
        answer["installed"] = install.into();
    }
    match ended {
        Ok(Ended::By(status)) => {
            answer["ok"] = status.success().into();
            answer["exitCode"] = status.code().into();
        }
        Ok(Ended::Stopped) => answer["timedOut"] = true.into(),
        Err(err) => answer["error"] = format!("{err:#}").into(),
    }
    answer["seconds"] = ((started.elapsed().as_secs_f64() * 10.0).round() / 10.0).into();
    let is_ok = answer["ok"] == true;
    if !is_watched && has_log {
        answer["log"] = crate::path::shown(&log).into();
        if !is_ok {
            answer["output"] = last_lines(&log).into();
        }
    }
    note(if is_ok { "done" } else { "failed" })?;
    Ok(answer)
}

/// What to tell the user if it did not work.
pub fn warning(answer: &Value) -> Option<String> {
    if answer["ok"] == true {
        return None;
    }
    let reason = match (&answer["exitCode"], &answer["error"]) {
        (Value::Number(code), _) => format!("ended with code {code}"),
        (_, Value::String(error)) => format!("failed: {error}"),
        _ if answer["timedOut"] == true => "took too long and was stopped".into(),
        _ => "was stopped".into(),
    };
    Some(format!(
        "The setup command {reason}. The files are complete. Run it again there with: codelapse setup --run"
    ))
}

fn limit() -> Duration {
    let seconds = std::env::var("CODELAPSE_SETUP_SECONDS").ok();
    let seconds = seconds
        .and_then(|text| text.parse().ok())
        .filter(|n| *n > 0);
    seconds.map_or(LIMIT, Duration::from_secs)
}

fn start(place: &Place, line: &str, is_watched: bool, log: &str, go_on: bool) -> Result<Child> {
    let mut command = shell(line);
    for name in PLACE {
        command.env_remove(name);
    }
    command
        .current_dir(place.folder)
        .env("CODELAPSE_PROJECT", crate::path::shown(place.project))
        .stdin(Stdio::null());
    if let Some(port) = place.port {
        command.env("PORT", port.to_string());
        command.env("CODELAPSE_PORT", port.to_string());
    }
    if is_watched {
        // Standard output is for the answer.
        let screen = || -> Result<Stdio> { Ok(own_errors()?.into()) };
        command.stdout(screen()?).stderr(screen()?);
    } else {
        // Not a pipe: a server that it starts would keep that open.
        let mut options = OpenOptions::new();
        let options = match go_on {
            true => options.append(true),
            false => options.write(true).truncate(true),
        };
        let file = options.create(true).open(log);
        let file = file.with_context(|| format!("Cannot write {log}"))?;
        command.stdout(file.try_clone()?).stderr(file);
        fs::detach(&mut command);
    }
    command.spawn().context("Cannot start the setup command")
}

#[cfg(unix)]
fn own_errors() -> Result<File> {
    use std::os::fd::AsFd;
    Ok(std::io::stderr().as_fd().try_clone_to_owned()?.into())
}

#[cfg(windows)]
fn own_errors() -> Result<File> {
    use std::os::windows::io::AsHandle;
    Ok(std::io::stderr().as_handle().try_clone_to_owned()?.into())
}

#[cfg(unix)]
fn shell(line: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", line]);
    command
}

/// The line is passed on as it is. With /s, only the outer quotes are taken off.
#[cfg(windows)]
fn shell(line: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let mut command = Command::new(format!("{root}\\System32\\cmd.exe"));
    command.raw_arg(format!("/d /s /c \"{line}\""));
    command
}

enum Ended {
    By(std::process::ExitStatus),
    Stopped,
}

fn wait(mut child: Child, limit: Option<Duration>) -> Result<Ended> {
    let Some(limit) = limit else {
        return Ok(Ended::By(child.wait()?));
    };
    let started = Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Ended::By(status));
        }
        if started.elapsed() >= limit {
            stop(&mut child);
            let _ = child.wait();
            return Ok(Ended::Stopped);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(100));
    }
}

/// Stops it with all that it has started.
#[cfg(unix)]
fn stop(child: &mut Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let Some(group) = Pid::from_raw(child.id() as i32) else {
        return;
    };
    let _ = kill_process_group(group, Signal::TERM);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = kill_process_group(group, Signal::KILL);
}

#[cfg(windows)]
fn stop(child: &mut Child) {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let _ = Command::new(format!("{root}\\System32\\taskkill.exe"))
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
}

fn last_lines(log: &str) -> String {
    const LINES: usize = 20;
    const MOST: u64 = 64 * 1024;
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(log)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(MOST)))?;
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        Ok(data)
    };
    let text = String::from_utf8_lossy(&read().unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(LINES)..].join("\n")
}
