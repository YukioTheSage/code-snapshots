//! One file of the index. It is never changed after it is written.
//!
//! It says which pieces each stored file content has, and in which pieces each
//! word is. Pieces are numbered through all files of the index, so a later file
//! can name a piece of an earlier one: content that changed in one place only
//! adds the piece that is new.

use super::words::Term;
use crate::engine::Hash;
use bytemuck::{Pod, Zeroable};
use rayon::prelude::*;
use xxhash_rust::xxh3::xxh3_64;

/// Changes whenever pieces or words are made in another way, which makes the
/// index be built again.
const MAGIC: &[u8; 8] = b"CLSRCH01";

/// What a piece is known by, wherever it is.
pub type Key = [u8; 16];

/// A stored file content.
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
#[repr(C)]
pub struct Content {
    pub hash: Hash,
    /// Where its places start, and how many it has. None, if it is no text.
    first: u32,
    count: u32,
}

/// Where in a content a piece is. Lines from 0, end not included.
#[derive(Clone, Copy, Pod, Zeroable, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Place {
    pub piece: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, Pod, Zeroable, Debug)]
#[repr(C)]
pub struct Piece {
    pub key: Key,
    pub words: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Entry {
    term: Term,
    /// Where its postings start.
    at: u32,
}

/// A word in a piece, and how often.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Posting {
    pub term: Term,
    pub piece: u32,
    pub count: u32,
}

pub struct Segment {
    /// The number of its first piece.
    pub base: u32,
    /// In order of their hash.
    contents: Vec<Content>,
    places: Vec<Place>,
    pub pieces: Vec<Piece>,
    /// In order, with one after the last.
    entries: Vec<Entry>,
    postings: Vec<u8>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Head {
    base: u32,
    contents: u32,
    places: u32,
    pieces: u32,
    entries: u32,
    postings: u32,
}

impl Segment {
    /// Each content comes with its places. The pieces of postings are numbered
    /// like all others.
    pub fn new(
        base: u32,
        mut found: Vec<(Hash, Vec<Place>)>,
        pieces: Vec<Piece>,
        mut words: Vec<Posting>,
    ) -> Segment {
        found.par_sort_unstable_by_key(|(hash, _)| *hash);
        words.par_sort_unstable();
        let mut contents = Vec::with_capacity(found.len());
        let mut places = Vec::new();
        for (hash, own) in found {
            contents.push(Content {
                hash,
                first: places.len() as u32,
                count: own.len() as u32,
            });
            places.extend(own);
        }
        let mut entries: Vec<Entry> = Vec::new();
        let mut postings = Vec::with_capacity(words.len() * 2);
        let mut last = 0;
        for word in &words {
            if entries.last().is_none_or(|entry| entry.term != word.term) {
                entries.push(Entry {
                    term: word.term,
                    at: postings.len() as u32,
                });
                last = base;
            }
            // Most words are in a piece once.
            let many = u32::from(word.count > 1);
            push_number(&mut postings, (word.piece - last) << 1 | many);
            if word.count > 1 {
                push_number(&mut postings, word.count);
            }
            last = word.piece;
        }
        entries.push(Entry {
            term: Term::MAX,
            at: postings.len() as u32,
        });
        Segment {
            base,
            contents,
            places,
            pieces,
            entries,
            postings,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let head = Head {
            base: self.base,
            contents: self.contents.len() as u32,
            places: self.places.len() as u32,
            pieces: self.pieces.len() as u32,
            entries: self.entries.len() as u32,
            postings: self.postings.len() as u32,
        };
        let parts: [&[u8]; 6] = [
            bytemuck::bytes_of(&head),
            bytemuck::cast_slice(&self.contents),
            bytemuck::cast_slice(&self.places),
            bytemuck::cast_slice(&self.pieces),
            bytemuck::cast_slice(&self.entries),
            &self.postings,
        ];
        let body = parts.concat();
        [MAGIC, &xxh3_64(&body).to_le_bytes()[..], &body].concat()
    }

    /// Nothing if it is damaged or of another version.
    pub fn decode(data: &[u8]) -> Option<Segment> {
        let (check, body) = data.strip_prefix(MAGIC)?.split_first_chunk()?;
        if u64::from_le_bytes(*check) != xxh3_64(body) {
            return None;
        }
        let mut rest = body;
        let head: Head = *take(&mut rest, 1)?.first()?;
        Some(Segment {
            base: head.base,
            contents: take(&mut rest, head.contents)?,
            places: take(&mut rest, head.places)?,
            pieces: take(&mut rest, head.pieces)?,
            entries: take(&mut rest, head.entries)?,
            postings: take(&mut rest, head.postings)?,
        })
    }

    pub fn end(&self) -> u32 {
        self.base + self.pieces.len() as u32
    }

    /// The places of a content, if it was read. There are none in one that is
    /// no text.
    pub fn places(&self, hash: &Hash) -> Option<&[Place]> {
        let i = self
            .contents
            .binary_search_by(|content| content.hash.cmp(hash))
            .ok()?;
        Some(self.places_of(&self.contents[i]))
    }

    fn places_of(&self, content: &Content) -> &[Place] {
        let first = content.first as usize;
        &self.places[first..first + content.count as usize]
    }

    pub fn contents(&self) -> impl Iterator<Item = (Hash, &[Place])> {
        self.contents
            .iter()
            .map(|content| (content.hash, self.places_of(content)))
    }

    /// Calls each with the pieces that have a word, and how often.
    pub fn each_posting(&self, term: Term, mut each: impl FnMut(u32, u32)) {
        let known = &self.entries[..self.entries.len() - 1];
        if let Ok(i) = known.binary_search_by_key(&term, |entry| entry.term) {
            self.read_postings(i, &mut each);
        }
    }

    fn read_postings(&self, i: usize, each: &mut impl FnMut(u32, u32)) {
        let range = self.entries[i].at as usize..self.entries[i + 1].at as usize;
        let mut data = &self.postings[range];
        let mut piece = self.base;
        while !data.is_empty() {
            let number = take_number(&mut data);
            piece += number >> 1;
            let count = if number & 1 == 1 {
                take_number(&mut data)
            } else {
                1
            };
            each(piece, count);
        }
    }

    pub fn all_postings(&self) -> Vec<Posting> {
        let mut all = Vec::with_capacity(self.postings.len());
        for i in 0..self.entries.len() - 1 {
            let term = self.entries[i].term;
            self.read_postings(i, &mut |piece, count| {
                all.push(Posting { term, piece, count });
            });
        }
        all
    }
}

fn take<T: Pod>(data: &mut &[u8], count: u32) -> Option<Vec<T>> {
    let bytes = (count as usize).checked_mul(size_of::<T>())?;
    let (own, rest) = data.split_at_checked(bytes)?;
    *data = rest;
    Some(bytemuck::pod_collect_to_vec(own))
}

fn push_number(data: &mut Vec<u8>, mut number: u32) {
    while number >= 0x80 {
        data.push(number as u8 | 0x80);
        number >>= 7;
    }
    data.push(number as u8);
}

fn take_number(data: &mut &[u8]) -> u32 {
    let mut number = 0;
    let mut shift = 0;
    while let Some((byte, rest)) = data.split_first() {
        *data = rest;
        number |= u32::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 || shift > 28 {
            break;
        }
    }
    number
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_comes_back_as_it_was() {
        let place = |piece, start| Place {
            piece,
            start,
            end: start + 5,
        };
        let piece = Piece {
            key: [3; 16],
            words: 9,
        };
        let posting = |term, piece, count| Posting { term, piece, count };
        let words = vec![
            posting(7, 1000, 1),
            posting(7, 401_000, 300),
            posting(2, 1001, 1),
        ];
        let made = Segment::new(
            1000,
            vec![
                ([9; 32], vec![place(3, 0), place(1000, 5)]),
                ([1; 32], Vec::new()),
            ],
            vec![piece; 2],
            words.clone(),
        );
        let data = made.encode();
        let read = Segment::decode(&data).unwrap();
        assert_eq!(read.end(), 1002);
        assert_eq!(read.places(&[1; 32]), Some(&[][..]));
        assert_eq!(read.places(&[9; 32]).unwrap()[1], place(1000, 5));
        assert_eq!(read.places(&[2; 32]), None);
        let mut found = Vec::new();
        read.each_posting(7, |piece, count| found.push((piece, count)));
        assert_eq!(found, [(1000, 1), (401_000, 300)]);
        assert_eq!(read.all_postings().len(), 3);

        for i in [0, 9, 20, data.len() - 1] {
            let mut bad = data.clone();
            bad[i] ^= 1;
            assert!(Segment::decode(&bad).is_none());
        }
        assert!(Segment::decode(&data[..data.len() - 1]).is_none());
    }
}
