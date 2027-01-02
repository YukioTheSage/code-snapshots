//! What --help prints.

use super::args::GLOBAL_OPTIONS;
use super::command::{Command, Opt};
use super::commands::{GROUPS, find_group, options_of};
use std::fmt::Write;

/// About one command, or the group words begin with, or everything.
pub fn text(words: &[String], command: Option<&Command>) -> String {
    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = match command {
        Some(command) => write_command(&mut out, command),
        None => write_group(&mut out, words),
    };
    out.push_str("\nOptions for every command:\n");
    write_options(&mut out, GLOBAL_OPTIONS);
    out.truncate(out.trim_end().len());
    out
}

fn write_command(out: &mut String, command: &Command) -> std::fmt::Result {
    let usage = format!("{} {}", command.name, command.args);
    writeln!(out, "Usage: codelapse {}\n", usage.trim_end())?;
    writeln!(out, "{}", command.description)?;
    let options = options_of(command);
    if !options.is_empty() {
        writeln!(out, "\nOptions:")?;
        write_options(out, &options);
    }
    Ok(())
}

fn write_group(out: &mut String, words: &[String]) -> std::fmt::Result {
    let group = words
        .first()
        .and_then(|word| find_group(word))
        .unwrap_or(&GROUPS[0]);
    let is_top = group.name.is_empty();
    let name = if is_top {
        String::new()
    } else {
        format!("{} ", group.name)
    };
    writeln!(
        out,
        "Usage: codelapse {name}<command> [options]\n\nCommands:"
    )?;
    for command in group.commands {
        let usage = format!("{} {}", command.name, command.args);
        writeln!(out, "  {:<36} {}", usage.trim_end(), command.description)?;
    }
    if is_top {
        writeln!(out, "\nGroups, each with its own --help:")?;
        for other in &GROUPS[1..] {
            let comma = if other.alias.is_empty() { "" } else { ", " };
            let names = [other.name, comma, other.alias].concat();
            writeln!(out, "  {names:<36} {}", other.description)?;
        }
    }
    Ok(())
}

fn write_options(out: &mut String, options: &[Opt]) {
    for option in options {
        let mut left = String::new();
        if !option.short.is_empty() {
            left += &format!("-{}, ", option.short);
        }
        left += &format!("--{}", option.name);
        if !option.value.is_empty() {
            left += &format!(" <{}>", option.value);
        }
        let mut description = option.description.to_owned();
        if !option.default.is_empty() {
            description += &format!(" (default {})", option.default);
        }
        let _ = writeln!(out, "  {left:<26} {description}");
    }
}
