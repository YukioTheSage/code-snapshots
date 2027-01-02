//! What is remembered about test runs: which saved state passed, and for a run that did
//! not pass as a whole, which tests failed in it.
//!
//! Each command has its own runs. If "npm test gift" passes, that says nothing about the
//! tests of the cart. And in a project where one test always fails, a run with only that
//! one is what the next run is compared with.

use super::command::Tests;
use super::output::Names;
use crate::engine::Store;
use crate::engine::requests::MODE;
use crate::fs::{self, Prepared, Sync};
use crate::util::now_ms;
use anyhow::{Context, Result};
use hashbrown::HashSet;
use serde::{Deserialize, Serialize};

const FILE: &str = "last-check";
/// The limits do not delete the snapshots of these, so there cannot be many.
const MOST: usize = 12;
/// Tests that are still running in the background. Each keeps a snapshot, too.
const MOST_WAITING: usize = 8;
const LONGEST: i64 = 24 * 60 * 60 * 1000;
/// Files that changed during a run. The snapshot from before it tells most of them.
const MOST_DURING: usize = 200;

/// A run after which later ones can be compared.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Run {
    /// Which tests, see Tests.
    pub name: String,
    /// The files as they were when the run began.
    pub snapshot: String,
    pub at: i64,
    /// These changed while the tests ran. Nobody knows which version the tests saw.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub during: Vec<String>,
    /// The tests that failed. None if all passed.
    #[serde(with = "short", skip_serializing_if = "HashSet::is_empty")]
    pub failed: HashSet<u64>,
    /// Those that passed, as far as they were named.
    #[serde(with = "short", skip_serializing_if = "HashSet::is_empty")]
    pub passed: HashSet<u64>,
}

/// Tests that were started in the background, and have not told how they ended.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Waiting {
    pub session: String,
    /// What the agent's program calls it.
    pub task: String,
    /// Where its output goes.
    pub output: String,
    pub tests: Tests,
    pub snapshot: String,
    pub at: i64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Runs {
    /// Oldest first.
    runs: Vec<Run>,
    waiting: Vec<Waiting>,
}

/// The run that a failure is compared with.
pub enum Last<'a> {
    /// The tests that fail now passed in it.
    Passed(&'a Run),
    /// Some tests failed in it already, and it is not known if these are the ones.
    Unsure(&'a Run),
    /// All that fail now also failed before, for as long as anybody knows.
    AlwaysFailed,
    Never,
}

impl Runs {
    /// What is damaged counts as nothing, as only a note depends on it.
    pub fn load(store: &Store) -> Runs {
        let path = store.path(FILE);
        // The store can be from a stranger, and a link can lead anywhere.
        let is_file = fs::lstat(&path).is_ok_and(|stat| stat.is_file());
        let data = is_file.then(|| fs::read(&path).ok()).flatten();
        let runs: Option<Runs> = data.and_then(|data| serde_json::from_slice(&data).ok());
        let mut runs = runs.unwrap_or_default();
        let oldest = now_ms() - LONGEST;
        runs.waiting.retain(|waiting| waiting.at > oldest);
        runs
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        let path = store.path(FILE);
        // A power cut also ends the agent, so this does not wait for the drive.
        Prepared::write(&path, &data, &store.tmp_dir(), MODE, Sync::None)
            .and_then(Prepared::put_in_place)
            .with_context(|| format!("Cannot write {path}"))
    }

    /// The snapshots that a limit must not delete.
    pub fn snapshots(&self) -> impl Iterator<Item = &String> {
        let runs = self.runs.iter().map(|run| &run.snapshot);
        runs.chain(self.waiting.iter().map(|waiting| &waiting.snapshot))
    }

    /// Notes a run in which all passed, or of which all that failed are named.
    pub fn add(&mut self, tests: &Tests, snapshot: &str, names: Names) {
        let run = Run {
            name: tests.name.clone(),
            snapshot: snapshot.to_owned(),
            at: now_ms(),
            during: Vec::new(),
            failed: names.failed,
            passed: names.passed,
        };
        // An older one is only of use if a test passed in it that fails in this one.
        let is_of_use = |old: &Run| old.name != run.name || !run.failed.is_subset(&old.failed);
        self.runs.retain(is_of_use);
        self.runs.push(run);
        let old = self.runs.len().saturating_sub(MOST);
        self.runs.drain(..old);
    }

    /// Notes which files changed while the newest run went on.
    pub fn changed_during(&mut self, mut files: Vec<String>) {
        files.truncate(MOST_DURING);
        if let Some(run) = self.runs.last_mut() {
            run.during = files;
        }
    }

    pub fn wait_for(&mut self, waiting: Waiting) {
        self.waiting.push(waiting);
        let old = self.waiting.len().saturating_sub(MOST_WAITING);
        self.waiting.drain(..old);
    }

    /// Takes out the tests that a notice is about.
    pub fn ended(&mut self, session: &str, task: &str) -> Option<Waiting> {
        let mut all = self.waiting.iter();
        let at = all.position(|one| one.session == session && one.task == task)?;
        Some(self.waiting.remove(at))
    }

    pub fn last(&self, tests: &Tests, now: &Names) -> Last<'_> {
        let newest_first = || self.runs.iter().rev();
        // If all tests passed, so did these.
        let is_wider = |run: &&Run| run.failed.is_empty() && tests.wider.contains(&run.name);
        let wider = newest_first().find(is_wider);
        let own: Vec<&Run> = newest_first()
            .filter(|run| run.name == tests.name)
            .collect();
        let Some(newest) = own.first() else {
            let has_all = |run: &&Run| !now.failed.is_empty() && now.failed.is_subset(&run.passed);
            let named = newest_first().find(has_all);
            let best = [wider, named]
                .into_iter()
                .flatten()
                .max_by_key(|run| run.at);
            return best.map_or(Last::Never, Last::Passed);
        };
        let passed = match own.iter().find(|run| run.failed.is_empty()) {
            // What fails is not named, or the oldest state in which each passed is asked for.
            Some(run) if now.failed.is_empty() => Some(*run),
            None if now.failed.is_empty() => None,
            _ => {
                // A run can stop at the first failure. Then those that are named as passed are
                // the ones that ran.
                let has_passed = |run: &Run, test: &u64| {
                    run.failed.is_empty() || run.passed.contains(test) || run.passed.is_empty()
                };
                let last_pass = |test: &u64| {
                    let others = || own.iter().filter(|run| !run.failed.contains(test));
                    let sure = others().find(|run| has_passed(run, test));
                    sure.or_else(|| others().next())
                };
                let passes: Vec<_> = now.failed.iter().filter_map(last_pass).collect();
                let is_known = now.is_complete || now.count <= newest.failed.len();
                if passes.is_empty() && is_known {
                    return Last::AlwaysFailed;
                }
                passes.into_iter().min_by_key(|run| run.at).copied()
            }
        };
        match (passed, wider) {
            (Some(run), Some(wider)) if wider.at > run.at => Last::Passed(wider),
            (Some(run), _) => Last::Passed(run),
            (None, Some(wider)) => Last::Passed(wider),
            // As many failed before.
            (None, None) if now.count > 0 && now.count <= newest.failed.len() => Last::AlwaysFailed,
            (None, None) => Last::Unsure(newest),
        }
    }
}

/// Hashes as one text, since reading thousands of numbers takes a while.
mod short {
    use super::*;
    use base64::prelude::{BASE64_STANDARD_NO_PAD, Engine};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(names: &HashSet<u64>, out: S) -> Result<S::Ok, S::Error> {
        let data: Vec<u8> = names.iter().flat_map(|name| name.to_le_bytes()).collect();
        out.serialize_str(&BASE64_STANDARD_NO_PAD.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<HashSet<u64>, D::Error> {
        let text = String::deserialize(from)?;
        let data = BASE64_STANDARD_NO_PAD.decode(text).unwrap_or_default();
        let (names, _) = data.as_chunks::<8>();
        Ok(names.iter().map(|name| u64::from_le_bytes(*name)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tests(name: &str, wider: &[&str]) -> Tests {
        Tests {
            name: name.into(),
            wider: wider.iter().map(|name| (*name).into()).collect(),
            ..Tests::default()
        }
    }

    fn names(failed: &[u64], passed: &[u64]) -> Names {
        Names {
            failed: failed.iter().copied().collect(),
            passed: passed.iter().copied().collect(),
            is_complete: !failed.is_empty(),
            count: failed.len(),
        }
    }

    /// The runs one after the other, each with a snapshot named like its place.
    fn after(all: &[(&str, &[u64], &[u64])]) -> Runs {
        let mut runs = Runs::default();
        for (i, (name, failed, passed)) in all.iter().enumerate() {
            runs.add(&tests(name, &[]), &i.to_string(), names(failed, passed));
            runs.runs.last_mut().unwrap().at = i as i64;
        }
        runs
    }

    fn last(runs: &Runs, tests: &Tests, now: &Names) -> String {
        match runs.last(tests, now) {
            Last::Passed(run) => run.snapshot.clone(),
            Last::Unsure(run) => format!("{}?", run.snapshot),
            Last::AlwaysFailed => "always".into(),
            Last::Never => "never".into(),
        }
    }

    #[test]
    fn a_failure_is_compared_with_the_run_where_it_passed() {
        let all = tests("all", &[]);
        let runs = after(&[("all", &[], &[]), ("gift", &[], &[])]);
        assert_eq!(last(&runs, &all, &names(&[1], &[])), "0");
        assert_eq!(last(&runs, &all, &names(&[], &[])), "0");
        assert_eq!(
            last(&runs, &tests("other", &[]), &names(&[1], &[])),
            "never"
        );

        // One always fails, and later another one, too.
        let runs = after(&[("all", &[1], &[]), ("all", &[1, 2], &[])]);
        assert_eq!(last(&runs, &all, &names(&[1], &[])), "always");
        assert_eq!(last(&runs, &all, &names(&[1, 2], &[])), "0");
        assert_eq!(last(&runs, &all, &names(&[1, 3], &[])), "1");
        // The oldest one, so that nothing is missing.
        assert_eq!(last(&runs, &all, &names(&[2, 3], &[])), "0");
        assert_eq!(last(&runs, &all, &names(&[], &[])), "1?");
        // Only the last ones of the output are there, and no more fail than before.
        let some = |count| Names {
            is_complete: false,
            count,
            ..names(&[1], &[])
        };
        assert_eq!(last(&runs, &all, &some(2)), "always");
        assert_eq!(last(&runs, &all, &some(3)), "1?");
    }

    #[test]
    fn a_test_that_did_not_run_did_not_pass() {
        let all = tests("all", &[]);
        let runs = after(&[
            ("all", &[9], &[1, 2]),
            ("all", &[1], &[5]),
            ("all", &[], &[]),
        ]);
        assert_eq!(last(&runs, &all, &names(&[2], &[])), "2");
        let runs = after(&[("all", &[9], &[1, 2]), ("all", &[1], &[5])]);
        assert_eq!(last(&runs, &all, &names(&[2], &[])), "0");
        // It is new.
        assert_eq!(last(&runs, &all, &names(&[3], &[])), "1");
    }

    #[test]
    fn what_a_newer_run_says_as_well_is_forgotten() {
        let runs = after(&[("a", &[1, 2], &[]), ("a", &[1], &[]), ("b", &[], &[])]);
        assert_eq!(runs.runs.len(), 2);
        let runs = after(&[("a", &[1], &[]), ("a", &[2], &[]), ("a", &[], &[])]);
        assert_eq!(runs.runs.len(), 1);
        let many: Vec<String> = (0..50).map(|i| i.to_string()).collect();
        let many: Vec<_> = many
            .iter()
            .map(|name| (&name[..], &[][..], &[][..]))
            .collect();
        assert_eq!(after(&many).runs.len(), MOST);
    }

    #[test]
    fn a_wider_run_and_the_names_of_tests_help() {
        let runs = after(&[("all", &[], &[1, 2]), ("gift", &[], &[2])]);
        let cart = tests("all cart", &["all"]);
        assert_eq!(last(&runs, &cart, &names(&[], &[])), "0");
        // Another command, but it named the same test.
        assert_eq!(last(&runs, &tests("x", &[]), &names(&[1], &[])), "0");
        assert_eq!(last(&runs, &tests("x", &[]), &names(&[2], &[])), "1");
        assert_eq!(last(&runs, &tests("x", &[]), &names(&[1, 3], &[])), "never");
    }

    #[test]
    fn it_can_be_read_again() {
        let mut runs = after(&[("all", &[1, u64::MAX], &[3])]);
        runs.changed_during(vec!["a".into()]);
        let text = serde_json::to_string(&runs).unwrap();
        let again: Runs = serde_json::from_str(&text).unwrap();
        assert_eq!(again.runs[0].failed, runs.runs[0].failed);
        assert_eq!(again.runs[0].passed, runs.runs[0].passed);
        assert_eq!(again.runs[0].during, ["a"]);
        assert_eq!(serde_json::from_str::<Runs>("{}").unwrap().runs.len(), 0);
    }
}
