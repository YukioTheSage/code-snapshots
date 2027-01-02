//! The ignore rules that do not come from .gitignore files in the workspace. No
//! snapshot has those files, so their text is kept beside it. Without that, a
//! later restore could not tell a file that was left out from one that was not
//! there.

use super::ignore::Rules;
use crate::fs;
use crate::git::{common_dir, find_repository};
use crate::path::{from_system, is_full, join, parent};
use crate::util::{home, warn};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct RuleFiles {
    /// There was a .snapshotignore, which takes the place of all files of git.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replace_git: bool,
    /// Later ones win.
    files: Vec<RuleFile>,
}

#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
struct RuleFile {
    /// The way from the folder the rules are about down to the workspace.
    #[serde(skip_serializing_if = "String::is_empty")]
    above: String,
    text: String,
}

impl RuleFiles {
    /// Reads .snapshotignore or, where there is none, what git reads besides
    /// the .gitignore files in the workspace. A file that is there and cannot be
    /// read is an error: guessing could save secrets it was meant to keep out.
    ///
    /// project is where git's files are looked for. For a copy of a project that is
    /// the project itself, as the copy has no repository.
    pub fn find(workspace: &str, project: &str, fold_case: bool) -> Result<RuleFiles> {
        match fs::read(&join(workspace, ".snapshotignore")) {
            Ok(text) => Ok(RuleFiles {
                replace_git: true,
                files: RuleFile::new("", &text).into_iter().collect(),
            }),
            Err(fs::Error::NotFound) => Ok(RuleFiles {
                replace_git: false,
                files: find_of_git(project, fold_case)?,
            }),
            Err(err) => Err(err).context("Cannot read .snapshotignore"),
        }
    }

    pub fn on_built_in(&self, fold_case: bool) -> Arc<Rules> {
        let built_in = Rules::built_in(fold_case);
        self.files.iter().fold(built_in, |rules, file| {
            rules.with_above(&file.above, file.text.as_bytes())
        })
    }

    /// As it is kept with a snapshot, or None when there is nothing to keep.
    pub fn encode(&self) -> Result<Option<Vec<u8>>> {
        if *self == RuleFiles::default() {
            return Ok(None);
        }
        Ok(Some(serde_json::to_vec(self)?))
    }

    pub fn decode(data: &[u8]) -> Result<RuleFiles> {
        Ok(serde_json::from_slice(data)?)
    }
}

impl RuleFile {
    /// Leaves out what is no rule, such as the comments that git puts in every
    /// new repository.
    fn new(above: &str, text: &[u8]) -> Option<RuleFile> {
        let text = String::from_utf8_lossy(text);
        let is_rule = |line: &&str| !line.trim().is_empty() && !line.starts_with('#');
        let rules: Vec<_> = text.split('\n').filter(is_rule).collect();
        (!rules.is_empty()).then(|| RuleFile {
            above: above.to_owned(),
            text: rules.join("\n"),
        })
    }
}

fn find_of_git(workspace: &str, fold_case: bool) -> Result<Vec<RuleFile>> {
    let (Some(repository), Some(common)) = (find_repository(workspace), common_dir(workspace))
    else {
        return Ok(Vec::new());
    };
    let top = repository.top;
    let way = workspace[top.len()..].trim_start_matches('/');
    let mut files = Vec::new();
    if let Some(path) = global_file(&top, &common) {
        match std::fs::read(&path) {
            Ok(text) => files.extend(RuleFile::new(way, &text)),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            // Git goes on without it too.
            Err(err) => warn(format!("Warning: {path} cannot be read: {err}")),
        }
    }
    let path = join(&common, "info/exclude");
    match std::fs::read(&path) {
        Ok(text) => files.extend(RuleFile::new(way, &text)),
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
        Err(err) => return Err(err).with_context(|| format!("Cannot read {path}")),
    }

    // Each folder from the top down to the one above the workspace.
    let mut rules = Rules::none(fold_case);
    for file in &files {
        rules = rules.with("", file.text.as_bytes());
    }
    let mut is_ignored = false;
    for next in steps(way) {
        let folder = parent(next);
        let path = join(&join(&top, folder), ".gitignore");
        match fs::read(&path) {
            Ok(text) => {
                rules = rules.with(folder, &text);
                files.extend(RuleFile::new(below(way, folder), &text));
            }
            Err(fs::Error::NotFound | fs::Error::IsLink) => {}
            Err(err) => return Err(err).with_context(|| format!("Cannot read {path}")),
        }
        is_ignored |= rules.ignores(folder, &next[start_of_name(next)..], true);
    }
    if is_ignored {
        // Git leaves out the whole workspace, but somebody wants snapshots of
        // it. The rules that are not about the workspace itself still count.
        for file in &mut files {
            file.drop_rules_about_workspace(fold_case);
        }
        files.retain(|file| !file.text.is_empty());
    }
    Ok(files)
}

impl RuleFile {
    fn drop_rules_about_workspace(&mut self, fold_case: bool) {
        let is_about = |line: &str| {
            let rule = Rules::none(fold_case).with("", line.as_bytes());
            steps(&self.above)
                .any(|step| rule.ignores(parent(step), &step[start_of_name(step)..], true))
        };
        let others: Vec<_> = self
            .text
            .split('\n')
            .filter(|line| !is_about(line))
            .collect();
        self.text = others.join("\n");
    }
}

/// "a", "a/b" and "a/b/c" for "a/b/c".
fn steps(way: &str) -> impl Iterator<Item = &str> {
    let ends = way.match_indices('/').map(|(i, _)| i);
    let last = (!way.is_empty()).then_some(way.len());
    ends.chain(last).map(|end| &way[..end])
}

fn start_of_name(path: &str) -> usize {
    path.rfind('/').map_or(0, |i| i + 1)
}

/// The rest of way under one of its folders.
fn below<'a>(way: &'a str, folder: &str) -> &'a str {
    way[folder.len()..].trim_start_matches('/')
}

// ---- The ignore file that git uses for all repositories ----

/// Reads the settings of git without starting it, which would take longer than
/// many saves do. Settings that only hold under a condition (includeIf) are not
/// looked at.
fn global_file(top: &str, common: &str) -> Option<String> {
    let home = home();
    let in_home = |path: &str| home.as_ref().map(|home| join(home, path));
    let variable = |name| {
        let value = std::env::var(name).ok();
        value
            .filter(|value| !value.is_empty())
            .map(|value| from_system(&value))
    };
    let own = variable("XDG_CONFIG_HOME").or_else(|| in_home(".config"));
    let mut settings = Vec::new();
    if cfg!(unix) {
        settings.push("/etc/gitconfig".to_owned());
    }
    match variable("GIT_CONFIG_GLOBAL") {
        Some(path) => settings.push(path),
        None => {
            settings.extend(own.as_ref().map(|own| join(own, "git/config")));
            settings.extend(in_home(".gitconfig"));
        }
    }
    settings.push(join(common, "config"));

    let mut found = None;
    for path in &settings {
        read_setting(path, home.as_deref(), 0, &mut found);
    }
    match found {
        Some(path) if path.is_empty() => None,
        Some(path) => Some(full_path(top, &path, home.as_deref())),
        None => own.map(|own| join(&own, "git/ignore")),
    }
}

fn full_path(base: &str, path: &str, home: Option<&str>) -> String {
    let path = from_system(path);
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => join(home, rest),
        _ if is_full(&path) => path,
        _ => join(base, &path),
    }
}

/// Looks for core.excludesFile in a settings file and in those it includes. The
/// last one counts.
fn read_setting(path: &str, home: Option<&str>, depth: usize, found: &mut Option<String>) {
    const DEEPEST: usize = 10;
    let Ok(text) = std::fs::read(path) else {
        return;
    };
    let mut section = String::new();
    for line in String::from_utf8_lossy(&text).lines() {
        let mut line = line.trim_start_matches('\u{feff}').trim();
        if let Some((name, rest)) = line.strip_prefix('[').and_then(|line| line.split_once(']')) {
            section = name.trim().to_ascii_lowercase();
            line = rest.trim();
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (section.as_str(), key.trim().to_ascii_lowercase().as_str()) {
            ("core", "excludesfile") => *found = Some(plain_value(value)),
            ("include", "path") if depth < DEEPEST => {
                let other = full_path(parent(path), &plain_value(value), home);
                read_setting(&other, home, depth + 1, found);
            }
            _ => {}
        }
    }
}

/// A value without its quotes and the comment after it.
fn plain_value(text: &str) -> String {
    let mut value = String::new();
    let mut length = 0;
    let mut in_quotes = false;
    let mut chars = text.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => in_quotes = !in_quotes,
            '#' | ';' if !in_quotes => break,
            '\\' => value.extend(chars.next()),
            _ => value.push(c),
        }
        if in_quotes || !c.is_whitespace() {
            length = value.len();
        }
    }
    value.truncate(length);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_git_does() {
        for (text, value) in [
            (" ~/.ignore  # mine", "~/.ignore"),
            (r#" "a # b" ; c"#, "a # b"),
            (r#""C:\\Users\\a b\\x""#, r"C:\Users\a b\x"),
            ("", ""),
        ] {
            assert_eq!(plain_value(text), value, "{text:?}");
        }
    }

    #[test]
    fn rules_about_the_workspace_itself_do_not_hide_it() {
        let mut file = RuleFile::new("sub/app", b"# x\n*\n\nsub/\n/sub/app\n.env\n!*.md").unwrap();
        file.drop_rules_about_workspace(false);
        assert_eq!(file.text, ".env\n!*.md");
    }
}
