//! Reads the command line.

use super::VERSION;
use super::call::Given;
use super::command::{Command, Opt};
use super::commands::{find_command, find_group, options_of};
use super::help;
use anyhow::{Context, Result, bail};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

pub static GLOBAL_OPTIONS: &[Opt] = &[
    Opt::flag("json", "Print JSON (most commands always do)"),
    Opt::flag(
        "silent",
        "Print nothing; only the exit code tells the result",
    ),
    Opt::flag("verbose", "Print how long the command took"),
    Opt::value(
        "timeout",
        "ms",
        "How long to wait for another CodeLapse command",
    ),
    Opt::flag("help", "Show help").short("h"),
    Opt::flag("version", "Show the version").short("V"),
];

pub enum Parsed {
    Run(Request),
    /// Something the command line answers by itself.
    Print {
        text: String,
        ok: bool,
    },
}

pub struct Request {
    pub command: &'static Command,
    pub args: Vec<String>,
    pub options: HashMap<String, Given>,
    pub silent: bool,
    pub verbose: bool,
    pub timeout: Duration,
}

pub fn parse(args: Vec<String>) -> Result<Parsed> {
    let is_empty = args.is_empty();
    // The command is the first one or two words that are not options, so
    // global options may come before or after it.
    let mut words: Vec<String> = Vec::new();
    let mut rest = VecDeque::new();
    let mut command = None;
    let mut args = args.into_iter();
    while command.is_none()
        && let Some(arg) = args.next()
    {
        if arg.starts_with('-') {
            let takes_value = arg == "--timeout";
            rest.push_back(arg);
            if takes_value {
                rest.extend(args.next());
            }
            continue;
        }
        if words.is_empty() && arg == "help" {
            let words: Vec<_> = args.collect();
            let text = help::text(&words, find_command(&words));
            return Ok(Parsed::Print { text, ok: true });
        }
        words.push(arg);
        command = find_command(&words);
        if command.is_none() && (words.len() == 2 || find_group(&words[0]).is_none()) {
            bail!("unknown command '{}'", words[words.len() - 1]);
        }
    }
    rest.extend(args);

    // A command with more words, such as `check npm test --watch`, takes those
    // words as they are. Options of CodeLapse then have to come first.
    if let Some(command) = command.filter(|command| command.rest) {
        return rest_request(command, rest, &words, is_empty);
    }

    let options = command.map(options_of).unwrap_or_default();
    let found = read_options(rest, &options)?;
    if found.contains_key("version") {
        return Ok(Parsed::Print {
            text: VERSION.into(),
            ok: true,
        });
    }
    let wants_help = found.contains_key("help");
    let Some(command) = command.filter(|_| !wants_help) else {
        return Ok(Parsed::Print {
            text: help::text(&words, command),
            ok: wants_help || is_empty,
        });
    };
    into_request(command, found)
}

/// The options by name. What is no option is under the empty name.
type Found = HashMap<String, Given>;

fn read_options(mut rest: VecDeque<String>, own: &[Opt]) -> Result<Found> {
    let mut found = Found::new();
    let mut words = Vec::new();
    while let Some(arg) = rest.pop_front() {
        if arg == "--" {
            words.extend(rest);
            break;
        }
        if arg == "-" || !arg.starts_with('-') {
            words.push(arg);
            continue;
        }
        let is_long = arg.starts_with("--");
        let (name, joined) = if is_long {
            match arg.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (arg.as_str(), None),
            }
        } else {
            let end = arg.char_indices().nth(2).map_or(arg.len(), |(i, _)| i);
            (
                &arg[..end],
                Some(&arg[end..]).filter(|value| !value.is_empty()),
            )
        };
        let Some(option) = own
            .iter()
            .chain(GLOBAL_OPTIONS)
            .find(|option| option.is_named(name))
        else {
            bail!("unknown option '{name}'");
        };
        let text = match (option.value.is_empty(), joined) {
            (true, None) => String::new(),
            (true, Some(_)) if is_long => bail!("option '--{}' takes no value", option.name),
            (true, Some(more)) => {
                // "-fs" means "-f -s".
                rest.push_front(format!("-{more}"));
                String::new()
            }
            (false, Some(value)) => value.to_owned(),
            (false, None) => match rest.pop_front() {
                Some(value) => value,
                None => bail!(
                    "option '--{} <{}>' argument missing",
                    option.name,
                    option.value
                ),
            },
        };
        found.insert(option.name.into(), Given { text, list: None });
    }
    let words = Given {
        list: Some(words),
        ..Given::default()
    };
    found.insert(String::new(), words);
    Ok(found)
}

/// Options of CodeLapse first, then the command to run, with its own options.
fn rest_request(
    command: &'static Command,
    mut rest: VecDeque<String>,
    words: &[String],
    is_empty: bool,
) -> Result<Parsed> {
    let mut found = Found::new();
    let mut args = Vec::new();
    while let Some(arg) = rest.pop_front() {
        if arg == "--" {
            args.extend(rest);
            break;
        }
        if arg == "-" || !arg.starts_with('-') {
            args.push(arg);
            args.extend(rest);
            break;
        }
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        let Some(option) = GLOBAL_OPTIONS.iter().find(|option| option.is_named(name)) else {
            args.push(arg);
            args.extend(rest);
            break;
        };
        let text = if option.value.is_empty() {
            String::new()
        } else if let Some((_, value)) = arg.split_once('=') {
            value.to_owned()
        } else {
            rest.pop_front().with_context(|| {
                format!(
                    "option '--{} <{}>' argument missing",
                    option.name, option.value
                )
            })?
        };
        found.insert(option.name.into(), Given { text, list: None });
    }
    if found.contains_key("version") {
        return Ok(Parsed::Print {
            text: VERSION.into(),
            ok: true,
        });
    }
    let wants_help = found.contains_key("help");
    if wants_help || is_empty {
        return Ok(Parsed::Print {
            text: help::text(words, Some(command)),
            ok: true,
        });
    }
    found.insert(
        String::new(),
        Given {
            list: Some(args),
            ..Given::default()
        },
    );
    into_request(command, found)
}

fn into_request(command: &'static Command, mut options: Found) -> Result<Parsed> {
    let args = options
        .remove("")
        .and_then(|words| words.list)
        .unwrap_or_default();
    let mut timeout = DEFAULT_TIMEOUT;
    if let Some(given) = options.remove("timeout") {
        match given.text.parse() {
            Ok(ms @ 1..) => timeout = Duration::from_millis(ms),
            _ => bail!(
                "Invalid timeout \"{}\". Expected a positive number of milliseconds.",
                given.text
            ),
        }
    }
    if command.needs_arg(args.len()) {
        let missing = command.args.split(' ').nth(args.len()).unwrap_or_default();
        bail!(
            "missing required argument '{}'",
            missing.trim_matches(['<', '>'])
        );
    }
    if args.len() > command.arg_count() && !command.rest {
        bail!(
            "too many arguments for '{}'. Put text with spaces in quotes.",
            command.name
        );
    }
    // `check` and `why` need to know that JSON was asked for. Other commands
    // already print JSON, so the flag changes nothing for them.
    if !command.rest && !command.has_words {
        options.remove("json");
    }
    Ok(Parsed::Run(Request {
        command,
        args,
        silent: options.contains_key("silent"),
        verbose: options.remove("verbose").is_some(),
        timeout,
        options,
    }))
}

impl Opt {
    /// name starts with one dash or two.
    fn is_named(&self, name: &str) -> bool {
        match name.strip_prefix("--") {
            Some(long) => self.name == long,
            None => !self.short.is_empty() && self.short == &name[1..],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(line: &str) -> Request {
        match parse(line.split(' ').map(str::to_owned).collect()) {
            Ok(Parsed::Run(request)) => request,
            Ok(Parsed::Print { text, .. }) => panic!("{line}: {text}"),
            Err(err) => panic!("{line}: {err}"),
        }
    }

    fn error(line: &str) -> String {
        let parsed = parse(line.split(' ').map(str::to_owned).collect());
        parsed.err().map(|err| err.to_string()).unwrap_or_default()
    }

    #[test]
    fn options_can_be_anywhere() {
        let found = request("--silent --timeout 5 snap new -fs text --tags=a,b --files x");
        assert_eq!(found.command.name, "snapshot create");
        assert_eq!(found.args, ["text"]);
        assert!(found.silent && found.timeout == Duration::from_millis(5));
        let text = |name: &str| found.options[name].text.as_str();
        assert_eq!(
            (text("tags"), text("files"), text("selective")),
            ("a,b", "x", "")
        );
        assert!(found.options.contains_key("favorite"));
        assert_eq!(request("snapshot create -- -x").args, ["-x"]);
        assert_eq!(request("snapshot create -tä").options["tags"].text, "ä");
    }

    #[test]
    fn mistakes_are_named() {
        for (line, message) in [
            ("nonsense", "unknown command 'nonsense'"),
            ("snapshot nonsense", "unknown command 'nonsense'"),
            ("status --nonsense", "unknown option '--nonsense'"),
            ("status --json=1", "option '--json' takes no value"),
            (
                "snapshot create -t",
                "option '--tags <tags>' argument missing",
            ),
            ("snapshot compare a", "missing required argument 'id2'"),
            (
                "snapshot show a b",
                "too many arguments for 'snapshot show'. Put text with spaces in quotes.",
            ),
        ] {
            assert_eq!(error(line), message);
        }
        assert!(error("status --timeout 0").starts_with("Invalid timeout \"0\""));
    }
}
