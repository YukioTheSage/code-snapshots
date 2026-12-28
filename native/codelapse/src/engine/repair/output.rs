//! What the output of a test run says: whether they passed, and which tests failed.
//!
//! Only the lines in which a test runner sums up are read. A test can print "2 failed
//! logins", and that must not count.

use hashbrown::HashSet;
use xxhash_rust::xxh3::xxh3_64;

/// The end of the output is what counts. Of a very long one, only so much is read.
const MOST: usize = 1 << 20;
/// More names of tests are not kept.
const MOST_NAMES: usize = 2000;

/// What a run printed, as far as it is understood.
#[derive(Default, Debug)]
pub struct Printed {
    /// Whether all passed. Nothing if the output does not say, or says both.
    pub passed: Option<bool>,
    /// The run was stopped before its end, or some of its results are missing.
    pub is_cut_off: bool,
    pub names: Names,
}

/// The tests that a run named, each as a hash of its name.
#[derive(Default, Debug)]
pub struct Names {
    pub failed: HashSet<u64>,
    pub passed: HashSet<u64>,
    /// As many are known to have failed as the run counted.
    pub is_complete: bool,
    /// How many failed, by the count of the run.
    pub count: usize,
}

pub fn read(output: &str) -> Printed {
    let mut start = output.len().saturating_sub(MOST);
    while !output.is_char_boundary(start) {
        start += 1;
    }
    let output = without_colors(&output[start..]);
    let mut printed = Printed::default();
    let (mut is_bad, mut is_good, mut is_named_bad) = (false, false, false);
    // cargo starts one program after the other, and each has a result of its own.
    let (mut started, mut ended) = (0, 0);
    // go test names no test that failed to build.
    let mut count = 0;
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match sum(line) {
            Some(Sum::Failed(some)) => {
                is_bad = true;
                count = count.max(some);
            }
            Some(Sum::Passed) => is_good = true,
            None => {}
        }
        if line.starts_with("Running ") && line.ends_with(')') || line.starts_with("Doc-tests ") {
            started += 1;
        }
        ended += usize::from(line.starts_with("test result: "));
        printed.is_cut_off |= is_stop(line);
        if let Some((name, failed)) = named(line) {
            is_named_bad |= failed;
            let hash = xxh3_64(name.as_bytes());
            let names = &mut printed.names;
            let list = if failed {
                &mut names.failed
            } else {
                &mut names.passed
            };
            if list.len() < MOST_NAMES {
                list.insert(hash);
            }
        }
    }
    let names = &mut printed.names;
    let failed = &names.failed;
    names.passed.retain(|name| !failed.contains(name));
    names.count = count;
    names.is_complete = !names.failed.is_empty() && names.failed.len() >= count.max(1);
    printed.is_cut_off |= started > ended && ended > 0;
    printed.passed = match (is_bad, is_good, is_named_bad) {
        (true, ..) => Some(false),
        // "FAIL" can also be what a test has printed.
        (false, true, true) => None,
        (false, true, false) => Some(true),
        (false, false, true) => Some(false),
        (false, false, false) => None,
    };
    printed
}

/// "\x1b[31mFAIL\x1b[0m" without what colors it.
fn without_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(code) = rest.strip_prefix('[') {
            let end = code.find(|c: char| c.is_ascii_alphabetic());
            rest = end.map_or("", |end| &code[end + 1..]);
        }
    }
    out.push_str(rest);
    out
}

/// Something other than the tests has ended the run.
fn is_stop(line: &str) -> bool {
    const STARTS: [&str; 7] = [
        "Command timed out",
        "command timed out",
        "[Request interrupted",
        "Command was aborted",
        "Terminated",
        "Killed",
        "^C",
    ];
    STARTS.iter().any(|start| line.starts_with(start))
}

enum Sum {
    /// So many failed, or 0 if the line does not say how many.
    Failed(usize),
    Passed,
}

/// Reads a line in which a test runner sums up.
fn sum(line: &str) -> Option<Sum> {
    const BAD: [&str; 7] = [
        "FAIL",
        "FAILED",
        "FAILURES!",
        "ERRORS!",
        "BUILD FAILED",
        "[INFO] BUILD FAILURE",
        "Some tests failed.",
    ];
    const BAD_STARTS: [&str; 8] = [
        "FAIL\t",
        "--- FAIL: ",
        "test result: FAILED",
        "error: test failed",
        "error: test run failed",
        "npm ERR! Test failed",
        "npm error Test failed",
        "error Command failed with exit code",
    ];
    const GOOD: [&str; 5] = [
        "OK",
        "PASS",
        "All tests passed!",
        "[INFO] BUILD SUCCESS",
        "All tests passed.",
    ];
    if BAD.contains(&line) || BAD_STARTS.iter().any(|start| line.starts_with(start)) {
        return Some(Sum::Failed(0));
    }
    // go: "ok  \tshop/cart\t0.01s"
    const GOOD_STARTS: [&str; 3] = ["ok  \t", "OK (", "BUILD SUCCESSFUL"];
    if GOOD.contains(&line) || GOOD_STARTS.iter().any(|start| line.starts_with(start)) {
        return Some(Sum::Passed);
    }
    let (good, bad) = counts(line)?;
    match (good, bad) {
        (_, Some(bad)) if bad > 0 => Some(Sum::Failed(bad)),
        (Some(good), _) if good > 0 => Some(Sum::Passed),
        _ => None,
    }
}

const BAD: [&str; 10] = [
    "failed", "failure", "failures", "failing", "fail", "fails", "error", "errors", "broken",
    "crashed",
];
const GOOD: [&str; 5] = ["passed", "passing", "pass", "passes", "succeeded"];
/// What else can stand in such a line.
const OTHER: [&str; 57] = [
    "a",
    "and",
    "assertions",
    "cancelled",
    "completed",
    "deselected",
    "did",
    "duration",
    "duration_ms",
    "examples",
    "example",
    "executed",
    "expect",
    "calls",
    "files",
    "file",
    "filtered",
    "finished",
    "flaky",
    "ignored",
    "in",
    "incomplete",
    "measured",
    "ms",
    "not",
    "of",
    "ok",
    "out",
    "pending",
    "ran",
    "rerun",
    "result",
    "risky",
    "run",
    "runs",
    "s",
    "seconds",
    "skipped",
    "skips",
    "snapshots",
    "suite",
    "suites",
    "summary",
    "test",
    "tests",
    "time",
    "todo",
    "todos",
    "total",
    "unexpected",
    "warning",
    "warnings",
    "with",
    "xfailed",
    "xpassed",
    "info",
    "min",
];

/// How many passed and how many failed, by a line that has nothing in it but such
/// numbers: "Tests: 1 failed, 2 passed", "=== 3 passed, 1 error in 0.1s ===", "# fail 0",
/// "Tests run: 5, Failures: 1, Errors: 0".
fn counts(line: &str) -> Option<(Option<usize>, Option<usize>)> {
    // Most lines are something else, so this has to be quick.
    if line.len() > 300 || !line.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    #[derive(PartialEq)]
    enum Token<'a> {
        Number(usize),
        Word(&'a str),
        /// ":" or "=" after a word.
        Is,
        Sign,
    }
    let small = line.to_ascii_lowercase();
    // node begins such lines with a small i that counts as a letter.
    let is_word = |c: char| c.is_alphabetic() && c != '\u{2139}' || c == '_';
    let mut tokens = Vec::new();
    let mut rest = &small[..];
    while let Some(c) = rest.chars().next() {
        let len = if c.is_ascii_digit() {
            // "0.12s", "12ms", "100%", "00:01"
            let len = rest.find(|c: char| !(c.is_alphanumeric() || ".%".contains(c)));
            let len = len.unwrap_or(rest.len());
            let digits = rest[..len].trim_end_matches(['.', '%']);
            tokens.push(digits.parse().map_or(Token::Sign, Token::Number));
            len
        } else if is_word(c) {
            let len = rest.find(|c: char| !is_word(c)).unwrap_or(rest.len());
            tokens.push(Token::Word(&rest[..len]));
            len
        } else {
            match c {
                ':' | '=' if matches!(tokens.last(), Some(Token::Word(_))) => {
                    tokens.push(Token::Is)
                }
                c if c.is_whitespace() => {}
                _ => tokens.push(Token::Sign),
            }
            c.len_utf8()
        };
        rest = &rest[len..];
    }
    let is_known = |token: &Token| match token {
        Token::Word(word) => BAD.contains(word) || GOOD.contains(word) || OTHER.contains(word),
        _ => true,
    };
    if !tokens.iter().all(is_known) {
        return None;
    }
    let (mut good, mut bad) = (None, None);
    for (i, token) in tokens.iter().enumerate() {
        let Token::Word(word) = token else { continue };
        let list = if BAD.contains(word) {
            &mut bad
        } else if GOOD.contains(word) {
            &mut good
        } else {
            continue;
        };
        let before = |back: usize| i.checked_sub(back).map(|at| &tokens[at]);
        let is_tests = |token: Option<&Token>| {
            matches!(
                token,
                Some(Token::Word("test" | "tests" | "suites" | "files"))
            )
        };
        let number = match (tokens.get(i + 1), tokens.get(i + 2)) {
            (Some(Token::Is), Some(Token::Number(number))) => Some(*number),
            (Some(Token::Is), _) => None,
            // "# fail 0" and nothing more.
            (Some(Token::Number(number)), None) if i <= 1 => Some(*number),
            _ => match before(1) {
                Some(Token::Number(number)) => Some(*number),
                other if is_tests(other) => match before(2) {
                    Some(Token::Number(number)) => Some(*number),
                    _ => None,
                },
                _ => None,
            },
        };
        if let Some(number) = number {
            *list = Some(list.unwrap_or(0) + number);
        }
    }
    // "5 examples, 0 failures" does not say that the others passed, but they did.
    if good.is_none() && bad == Some(0) {
        let is_tests = |token: &Token| {
            matches!(
                token,
                Token::Word("test" | "tests" | "example" | "examples" | "runs")
            )
        };
        let is_some = |token: &Token| matches!(token, Token::Number(number) if *number > 0);
        good = (tokens.iter().any(is_tests) && tokens.iter().any(is_some)).then_some(1);
    }
    (good.is_some() || bad.is_some()).then_some((good, bad))
}

/// The name of a test in this line, and whether it failed.
fn named(line: &str) -> Option<(&str, bool)> {
    fn of(name: &str, failed: bool) -> Option<(&str, bool)> {
        let name = without_time(name);
        (!name.is_empty()).then_some((name, failed))
    }
    // cargo: "test cart::total ... ok"
    if let Some((name, end)) = line
        .strip_prefix("test ")
        .and_then(|rest| rest.split_once(" ... "))
    {
        return match end.split([' ', ',']).next()? {
            "ok" => of(name, false),
            "FAILED" => of(name, true),
            _ => None,
        };
    }
    // TAP: "not ok 2 - total # TODO"
    let tap = [("not ok ", true), ("ok ", false)];
    if let Some((rest, failed)) = tap
        .iter()
        .find_map(|(start, failed)| Some((line.strip_prefix(start)?, *failed)))
    {
        let (name, note) = rest.split_once(" # ").unwrap_or((rest, ""));
        let note = note.to_ascii_uppercase();
        if note.starts_with("TODO") || note.starts_with("SKIP") {
            return None;
        }
        let name = name.trim_start_matches(|c: char| c.is_ascii_digit());
        return of(name.trim_start_matches([' ', '-']), failed);
    }
    // go: "FAIL\tshop/cart\t0.01s", "--- FAIL: TestCart (0.00s)"
    let tabs = [("FAIL\t", true), ("ok  \t", false)];
    for (start, failed) in tabs {
        if let Some(rest) = line.strip_prefix(start) {
            return of(rest.split(['\t', ' ']).next()?, failed);
        }
    }
    let starts = [
        ("--- FAIL: ", true),
        ("--- PASS: ", false),
        ("FAIL: ", true),
        ("ERROR: ", true),
        ("FAIL ", true),
        ("FAILED ", true),
        ("PASS ", false),
        ("PASSED ", false),
        ("\u{2715} ", true),
        ("\u{2716} ", true),
        ("\u{2717} ", true),
        ("\u{d7} ", true),
        ("\u{2713} ", false),
        ("\u{2714} ", false),
    ];
    for (start, failed) in starts {
        let Some(name) = line.strip_prefix(start) else {
            continue;
        };
        let name = name.trim_start();
        if name.starts_with("failing tests") || name.starts_with('(') {
            return None;
        }
        // nextest: "FAIL [   0.01s] shop cart::total"
        let name = match name.strip_prefix('[') {
            Some(rest) => rest.split_once(']')?.1.trim_start(),
            None => name,
        };
        // pytest: "FAILED tests/a.py::test_total - assert 1 == 2"
        let name = name.split_once(" - ").map_or(name, |(name, _)| name);
        return of(name, failed);
    }
    // pytest -v: "tests/a.py::test_total PASSED [ 50%]"
    if line.contains("::") {
        for (word, failed) in [(" PASSED", false), (" FAILED", true), (" ERROR", true)] {
            if let Some((name, _)) = line.split_once(word) {
                return of(name, failed);
            }
        }
    }
    None
}

/// "src/cart.test.js (5.1 s)" takes another time in each run.
fn without_time(name: &str) -> &str {
    let name = name.trim();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some((start, time)) = name
            .strip_suffix(close)
            .and_then(|name| name.rsplit_once(open))
            && time.starts_with(|c: char| c.is_ascii_digit())
            && time.ends_with('s')
        {
            return start.trim_end();
        }
    }
    let Some((start, time)) = name.rsplit_once(' ') else {
        return name;
    };
    let number = time.trim_end_matches("ms").trim_end_matches('s');
    let is_time = number.len() < time.len() && number.parse::<f64>().is_ok();
    if is_time { start.trim_end() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_line_that_sums_up_counts() {
        let passed = |output: &str| read(output).passed;
        for output in [
            "Tests:       2 passed, 2 total",
            "Test Suites: 1 passed, 1 total\nTests:       3 passed, 3 total\nSnapshots:   0 total\nTime:        0.5 s",
            " Test Files  1 passed (1)\n      Tests  3 passed (3)",
            "\x1b[32m\x1b[1m3 passed\x1b[0m\x1b[32m in 0.01s\x1b[0m",
            "===== 3 passed, 1 warning in 0.12s =====",
            "  3 passing (12ms)",
            "test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
            "ok  \tshop/cart\t0.01s",
            "# tests 3\n# pass 3\n# fail 0",
            "\u{2139} tests 3\n\u{2139} pass 3\n\u{2139} fail 0",
            "Tests run: 5, Failures: 0, Errors: 0, Skipped: 0",
            "5 examples, 0 failures",
            "OK (5 tests, 10 assertions)",
            "Ran 3 tests in 0.001s\n\nOK",
            "ok | 5 passed | 0 failed (12ms)",
            " 5 pass\n 0 fail\nRan 5 tests across 1 file. [8.00ms]",
            "Passed!  - Failed:     0, Passed:     2, Skipped:     0, Total:     2, Duration: 5 ms",
            "100% tests passed, 0 tests failed out of 5",
            "2 failed logins are refused\nTests: 1 passed",
            "it should fail 3 times\n1 passed",
        ] {
            assert_eq!(passed(output), Some(true), "{output}");
        }
        for output in [
            "Tests:       1 failed, 2 passed, 3 total",
            "Test Suites: 1 failed, 1 passed, 2 total\nTests:       2 passed, 2 total",
            "      Tests  1 failed | 2 passed (3)",
            "1 failed, 2 passed in 0.12s",
            "3 passed, 1 error in 0.1s",
            "  3 passing (12ms)\n  1 failing",
            "test result: FAILED. 4 passed; 1 failed; 0 ignored",
            "test result: FAILED. 4 passed; 1 failed\ntest result: ok. 1 passed; 0 failed",
            "ok  \tx/a\t0.1s\nFAIL\tx/b\t0.2s\nFAIL",
            "FAIL\tx/b [build failed]\nok  \tx/c\t0.1s",
            "--- FAIL: TestCart (0.00s)\nok  \tx/c\t0.1s",
            "# pass 3\n# fail 1",
            "Tests run: 5, Failures: 0, Errors: 2, Skipped: 0",
            "Tests: 5, Assertions: 5, Failures: 1.",
            "5 examples, 1 failure",
            "FAILED (failures=1, errors=2)",
            "FAILED (errors=1)",
            "5 tests completed, 1 failed",
            "Executed 5 tests, with 1 failure (0 unexpected) in 0.1 (0.2) seconds",
            "FAIL src/cart.js",
            "npm error Test failed.  See above for more details.",
            "80% tests passed, 1 tests failed out of 5",
        ] {
            assert_eq!(passed(output), Some(false), "{output}");
        }
        for output in [
            "",
            "all good",
            "0 tests",
            "2 failed logins are refused",
            "FAIL is what a test prints\nTests: 1 passed",
            "Found 0 errors.",
            "should pass 3 times",
        ] {
            assert_eq!(passed(output), None, "{output}");
        }
    }

    #[test]
    fn a_run_that_was_stopped_is_seen() {
        for output in [
            "Tests: 1 passed\nTerminated",
            "Command timed out after 2m",
            "Running unittests a (x)\ntest result: ok. 1 passed; 0 failed\nRunning tests/b.rs (y)\ntest c ... ok",
        ] {
            assert!(read(output).is_cut_off, "{output}");
        }
        let whole = "Running unittests a (x)\ntest result: ok. 1 passed; 0 failed\nDoc-tests a\ntest result: ok. 0 passed; 0 failed";
        assert!(!read(whole).is_cut_off);
    }

    #[test]
    fn a_test_has_the_same_name_in_each_run() {
        let names = |output: &str| {
            let names = read(output).names;
            (names.failed, names.passed)
        };
        for (a, b) in [
            ("FAIL src/a.test.js (5.1 s)", "FAIL src/a.test.js"),
            ("PASS src/a.test.js (5.1 s)", "PASS src/a.test.js (12 ms)"),
            ("\u{2713} adds (3 ms)", "\u{2713} adds"),
            ("\u{2716} adds (0.53ms)", "\u{2716} adds"),
            ("--- FAIL: TestCart (0.00s)", "--- FAIL: TestCart (0.10s)"),
            ("FAILED a.py::test_x - assert 1 == 2", "FAILED a.py::test_x"),
            ("a.py::test_x PASSED [ 10%]", "PASSED a.py::test_x"),
            ("not ok 2 - total", "not ok 3 - total"),
            ("FAIL\tshop/cart\t0.1s", "FAIL\tshop/cart [build failed]"),
            ("test a::b ... FAILED", "test a::b ... FAILED"),
            (
                "FAIL [   0.01s] shop cart::total",
                "FAIL [   0.02s] shop cart::total",
            ),
        ] {
            assert_eq!(names(a), names(b), "{a}");
            assert_ne!(names(a), Default::default(), "{a}");
        }
        for output in [
            "not ok 2 - total # TODO later",
            "ok 1 - total # SKIP",
            "\u{2716} failing tests:",
            "test a ... ignored",
        ] {
            assert_eq!(names(output), Default::default(), "{output}");
        }
    }

    #[test]
    fn it_is_known_whether_all_that_failed_are_named() {
        let is_complete = |output: &str| read(output).names.is_complete;
        assert!(is_complete(
            "FAILED a.py::x\nFAILED a.py::y\n2 failed in 0.1s"
        ));
        assert!(!is_complete("FAILED a.py::y\n2 failed in 0.1s"));
        assert!(!is_complete("2 failed in 0.1s"));
        assert!(is_complete("FAIL src/a.test.js"));
    }
}
