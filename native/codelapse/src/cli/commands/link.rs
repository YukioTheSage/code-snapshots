//! The link of the project with the same one on other computers.

use crate::cli::agents;
use crate::cli::call::{Call, Reply, Session};
use crate::cli::command::{Command, Opt};
use crate::cli::show;
use crate::engine::bring::Kept;
use crate::engine::copies::{CopyOf, check_name};
use crate::engine::save::{self, Details};
use crate::engine::{Access, Config, Store};
use crate::link::crypt::{self, Code};
use crate::link::news::{self, quiet_for};
use crate::link::server::Server;
use crate::link::sync::{Worker, load_peers, problems, still_open};
use crate::link::take::{Taken, how_to_settle, take};
use crate::link::{Link, Settings};
use crate::path::{from_system, join, shown};
use crate::util::{hex, now_ms, random_hex, warn};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::net::{IpAddr, TcpListener, UdpSocket};

const NAME: Opt = Opt::value(
    "name",
    "name",
    "What the others call this computer (default: its own name)",
);
const NO_REQUESTS: Opt = Opt::flag(
    "no-requests",
    "Do not send what you ask your agents for, only the files they change",
);

pub static COMMANDS: &[Command] = &[
    Command::new(
        "link serve",
        "",
        "Run the server that the computers meet on, until it is stopped",
        run_serve,
    )
    .options(&[
        Opt::value("port", "number", "Where it listens").default("7420"),
        Opt::value(
            "bind",
            "address",
            "Listen only on this address of the computer",
        )
        .default("0.0.0.0"),
        Opt::value("data", "folder", "Where it keeps what is encrypted"),
        Opt::value(
            "address",
            "url",
            "How others reach it, if it is behind a proxy, such as https://link.example.com",
        ),
        Opt::value("max-mb", "number", "Room for each linked project").default("1000"),
    ]),
    Command::new(
        "link create",
        "<server>",
        "Link this project, with the address that \"link serve\" shows",
        run_create,
    )
    .options(&[NAME, NO_REQUESTS]),
    Command::new(
        "link join",
        "<code>",
        "Link this project with one on another computer, with the code from there",
        run_join,
    )
    .options(&[NAME, NO_REQUESTS]),
    Command::new(
        "link code",
        "",
        "Show the code again that another computer needs to join",
        run_code,
    ),
    Command::new(
        "link status",
        "",
        "Show the other computers, what they changed, and whether the link works",
        run_status,
    )
    .alias("ls"),
    Command::new(
        "link take",
        "[computer]",
        "Bring what was done on another computer so far into this project",
        run_take,
    )
    .options(&[Opt::flag("dry-run", "Only show what would change")]),
    Command::new(
        "link sync",
        "",
        "Send and get what is new now, without the program in the background",
        run_sync,
    ),
    Command::new(
        "link run",
        "",
        "Keep the link up to date until this is stopped (agents start it by themselves)",
        run_run,
    )
    .options(&[Opt::flag(
        "idle",
        "Stop after two hours in which nothing changed",
    )]),
    Command::new(
        "link leave",
        "",
        "End the link on this computer, and delete what it sent from the server",
        run_leave,
    ),
];

// ---- serve ----

fn run_serve(call: &Call) -> Result<Reply> {
    let port = call.number("port", 0)?.unwrap_or(7420);
    let port = u16::try_from(port).context("There is no such port")?;
    let bind = call.text("bind").unwrap_or("0.0.0.0");
    let dir = match call.text("data") {
        Some(typed) => call.session.typed_path(typed),
        None => join(&crate::link::top()?, "server"),
    };
    let most = call.number("max-mb", 1)?.unwrap_or(1000) as u64 * 1024 * 1024;
    let bind: IpAddr = bind.parse().context("This is not an address")?;
    let listener =
        TcpListener::bind((bind, port)).with_context(|| format!("Cannot listen on port {port}"))?;
    let port = listener.local_addr()?.port();
    let server = Server::open(&dir, most)?;
    let address = match call.text("address") {
        Some(typed) => check_address(typed)?.0,
        None => {
            let own = if bind.is_unspecified() {
                own_address()
            } else {
                bind
            };
            match own {
                IpAddr::V6(own) => format!("http://[{own}]:{port}"),
                IpAddr::V4(own) => format!("http://{own}:{port}"),
            }
        }
    };
    let address = format!("{address}/#{}", server.key());
    let said = json!({
        "success": true,
        "address": address,
        "data": shown(&dir),
        "message": format!("The server runs. In a project, run: codelapse link create \"{address}\""),
    });
    println!("{said}");
    server.run(&listener)?;
    Ok(Reply::printed())
}

/// The address that others in the same network reach this computer by. Nothing is sent
/// for this.
fn own_address() -> IpAddr {
    let ask = || {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    ask().unwrap_or(IpAddr::from([127, 0, 0, 1]))
}

/// The address without its key, and the key.
fn check_address(typed: &str) -> Result<(String, &str)> {
    let (address, key) = typed.split_once('#').unwrap_or((typed, ""));
    let address = address.trim().trim_end_matches('/');
    let host = address
        .strip_prefix("http://")
        .or(address.strip_prefix("https://"));
    if host.is_none_or(|host| host.is_empty() || host.contains(['?', '@', ' '])) {
        bail!("{address:?} is not the address of a server. It looks like http://192.168.1.5:7420");
    }
    Ok((address.to_owned(), key.trim()))
}

// ---- create, join, leave ----

/// The project and its settings. The hooks of agents may have been set up further up.
fn project_of(call: &Call) -> Result<(String, Config)> {
    let folder = &call.session.folder;
    let project = agents::project_of(folder).unwrap_or_else(|| call.workspace().to_owned());
    let config = config_of(call, &project)?;
    Ok((project, config))
}

fn config_of(call: &Call, project: &str) -> Result<Config> {
    let session = Session {
        folder: project.to_owned(),
        workspace: project.to_owned(),
        ..call.session.clone()
    };
    session.config()
}

fn find(call: &Call) -> Result<(Link, Config)> {
    let found = Link::find(&call.session.folder);
    let (project, link) = found.context(
        "This project is not linked with another computer. \"codelapse link create\" and \"codelapse link join\" do that",
    )?;
    let config = config_of(call, &project)?;
    Ok((link, config))
}

fn run_create(call: &Call) -> Result<Reply> {
    let (server, key) = check_address(call.arg(0))?;
    if key.is_empty() {
        bail!(
            "The address has no key. Copy all of what \"codelapse link serve\" shows, with the part after #"
        );
    }
    let secret = hex(&crypt::random());
    let room = crypt::Keys::new(&secret)?.room();
    let code = Code {
        permit: crypt::permit(key, &room),
        server,
        secret,
    };
    let (link, reply) = begin(call, &code)?;
    Ok(reply.with("code", code.text()?).with(
        "message",
        format!(
            "This project is linked as {}. On the other computer, in the same project, run: codelapse link join <code>. Whoever has the code can read and change what is linked, so send it like a password",
            link.settings.name
        ),
    ))
}

fn run_join(call: &Call) -> Result<Reply> {
    let code = Code::read(call.arg(0))?;
    check_address(&code.server)?;
    let (link, mut reply) = begin(call, &code)?;
    let peers = load_peers(&link);
    let names: Vec<_> = peers.iter().map(|peer| peer.state.name.clone()).collect();
    let is_empty = |peer: &crate::link::common::Peer| peer.files.is_empty();
    if let Some(peer) = peers
        .iter()
        .find(|peer| !is_empty(peer) && peer.shares_nothing(&link))
    {
        reply.set(
            "warning",
            format!(
                "No file here is the same as on {}. Is this the same project, and the same folder of it?",
                peer.state.name
            ),
        );
    }
    Ok(reply.with("computers", names).with(
        "message",
        format!("This project is linked as {}", link.settings.name),
    ))
}

/// Links the project. If the server cannot be reached, nothing is left behind.
fn begin(call: &Call, code: &Code) -> Result<(Link, Reply)> {
    let (project, config) = project_of(call)?;
    let name = match call.text("name") {
        Some(name) => name.to_owned(),
        None => own_name(),
    };
    check_name(&name).with_context(|| "Name this computer with --name")?;
    let mut store = Store::open(&project, &config, Access::Write)?;
    if store
        .copy_of
        .as_ref()
        .is_some_and(|of: &CopyOf| !of.project.is_empty())
    {
        bail!(
            "This folder is a copy. Link the project itself: {}",
            shown(store.project())
        );
    }
    let about = Details {
        description: "Before linking with other computers".into(),
        tags: vec!["auto".into()],
        ..Details::default()
    };
    save::create_if_changed(&mut store, &config, about)?;
    drop(store);

    let link = Link::create(Settings {
        project: project.clone(),
        server: code.server.clone(),
        permit: code.permit.clone(),
        secret: code.secret.clone(),
        device: random_hex::<16>(),
        name: name.clone(),
        hides_requests: call.has("no-requests"),
        created_at: now_ms(),
    })?;
    let worker = Worker::new(link, &config)?;
    let started = worker.receive(std::time::Duration::ZERO).and_then(|()| {
        let peers = load_peers(&worker.link);
        let mut names = peers.iter().map(|peer| &peer.state.name);
        if names.any(|other| other.eq_ignore_ascii_case(&name)) {
            bail!("Another computer in this link is called {name}. Name this one with --name");
        }
        worker.once()
    });
    if let Err(err) = started {
        let _ = worker.link.delete();
        return Err(err.context("The project was not linked"));
    }
    let link = worker.link;
    link.keep_running();
    let mut reply = Reply::new()
        .with("project", shown(&project))
        .with("name", name)
        .with("server", code.server.as_str());
    if code.server.starts_with("http://") {
        reply.set(
            "note",
            "The address begins with http://. What is sent is encrypted by CodeLapse all the same",
        );
    }
    Ok((link, reply))
}

/// The name of this computer, as far as it can be one here.
fn own_name() -> String {
    let named = ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok());
    let name = named
        .filter(|name| !name.is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| {
            let asked = std::process::Command::new("hostname").output().ok()?;
            String::from_utf8(asked.stdout).ok()
        });
    let name = name.unwrap_or_default();
    let name = name
        .trim()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    let name = name.trim_matches('-');
    if name.is_empty() {
        "computer".into()
    } else {
        name.into()
    }
}

fn run_code(call: &Call) -> Result<Reply> {
    let (link, _) = find(call)?;
    let code = Code {
        server: link.settings.server.clone(),
        permit: link.settings.permit.clone(),
        secret: link.settings.secret.clone(),
    };
    Ok(Reply::new().with("code", code.text()?).with(
        "message",
        "Whoever has the code can read and change what is linked, so send it like a password",
    ))
}

fn run_leave(call: &Call) -> Result<Reply> {
    let (link, config) = find(call)?;
    let worker = Worker::new(link, &config)?;
    let left = worker.leave();
    worker.link.delete()?;
    let mut reply = Reply::new().with("message", "This computer has left the link");
    if let Err(err) = left {
        reply.set(
            "warning",
            format!(
                "The server could not be told, so what this computer sent is still there, encrypted: {err:#}"
            ),
        );
    }
    Ok(reply)
}

// ---- status ----

fn run_status(call: &Call) -> Result<Reply> {
    /// More than this nobody wants to read in a list.
    const NAMED: usize = 20;
    let Some((project, link)) = Link::find(&call.session.folder) else {
        return Ok(Reply::new().with("linked", false));
    };
    let contact = link.contact();
    let seen = news::seen(&link);
    let news = news::load(&link).into_iter().map(|news| {
        let quiet = quiet_for(contact.worked_at, seen.get(&news.device).copied());
        let mut item = json!({
            "name": news.name,
            "connected": quiet.is_none(),
            "changedCount": news.files.len(),
            "changed": news.files.iter().take(NAMED).map(|file| &file.path).collect::<Vec<_>>(),
        });
        if let Some(at) = seen.get(&news.device) {
            item["lastSeen"] = (*at).into();
        }
        if !news.request.is_empty() {
            item["request"] = news.request.into();
        }
        item["atWork"] = news.is_at_work.into();
        let unsure = news.files.iter().filter(|file| file.unsure);
        let unsure: Vec<_> = unsure.take(NAMED).map(|file| &file.path).collect();
        if !unsure.is_empty() {
            item["unknownWhoChanged"] = json!(unsure);
        }
        item
    });
    let mut reply = Reply::new()
        .with("linked", true)
        .with("project", shown(&project))
        .with("name", link.settings.name.as_str())
        .with("server", link.settings.server.as_str())
        .with("sendsRequests", !link.settings.hides_requests)
        .with("running", link.is_running())
        .with("lastContact", contact.worked_at)
        .with("computers", news.collect::<Value>());
    let open: Vec<String> = still_open(&link).into_iter().map(|one| one.path).collect();
    if !open.is_empty() {
        reply.set("twoVersionsIn", open);
        reply.set(
            "warning",
            "Nothing new is sent from here until the files in twoVersionsIn are settled",
        );
    }
    let mut problems = problems(&link);
    if !contact.problem.is_empty() {
        problems.insert(0, contact.problem);
    }
    if !problems.is_empty() {
        reply.set("problems", problems);
    }
    Ok(reply)
}

// ---- keeping it up to date ----

fn run_sync(call: &Call) -> Result<Reply> {
    let (link, config) = find(call)?;
    Worker::new(link, &config)?.once()?;
    Ok(Reply::new().with("message", "Everything is up to date"))
}

fn run_run(call: &Call) -> Result<Reply> {
    let (link, config) = find(call)?;
    let is_idle = call.has("idle");
    if !is_idle {
        warn("The link is kept up to date until you stop this");
    }
    Worker::new(link, &config)?.run(is_idle)?;
    Ok(Reply::new().with("message", "Stopped"))
}

// ---- take ----

fn run_take(call: &Call) -> Result<Reply> {
    let (link, config) = find(call)?;
    let for_show = call.has("dry-run");
    let taken = take(&link, &config, call.arg(0), for_show)?;
    let reply = show_taken(&link, &taken, for_show);
    if !for_show {
        link.keep_running();
        // The next look puts right what this could not.
        let _ = Worker::new(link, &config).and_then(|worker| worker.refresh());
    }
    Ok(reply)
}

fn show_taken(link: &Link, taken: &Taken, for_show: bool) -> Reply {
    let from = &taken.from;
    let mut reply = Reply::new()
        .with("from", from.as_str())
        .with("project", shown(&from_system(&link.settings.project)));
    if !taken.unsettled.is_empty() {
        reply.fail();
        reply.set(
            "error",
            "Nothing was changed. The files in twoVersionsIn still have two versions. Choose what counts, and delete the lines with <<<<<<<, ======= and >>>>>>>, or the file named there",
        );
        let open = taken.unsettled.iter().map(|one| {
            let mut item = json!({ "path": one.path });
            if !one.beside.is_empty() {
                item["otherVersion"] = one.beside.as_str().into();
            }
            item
        });
        reply.set("twoVersionsIn", open.collect::<Value>());
        return reply;
    }
    reply.set(
        "changes",
        json!({
            "added": taken.added,
            "modified": taken.modified,
            "deleted": taken.deleted,
        }),
    );
    if !taken.merged.is_empty() {
        reply.set("mergedByLine", taken.merged.clone());
    }
    if !taken.moved.is_empty() {
        let moved = taken.moved.iter();
        let moved = moved.map(|moved| json!({ "from": moved.from, "to": moved.to }));
        reply.set("followedRenames", moved.collect::<Value>());
    }
    if !taken.clashes.is_empty() {
        let clashes = taken.clashes.iter().map(|clash| {
            let mut item = json!({ "path": clash.path, "reason": clash.reason });
            if let Some(kept) = &clash.kept {
                if let Kept::Beside(path) = kept {
                    item["otherVersion"] = path.as_str().into();
                }
                item["settle"] = how_to_settle(kept).into();
            }
            item
        });
        reply.set("conflicts", clashes.collect::<Value>());
    }
    if !taken.missing.is_empty() {
        reply.set("missing", taken.missing.clone());
        reply.set(
            "warning",
            "The files in missing were changed there too, but are too large or did not get here yet. Try again in a moment",
        );
    }
    if let Some(snapshot) = &taken.snapshot {
        reply.set("snapshot", show::snapshot(snapshot));
    }
    if taken.is_refused {
        reply.fail();
        reply.set(
            "error",
            "Nothing was changed, because of the files in conflicts",
        );
        return reply;
    }
    let count = taken.added.len() + taken.modified.len() + taken.deleted.len();
    let files = format!("{count} {}", if count == 1 { "file" } else { "files" });
    if !for_show {
        let text = match (count, taken.clashes.is_empty()) {
            (0, true) => format!("This project already has everything from {from}"),
            (_, true) => format!("Took {files} from {from}"),
            (_, false) => format!(
                "Took {files} from {from}. Both changed the files in conflicts. Settle them before you go on"
            ),
        };
        reply.set("message", text);
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooks_of_agents_are_never_sent() {
        for agent in agents::AGENTS {
            assert!(!crate::link::state::is_shared(agent.file), "{}", agent.file);
        }
    }

    #[test]
    fn an_address_is_checked() {
        let (address, key) = check_address(" https://a.example/#k ").unwrap();
        assert_eq!((&address[..], key), ("https://a.example", "k"));
        for wrong in ["", "a.example", "ftp://x", "http://", "http://u@x"] {
            assert!(check_address(wrong).is_err(), "{wrong}");
        }
    }
}
