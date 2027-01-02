//! The link between computers. Each of them has the project in a folder of its own, and
//! an agent on one hears what the others changed, and can take it over.
//!
//! The computers never talk to each other directly. Each puts its newest state on a small
//! server and gets those of the others from there, so none of them has to be on at the
//! same time or be reachable. The server is this program too (`server`), and anybody can
//! run it. It only holds what it cannot read: `crypt` encrypts everything with a key that
//! the computers share.
//!
//! An agent never waits for the network. A program in the background (`sync`) keeps what
//! the others did on this computer, and `news` reads that.
//!
//! Nothing of a link is in the project's folder. Whoever sends somebody a project could
//! otherwise make their computer send it back with all that is done in it.

pub mod common;
pub mod crypt;
pub mod log;
pub mod news;
pub mod server;
pub mod state;
pub mod sync;
pub mod take;
pub mod wire;

use crate::engine::objects::sha256;
use crate::engine::{Config, Hash};
use crate::fs::{self, Mode};
use crate::path::{from_system, is_full, join, parent};
use crate::util::{hex, home, now_ms};
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

const SETTINGS: &str = "link";
const CONTACT: &str = "contact";
const RUNNING: &str = "running";
const AHEAD: &str = "ahead";

/// What a computer has to know about a link.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub project: String,
    /// The address of the server.
    pub server: String,
    /// What the server wants to see from those who use it.
    pub permit: String,
    /// The secret of this link, as hexadecimal digits.
    pub secret: String,
    /// This computer.
    pub device: String,
    pub name: String,
    /// The others do not get to see what the agents here were asked for.
    pub hides_requests: bool,
    pub created_at: i64,
}

/// How the last talk with the server went.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Contact {
    /// When it last worked.
    pub worked_at: i64,
    /// Why it does not work now.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub problem: String,
}

/// The link of one project, and the folder with all that belongs to it.
pub struct Link {
    pub dir: String,
    pub settings: Settings,
}

/// Nobody else changes the files of the link until this is dropped.
pub struct Held {
    _file: File,
}

/// Where the links of this user are.
pub fn top() -> Result<String> {
    let named = |name| {
        let path = from_system(std::env::var_os(name)?.to_str()?);
        is_full(&path).then(|| path.trim_end_matches('/').to_owned())
    };
    if let Some(path) = named("CODELAPSE_HOME") {
        return Ok(path);
    }
    let own = if cfg!(windows) {
        named("LOCALAPPDATA").map(|path| join(&path, "CodeLapse"))
    } else {
        named("XDG_DATA_HOME").map(|path| join(&path, "codelapse"))
    };
    own.or_else(|| Some(join(&home()?, ".local/share/codelapse")))
        .context("Cannot find your home folder")
}

/// Makes a folder that only this user can look into.
pub fn make_private(dir: &str) -> Result<()> {
    fs::make_dirs(dir)
        .and_then(|()| {
            if cfg!(unix) {
                fs::set_mode(dir, 0o700)
            } else {
                Ok(())
            }
        })
        .with_context(|| format!("Cannot create {dir}"))
}

fn dir_of(project: &str) -> Result<String> {
    let real = std::fs::canonicalize(project).ok();
    let real = real.and_then(|path| Some(from_system(path.to_str()?)));
    let real = real.unwrap_or_else(|| project.to_owned());
    let mut name = real.trim_start_matches("//?/").to_owned();
    if cfg!(windows) {
        name.make_ascii_lowercase();
    }
    let name = hex(&sha256(name.as_bytes())[..16]);
    Ok(join(&top()?, &format!("links/{name}")))
}

impl Link {
    /// The link of the project in this folder, if it has one.
    pub fn of(project: &str) -> Option<Link> {
        let dir = dir_of(project).ok()?;
        let settings: Settings = read(&join(&dir, SETTINGS))?;
        Some(Link { dir, settings })
    }

    /// The link of the nearest folder, from this one up.
    pub fn find(folder: &str) -> Option<(String, Link)> {
        const LEVELS: usize = 20;
        let above = std::iter::successors(Some(folder), |folder| Some(parent(folder)));
        let mut above = above.take(LEVELS).take_while(|folder| !folder.is_empty());
        above.find_map(|folder| Some((folder.to_owned(), Link::of(folder)?)))
    }

    pub fn create(settings: Settings) -> Result<Link> {
        let dir = dir_of(&settings.project)?;
        if fs::exists(&join(&dir, SETTINGS)) {
            bail!("This project is linked already. \"codelapse link leave\" ends that");
        }
        make_private(&top()?)?;
        make_private(&dir)?;
        for name in ["blobs", "peers", "tmp"] {
            fs::make_dirs(&join(&dir, name)).with_context(|| format!("Cannot write in {dir}"))?;
        }
        let link = Link { dir, settings };
        link.write(SETTINGS, &link.settings)?;
        Ok(link)
    }

    /// Forgets the link on this computer.
    pub fn delete(&self) -> Result<()> {
        // First, as whoever runs in the background stops when this is gone.
        let _ = fs::remove(&self.path(SETTINGS));
        let started = Instant::now();
        while self.is_running() && started.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        loop {
            // It can still write something while this deletes.
            match fs::remove_tree(&self.dir) {
                Err(_) if started.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                done => return done.with_context(|| format!("Cannot delete {}", self.dir)),
            }
        }
    }

    pub fn is_there(&self) -> bool {
        let now: Option<Settings> = read(&self.path(SETTINGS));
        now.is_some_and(|now| now.device == self.settings.device)
    }

    pub fn path(&self, name: &str) -> String {
        join(&self.dir, name)
    }

    pub fn keys(&self) -> Result<crypt::Keys> {
        crypt::Keys::new(&self.settings.secret)
    }

    pub fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        read(&self.path(name))
    }

    pub fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let (path, data) = (self.path(name), serde_json::to_vec(value)?);
        fs::write_safely(&path, &data, &self.path("tmp"), private())
            .with_context(|| format!("Cannot write {path}"))
    }

    /// The same for what can be got again.
    pub fn note(&self, name: &str, value: &impl Serialize) -> Result<()> {
        self.write_soon(name, &serde_json::to_vec(value)?)
    }

    /// Whoever reads the file sees the old or the new version. After a power cut the old
    /// one can be back.
    pub fn write_soon(&self, name: &str, data: &[u8]) -> Result<()> {
        let path = self.path(name);
        fs::write_soon(&path, data, &self.path("tmp"), private())
            .with_context(|| format!("Cannot write {path}"))
    }

    pub fn hold(&self, patience: Duration) -> Result<Held> {
        let file = open_lock(&self.path("lock"))?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Held { _file: file }),
                Err(TryLockError::WouldBlock) if started.elapsed() < patience => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => {
                    bail!("The link is busy: another CodeLapse command is still using it")
                }
                Err(TryLockError::Error(err)) => return Err(err).context("Cannot lock the link"),
            }
        }
    }

    // ---- The program in the background ----

    /// Nothing if one runs already. It counts as running until this is dropped.
    pub fn start_running(&self) -> Result<Option<Held>> {
        let file = open_lock(&self.path(RUNNING))?;
        // Whoever only asks whether one runs has the lock for a moment too.
        for _ in 0..20 {
            if file.try_lock().is_ok() {
                return Ok(Some(Held { _file: file }));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(None)
    }

    pub fn is_running(&self) -> bool {
        let file = File::open(self.path(RUNNING));
        // Shared, so that two who ask at once do not take each other for it.
        file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
    }

    /// Makes sure that one runs.
    pub fn keep_running(&self) {
        if std::env::var_os("CODELAPSE_NO_BACKGROUND").is_none() && !self.is_running() {
            // Without it an agent only hears older news.
            let _ = crate::util::run_later(&self.settings.project, &["link", "run", "--idle"]);
        }
    }

    pub fn contact(&self) -> Contact {
        self.read(CONTACT).unwrap_or_default()
    }

    pub fn note_contact(&self, result: &Result<()>) {
        if !self.is_there() {
            return;
        }
        let contact = match result {
            Ok(()) => Contact {
                worked_at: now_ms(),
                problem: String::new(),
            },
            Err(err) => Contact {
                problem: format!("{err:#}"),
                ..self.contact()
            },
        };
        let _ = self.note(CONTACT, &contact);
    }

    /// How far the clock of the server is ahead of the one here, in ms. All computers
    /// give times by that one, so that a wrong clock does not matter.
    pub fn ahead(&self) -> i64 {
        self.read(AHEAD).unwrap_or(0)
    }

    pub fn note_ahead(&self, ahead: i64) -> Result<()> {
        const WORTH: i64 = 1000;
        if (ahead - self.ahead()).abs() > WORTH {
            self.note(AHEAD, &ahead)?;
        }
        Ok(())
    }

    // ---- Content ----

    /// Text and other files, as the computers exchange them.
    pub fn blob(&self, hash: &Hash) -> Option<Vec<u8>> {
        let data = fs::read(&self.path(&blob_name(hash))).ok()?;
        (sha256(&data) == *hash).then_some(data)
    }

    pub fn has_blob(&self, hash: &Hash) -> bool {
        fs::exists(&self.path(&blob_name(hash)))
    }

    pub fn put_blob(&self, hash: &Hash, data: &[u8]) -> Result<()> {
        if self.has_blob(hash) {
            return Ok(());
        }
        self.write_soon(&blob_name(hash), data)
    }

    /// Deletes the content that is not among these.
    pub fn keep_blobs(&self, keeps: impl Fn(&str) -> bool) {
        for entry in fs::list(&self.path("blobs")).unwrap_or_default() {
            if let Ok(name) = entry.name
                && !keeps(&name)
            {
                let _ = fs::remove(&self.path(&format!("blobs/{name}")));
            }
        }
    }
}

/// Only this user can read what is written.
fn private() -> Mode {
    if cfg!(unix) {
        Mode::Exact(0o600)
    } else {
        Mode::File
    }
}

fn blob_name(hash: &Hash) -> String {
    format!("blobs/{}", hex(hash))
}

fn read<T: DeserializeOwned>(path: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn open_lock(path: &str) -> Result<File> {
    let mut options = OpenOptions::new();
    let options = options.read(true).write(true).create(true).truncate(false);
    options
        .open(path)
        .with_context(|| format!("Cannot open {path}"))
}

/// The settings of the project for looking at its snapshots, without waiting for long.
pub fn patient(config: &Config, patience: Duration) -> Config {
    Config {
        timeout: patience,
        ..config.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_while_somebody_asks_whether_it_runs() {
        let dir = std::env::temp_dir().join(format!("codelapse-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = Link {
            dir: crate::path::from_system(&dir.to_string_lossy()),
            settings: Settings::default(),
        };
        let asks = open_lock(&link.path(RUNNING)).unwrap();
        asks.try_lock_shared().unwrap();
        // Another one who asks gets the right answer.
        assert!(!link.is_running());
        let held = std::thread::scope(|scope| {
            let starts = scope.spawn(|| link.start_running().unwrap());
            std::thread::sleep(Duration::from_millis(20));
            drop(asks);
            starts.join().unwrap()
        });
        assert!(held.is_some() && link.is_running());
        assert!(link.start_running().unwrap().is_none());
        drop(held);
        assert!(!link.is_running());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
