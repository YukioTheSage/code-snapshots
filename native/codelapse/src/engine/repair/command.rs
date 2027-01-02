//! Which tests a command line runs, and what its exit code says about them.
//!
//! "npm test | tail -3" ends like tail, "npm test; true" always ends well, and
//! `git commit -m "fix npm test"` runs no test at all. So the line is read as a shell
//! reads it, as far as that is needed. Whatever stays unclear is not taken for a test,
//! or its exit code for a result.

use crate::engine::objects::sha256;
use crate::path::{is_full, join, parent};
use crate::util::hex;
use serde::{Deserialize, Serialize};

/// The tests that a command runs.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct Tests {
    /// Names the folder and the tests, however the output is cut. The command itself is
    /// not kept, as it can hold a password.
    pub name: String,
    /// The names of runs that hold these tests and more, such as "npm test" for
    /// "npm test cart".
    pub wider: Vec<String>,
    /// If the line ends well, they passed.
    pub zero_is_pass: bool,
    /// If it does not end well, they failed.
    pub other_is_fail: bool,
}

/// What stands between two commands in a line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Then {
    And,
    Or,
    Pipe,
    /// ";" or a new line.
    Next,
    /// "&": nobody waits for it.
    Background,
    End,
}

/// One command of a line, and what comes after it.
#[derive(Debug)]
struct Part {
    words: Vec<String>,
    then: Then,
    /// Files that it writes from the start, with ">".
    into: Vec<String>,
    /// The brackets that it is in, each with a number of its own.
    brackets: Vec<usize>,
}

/// Where the commands of a line are run. What is in brackets has a folder of its own, so
/// that a "cd" in there ends with them.
struct Place {
    folder: String,
    /// The brackets around, and the folder that was left for each.
    left: Vec<(usize, String)>,
}

impl Place {
    fn new(folder: &str) -> Place {
        Place {
            folder: folder.trim_end_matches('/').to_owned(),
            left: Vec::new(),
        }
    }

    /// Goes to where this command is run.
    fn enter(&mut self, brackets: &[usize]) {
        let both = self.left.iter().zip(brackets);
        let same = both.take_while(|((left, _), now)| left == *now).count();
        if let Some((_, folder)) = self.left.drain(same..).next() {
            self.folder = folder;
        }
        for number in &brackets[same..] {
            self.left.push((*number, self.folder.clone()));
        }
    }
}

/// One command of a line, for others than tests.
#[derive(PartialEq, Eq, Debug)]
pub struct Ran {
    /// The program without its folder, and what it was given.
    pub words: Vec<String>,
    /// Where it is run.
    pub folder: String,
    /// Files that it writes from the start, with ">".
    pub into: Vec<String>,
}

/// The commands of a line that is run in this folder, as far as they can be told, also
/// those in `bash -c "..."`.
pub fn commands_in(line: &str, folder: &str) -> Vec<Ran> {
    commands(line, folder, 0)
}

fn commands(line: &str, folder: &str, depth: usize) -> Vec<Ran> {
    const DEEPEST: usize = 4;
    let mut place = Place::new(folder);
    let mut found = Vec::new();
    for part in split(line).unwrap_or_default() {
        place.enter(&part.brackets);
        let mut words = &part.words[..];
        // "if", "sudo", "env A=1" and such stand in front of what is run.
        while let Some(first) = words.first() {
            let count = if is_keyword(words) || is_setting(first) {
                1
            } else {
                let rest = &words[1..];
                match &program(first)[..] {
                    "time" | "nohup" | "command" | "exec" | "env" | "nice" | "sudo" => {
                        1 + options_end(rest, &["-n", "-u"])
                    }
                    "timeout" | "gtimeout" => 2 + options_end(rest, &["-k", "-s"]),
                    _ => break,
                }
            };
            words = words.get(count..).unwrap_or_default();
        }
        if let [cd, to] = words
            && matches!(&cd[..], "cd" | "pushd" | "Set-Location")
        {
            place.folder = go(&place.folder, to);
            continue;
        }
        if let Some(line) = shell_line(words).filter(|_| depth < DEEPEST) {
            found.extend(commands(&line, &place.folder, depth + 1));
        }
        let mut words = words.to_vec();
        if let Some(first) = words.first_mut() {
            *first = program(first);
        }
        found.push(Ran {
            words,
            folder: place.folder.clone(),
            into: part.into,
        });
    }
    found
}

/// The tests in a command line that is run in this folder. Nothing if there are none, or
/// if `codelapse check` runs them, which looks after the result itself.
pub fn tests_in(line: &str, folder: &str) -> Option<Tests> {
    read(line, folder, false)
}

/// The same for a command that somebody says is a test, whatever its name.
pub fn tests_of(args: &[String], folder: &str) -> Tests {
    let found = match args {
        [line] => read(line, folder, true),
        words => match shell_line(words) {
            Some(line) => read(&line, folder, true),
            None => named(words, 0).map(|words| Tests::new(folder, &[words], true, true)),
        },
    };
    found.unwrap_or_else(|| Tests::new(folder, &[args.to_vec()], true, true))
}

impl Tests {
    fn new(folder: &str, runs: &[Vec<String>], zero_is_pass: bool, other_is_fail: bool) -> Tests {
        let name = |runs: &[Vec<String>]| {
            let runs = runs.iter().map(|words| words.join("\u{1f}"));
            let whole = [folder.to_owned()].into_iter().chain(runs);
            let whole = whole.collect::<Vec<_>>().join("\0");
            hex(&sha256(whole.as_bytes())[..8])
        };
        let mut wider = Vec::new();
        if let [words] = runs {
            // Up to the first word that does more than to pick some of the tests.
            let mut end = words.len();
            while end > 1 && picks_some(&words[..end]) {
                end -= 1;
                wider.push(name(&[words[..end].to_vec()]));
            }
        }
        Tests {
            name: name(runs),
            wider,
            zero_is_pass,
            other_is_fail,
        }
    }
}

/// Whether the last word only picks some of the tests: a file, a name, or "-t name".
fn picks_some(words: &[String]) -> bool {
    const PICKS: [&str; 12] = [
        "--",
        "-t",
        "-k",
        "-g",
        "-f",
        "-run",
        "--run",
        "--grep",
        "--filter",
        "--test",
        "--testNamePattern",
        "--testPathPattern",
    ];
    let [.., before, last] = words else {
        return false;
    };
    if last.starts_with('-') {
        let name = last.split_once('=').map_or(&last[..], |(name, _)| name);
        return PICKS.contains(&name);
    }
    // "-u" and "--config" change how the tests run, and so does the word after them.
    !before.starts_with('-') || PICKS.contains(&&before[..])
}

fn read(line: &str, folder: &str, is_test: bool) -> Option<Tests> {
    let parts = split(line)?;
    let mut place = Place::new(folder);
    let mut runs: Vec<(usize, Vec<String>)> = Vec::new();
    let mut inner = None;
    let mut first_folder = None;
    let mut has_pipefail = false;
    for (i, part) in parts.iter().enumerate() {
        place.enter(&part.brackets);
        match &part.words[..] {
            [cd, to] if matches!(&cd[..], "cd" | "pushd" | "Set-Location") => {
                place.folder = go(&place.folder, to);
                continue;
            }
            [set, rest @ ..] if set == "set" => {
                has_pipefail |= rest.iter().any(|word| word == "pipefail");
                continue;
            }
            _ => {}
        }
        if is_own_check(&part.words) {
            return None;
        }
        if let Some(line) = shell_line(&part.words) {
            if let Some(found) = read(&line, &place.folder, false) {
                // One in another one: only as good as both.
                if parts.len() == 1 {
                    return Some(found);
                }
                runs.push((i, vec![found.name.clone()]));
                inner = Some(found);
            }
        } else if let Some(words) = named(&part.words, 0) {
            runs.push((i, words));
        } else {
            continue;
        }
        first_folder.get_or_insert_with(|| place.folder.clone());
    }
    if runs.is_empty() && is_test {
        let of_user = |part: &&Part| !is_harmless(&part.words);
        let first = parts.iter().position(|part| of_user(&part))?;
        runs.push((first, parts[first].words.clone()));
        first_folder = Some(place.folder);
    }
    let last = runs.last()?.0;
    let (mut zero, mut other) = (true, true);
    let words = |i: usize| parts[i].words.first().map_or("", String::as_str);
    if parts.iter().any(|part| is_keyword(&part.words)) {
        (zero, other) = (false, false);
    }
    // After the last tests.
    for part in &parts[last..] {
        match part.then {
            Then::End => {}
            Then::And => other = false,
            Then::Pipe if has_pipefail && zero => other = false,
            _ => (zero, other) = (false, false),
        }
    }
    // Between the tests, and before them.
    for (at, (i, _)) in runs.iter().enumerate() {
        if at + 1 < runs.len()
            && parts[*i..runs[at + 1].0]
                .iter()
                .any(|p| p.then != Then::And)
        {
            zero = false;
        }
        for before in (0..*i).rev() {
            match parts[before].then {
                // If the build before them fails, they did not run at all.
                Then::And => {
                    let is_run = runs.iter().any(|(run, _)| *run == before);
                    other &= is_run || is_harmless(&parts[before].words);
                }
                Then::Next => break,
                Then::Pipe if words(before) == "echo" || words(before) == "yes" => {}
                _ => {
                    (zero, other) = (false, false);
                    break;
                }
            }
        }
    }
    if let Some(inner) = &inner {
        zero &= inner.zero_is_pass;
        other &= inner.other_is_fail;
    }
    let runs: Vec<Vec<String>> = runs.into_iter().map(|(_, words)| words).collect();
    let folder = first_folder.unwrap_or_default();
    Some(Tests::new(&folder, &runs, zero, other))
}

/// The folder after "cd".
fn go(from: &str, to: &str) -> String {
    let to = to.replace('\\', "/");
    let mut place = if is_full(&to) {
        return to.trim_end_matches('/').to_owned();
    } else {
        from.to_owned()
    };
    for name in to.split('/') {
        match name {
            "" | "." => {}
            ".." => place = parent(&place).to_owned(),
            name => place = join(&place, name),
        }
    }
    place
}

fn is_keyword(words: &[String]) -> bool {
    const WORDS: [&str; 14] = [
        "!", "if", "then", "elif", "else", "fi", "while", "until", "for", "do", "done", "case",
        "function", "trap",
    ];
    words.first().is_some_and(|word| WORDS.contains(&&word[..]))
}

/// Commands that never are the reason why a line ends badly, as far as anybody cares.
fn is_harmless(words: &[String]) -> bool {
    let Some(first) = words.iter().find(|word| !is_setting(word)) else {
        return true;
    };
    matches!(
        program(first).as_str(),
        "cd" | "clear"
            | "echo"
            | "export"
            | "pushd"
            | "pwd"
            | "set"
            | "sleep"
            | "source"
            | "."
            | "true"
            | "unset"
    )
}

/// "PORT=1" in front of a command.
fn is_setting(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// "C:\tools\npm.CMD" is npm.
fn program(word: &str) -> String {
    let word = word.replace('\\', "/");
    let name = word
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let ends = [".exe", ".cmd", ".bat", ".ps1"];
    let short = ends.iter().find_map(|end| name.strip_suffix(end));
    short.unwrap_or(&name).to_owned()
}

fn is_own_check(words: &[String]) -> bool {
    let mut words = words.iter().skip_while(|word| is_setting(word));
    let first = words.next().map(|word| program(word)).unwrap_or_default();
    let is_ours = match &first[..] {
        "npx" | "bunx" => words
            .next()
            .is_some_and(|word| word.starts_with("codelapse")),
        name => matches!(name, "codelapse" | "cl"),
    };
    is_ours
        && words
            .find(|word| !word.starts_with('-'))
            .is_some_and(|word| word == "check")
}

/// What stands in `bash -c "..."`.
fn shell_line(words: &[String]) -> Option<String> {
    let mut words = words.iter().skip_while(|word| is_setting(word));
    let first = program(words.next()?);
    let is_shell = matches!(
        &first[..],
        "sh" | "bash" | "zsh" | "dash" | "cmd" | "powershell" | "pwsh"
    );
    if !is_shell {
        return None;
    }
    let is_start = |word: &String| {
        let word = word.to_ascii_lowercase();
        match &first[..] {
            "cmd" => matches!(&word[..], "/c" | "/s/c"),
            "powershell" | "pwsh" => matches!(&word[..], "-c" | "-command"),
            _ => word.starts_with('-') && !word.starts_with("--") && word.ends_with('c'),
        }
    };
    words.find(|word| is_start(word))?;
    let rest: Vec<&str> = words.map(String::as_str).collect();
    match &first[..] {
        // These take all that follows.
        "cmd" | "powershell" | "pwsh" => (!rest.is_empty()).then(|| rest.join(" ")),
        _ => rest.first().map(|line| (*line).to_owned()),
    }
}

/// The words that say which tests these are, if this runs tests.
fn named(words: &[String], depth: usize) -> Option<Vec<String>> {
    if depth > 8 {
        return None;
    }
    // "if npm test; then ..."
    if is_keyword(words) {
        return named(&words[1..], depth + 1);
    }
    // A setting can change what is tested, so it belongs to the name.
    let settings = words.iter().take_while(|word| is_setting(word)).count();
    if settings > 0 {
        let mut all = words[..settings].to_vec();
        all.extend(named(&words[settings..], depth + 1)?);
        return Some(all);
    }
    let first = program(words.first()?);
    let rest = &words[1..];
    let skip = |rest: &[String], count: usize| named(rest.get(count..)?, depth + 1);
    let after_options = |valued: &[&str]| options_end(rest, valued);
    match &first[..] {
        "time" | "nohup" | "command" | "exec" | "env" | "cross-env" | "nice" | "stdbuf"
        | "xvfb-run" | "sudo" | "winpty" => {
            return skip(rest, after_options(&["-n", "-u", "-s"]));
        }
        "timeout" | "gtimeout" => return skip(rest, after_options(&["-k", "-s"]) + 1),
        "npx" | "bunx" | "pnpx" => return skip(rest, after_options(&["-p", "--package"])),
        "uv" | "poetry" | "pipenv" | "pdm" | "hatch" | "rye" | "dotenvx" => {
            let at = after_options(&[]);
            let is_run = rest.get(at).is_some_and(|word| word == "run");
            let after = rest.get(at + 1..)?;
            let options = options_end(after, &["--with", "-p", "--python", "--extra", "--group"]);
            return is_run.then(|| skip(after, options)).flatten();
        }
        "dotenv" => {
            let at = rest.iter().position(|word| word == "--")?;
            return skip(rest, at + 1);
        }
        "bundle" | "mise" => {
            let is_exec = rest.first().is_some_and(|word| word == "exec");
            let at = 1 + usize::from(rest.get(1).is_some_and(|word| word == "--"));
            return is_exec.then(|| skip(rest, at)).flatten();
        }
        _ => {}
    }
    const NO_RUN: [&str; 17] = [
        "--help",
        "-h",
        "--version",
        "--no-run",
        "--collect-only",
        "--collectonly",
        "--co",
        "--list",
        "--listTests",
        "--list-tests",
        "--showConfig",
        "--show-config",
        "--clearCache",
        "--init",
        "--dry-run",
        "-DskipTests",
        "-list",
    ];
    let is_none = |word: &String| {
        let name = word.split_once('=').map_or(&word[..], |(name, _)| name);
        NO_RUN.contains(&name) || name == "-Dmaven.test.skip"
    };
    if rest.iter().any(is_none) {
        return None;
    }
    let word = |i: usize| rest.get(i).map_or("", String::as_str);
    let kept = |start: &[&str], rest: &[String]| {
        let start = start.iter().map(|word| (*word).to_owned());
        let rest = rest.iter().filter(|word| !is_about_output(word));
        Some(start.chain(rest.cloned()).collect::<Vec<_>>())
    };
    let whole = || kept(&[&first], rest);
    let is_test = |word: &str| matches!(word, "test" | "tests" | "check");
    let has = |is_it: &dyn Fn(&str) -> bool| rest.iter().any(|word| is_it(word));
    match &first[..] {
        "npm" | "pnpm" | "yarn" | "bun" => {
            const VALUED: [&str; 9] = [
                "--prefix",
                "-C",
                "--dir",
                "--filter",
                "-F",
                "--cwd",
                "-w",
                "--workspace",
                "--config",
            ];
            let mut at = options_end(rest, &VALUED);
            if word(at) == "workspace" {
                at += 2;
            }
            let options = &rest[..at.min(rest.len())];
            let after = |more: usize| rest.get(at + more..).unwrap_or_default();
            let script = match word(at) {
                "t" | "tst" => "test",
                "run" | "run-script" => {
                    let next = options_end(after(1), &VALUED);
                    let script = after(1 + next).first().map_or("", String::as_str);
                    at += 1 + next;
                    script
                }
                "exec" | "x" | "dlx" => {
                    let next = options_end(after(1), &["-p", "--package"]);
                    return skip(after(1), next);
                }
                verb => verb,
            };
            if is_test_script(script) {
                let mut words = vec![first.clone(), script.to_owned()];
                words.extend(
                    options
                        .iter()
                        .filter(|word| !is_about_output(word))
                        .cloned(),
                );
                let rest = rest.get(at + 1..).unwrap_or_default();
                words.extend(kept(&[], rest)?);
                return Some(words);
            }
            // "yarn jest"
            let is_program = first != "npm" && !script.is_empty();
            is_program.then(|| skip(rest, at)).flatten()
        }
        "jest" | "mocha" | "ava" | "tap" | "jasmine" | "pytest" | "py.test" | "tox" | "nox"
        | "nose2" | "phpunit" | "pest" | "paratest" | "rspec" | "ctest" | "bats" | "gotestsum"
        | "busted" => whole(),
        "vitest" => (!matches!(word(0), "list" | "bench" | "init"))
            .then(whole)
            .flatten(),
        "playwright" | "ng" | "react-scripts" | "deno" | "dart" | "flutter" | "swift" | "mix"
        | "composer" | "dotnet" | "sbt" | "lein" | "stack" | "cabal" | "bazel" | "rails" => {
            is_test(word(0)).then(whole).flatten()
        }
        "cypress" | "karma" => matches!(word(0), "run" | "start").then(whole).flatten(),
        "go" => (word(0) == "test" && !has(&|word| word == "-c"))
            .then(whole)
            .flatten(),
        "zig" => (word(0) == "build" && word(1) == "test")
            .then(whole)
            .flatten(),
        "turbo" | "nx" | "lerna" | "ant" | "mvn" | "mvnw" | "make" | "gmake" | "just" | "task"
        | "rake" | "invoke" | "xcodebuild" => {
            let is_it = |word: &str| {
                is_test(word)
                    || word.starts_with("test:")
                    || matches!(word, "verify" | "integration-test")
            };
            has(&is_it).then(whole).flatten()
        }
        "gradle" | "gradlew" => {
            let is_it = |word: &str| {
                let task = word.rsplit(':').next().unwrap_or_default();
                !word.starts_with('-') && (is_test(task) || task.ends_with("Test"))
            };
            has(&is_it).then(whole).flatten()
        }
        "cargo" => {
            let at = usize::from(word(0).starts_with('+'));
            let is_it = matches!(word(at), "test" | "t")
                || word(at) == "nextest" && matches!(word(at + 1), "run" | "r");
            let rest = rest.get(at + 1..).unwrap_or_default();
            is_it.then(|| kept(&["cargo", "test"], rest)).flatten()
        }
        "node" | "tsx" | "ts-node" | "bash" | "sh" | "zsh" | "ruby" | "php" | "perl" => {
            let is_runner = has(&|word| word == "--test");
            let file = rest.iter().find(|word| !word.starts_with('-'));
            let is_artisan = file.is_some_and(|file| file == "artisan") && word(1) == "test";
            let is_file = file.is_some_and(|file| is_test_file(file));
            (is_runner || is_artisan || is_file).then(whole).flatten()
        }
        "python" | "python3" | "py" => {
            let at = after_options(&["-W", "-X"]);
            let is_module = word(at) == "-m" || rest.iter().any(|word| word == "-m");
            if is_module {
                let at = rest.iter().position(|word| word == "-m")? + 1;
                return match word(at) {
                    "pytest" => kept(&["pytest"], &rest[at + 1..]),
                    "unittest" | "nose2" | "tox" | "nox" => whole(),
                    _ => None,
                };
            }
            let is_django = word(at).ends_with("manage.py") && word(at + 1) == "test";
            (is_django || is_test_file(word(at))).then(whole).flatten()
        }
        _ => {
            let is_path = words[0].contains(['/', '\\']);
            (is_path && is_test_file(&words[0])).then(whole).flatten()
        }
    }
}

/// How many words are options, with the values that some of them take.
fn options_end(words: &[String], valued: &[&str]) -> usize {
    let mut at = 0;
    while let Some(word) = words.get(at) {
        if is_setting(word) {
            // "env PORT=1 npm test"
        } else if !word.starts_with('-') || word == "-" {
            break;
        } else if valued.contains(&&word[..]) {
            at += 1;
        }
        at += 1;
    }
    at
}

/// "test", "test:unit" and "unit-test", but not "latest".
fn is_test_script(name: &str) -> bool {
    let mut parts = name.split([':', '-', '_', '.', '/']);
    parts.any(|part| matches!(part, "test" | "tests"))
}

/// "run-tests.sh", "test.js", "cart.test.mjs"
fn is_test_file(path: &str) -> bool {
    let path = path.replace('\\', "/");
    is_test_script(path.rsplit('/').next().unwrap_or_default())
}

/// Options that only change what is printed. With and without them, it is the same run.
fn is_about_output(word: &str) -> bool {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    matches!(
        name,
        "--silent"
            | "-s"
            | "--quiet"
            | "-q"
            | "-qq"
            | "--verbose"
            | "-v"
            | "-vv"
            | "--color"
            | "--colors"
            | "--no-color"
            | "--nocapture"
    ) || name == "--reporter" && word.contains('=')
}

/// What the next word of a line is.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Next {
    #[default]
    Word,
    /// A file that the output is added to, or that the input is from.
    File,
    /// A file that gets the output and nothing else.
    Into,
    /// What a text ends with that begins in the next line.
    TextEnd,
}

/// The commands of a line, as far as it was read.
#[derive(Default)]
struct Parts {
    done: Vec<Part>,
    words: Vec<String>,
    word: Option<String>,
    next: Next,
    into: Vec<String>,
    text_ends: Vec<String>,
    /// Those that are open, and how many there were.
    brackets: Vec<usize>,
    count: usize,
    /// Those around the command that is read now.
    around: Vec<usize>,
}

impl Parts {
    fn add(&mut self, c: char) {
        self.word.get_or_insert_default().push(c);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            match std::mem::take(&mut self.next) {
                Next::Word => {
                    if self.words.is_empty() {
                        self.around.clone_from(&self.brackets);
                    }
                    self.words.push(word);
                }
                Next::File => {}
                Next::Into => self.into.push(word),
                Next::TextEnd => self.text_ends.push(word),
            }
        }
    }

    fn end_part(&mut self, then: Then) {
        self.end_word();
        let into = std::mem::take(&mut self.into);
        if !self.words.is_empty() {
            let words = std::mem::take(&mut self.words);
            let brackets = std::mem::take(&mut self.around);
            self.done.push(Part {
                words,
                then,
                into,
                brackets,
            });
        }
    }
}

/// Cuts a line into its commands. Nothing if it is too odd to say.
fn split(line: &str) -> Option<Vec<Part>> {
    let mut parts = Parts::default();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let text = parts.word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => text.push(c),
                    }
                }
            }
            '"' => {
                let text = parts.word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if chars.peek().is_some_and(|c| "\"\\$`".contains(*c)) => {
                            text.extend(chars.next());
                        }
                        c => text.push(c),
                    }
                }
            }
            '\\' => match chars.peek() {
                Some('\n') => _ = chars.next(),
                Some('\r') => {
                    chars.next();
                    chars.next_if_eq(&'\n');
                }
                Some(next) if next.is_whitespace() || "'\"\\|&;()<>$`#*?".contains(*next) => {
                    parts.word.get_or_insert_default().extend(chars.next());
                }
                // A path on Windows.
                _ => parts.add(c),
            },
            '`' | '$' if c == '`' || chars.peek() == Some(&'(') => {
                // What another command prints. It is a part of the word.
                let text = parts.word.get_or_insert_default();
                text.push(c);
                let mut depth = 0;
                loop {
                    let next = chars.next()?;
                    text.push(next);
                    match next {
                        '(' => depth += 1,
                        ')' if c == '$' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        '`' if c == '`' => break,
                        _ => {}
                    }
                }
            }
            '#' if parts.word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '\n' => {
                parts.end_part(Then::Next);
                for end in std::mem::take(&mut parts.text_ends) {
                    // The text that a command gets is not a command.
                    loop {
                        let mut text = String::new();
                        while let Some(c) = chars.next_if(|c| *c != '\n') {
                            text.push(c);
                        }
                        let is_over = chars.next().is_none();
                        if text.trim() == end || is_over {
                            break;
                        }
                    }
                }
            }
            c if c.is_whitespace() => {
                parts.end_word();
            }
            ';' => {
                parts.end_part(Then::Next);
            }
            '(' => {
                parts.end_word();
                parts.count += 1;
                parts.brackets.push(parts.count);
            }
            ')' => {
                parts.end_word();
                parts.brackets.pop();
            }
            '|' => {
                let then = if chars.next_if_eq(&'|').is_some() {
                    Then::Or
                } else {
                    chars.next_if_eq(&'&');
                    Then::Pipe
                };
                parts.end_part(then);
            }
            '&' => match chars.peek() {
                Some('&') => {
                    chars.next();
                    parts.end_part(Then::And);
                }
                // "&>file"
                Some('>') => {
                    parts.end_word();
                    let mut count = 0;
                    while chars.next_if_eq(&'>').is_some() {
                        count += 1;
                    }
                    parts.next = if count == 1 { Next::Into } else { Next::File };
                }
                _ => {
                    parts.end_part(Then::Background);
                }
            },
            '>' | '<' => {
                // "2>&1" and "2>/dev/null": the number belongs to the sign.
                if parts
                    .word
                    .as_ref()
                    .is_some_and(|word| word.bytes().all(|b| b.is_ascii_digit()))
                {
                    parts.word = None;
                }
                parts.end_word();
                if c == '<' && chars.peek() == Some(&'<') {
                    chars.next();
                    if chars.next_if_eq(&'<').is_some() {
                        parts.next = Next::File;
                        continue;
                    }
                    chars.next_if_eq(&'-');
                    parts.next = Next::TextEnd;
                    continue;
                }
                let is_added = chars.peek() == Some(&'>');
                while chars.next_if(|c| ">|".contains(*c)).is_some() {}
                if chars.next_if_eq(&'&').is_some() {
                    while chars.next_if(|c| c.is_ascii_digit() || *c == '-').is_some() {}
                } else if c == '>' && !is_added {
                    parts.next = Next::Into;
                } else {
                    parts.next = Next::File;
                }
            }
            c => parts.add(c),
        }
    }
    parts.end_part(Then::End);
    let mut done = parts.done;
    if let Some(last) = done.last_mut()
        && last.then == Then::Next
    {
        last.then = Then::End;
    }
    (!done.is_empty()).then_some(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tests(line: &str) -> Option<Tests> {
        tests_in(line, "/p")
    }

    #[test]
    fn only_what_runs_tests_is_a_test() {
        for line in [
            "npm test",
            "npm t",
            "npm run test:unit",
            "npm --prefix web test",
            "pnpm -r test",
            "yarn workspace web test",
            "yarn jest src/cart",
            "bun test",
            "npx --yes jest",
            "npx vitest run",
            "cd app && npm test",
            "CI=1 npm test",
            "npm test | tail -3",
            "npm test 2>&1 | tail -3",
            "cargo test",
            "cargo +nightly t",
            "cargo nextest run",
            "go test ./...",
            "pytest -q",
            "python -m pytest",
            "python3 manage.py test",
            "uv run pytest",
            "bundle exec rspec",
            "timeout 60 npm test",
            "env A=1 npm test",
            "./gradlew :app:testDebugUnitTest :app:test",
            ".\\gradlew.bat test",
            "C:\\nodejs\\npm.cmd test",
            "mvn -q test",
            "make -C lib test",
            "node --test",
            "node test.js",
            "bash scripts/run-tests.sh",
            "bash -lc 'npm test'",
            "(cd app && npm test)",
            "npm test # all of them",
            "git add . && npm test",
            "cat <<EOF > a\nx\nEOF\nnpm test",
        ] {
            assert!(tests(line).is_some(), "{line}");
        }
        for line in [
            "",
            "npm install",
            "npm run latest",
            "npm run build",
            "echo npm test",
            "echo test",
            "git commit -m \"fix npm test\"",
            "git commit -m 'a\nnpm test\nb'",
            "grep -r \"npm test\" .",
            "cargo test --no-run",
            "cargo test -- --list",
            "cargo build",
            "go test -c ./x",
            "pytest --collect-only",
            "npx jest --listTests",
            "npm test -- --help",
            "mvn install -DskipTests test",
            "cat <<EOF > a\nnpm test\nEOF",
            "# npm test",
            "codelapse check npm test",
            "npx codelapse-cli check npm test",
            "cat test.js",
            "vim cart.test.js",
            "npm test 'unfinished",
        ] {
            assert_eq!(tests(line), None, "{line}");
        }
    }

    #[test]
    fn the_exit_code_counts_only_where_it_is_that_of_the_tests() {
        for (line, zero, other) in [
            ("npm test", true, true),
            ("npm test 2>&1", true, true),
            ("npm test > out.txt 2>&1", true, true),
            ("npm test &> out.txt", true, true),
            ("npm test;", true, true),
            ("npm test\n", true, true),
            ("cd app && npm test", true, true),
            ("sleep 1; npm test", true, true),
            ("export A=1 && npm test", true, true),
            ("npm run build && npm test", true, false),
            ("npm run build; npm test", true, true),
            ("npm test && npm run lint", true, false),
            ("npm test && pytest", true, true),
            ("npm test; pytest", false, true),
            ("npm test | tail -3", false, false),
            ("npm test 2>&1 | tail -3", false, false),
            ("set -o pipefail; npm test | tail -3", true, false),
            ("npm test; true", false, false),
            ("npm test\ntrue", false, false),
            ("npm test || true", false, false),
            ("npm test &", false, false),
            ("npm ci || npm test", false, false),
            ("if npm test; then echo ok; fi", false, false),
            ("! npm test", false, false),
            ("bash -c 'npm test'", true, true),
            ("bash -c 'npm test; true'", false, false),
            ("bash -c 'npm test' | tail", false, false),
            ("echo 'a|b;c' && npm test", true, true),
        ] {
            let found = tests(line).unwrap_or_else(|| panic!("{line}"));
            let trust = (found.zero_is_pass, found.other_is_fail);
            assert_eq!(trust, (zero, other), "{line}");
        }
    }

    #[test]
    fn the_same_tests_have_the_same_name() {
        let name = |line: &str| tests(line).unwrap().name;
        for line in [
            "npm t",
            "npm run test",
            "npm test 2>&1 | tail -20",
            "npm test --silent",
            "sleep 2; npm test",
            "timeout 60 npm test",
            "cd /p && npm test",
        ] {
            assert_eq!(name(line), name("npm test"), "{line}");
        }
        for line in [
            "npm test cart",
            "cd app && npm test",
            "CI=1 npm test",
            "npm run test:unit",
        ] {
            assert_ne!(name(line), name("npm test"), "{line}");
        }
        assert_eq!(
            name("cd app && npm test"),
            tests_in("npm test", "/p/app").unwrap().name
        );
        assert_eq!(name("cd app/../app && npm test"), name("cd app; npm test"));
        assert_eq!(name("python -m pytest a.py"), name("pytest a.py"));
    }

    #[test]
    fn a_wider_run_holds_these_tests() {
        let is_wider = |wide: &str, narrow: &str| {
            let narrow = tests(narrow).unwrap();
            narrow.wider.contains(&tests(wide).unwrap().name)
        };
        assert!(is_wider("npm test", "npm test cart"));
        assert!(is_wider("npm test", "npm test -- -t 'gift wrap'"));
        assert!(is_wider("pytest", "pytest tests/a.py -k name"));
        assert!(is_wider("cargo test", "cargo test --test repair"));
        assert!(!is_wider("npm test cart", "npm test"));
        assert!(!is_wider("npm test", "npm test"));
        // These can run other tests, or in another way.
        assert!(!is_wider("cargo test", "cargo test --all-features"));
        assert!(!is_wider("npx jest", "npx jest --config other.js"));
    }

    #[test]
    fn a_command_that_is_said_to_be_a_test_is_one() {
        let of = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            tests_of(&args, "/p")
        };
        assert_eq!(of(&["npm", "test"]), tests("npm test").unwrap());
        assert_eq!(of(&["npm test"]), tests("npm test").unwrap());
        assert!(of(&["node", "all.mjs", "a;b"]).zero_is_pass);
        assert!(!of(&["sh", "-c", "node all.mjs; true"]).zero_is_pass);
        assert!(!of(&["make verify-all | tail"]).zero_is_pass);
        assert!(of(&["make verify-all"]).other_is_fail);
        assert_ne!(of(&["a"]).name, of(&["b"]).name);
    }
}
