//! The two slowest commands of CodeLapse in Rust, to compare with the Odin
//! version. See README.md.

mod fs;
mod ignore;
mod manifest;
mod restore;
mod save;
mod scan;
mod store;

use serde::Serialize;
use serde_json::Value;
use std::io::Write;
use store::{Skipped, Snapshot, Store};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Every step that can fail returns one of these, with a text for the user.
pub type Res<T> = Result<T, String>;

pub struct Config {
    pub location: String,
    pub max_snapshots: usize,
    pub max_file_bytes: i64,
    pub add_commit_info: bool,
}

const USAGE: &str = "Usage:
  codelapse-rs snapshot create [description] [--tags a,b] [--notes text] [--favorite]
  codelapse-rs snapshot restore <id> [--backup]";

pub fn warn(text: &str) {
    eprintln!("{text}");
}

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

#[cfg(feature = "crash-test")]
mod crash {
    use std::sync::LazyLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts up to the number in an environment variable.
    pub struct Countdown(LazyLock<usize>, AtomicUsize);

    pub static CRASH: Countdown = Countdown(LazyLock::new(|| read("CODELAPSE_CRASH_AT")), AtomicUsize::new(1));
    pub static FAIL: Countdown = Countdown(LazyLock::new(|| read("CODELAPSE_FAIL_AT")), AtomicUsize::new(1));

    fn read(name: &str) -> usize {
        std::env::var(name).ok().and_then(|text| text.parse().ok()).unwrap_or(0)
    }

    impl Countdown {
        pub fn is_now(&self) -> bool {
            self.1.fetch_add(1, Ordering::SeqCst) == *self.0
        }
    }
}

/// The program can be made to stop dead here, to prove that the next command
/// can recover. Normal builds contain none of this.
#[inline(always)]
pub fn crash_point() {
    #[cfg(feature = "crash-test")]
    if crash::CRASH.is_now() {
        std::process::exit(99);
    }
}

#[inline(always)]
pub fn fail_point() -> bool {
    #[cfg(feature = "crash-test")]
    return crash::FAIL.is_now();
    #[cfg(not(feature = "crash-test"))]
    false
}

fn find_workspace(start: &str) -> String {
    let mut dir = start;
    for _ in 0..10 {
        let signs = [".git", "package.json", ".snapshots", "tsconfig.json", ".vscode"];
        if signs.iter().any(|sign| fs::stat(&fs::join(dir, sign)).is_ok()) {
            return dir.to_owned();
        }
        dir = fs::parent_path(dir);
        if dir.is_empty() {
            break;
        }
    }
    start.to_owned()
}

/// Only the settings these two commands use.
fn load_config(workspace: &str) -> Res<Config> {
    let path = fs::join(workspace, ".vscode/codelapse.json");
    let file: Value = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|err| format!("{path}: {err}"))?,
        Err(err) if fs::missing(err) => Value::Null,
        Err(err) => return Err(format!("Cannot read {path}: {}", fs::error_text(err))),
    };
    let number = |key: &str, default: i64, least: i64| match file.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_i64()
            .filter(|n| *n >= least)
            .ok_or_else(|| format!("{path}: {key} must be a number of at least {least}")),
    };
    if number("maxSnapshotStoreBytes", 0, 0)? != 0 {
        return Err("This comparison does not support maxSnapshotStoreBytes".into());
    }
    let mut max_snapshots = number("maxSnapshots", 50, 1)?;
    if let Some(n) = std::env::var("CODELAPSE_MAX_SNAPSHOTS").ok().and_then(|text| text.parse().ok()) {
        max_snapshots = if n >= 1 { n } else { max_snapshots };
    }
    let location = file.get("snapshotLocation").and_then(Value::as_str).unwrap_or(".snapshots");
    let parts: Vec<_> = location.split('/').filter(|part| !matches!(*part, "" | ".")).collect();
    let inside = !location.starts_with('/') && !parts.is_empty() && parts.iter().all(|part| fs::valid_name(part));
    if !inside || fs::is_git_name(parts[parts.len() - 1]) {
        return Err(format!("The snapshot folder must be inside the workspace, not {location:?}"));
    }
    Ok(Config {
        location: parts.join("/"),
        max_snapshots: max_snapshots as usize,
        max_file_bytes: number("maxFileBytes", 104_857_600, 0)?,
        add_commit_info: file.pointer("/git/addCommitInfo").and_then(Value::as_bool).unwrap_or(true),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownSkipped<'a> {
    path: &'a str,
    reason: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    kept_last_version: bool,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct ShownSnapshot<'a> {
    id: &'a str,
    description: &'a str,
    timestamp: i64,
    #[serde(skip_serializing_if = "str::is_empty")]
    git_branch: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    git_commit_hash: &'a str,
    tags: &'a [String],
    #[serde(skip_serializing_if = "str::is_empty")]
    notes: &'a str,
    is_favorite: bool,
    is_selective: bool,
    selected_files: &'a [String],
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Reply<'a> {
    success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<ShownSnapshot<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restored_files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted_files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup_snapshot: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped: Vec<ShownSkipped<'a>>,
}

fn show(skipped: &[Skipped]) -> Vec<ShownSkipped<'_>> {
    skipped
        .iter()
        .map(|s| ShownSkipped { path: &s.path, reason: &s.reason, kept_last_version: s.kept })
        .collect()
}

fn print(reply: &Reply) -> bool {
    let mut text = serde_json::to_vec(reply).unwrap_or_default();
    text.push(b'\n');
    std::io::stdout().write_all(&text).is_ok()
}

fn run(args: &[String]) -> Res<bool> {
    let mut words = Vec::new();
    let mut snapshot = Snapshot::default();
    let mut backup = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().cloned().ok_or(USAGE);
        match arg.as_str() {
            "--json" => {}
            "--favorite" => snapshot.is_favorite = true,
            "--backup" => backup = true,
            "--notes" => snapshot.notes = value()?,
            "--tags" => {
                let tags = value()?;
                let tags = tags.split(',').map(str::trim).filter(|tag| !tag.is_empty());
                snapshot.tags = tags.map(str::to_owned).collect();
            }
            other if other.starts_with("--") => return Err(USAGE.into()),
            other => words.push(other),
        }
    }
    let cwd = std::env::current_dir().map_err(|err| format!("Cannot find the current folder: {err}"))?;
    let cwd = cwd.to_str().ok_or("The current folder has a name that is not valid text")?;
    if cwd == "/" {
        return Err("Refusing to use the top of the drive as the workspace. Run this inside a project folder.".into());
    }
    let workspace = find_workspace(cwd);
    let config = load_config(&workspace)?;
    // As many threads as the Odin version uses.
    rayon::ThreadPoolBuilder::new()
        .num_threads(cores().min(8))
        .build_global()
        .map_err(|err| err.to_string())?;

    match words[..] {
        ["snapshot", "create", ref description @ ..] if description.len() <= 1 => {
            let given = description.first().copied().unwrap_or_default();
            snapshot.description = if given.is_empty() { "CLI snapshot" } else { given }.to_owned();
            let mut store = Store::open(&workspace, &config)?;
            let s = save::create(&mut store, &config, snapshot)?;
            Ok(print(&Reply {
                success: true,
                snapshot: Some(ShownSnapshot {
                    id: &s.id,
                    description: &s.description,
                    timestamp: s.timestamp,
                    git_branch: &s.git_branch,
                    git_commit_hash: &s.git_commit_hash,
                    tags: &s.tags,
                    notes: &s.notes,
                    is_favorite: s.is_favorite,
                    is_selective: s.is_selective,
                    selected_files: &s.selected_files,
                }),
                message: Some(format!("Snapshot \"{}\" created successfully", s.description)),
                skipped: show(&s.skipped),
                ..Reply::default()
            }))
        }
        ["snapshot", "restore", id] => {
            let mut store = Store::open(&workspace, &config)?;
            let result = restore::restore(&mut store, &config, id, backup)?;
            Ok(print(&Reply {
                success: true,
                message: Some(format!("Snapshot {id} restored successfully")),
                restored_files: Some(result.files),
                deleted_files: Some(result.deleted),
                backup_snapshot: result.backup_id.as_deref(),
                skipped: show(&result.skipped),
                ..Reply::default()
            }))
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let good = run(&args).unwrap_or_else(|err| {
        print(&Reply { error: Some(&err), ..Reply::default() });
        false
    });
    std::process::exit(!good as i32);
}
