//! Talks to the extension in a running VS Code, which answers what needs the
//! editor or its search index. It leaves the address it listens on, and a key,
//! in the workspace. Each message is one line of JSON.

use super::call::Session;
use super::channel::Channel;
use super::print_out;
use crate::engine::CONNECTION_FILE;
use crate::fs;
use crate::json;
use crate::path::{join, parent};
use serde_json::{Value, json};
use std::fmt;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum Failure {
    /// There is no extension, or it is gone. The text says why.
    NotThere(String),
    /// The extension's own answer.
    Refused(String),
}

use Failure::{NotThere, Refused};

type Result<T> = std::result::Result<T, Failure>;

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            NotThere(reason) => write!(
                f,
                "This needs VS Code, running with the CodeLapse extension in this folder. The extension cannot be reached: {reason}."
            ),
            Refused(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for Failure {}

fn not_there<T>(reason: &str) -> Result<T> {
    Err(NotThere(reason.into()))
}

/// Asks one thing.
pub fn ask(session: &Session, method: &str, data: Value) -> Result<Value> {
    Extension::connect(session)?.ask(method, data)
}

/// Prints log lines until the extension stops or somebody presses Ctrl+C.
pub fn follow_logs(session: &Session, data: Value) -> Result<()> {
    let mut extension = Extension::connect(session)?;
    extension.ask("streamLogs", data)?;
    while let Ok(line) = extension.receive(None) {
        let message = json::parse(&line).unwrap_or_default();
        let event = &message["event"];
        if json::text(event, "type") == "log" && !print_out(&event["data"]) {
            break;
        }
    }
    Ok(())
}

struct Extension {
    channel: Channel,
    /// What has arrived and was not handed out yet.
    received: Vec<u8>,
    last_id: u64,
    timeout: Duration,
}

impl Extension {
    fn connect(session: &Session) -> Result<Extension> {
        // VS Code can have a folder inside the project open.
        let file = find_connection_file(&session.folder)
            .or_else(|| find_connection_file(&session.workspace));
        let Some(file) = file else {
            return not_there("it has left no connection file");
        };
        let address = json::text(&file, "socketPath");
        let (false, Some(token)) = (address.is_empty(), file.get("authToken")) else {
            return not_there("its connection file is incomplete; restart VS Code");
        };
        let Ok(channel) = Channel::open(address, session.timeout) else {
            return not_there("it does not listen any more");
        };
        let mut extension = Extension {
            channel,
            received: Vec::new(),
            last_id: 0,
            timeout: session.timeout,
        };
        match extension.ask("authenticate", json!({ "token": token })) {
            Ok(answer) if json::is_true(&answer, "authenticated") => Ok(extension),
            Ok(_) => not_there("it did not accept the key"),
            Err(NotThere(reason) | Refused(reason)) => Err(NotThere(reason)),
        }
    }

    fn ask(&mut self, method: &str, data: Value) -> Result<Value> {
        self.last_id += 1;
        let question = json!({ "id": self.last_id, "method": method, "data": data });
        if self
            .channel
            .write(format!("{question}\n").as_bytes())
            .is_err()
        {
            return not_there("it closed the connection");
        }
        loop {
            let line = self.receive(Some(self.timeout))?;
            let Ok(mut message) = json::parse(&line) else {
                return not_there("it sent something that is not JSON");
            };
            let is_other = message
                .get("id")
                .is_some_and(|id| id.as_u64() != Some(self.last_id));
            if is_other || json::text(&message, "type") == "event" {
                continue;
            }
            if !json::is_true(&message, "success") {
                let reason = match json::text(&message, "error") {
                    "" => "Unknown error",
                    reason => reason,
                };
                return Err(Refused(reason.into()));
            }
            return Ok(message
                .get_mut("result")
                .map(Value::take)
                .unwrap_or_default());
        }
    }

    /// The next line. With a limit, the extension has to finish it in time.
    fn receive(&mut self, limit: Option<Duration>) -> Result<String> {
        const MOST: usize = 256 << 20;
        let started = Instant::now();
        let mut seen = 0;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            if let Some(end) = memchr::memchr(b'\n', &self.received[seen..]) {
                let rest = self.received.split_off(seen + end + 1);
                let line = std::mem::replace(&mut self.received, rest);
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
            seen = self.received.len();
            if seen > MOST {
                return not_there("it sent an answer that is too large");
            }
            let left = limit.map(|limit| limit.saturating_sub(started.elapsed()));
            if left == Some(Duration::ZERO) {
                return not_there("it did not answer in time");
            }
            match self.channel.read(&mut buffer, left) {
                Ok(count @ 1..) => self.received.extend_from_slice(&buffer[..count]),
                Err(err) if err.kind() == ErrorKind::TimedOut => {}
                _ => return not_there("it closed the connection"),
            }
        }
    }
}

/// In this folder or one of those above it.
fn find_connection_file(folder: &str) -> Option<Value> {
    const LEVELS: usize = 5;
    std::iter::successors(Some(folder), |folder| Some(parent(folder)))
        .take(LEVELS)
        .take_while(|folder| !folder.is_empty())
        .filter_map(|folder| fs::read(&join(folder, CONNECTION_FILE)).ok())
        .filter_map(|data| json::parse(&String::from_utf8_lossy(&data)).ok())
        .find(Value::is_object)
}
