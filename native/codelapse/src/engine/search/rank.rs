//! Puts pieces of code in the order of how well they answer a question.
//!
//! The start is BM25 over the words of a piece and of its path and, if there are
//! vectors, how close it is in meaning. Then come the things these do not say: a
//! definition of the name that was asked for goes first, files named after the
//! subject go up, tests and examples go down, and one file does not take all
//! places.

use super::files::FileState;
use super::index::Index;
use super::question::Question;
use super::segment::{Key, Place};
use super::vectors::Vectors;
use super::words::{each_word, term};
use crate::path::{base_name, parent};
use hashbrown::HashMap;

// Chosen by trying them on 22 projects, and checked on 12 others.

/// How much a word counts that is there many times, and how much long pieces
/// lose. The usual names of these are k1 and b.
const REPEATED: f32 = 1.6;
const LENGTH: f32 = 0.75;
/// Pieces that are looked at closer.
const CANDIDATES: usize = 200;
/// How much of the score is the closeness in meaning, if that is known, and what
/// counts as far: 0 is the average piece and 1 the best one.
const MEANING: f32 = 0.4;
const FAR: f32 = 0.3;
/// What can be added to the score of a piece. That of the best is 1 before.
const FILE_ABOUT_IT: f32 = 0.3;
const FILE_NAMED_SO: f32 = 1.0;
const WHOLE_FILE_NAME: f32 = 0.6;
const DEFINES_THE_NAME: f32 = 3.0;
const DEFINES_A_NAME: f32 = 0.5;
/// What each further piece of a file keeps of its score.
const NEXT_IN_FILE: f32 = 0.3;
/// The same for code that is gone from the newest snapshot.
const GONE: f32 = 0.65;

/// One bit for each word of the question.
type Bits = u64;
pub const MOST_WORDS: usize = Bits::BITS as usize;

/// A question as a vector, and those of the same model to compare it with.
pub struct Meaning<'a> {
    pub question: &'a [f32],
    pub vectors: &'a Vectors,
}

/// A piece in the order.
pub struct Ranked<'a> {
    pub state: &'a FileState,
    pub place: Place,
    /// How much of the question is in it, or how close it is in meaning, from 0
    /// to 1.
    pub score: f32,
    pub words: Vec<&'a str>,
}

#[derive(Default)]
struct Candidate {
    piece: u32,
    score: f32,
    words: Bits,
    closeness: f32,
    defines: bool,
}

/// No file state has the piece.
const NONE: u32 = u32::MAX;

pub struct Ranking<'a> {
    index: &'a Index,
    states: &'a [FileState],
    question: &'a Question,
    /// For each piece, the state it is shown in, or NONE.
    owners: Vec<u32>,
    /// How many pieces have one.
    pub pieces: usize,
    /// How rare each word of the question is.
    rarity: Vec<f32>,
    /// The words of the question in the path of a state.
    in_path: HashMap<u32, Bits>,
}

impl<'a> Ranking<'a> {
    pub fn new(index: &'a Index, states: &'a [FileState], question: &'a Question) -> Ranking<'a> {
        let mut owners = vec![NONE; index.end() as usize];
        let mut pieces = 0;
        for (i, state) in states.iter().enumerate() {
            for place in index.places(&state.hash).unwrap_or_default() {
                let owner = &mut owners[place.piece as usize];
                let is_better = match states.get(*owner as usize) {
                    None => {
                        pieces += 1;
                        true
                    }
                    // The same code in two files is shown in the better one.
                    Some(now) => {
                        now.is_gone == state.is_gone
                            && now.standing.factor() < state.standing.factor()
                    }
                };
                if is_better {
                    *owner = i as u32;
                }
            }
        }
        Ranking {
            index,
            states,
            question,
            owners,
            pieces,
            rarity: Vec::new(),
            in_path: HashMap::new(),
        }
    }

    /// The best first, with at most count of them.
    pub fn rank(mut self, meaning: Option<Meaning>, count: usize) -> Vec<Ranked<'a>> {
        let mut found = self.find_by_words();
        if let Some(meaning) = &meaning {
            self.add_meaning(&mut found, meaning);
        }
        let mut candidates: Vec<Candidate> = found.into_values().collect();
        self.add_context(&mut candidates);
        self.spread_over_files(&mut candidates);
        candidates.truncate(count);
        candidates
            .iter()
            .map(|candidate| self.describe(candidate))
            .collect()
    }

    fn owner(&self, piece: u32) -> &'a FileState {
        &self.states[self.owners[piece as usize] as usize]
    }

    /// Every piece that some state has, with its number.
    fn pieces(&self) -> impl Iterator<Item = (u32, &super::segment::Piece)> {
        let segments = self.index.segments.iter();
        segments
            .flat_map(|segment| (segment.base..).zip(&segment.pieces))
            .filter(|(piece, _)| self.owners[*piece as usize] != NONE)
    }

    fn find_by_words(&mut self) -> HashMap<u32, Candidate> {
        let words = &self.question.words;
        let mut with_word_in_path = vec![Vec::new(); words.len()];
        for (i, state) in (0..).zip(self.states) {
            let mut bits: Bits = 0;
            each_word(&state.path, |word| {
                let term = term(word);
                if let Some(at) = words.iter().position(|word| word.term == term) {
                    bits |= 1 << at;
                }
            });
            if bits != 0 {
                self.in_path.insert(i, bits);
                for at in each_bit(bits) {
                    with_word_in_path[at].push(i);
                }
            }
        }

        // Code with a long history does not make its words common.
        let now = self
            .pieces()
            .filter(|(piece, _)| !self.owner(*piece).is_gone);
        let (all, all_words) = now.fold((0.0f32, 0.0f32), |(all, words), (_, piece)| {
            (all + 1.0, words + piece.words as f32)
        });
        let average = (all_words / all.max(1.0)).max(1.0);
        let mut found: HashMap<u32, Candidate> = HashMap::new();
        let mut counts: HashMap<u32, f32> = HashMap::new();
        for (at, word) in words.iter().enumerate() {
            counts.clear();
            for segment in &self.index.segments {
                segment.each_posting(word.term, |piece, count| {
                    if self.owners[piece as usize] != NONE {
                        counts.insert(piece, count as f32);
                    }
                });
            }
            for i in &with_word_in_path[at] {
                let state = &self.states[*i as usize];
                for place in self.index.places(&state.hash).unwrap_or_default() {
                    if self.owners[place.piece as usize] == *i {
                        *counts.entry(place.piece).or_default() += 1.0;
                    }
                }
            }
            let having = counts.keys().filter(|piece| !self.owner(**piece).is_gone);
            let having = having.count() as f32;
            let rarity = (1.0 + (all - having + 0.5) / (having + 0.5)).ln();
            self.rarity.push(rarity);
            for (&piece, count) in &counts {
                let length = self.index.piece(piece).words as f32 / average;
                let most = REPEATED * (1.0 - LENGTH + LENGTH * length);
                let candidate = candidate(&mut found, piece);
                candidate.score += rarity * count * (REPEATED + 1.0) / (count + most);
                candidate.words |= 1 << at;
            }
        }
        for name in self.question.definitions() {
            for segment in &self.index.segments {
                segment.each_posting(name, |piece, _| {
                    if self.owners[piece as usize] != NONE {
                        candidate(&mut found, piece).defines = true;
                    }
                });
            }
        }
        self.keep_best(&mut found);
        let best = found.values().map(|c| c.score).fold(0.0, f32::max);
        for candidate in found.values_mut() {
            candidate.score /= best.max(f32::MIN_POSITIVE);
        }
        found
    }

    /// Old versions of some code do not take the places of other code.
    fn keep_best(&self, found: &mut HashMap<u32, Candidate>) {
        let mut all: Vec<_> = std::mem::take(found).into_values().collect();
        sort(&mut all);
        let mut counts = [0; 2];
        all.retain(|candidate| {
            let count = &mut counts[usize::from(self.owner(candidate.piece).is_gone)];
            *count += 1;
            candidate.defines || *count <= CANDIDATES
        });
        found.extend(
            all.into_iter()
                .map(|candidate| (candidate.piece, candidate)),
        );
    }

    fn add_meaning(&self, found: &mut HashMap<u32, Candidate>, meaning: &Meaning) {
        let pieces: Vec<(u32, Key)> = self.pieces().map(|(i, piece)| (i, piece.key)).collect();
        let mut close = meaning.vectors.compare(meaning.question, &pieces);
        if close.is_empty() {
            return;
        }
        close.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let average = close.iter().map(|(_, c)| c).sum::<f32>() / close.len() as f32;
        let best = close[0].1;
        // Models differ in how close they put things that have nothing in common.
        let far = average + FAR * (best - average);
        for candidate in found.values_mut() {
            candidate.score *= 1.0 - MEANING;
        }
        for (i, (piece, closeness)) in close.into_iter().enumerate() {
            if i >= CANDIDATES && !found.contains_key(&piece) {
                continue;
            }
            let candidate = candidate(found, piece);
            candidate.closeness = closeness;
            let part = (closeness - far) / (best - far).max(f32::MIN_POSITIVE);
            candidate.score += MEANING * part.max(0.0);
        }
    }

    /// What neither words nor vectors say.
    fn add_context(&self, candidates: &mut [Candidate]) {
        sort(candidates);
        // A file with several good pieces is about the subject.
        let mut files: HashMap<(&str, bool), (f32, usize)> = HashMap::new();
        for (i, candidate) in candidates.iter().enumerate() {
            let state = self.owner(candidate.piece);
            let file = files.entry((&state.path, state.is_gone));
            file.or_insert((0.0, i)).0 += candidate.score;
        }
        let largest = files.values().map(|(sum, _)| *sum).fold(0.0, f32::max);
        for (sum, first) in files.into_values() {
            candidates[first].score += FILE_ABOUT_IT * sum / largest.max(f32::MIN_POSITIVE);
        }
        for candidate in candidates.iter_mut() {
            let state = self.owner(candidate.piece);
            if self.question.is_name {
                if candidate.defines {
                    let own = self.is_named_after(&state.path);
                    candidate.score += DEFINES_THE_NAME * if own { 1.5 } else { 1.0 };
                }
            } else {
                candidate.score += DEFINES_A_NAME * f32::from(candidate.defines);
                candidate.score += FILE_NAMED_SO * self.match_name(&state.path);
            }
            candidate.score *= state.standing.factor();
            if state.is_gone {
                candidate.score *= GONE;
            }
        }
    }

    fn is_named_after(&self, path: &str) -> bool {
        let stem = base_name(path).split('.').next().unwrap_or_default();
        let stem = stem.replace(['_', '-'], "");
        let mut names = self.question.names.iter();
        names.any(|name| name.replace('_', "").eq_ignore_ascii_case(&stem))
    }

    /// How well the name of a file, and of its folder, fits the question.
    fn match_name(&self, path: &str) -> f32 {
        let mut asked: Bits = 0;
        let mut look_for = |word: &str| {
            let words = self.question.words.iter().enumerate();
            let found = words.filter(|(_, asked)| are_related(&asked.text, word));
            let bits = found.fold(0, |bits, (at, _)| bits | 1 << at);
            asked |= bits;
            bits != 0
        };
        each_word(base_name(parent(path)), |word| {
            look_for(word);
        });
        let name = base_name(path);
        let name = name.rsplit_once('.').map_or(name, |(name, _)| name);
        let (mut all, mut matched) = (0.0f32, 0.0);
        each_word(name, |word| {
            all += 1.0;
            matched += f32::from(look_for(word));
        });
        let of_question = asked.count_ones() as f32 / self.question.words.len().max(1) as f32;
        let of_name = matched / all.max(1.0);
        of_question + WHOLE_FILE_NAME * of_name * of_question.sqrt()
    }

    fn spread_over_files(&self, candidates: &mut [Candidate]) {
        sort(candidates);
        let mut taken: HashMap<(&str, bool), i32> = HashMap::new();
        for candidate in candidates.iter_mut() {
            let state = self.owner(candidate.piece);
            let before = taken.entry((&state.path, state.is_gone)).or_default();
            candidate.score *= NEXT_IN_FILE.powi(*before);
            *before += 1;
        }
        sort(candidates);
    }

    fn describe(&self, candidate: &Candidate) -> Ranked<'a> {
        let state = self.owner(candidate.piece);
        let in_path = self.in_path.get(&self.owners[candidate.piece as usize]);
        let words = candidate.words | in_path.copied().unwrap_or_default();
        let all: f32 = self.rarity.iter().sum();
        let share: f32 = each_bit(words).map(|at| self.rarity[at]).sum();
        let places = self.index.places(&state.hash).unwrap_or_default();
        let place = places.iter().find(|place| place.piece == candidate.piece);
        Ranked {
            state,
            place: *place.expect("the owner of a piece has it"),
            score: (share / all.max(f32::MIN_POSITIVE))
                .max(candidate.closeness)
                .min(1.0),
            words: each_bit(words)
                .map(|at| self.question.words[at].text.as_str())
                .collect(),
        }
    }
}

fn candidate(found: &mut HashMap<u32, Candidate>, piece: u32) -> &mut Candidate {
    found.entry(piece).or_insert_with(|| Candidate {
        piece,
        ..Candidate::default()
    })
}

fn each_bit(bits: Bits) -> impl Iterator<Item = usize> {
    (0..MOST_WORDS).filter(move |at| bits & 1 << at != 0)
}

/// Pieces that are as good as each other stay in the same order every time.
fn sort(candidates: &mut [Candidate]) {
    candidates.sort_unstable_by(|a, b| {
        let by_score = b.score.total_cmp(&a.score);
        by_score.then(a.piece.cmp(&b.piece))
    });
}

/// "auth" and "authent", but not "to" and "token".
fn are_related(a: &str, b: &str) -> bool {
    const SHORTEST: usize = 3;
    a == b || (a.len().min(b.len()) >= SHORTEST && (a.starts_with(b) || b.starts_with(a)))
}
