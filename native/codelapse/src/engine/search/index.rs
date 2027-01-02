//! The index of all pieces of code in the store, in `store/search`. It only
//! ever saves time: it is made from the snapshots, and what is missing from it
//! is added by the search that notices.
//!
//! ```text
//! search/lock       held while the index is changed
//! search/list       names of the files that count, in order
//! search/<x>.words  pieces and words, see `segment`
//! ```

use super::chunks::{Pieces, Span, each_definition, split};
use super::segment::{Key, Piece, Place, Posting, Segment};
use super::words::{Term, definition_term, each_word, term};
use crate::diff::as_text;
use crate::engine::{Hash, Store};
use crate::fs::{self, Mode, Sync};
use crate::path::join;
use crate::util::{random_hex, start_threads};
use anyhow::{Context, Result};
use hashbrown::{HashMap, HashSet};
use rayon::prelude::*;
use std::fs::{File, OpenOptions};
use std::sync::{Arc, Mutex};
use xxhash_rust::xxh3::xxh3_128;

/// A line this long on average is made by a program, not by a person.
const LONGEST_LINES: usize = 400;

/// The words of a name count this much more where it is defined.
const DEFINED_COUNTS: u32 = 2;

#[derive(Default)]
pub struct Index {
    pub segments: Vec<Arc<Segment>>,
}

/// What an update did.
#[derive(Default, Clone, Copy, Debug)]
pub struct Added {
    pub contents: usize,
    pub pieces: usize,
}

impl Index {
    /// The index with at least these contents in it.
    pub fn open(store: &Store, wanted: &[Hash]) -> Result<(Index, Added)> {
        let index = Index::load(store).unwrap_or_default();
        if index.missing(wanted).is_empty() {
            return Ok((index, Added::default()));
        }
        // Another search may be adding the same.
        let lock = lock(store);
        let mut index = Index::load(store).unwrap_or_default();
        if index.is_mostly_unused(store) {
            index = Index::default();
        }
        let missing = index.missing(wanted);
        let added = index.add(store, &missing);
        if lock.is_ok() && added.contents > 0 {
            // A store that cannot be written to can still be searched.
            let _ = index.save(store);
        }
        Ok((index, added))
    }

    pub fn load(store: &Store) -> Option<Index> {
        const ATTEMPTS: usize = 3;
        // Another command can put files together between the two reads.
        (0..ATTEMPTS).find_map(|_| Index::load_once(store))
    }

    fn load_once(store: &Store) -> Option<Index> {
        let mut index = Index::default();
        for name in read_list(store)? {
            let segment = load_segment(&join(&dir(store), &name))?;
            if segment.base != index.end() {
                return None;
            }
            index.segments.push(segment);
        }
        Some(index)
    }

    /// How many pieces there are.
    pub fn end(&self) -> u32 {
        self.segments.last().map_or(0, |last| last.end())
    }

    pub fn places(&self, hash: &Hash) -> Option<&[Place]> {
        self.segments
            .iter()
            .find_map(|segment| segment.places(hash))
    }

    pub fn piece(&self, number: u32) -> &Piece {
        let i = self
            .segments
            .partition_point(|segment| segment.end() <= number);
        let segment = &self.segments[i];
        &segment.pieces[(number - segment.base) as usize]
    }

    /// Whether most of it is about content that a cleanup has removed.
    fn is_mostly_unused(&self, store: &Store) -> bool {
        let all = self.segments.iter().flat_map(|part| part.contents());
        let (mut used, mut unused) = (0, 0);
        for (hash, _) in all {
            if store.objects.has(&hash) {
                used += 1;
            } else {
                unused += 1;
            }
        }
        unused > used
    }

    /// The keys of all pieces.
    pub fn keys(&self) -> impl Iterator<Item = &Key> {
        let segments = self.segments.iter();
        segments.flat_map(|segment| segment.pieces.iter().map(|piece| &piece.key))
    }

    fn missing(&self, wanted: &[Hash]) -> Vec<Hash> {
        let mut seen = HashSet::new();
        wanted
            .iter()
            .filter(|hash| self.places(hash).is_none() && seen.insert(**hash))
            .copied()
            .collect()
    }

    fn add(&mut self, store: &Store, missing: &[Hash]) -> Added {
        const WORTH_SHARING: usize = 8;
        let read = |hash: &Hash| {
            // What cannot be read now is tried again by the next search.
            let data = store.objects.get(hash).ok()?;
            Some((*hash, read_content(&data)))
        };
        let read: Vec<_> = if missing.len() < WORTH_SHARING {
            missing.iter().filter_map(read).collect()
        } else {
            start_threads();
            missing.par_iter().filter_map(read).collect()
        };

        let known = self.segments.iter().flat_map(|segment| {
            let numbers = segment.base..;
            segment.pieces.iter().map(|piece| piece.key).zip(numbers)
        });
        let mut known: HashMap<Key, u32> = known.collect();
        let base = self.end();
        let mut contents = Vec::with_capacity(read.len());
        let mut pieces = Vec::new();
        let mut postings = Vec::new();
        for (hash, found) in read {
            let mut places = Vec::with_capacity(found.len());
            for new in found {
                let next = base + pieces.len() as u32;
                let number = *known.entry(new.piece.key).or_insert(next);
                if number == next {
                    pieces.push(new.piece);
                    postings.extend(new.words.into_iter().map(|(term, count)| Posting {
                        term,
                        piece: number,
                        count,
                    }));
                }
                places.push(Place {
                    piece: number,
                    start: new.start,
                    end: new.end,
                });
            }
            contents.push((hash, places));
        }
        let added = Added {
            contents: contents.len(),
            pieces: pieces.len(),
        };
        if added.contents > 0 {
            let segment = Segment::new(base, contents, pieces, postings);
            self.segments.push(Arc::new(segment));
            self.merge();
        }
        added
    }

    /// Puts the last files together, so that there are never many, and a large
    /// one is not written again for a small addition.
    fn merge(&mut self) {
        const TIMES: usize = 4;
        let size = |segment: &Segment| segment.pieces.len().max(64);
        let mut from = self.segments.len() - 1;
        let mut total = size(&self.segments[from]);
        while from > 0 && size(&self.segments[from - 1]) < total * TIMES {
            from -= 1;
            total += size(&self.segments[from]);
        }
        let parts = self.segments.split_off(from);
        if let [one] = &parts[..] {
            self.segments.push(one.clone());
            return;
        }
        let contents = parts
            .iter()
            .flat_map(|part| part.contents())
            .map(|(hash, places)| (hash, places.to_vec()));
        let pieces = parts.iter().flat_map(|part| part.pieces.iter().copied());
        let postings = parts.iter().flat_map(|part| part.all_postings());
        let merged = Segment::new(
            parts[0].base,
            contents.collect(),
            pieces.collect(),
            postings.collect(),
        );
        self.segments.push(Arc::new(merged));
    }

    fn save(&self, store: &Store) -> Result<()> {
        let dir = dir(store);
        let old = read_list(store).unwrap_or_default();
        let mut cache = CACHE.lock().unwrap_or_else(|err| err.into_inner());
        let mut names = Vec::new();
        for segment in &self.segments {
            let kept = cache
                .iter()
                .find(|(path, cached)| path.starts_with(&dir) && Arc::ptr_eq(cached, segment));
            if let Some((path, _)) = kept {
                names.push(path[dir.len() + 1..].to_owned());
                continue;
            }
            let name = format!("{}.words", random_hex::<8>());
            let path = join(&dir, &name);
            let tmp = fs::temporary_name(&store.tmp_dir());
            fs::write(&tmp, &segment.encode(), Mode::File, Sync::None)
                .and_then(|()| fs::rename(&tmp, &path, Sync::None))
                .context("Cannot save the search index")?;
            cache.push((path, segment.clone()));
            names.push(name);
        }
        fs::write_soon(
            &join(&dir, "list"),
            names.join("\n").as_bytes(),
            &store.tmp_dir(),
            Mode::File,
        )?;
        for name in old.iter().filter(|name| !names.contains(name)) {
            let path = join(&dir, name);
            let _ = fs::remove(&path);
            cache.retain(|(cached, _)| *cached != path);
        }
        Ok(())
    }
}

/// Files that were read stay in memory, for `serve`. They never change.
static CACHE: Mutex<Vec<(String, Arc<Segment>)>> = Mutex::new(Vec::new());

fn load_segment(path: &str) -> Option<Arc<Segment>> {
    let mut cache = CACHE.lock().unwrap_or_else(|err| err.into_inner());
    if let Some((_, segment)) = cache.iter().find(|(cached, _)| cached == path) {
        return Some(segment.clone());
    }
    let segment = Arc::new(Segment::decode(&fs::read(path).ok()?)?);
    cache.push((path.to_owned(), segment.clone()));
    Some(segment)
}

pub fn dir(store: &Store) -> String {
    store.path("search")
}

fn read_list(store: &Store) -> Option<Vec<String>> {
    let data = fs::read(&join(&dir(store), "list")).ok()?;
    let text = String::from_utf8(data).ok()?;
    let is_name = |name: &str| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.');
    text.lines()
        .map(|name| is_name(name).then(|| name.to_owned()))
        .collect()
}

/// Waits for other searches that change the index. It is given back when the
/// file is closed.
pub fn lock(store: &Store) -> Result<File> {
    let dir = dir(store);
    fs::make_dirs(&dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(join(&dir, "lock"))?;
    file.lock()?;
    Ok(file)
}

struct NewPiece {
    piece: Piece,
    start: u32,
    end: u32,
    words: Vec<(Term, u32)>,
}

/// Nothing for what is no text that a person wrote.
fn read_content(data: &[u8]) -> Vec<NewPiece> {
    let Some(text) = as_text(data) else {
        return Vec::new();
    };
    let lines = memchr::memchr_iter(b'\n', data).count() + 1;
    if text.len() / lines > LONGEST_LINES {
        return Vec::new();
    }
    let pieces = split(text);
    let spans = pieces.spans.iter();
    spans
        .map(|span| {
            let (piece, words) = read_piece(&pieces, *span);
            NewPiece {
                piece,
                start: span.start as u32,
                end: span.end as u32,
                words,
            }
        })
        .collect()
}

fn read_piece(pieces: &Pieces, span: Span) -> (Piece, Vec<(Term, u32)>) {
    let mut words: HashMap<Term, u32> = HashMap::new();
    let mut total = 0;
    let mut whole = String::new();
    for line in pieces.around(span) {
        whole.push_str(line);
        each_word(line, |word| *words.entry(term(word)).or_default() += 1);
    }
    whole.push('\0');
    for line in pieces.lines(span) {
        whole.push_str(line);
        each_word(line, |word| {
            total += 1;
            *words.entry(term(word)).or_default() += 1;
        });
        each_definition(line, |name| {
            words.insert(definition_term(name), 1);
            // What a piece defines says more about it than what it uses.
            each_word(name, |word| {
                *words.entry(term(word)).or_default() += DEFINED_COUNTS;
            });
        });
    }
    let piece = Piece {
        key: xxh3_128(whole.as_bytes()).to_le_bytes(),
        words: total,
    };
    (piece, words.into_iter().collect())
}

/// A piece as an AI model gets it: with the first lines of what it is in.
pub fn text_to_read(text: &str, place: Place) -> String {
    let pieces = split(text);
    let span = Span {
        start: place.start as usize,
        end: place.end as usize,
    };
    let around = pieces.around(span);
    around.into_iter().rev().chain(pieces.lines(span)).collect()
}
