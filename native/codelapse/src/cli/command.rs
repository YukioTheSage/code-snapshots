//! What a command is. The tables with all of them are in `commands`.

use super::ask::Ask;
use super::call::{Call, Reply};
use anyhow::Result;

/// An option, and what it is for.
#[derive(Clone, Copy)]
pub struct Opt {
    pub name: &'static str,
    /// One letter, or empty.
    pub short: &'static str,
    /// What its value is, or empty when it takes none.
    pub value: &'static str,
    pub description: &'static str,
    /// What counts without it, where help has to say so.
    pub default: &'static str,
}

impl Opt {
    pub const fn flag(name: &'static str, description: &'static str) -> Opt {
        Opt::value(name, "", description)
    }

    pub const fn value(name: &'static str, value: &'static str, description: &'static str) -> Opt {
        Opt {
            name,
            short: "",
            value,
            description,
            default: "",
        }
    }

    pub const fn short(self, short: &'static str) -> Opt {
        Opt { short, ..self }
    }

    pub const fn default(self, default: &'static str) -> Opt {
        Opt { default, ..self }
    }
}

pub struct Command {
    /// With its group: "snapshot create".
    pub name: &'static str,
    pub alias: &'static str,
    /// "<needed> [optional]"
    pub args: &'static str,
    pub description: &'static str,
    pub options: &'static [Opt],
    pub run: fn(&Call) -> Result<Reply>,
    /// For the commands that VS Code answers. It then describes the options.
    pub ask: Option<&'static Ask>,
    /// Shown when it fails.
    pub suggestions: &'static [&'static str],
    /// More words after the named ones, such as the test command of `check`.
    pub rest: bool,
    /// At a terminal it answers in words. Everywhere else, and with --json, as JSON.
    pub has_words: bool,
}

impl Command {
    pub const fn new(
        name: &'static str,
        args: &'static str,
        description: &'static str,
        run: fn(&Call) -> Result<Reply>,
    ) -> Command {
        Command {
            name,
            alias: "",
            args,
            description,
            options: &[],
            run,
            ask: None,
            suggestions: &[],
            rest: false,
            has_words: false,
        }
    }

    pub const fn with_words(self) -> Command {
        Command {
            has_words: true,
            ..self
        }
    }

    pub const fn rest(self) -> Command {
        Command { rest: true, ..self }
    }

    pub const fn alias(self, alias: &'static str) -> Command {
        Command { alias, ..self }
    }

    pub const fn options(self, options: &'static [Opt]) -> Command {
        Command { options, ..self }
    }

    pub const fn ask(self, ask: &'static Ask) -> Command {
        Command {
            ask: Some(ask),
            ..self
        }
    }

    pub const fn suggestions(self, suggestions: &'static [&'static str]) -> Command {
        Command {
            suggestions,
            ..self
        }
    }

    /// The name inside its group.
    pub fn short_name(&self) -> &'static str {
        self.name
            .split_once(' ')
            .map_or(self.name, |(_, name)| name)
    }

    pub fn needs_arg(&self, index: usize) -> bool {
        self.args
            .split(' ')
            .nth(index)
            .is_some_and(|arg| arg.starts_with('<'))
    }

    /// How many arguments it can have.
    pub fn arg_count(&self) -> usize {
        self.args.split_whitespace().count()
    }
}

/// Commands that share their first word.
pub struct Group {
    pub name: &'static str,
    pub alias: &'static str,
    pub description: &'static str,
    pub commands: &'static [Command],
}
