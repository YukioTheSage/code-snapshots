//! Finds code in all snapshots at once, by words and, if there are vectors, by
//! meaning.
//!
//! Every piece of code is in the index once, however many snapshots have it.
//! `words` and `chunks` say what a word and a piece are, `segment` and `index`
//! keep them, `vectors` keeps what an AI model made of them, and `rank` puts what
//! was found in order.

mod chunks;
mod files;
mod index;
mod question;
mod rank;
mod segment;
mod vectors;
mod words;

pub use files::{language, may_hold_secrets};
pub use index::Added;

use super::{Hash, Snapshot, Store};
use crate::util::hex;
use anyhow::{Context, Result};
use files::{FileState, is_language, list_states};
use hashbrown::{HashMap, HashSet};
use index::Index;
use question::Question;
use rank::{Meaning, Ranked, Ranking};
use segment::Key;
use std::cmp::Reverse;
use vectors::Vectors;

pub struct Search<'a> {
    pub text: &'a str,
    /// Empty for all.
    pub languages: Vec<String>,
    pub limit: usize,
    /// The lowest score that is still shown, from 0 to 1.
    pub least: f32,
    /// The question as a vector, and the name of the model that made it.
    pub vector: Option<(String, Vec<f32>)>,
}

/// A piece of code that was found.
pub struct Found {
    pub path: String,
    /// The newest snapshot that has it, as a position in the list.
    pub snapshot: usize,
    /// It is not in the newest state of the file, or the file is gone.
    pub is_gone: bool,
    /// Lines from 0, end not included.
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// How much of the question is in it, or how close it is in meaning, from 0
    /// to 1. The order also goes by other things.
    pub score: f32,
    /// The words of the question that are in it, without their endings.
    pub words: Vec<String>,
}

pub struct Answer {
    pub found: Vec<Found>,
    /// How many different pieces of code were searched.
    pub pieces: usize,
    /// Whether vectors were used.
    pub by_meaning: bool,
    /// What the snapshots are written in, whatever was asked for. The one with
    /// the most files is first.
    pub languages: Vec<&'static str>,
}

/// Snapshots are given with the newest first.
pub fn search(store: &Store, snapshots: &[&Snapshot], asked: &Search) -> Result<Answer> {
    let mut states = list_states(store, snapshots);
    let languages = list_languages(&states);
    if !asked.languages.is_empty() {
        states.retain(|state| {
            let mut languages = asked.languages.iter();
            languages.any(|language| is_language(&state.path, language))
        });
    }
    let (index, _) = Index::open(store, &hashes(&states))?;
    let question = Question::new(asked.text);
    let vectors = asked.vector.as_ref().and_then(|(model, question)| {
        let vectors = Vectors::open(store, model)?;
        Some((vectors, question))
    });
    let meaning = vectors
        .as_ref()
        .map(|(vectors, question)| Meaning { question, vectors });
    let ranking = Ranking::new(&index, &states, &question);
    let pieces = ranking.pieces;
    // Some are left out below.
    let mut ranked = ranking.rank(meaning, asked.limit.saturating_mul(4));
    ranked.retain(|ranked| ranked.score >= asked.least);
    Ok(Answer {
        found: without_older_versions(store, &ranked, asked.limit),
        pieces,
        by_meaning: vectors.is_some(),
        languages,
    })
}

/// Adds snapshots to the index before anybody searches.
pub fn prepare(store: &Store, snapshots: &[&Snapshot]) -> Result<Added> {
    let states = list_states(store, snapshots);
    let (_, added) = Index::open(store, &hashes(&states))?;
    Ok(added)
}

fn list_languages(states: &[FileState]) -> Vec<&'static str> {
    let mut files: HashMap<&str, usize> = HashMap::new();
    for state in states {
        *files.entry(language(&state.path)).or_default() += 1;
    }
    files.remove("unknown");
    let mut languages: Vec<_> = files.into_iter().collect();
    languages.sort_by_key(|&(name, files)| (Reverse(files), name));
    languages.into_iter().map(|(name, _)| name).collect()
}

fn hashes(states: &[FileState]) -> Vec<Hash> {
    states.iter().map(|state| state.hash).collect()
}

/// Code that was edited is in the index in each of its versions. Only one of
/// those that are much alike is shown: the newest.
fn without_older_versions(store: &Store, ranked: &[Ranked], limit: usize) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    for next in ranked {
        let Some(text) = read_lines(store, next) else {
            continue;
        };
        let next = Found {
            path: next.state.path.clone(),
            snapshot: next.state.snapshot,
            is_gone: next.state.is_gone,
            start: next.place.start as usize,
            end: next.place.end as usize,
            text,
            score: next.score,
            words: next.words.iter().map(|word| (*word).to_owned()).collect(),
        };
        let alike = found.iter().position(|known| {
            known.path == next.path
                && known.snapshot != next.snapshot
                && are_alike(&known.text, &next.text)
        });
        match alike {
            Some(i) if next.snapshot < found[i].snapshot => found[i] = next,
            Some(_) => {}
            None if found.len() < limit => found.push(next),
            None => break,
        }
    }
    found
}

fn read_lines(store: &Store, ranked: &Ranked) -> Option<String> {
    let data = store.objects.get(&ranked.state.hash).ok()?;
    let text = String::from_utf8(data).ok()?;
    let (start, end) = (ranked.place.start as usize, ranked.place.end as usize);
    let lines = text.split_inclusive('\n');
    Some(lines.skip(start).take(end - start).collect())
}

/// Whether half of the lines of the shorter one are in the other.
fn are_alike(a: &str, b: &str) -> bool {
    let lines = |text| -> HashSet<&str> {
        let lines = str::lines(text).map(str::trim);
        lines.filter(|line| line.len() > 2).collect()
    };
    let (a, b) = (lines(a), lines(b));
    let same = a.intersection(&b).count();
    same > 0 && same * 2 >= a.len().min(b.len())
}

/// A piece that has no vector of a model yet.
pub struct Unread {
    pub key: String,
    pub path: String,
    pub text: String,
}

pub struct Unreads {
    /// How many there are in all.
    pub total: usize,
    /// How many have one.
    pub known: usize,
    pub first: Vec<Unread>,
}

/// What to give to an AI model, newest first. That can be one on somebody else's
/// computer, so files that are there to hold secrets are left out.
pub fn list_without_vector(
    store: &Store,
    snapshots: &[&Snapshot],
    model: &str,
    limit: usize,
) -> Result<Unreads> {
    let mut states = list_states(store, snapshots);
    let (index, _) = Index::open(store, &hashes(&states))?;
    states.retain(|state| !may_hold_secrets(&state.path));
    let vectors = Vectors::open(store, model);
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    let mut known = 0;
    for state in &states {
        for place in index.places(&state.hash).unwrap_or_default() {
            let key = index.piece(place.piece).key;
            let is_known = vectors.as_ref().is_some_and(|vectors| vectors.has(&key));
            if seen.insert(key) {
                if is_known {
                    known += 1;
                } else {
                    wanted.push((key, state, place));
                }
            }
        }
    }
    let total = wanted.len();
    let mut texts: HashMap<Hash, String> = HashMap::new();
    let mut first = Vec::new();
    for (key, state, place) in wanted.into_iter().take(limit) {
        if !texts.contains_key(&state.hash) {
            let text = String::from_utf8(store.objects.get(&state.hash)?);
            texts.insert(state.hash, text.context("Text was stored that is none")?);
        }
        first.push(Unread {
            key: hex(&key),
            path: state.path.clone(),
            text: index::text_to_read(&texts[&state.hash], *place),
        });
    }
    Ok(Unreads {
        total,
        known,
        first,
    })
}

/// Keeps the vectors that a model made of pieces, by their keys.
pub fn save_vectors(store: &Store, model: &str, new: &[(Key, Vec<f32>)]) -> Result<()> {
    let index = Index::load(store).unwrap_or_default();
    let in_use = index.keys().copied().collect();
    vectors::save(store, model, new, &in_use)
}
