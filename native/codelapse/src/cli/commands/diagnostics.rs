//! Health checks, and the logs and timings the extension keeps.

use crate::cli::VERSION;
use crate::cli::call::{Call, Reply, Session};
use crate::cli::command::{Command, Opt};
use crate::cli::extension::{self, Failure};
use crate::dates;
use crate::engine::check::{BrokenFile, check};
use crate::engine::left_out::find_left_out;
use crate::engine::{Access, Store};
use crate::git::read_head;
use crate::json::Object;
use crate::path::shown;
use crate::settings::{self, DEFAULT_LOCATION};
use crate::util::{name_some, now_ms};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub static COMMANDS: &[Command] = &[
    Command::new(
        "diagnostics run",
        "",
        "Check the snapshots, the settings and git",
        run_all,
    )
    .options(&[
        Opt::flag("no-system", "Leave out what system this is"),
        Opt::flag("no-snapshots", "Do not read the snapshots"),
        Opt::flag("no-git", "Do not look at git"),
        Opt::flag("no-config", "Do not check the settings"),
    ]),
    Command::new(
        "diagnostics system",
        "",
        "Show the version, the system and the space used",
        run_system,
    ),
    Command::new(
        "diagnostics health",
        "",
        "Give the state of everything as one score",
        run_health,
    )
    .options(&[
        Opt::flag("no-performance", "Accepted for older scripts"),
        Opt::flag("no-connectivity", "Do not look at git"),
        Opt::flag("no-storage", "Do not read the snapshots"),
    ]),
    Command::new(
        "diagnostics performance",
        "",
        "Show timings, from VS Code",
        run_performance,
    )
    .options(&[
        Opt::flag("no-history", "Leave out earlier timings"),
        Opt::value("time-range", "range", "1h, 6h or 1d"),
    ]),
    Command::new(
        "diagnostics logs",
        "",
        "Show the log of the extension",
        run_logs,
    )
    .options(&[
        Opt::value("lines", "number", "How many (default 100)").short("l"),
        Opt::value("level", "level", "error, warn, info or debug"),
        Opt::value("since", "time", "Only since a time (1h, 2d)"),
        Opt::flag("follow", "Keep printing new lines").short("f"),
    ]),
    Command::new(
        "diagnostics clear-logs",
        "",
        "Empty the log of the extension",
        run_clear_logs,
    )
    .options(&[
        Opt::value("older-than", "time", "Only lines older than this"),
        Opt::value("level", "level", "Only lines of this level"),
    ]),
];

// ---- Checks ----

struct Check {
    name: &'static str,
    /// What was found, or what is wrong.
    result: Result<String, String>,
}

impl Check {
    fn ok(&self) -> bool {
        self.result.is_ok()
    }

    fn detail(&self) -> &str {
        match &self.result {
            Ok(text) | Err(text) => text,
        }
    }
}

/// Wrong settings are something to report, so the defaults do then.
fn open(call: &Call) -> Result<Store> {
    if call.config().is_ok() {
        return call.open(Access::Read);
    }
    let Session {
        workspace, timeout, ..
    } = call.session;
    let config = settings::to_config(workspace, &settings::defaults(), *timeout)?;
    Store::open(workspace, &config, Access::Read)
}

/// The parts of the project that are looked at.
struct Parts {
    snapshots: bool,
    git: bool,
    config: bool,
}

struct Report {
    checks: Vec<Check>,
    broken: Vec<BrokenFile>,
    /// Unless it cannot be opened.
    store: Option<Store>,
    config_error: Option<String>,
    /// Files that git tracks and snapshots do not have.
    left_out: Vec<String>,
}

impl Report {
    fn new(call: &Call, parts: Parts) -> Report {
        let config = call.config().map_err(|err| format!("{err:#}"));
        let store = open(call).map_err(|err| format!("{err:#}"));
        let mut checks = Vec::new();
        let mut add = |name, result| checks.push(Check { name, result });
        let mut broken = Vec::new();
        if parts.snapshots {
            match &store {
                Err(err) => add("snapshot-store", Err(err.clone())),
                Ok(store) => {
                    broken = find_broken(store);
                    let summary = match broken.first() {
                        None => Ok("all snapshot content is complete and undamaged".into()),
                        Some(first) => {
                            Err(format!("{} problem(s); the first is {first}", broken.len()))
                        }
                    };
                    add("snapshot-integrity", summary);
                    let (count, bytes) = (store.snapshots().len(), store.objects.total_bytes());
                    add(
                        "snapshot-store",
                        Ok(format!("{count} snapshot(s), {bytes} bytes")),
                    );
                }
            }
        }
        let config_error = config.err();
        let mut left_out = Vec::new();
        if parts.config {
            let valid = || Ok("configuration is valid".into());
            add("config", config_error.clone().map_or_else(valid, Err));
        }
        if parts.git {
            // Without good settings or a store there is no telling.
            if let (Ok(store), Ok(config)) = (&store, call.config()) {
                left_out = find_left_out(store, config).unwrap_or_default();
            }
            let mut text = describe_git(call.workspace());
            if !left_out.is_empty() {
                text += &format!(
                    "; snapshots leave out {} file(s) that git tracks, as an ignore rule names them: {}",
                    left_out.len(),
                    name_some(&left_out)
                );
            }
            add("git", Ok(text));
        }
        add("workspace", Ok(shown(call.workspace())));
        Report {
            checks,
            broken,
            store: store.ok(),
            config_error,
            left_out,
        }
    }

    fn failed(&self) -> usize {
        self.checks.iter().filter(|check| !check.ok()).count()
    }

    fn add_to(&self, reply: &mut Reply) {
        let show = |check: &Check| json!({ "name": check.name, "ok": check.ok(), "detail": check.detail() });
        reply.set("healthy", self.failed() == 0);
        reply.set("checks", self.checks.iter().map(show).collect::<Value>());
    }
}

fn find_broken(store: &Store) -> Vec<BrokenFile> {
    let damaged = store.damaged().map(|problem| BrokenFile {
        snapshot: String::new(),
        path: String::new(),
        reason: problem.clone(),
        missing: false,
    });
    let mut broken: Vec<_> = damaged.collect();
    broken.extend(check(store, store.snapshots()));
    broken
}

fn describe_git(workspace: &str) -> String {
    match read_head(workspace) {
        (branch, commit) if branch.is_empty() && commit.is_empty() => {
            "not a git repository (informational)".into()
        }
        (branch, commit) if branch == "HEAD" => format!("repository on commit {commit}"),
        (branch, _) => format!("repository on branch {branch}"),
    }
}

fn run_all(call: &Call) -> Result<Reply> {
    let time = dates::iso(now_ms());
    let parts = Parts {
        snapshots: !call.has("no-snapshots"),
        git: !call.has("no-git"),
        config: !call.has("no-config"),
    };
    let report = Report::new(call, parts);
    let mut reply = Reply::new().with("generatedAt", time.as_str());
    report.add_to(&mut reply);

    let mut by_snapshot = BTreeMap::<&str, Vec<&str>>::new();
    for file in report
        .broken
        .iter()
        .filter(|file| !file.snapshot.is_empty())
    {
        let what = if file.path.is_empty() {
            &file.reason
        } else {
            &file.path
        };
        by_snapshot.entry(&file.snapshot).or_default().push(what);
    }
    reply.set(
        "integrity",
        json!({
            "unrecoverableFileCount": report.broken.len(),
            "brokenSnapshotIds": by_snapshot.keys().collect::<Vec<_>>(),
            "perSnapshot": by_snapshot,
        }),
    );
    let diagnose = |check: &Check| {
        json!({
            "category": check.name,
            "level": if check.ok() { "info" } else { "error" },
            "message": check.detail(),
            "details": { "ok": check.ok() },
            "timestamp": time,
        })
    };
    reply.set(
        "diagnostics",
        report.checks.iter().map(diagnose).collect::<Value>(),
    );
    if let Some(store) = report.store.as_ref().filter(|_| !call.has("no-snapshots")) {
        let (count, bytes) = (store.snapshots().len(), store.objects.total_bytes());
        reply.set(
            "store",
            json!({ "snapshotCount": count, "totalBytes": bytes }),
        );
    }
    if !call.has("no-config") {
        let errors: Vec<_> = report.config_error.iter().collect();
        reply.set(
            "config",
            json!({ "valid": errors.is_empty(), "errors": errors }),
        );
    }
    if !call.has("no-git") {
        let (branch, commit) = read_head(call.workspace());
        let mut git = json!({ "available": !branch.is_empty() || !commit.is_empty() });
        if !branch.is_empty() {
            git["branch"] = branch.into();
        }
        git["leftOut"] = report.left_out.clone().into();
        reply.set("git", git);
    }
    reply.set("version", VERSION);
    if !call.has("no-system") {
        reply.set("systemInfo", describe_system(call, report.store.as_ref()));
    }
    let failed = report.failed();
    let good = report.checks.len() - failed;
    Ok(reply.with(
        "summary",
        json!({ "info": good, "warnings": !report.left_out.is_empty() as u8, "errors": failed }),
    ))
}

fn run_health(call: &Call) -> Result<Reply> {
    let parts = Parts {
        snapshots: !call.has("no-storage"),
        git: !call.has("no-connectivity"),
        config: true,
    };
    let report = Report::new(call, parts);
    let mut reply = Reply::new();
    report.add_to(&mut reply);
    let mut health = Object::new();
    for check in &report.checks {
        let state = json!({ "healthy": check.ok(), "message": check.detail() });
        health.insert(check.name.into(), state);
    }
    let failed = report.checks.iter().filter(|check| !check.ok());
    let issues: Value = failed
        .map(|check| json!({ "message": check.detail() }))
        .collect();
    Ok(reply
        .with("health", health)
        .with("score", 100_usize.saturating_sub(25 * report.failed()))
        .with("issues", issues))
}

fn describe_system(call: &Call, store: Option<&Store>) -> Value {
    let (branch, commit) = read_head(call.workspace());
    let location = call
        .config()
        .map_or(DEFAULT_LOCATION, |config| &config.location);
    let mut info = json!({
        "version": VERSION,
        "extensionVersion": VERSION,
        "workspace": shown(call.workspace()),
        "snapshotLocation": location,
        "totalSnapshots": store.map_or(0, |store| store.snapshots().len()),
        "diskUsage": size_text(store.map_or(0, |store| store.objects.total_bytes())),
        "gitRepository": !branch.is_empty() || !commit.is_empty(),
    });
    if !branch.is_empty() {
        info["gitBranch"] = branch.into();
    }
    // The names Node gives them, which scripts know.
    info["platform"] = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
    .into();
    info["architecture"] = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    }
    .into();
    info
}

fn size_text(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    match bytes {
        0..KB => format!("{bytes} B"),
        KB..MB => format!("{:.1} KB", bytes as f64 / KB as f64),
        _ => format!("{:.1} MB", bytes as f64 / MB as f64),
    }
}

fn run_system(call: &Call) -> Result<Reply> {
    let store = open(call)?;
    Ok(Reply::new().with("systemInfo", describe_system(call, Some(&store))))
}

// ---- What only the extension knows ----

const NO_EXTENSION: &str =
    "VS Code with the CodeLapse extension is not running here, and nothing else keeps this.";

/// Without the extension there are no logs and timings, which is an answer and
/// not a failure.
fn ask(call: &Call, method: &str, data: Value) -> Result<Option<Value>> {
    match extension::ask(call.session, method, data) {
        Ok(answer) => Ok(Some(answer)),
        Err(Failure::NotThere(_)) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Copies parts of the answer. Each has a value for when it is not there.
fn copy_parts<const N: usize>(answer: Option<&Value>, parts: [(&str, Value); N]) -> Reply {
    let mut reply = Reply::new();
    for (name, default) in parts {
        let found = answer.and_then(|answer| answer.get(name)).cloned();
        reply.set(name, found.unwrap_or(default));
    }
    reply
}

fn note_if_missing(reply: Reply, answer: Option<&Value>) -> Reply {
    if answer.is_some() {
        reply
    } else {
        reply.with("message", NO_EXTENSION)
    }
}

fn run_performance(call: &Call) -> Result<Reply> {
    let data = json!({
        "includeHistory": !call.has("no-history"),
        "timeRange": call.text("time-range").unwrap_or("1h"),
    });
    let answer = ask(call, "getPerformanceMetrics", data)?;
    let reply = copy_parts(
        answer.as_ref(),
        [("metrics", json!({})), ("history", json!([]))],
    );
    Ok(note_if_missing(reply, answer.as_ref()))
}

fn run_logs(call: &Call) -> Result<Reply> {
    let mut data = json!({
        "lines": call.number("lines", 1)?.unwrap_or(100),
        "level": call.text("level").unwrap_or("all"),
    });
    if let Some(since) = call.text("since") {
        data["since"] = since.into();
    }
    if call.has("follow") {
        extension::follow_logs(call.session, data)?;
        return Ok(Reply::printed());
    }
    let answer = ask(call, "getLogs", data)?;
    let reply = copy_parts(
        answer.as_ref(),
        [("logs", json!([])), ("totalEntries", json!(0))],
    );
    Ok(note_if_missing(reply, answer.as_ref()))
}

fn run_clear_logs(call: &Call) -> Result<Reply> {
    let mut data = json!({});
    for (option, name) in [("older-than", "olderThan"), ("level", "level")] {
        if let Some(text) = call.text(option) {
            data[name] = text.into();
        }
    }
    let answer = ask(call, "clearLogs", data)?;
    let message = if answer.is_some() {
        "Logs cleared successfully"
    } else {
        NO_EXTENSION
    };
    Ok(copy_parts(answer.as_ref(), [("clearedEntries", json!(0))]).with("message", message))
}
