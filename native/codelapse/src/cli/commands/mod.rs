//! All commands, by group. Each group has a table that says what its commands
//! take, followed by what they do.

pub mod agent;
mod analyze;
mod batch;
mod check;
mod chunk;
mod config;
mod copy;
mod diagnostics;
mod files;
pub mod filter;
pub mod find;
mod git;
mod hooks;
mod link;
mod requests;
mod rules;
mod search;
pub mod snapshots;
mod status;
mod store;
mod utility;
mod who;
mod workspace;
pub mod worktree;

use super::command::{Command, Group, Opt};

/// The first one has the commands that are one word.
pub static GROUPS: &[Group] = &[
    group("", "", "", status::COMMANDS),
    group(
        "snapshot",
        "snap",
        "Save, restore, compare and manage snapshots",
        snapshots::COMMANDS,
    ),
    group(
        "files",
        "",
        "Look at, compare, restore and export single files",
        files::COMMANDS,
    ),
    group(
        "filter",
        "f",
        "Find snapshots and edit their details",
        filter::COMMANDS,
    ),
    group("git", "g", "Work with git", git::COMMANDS),
    group(
        "worktree",
        "wt",
        "Git worktrees that are ready at once",
        worktree::COMMANDS,
    ),
    group(
        "copy",
        "",
        "Copies of the project in which agents work at the same time, merged when done",
        copy::COMMANDS,
    ),
    group(
        "agent",
        "",
        "Steps of AI agents: save each one, and undo one alone",
        agent::COMMANDS,
    ),
    group(
        "link",
        "",
        "Let agents on several computers know of each other's work",
        link::COMMANDS,
    ),
    group(
        "rules",
        "r",
        "Rules for automatic snapshots",
        rules::COMMANDS,
    ),
    group("config", "cfg", "Settings", config::COMMANDS),
    group(
        "workspace",
        "ws",
        "The workspace and what is open in the editor",
        workspace::COMMANDS,
    ),
    group(
        "utility",
        "util",
        "Check or export a snapshot",
        utility::COMMANDS,
    ),
    group(
        "diagnostics",
        "diag",
        "Health checks and logs",
        diagnostics::COMMANDS,
    ),
    group(
        "store",
        "",
        "The folder all snapshots are kept in",
        store::COMMANDS,
    ),
    group("search", "", "Search in snapshots", search::COMMANDS),
    group(
        "search-enhanced",
        "se",
        "Search in snapshots, with more detail",
        search::DETAILED_COMMANDS,
    ),
    group(
        "analyze",
        "an",
        "Analyse code (needs VS Code)",
        analyze::COMMANDS,
    ),
    group(
        "chunk",
        "ch",
        "Split code into parts (needs VS Code)",
        chunk::COMMANDS,
    ),
];

const fn group(
    name: &'static str,
    alias: &'static str,
    description: &'static str,
    commands: &'static [Command],
) -> Group {
    Group {
        name,
        alias,
        description,
        commands,
    }
}

/// The group with this name or alias.
pub fn find_group(word: &str) -> Option<&'static Group> {
    let named = &GROUPS[1..];
    named
        .iter()
        .find(|group| is_called(word, group.name, group.alias))
}

/// The command that these one or two words name.
pub fn find_command<T: AsRef<str>>(words: &[T]) -> Option<&'static Command> {
    let (group, name) = match words {
        [] => return None,
        [name] => (&GROUPS[0], name),
        [group, name, ..] => (find_group(group.as_ref())?, name),
    };
    let mut commands = group.commands.iter();
    commands.find(|command| is_called(name.as_ref(), command.short_name(), command.alias))
}

fn is_called(word: &str, name: &str, alias: &str) -> bool {
    !word.is_empty() && (word == name || word == alias)
}

/// The options of a command, wherever they are described.
pub fn options_of(command: &Command) -> Vec<Opt> {
    match command.ask {
        None => command.options.to_vec(),
        Some(ask) => ask
            .fields
            .iter()
            .copied()
            .flatten()
            .map(|field| field.opt)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_command_and_option_can_be_reached() {
        for group in GROUPS {
            for command in group.commands {
                let words: Vec<_> = command.name.split(' ').collect();
                let found = find_command(&words).map(|found| found.name);
                assert_eq!(found, Some(command.name));
                let mut seen = HashSet::new();
                for option in options_of(command) {
                    assert!(
                        seen.insert(option.name),
                        "{} --{}",
                        command.name,
                        option.name
                    );
                    assert!(
                        option.short.is_empty() || seen.insert(option.short),
                        "{} -{}",
                        command.name,
                        option.short
                    );
                }
            }
        }
    }
}
