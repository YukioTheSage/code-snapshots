//! What pieces of code mean, as an AI model sees it: one vector for each. They
//! come from outside. This keeps them, by the key of the piece, so that code
//! which many snapshots share is sent to the model once.
//!
//! `store/search/<model>.vectors` has a head and then batches, each with a check
//! of its own. A batch that was cut short is left out and written over.

use super::index::{dir, lock};
use super::segment::Key;
use crate::engine::Store;
use crate::fs::{self, Mode, Sync};
use crate::path::join;
use anyhow::{Context, Result, bail};
use hashbrown::{HashMap, HashSet};
use rayon::prelude::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};
use xxhash_rust::xxh3::{xxh3_64, xxh3_128};

const MAGIC: &[u8; 8] = b"CLVECT01";
/// Magic, and the length of the vectors.
const HEAD: usize = 12;
/// Number of rows, and a check.
const BATCH_HEAD: usize = 12;
const LARGEST: usize = 1 << 14;

/// Each number is kept as one byte. That is a quarter of the size, and the
/// order of what is found hardly changes.
#[derive(Clone)]
pub struct Vectors {
    length: usize,
    /// Key, then the numbers, for each.
    rows: Vec<u8>,
    by_key: HashMap<Key, u32>,
    /// One over the length of each vector.
    scales: Vec<f32>,
    /// How much of the file is right.
    bytes: u64,
}

/// The last file that was read, for `serve`.
static CACHE: Mutex<Option<(String, Arc<Vectors>)>> = Mutex::new(None);

fn path_of(store: &Store, model: &str) -> String {
    let name = crate::util::hex(&xxh3_128(model.as_bytes()).to_le_bytes());
    join(&dir(store), &format!("{name}.vectors"))
}

impl Vectors {
    /// Nothing when there are none of this model.
    pub fn open(store: &Store, model: &str) -> Option<Arc<Vectors>> {
        let path = path_of(store, model);
        let size = fs::stat(&path).ok()?.size as u64;
        let mut cache = CACHE.lock().unwrap_or_else(|err| err.into_inner());
        if let Some((cached, vectors)) = &mut *cache
            && *cached == path
        {
            if vectors.bytes < size
                && let Ok(added) = read_from(&path, vectors.bytes)
            {
                Arc::make_mut(vectors).add_batches(&added);
            }
            if vectors.bytes == size {
                return Some(vectors.clone());
            }
        }
        let vectors = Arc::new(Vectors::decode(&fs::read(&path).ok()?)?);
        *cache = Some((path, vectors.clone()));
        Some(vectors)
    }

    fn decode(data: &[u8]) -> Option<Vectors> {
        let length = data.strip_prefix(MAGIC)?.first_chunk()?;
        let length = u32::from_le_bytes(*length) as usize;
        if length == 0 || length > LARGEST {
            return None;
        }
        let mut vectors = Vectors {
            length,
            rows: Vec::with_capacity(data.len()),
            by_key: HashMap::new(),
            scales: Vec::new(),
            bytes: HEAD as u64,
        };
        vectors.add_batches(&data[HEAD..]);
        Some(vectors)
    }

    /// Up to the first that is not right.
    fn add_batches(&mut self, mut rest: &[u8]) {
        let row = size_of::<Key>() + self.length;
        let known = self.rows.len();
        while let Some((head, after)) = rest.split_first_chunk::<BATCH_HEAD>() {
            let count = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let bytes = count.checked_mul(row);
            let Some((rows, after)) = bytes.and_then(|bytes| after.split_at_checked(bytes)) else {
                break;
            };
            if head[4..] != xxh3_64(rows).to_le_bytes() {
                break;
            }
            self.rows.extend_from_slice(rows);
            self.bytes += (BATCH_HEAD + rows.len()) as u64;
            rest = after;
        }
        for (i, row) in (known / row..).zip(self.rows[known..].chunks_exact(row)) {
            let (key, numbers) = row.split_first_chunk().expect("a row starts with a key");
            self.by_key.insert(*key, i as u32);
            let numbers: &[i8] = bytemuck::cast_slice(numbers);
            let square = numbers.iter().map(|n| i32::from(*n).pow(2)).sum::<i32>();
            self.scales.push(1.0 / (square as f32).sqrt().max(1.0));
        }
    }

    pub fn has(&self, key: &Key) -> bool {
        self.by_key.contains_key(key)
    }

    /// How close each of these pieces is to a question: 1 for the same, 0 for
    /// unrelated. Those without a vector are left out.
    pub fn compare(&self, question: &[f32], pieces: &[(u32, Key)]) -> Vec<(u32, f32)> {
        const WORTH_SHARING: usize = 4096;
        if question.len() != self.length {
            return Vec::new();
        }
        let question = to_bytes(question);
        let square = question.iter().map(|n| i32::from(*n).pow(2)).sum::<i32>();
        let scale = 1.0 / (square as f32).sqrt().max(1.0);
        let row = size_of::<Key>() + self.length;
        let compare = |(piece, key): &(u32, Key)| {
            let i = *self.by_key.get(key)? as usize;
            let numbers = &self.rows[i * row + size_of::<Key>()..(i + 1) * row];
            let sum = multiply(&question, bytemuck::cast_slice(numbers));
            Some((*piece, sum as f32 * scale * self.scales[i]))
        };
        if pieces.len() < WORTH_SHARING {
            pieces.iter().filter_map(compare).collect()
        } else {
            crate::util::start_threads();
            pieces.par_iter().filter_map(compare).collect()
        }
    }
}

fn read_from(path: &str, start: u64) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(data)
}

fn multiply(a: &[i8], b: &[i8]) -> i32 {
    let pairs = a.iter().zip(b);
    pairs
        .map(|(a, b)| i32::from(i16::from(*a) * i16::from(*b)))
        .sum()
}

/// The direction of a vector, which is all that counts.
fn to_bytes(vector: &[f32]) -> Vec<i8> {
    let largest = vector.iter().fold(0.0f32, |most, n| most.max(n.abs()));
    let scale = 127.0 / largest.max(f32::MIN_POSITIVE);
    vector.iter().map(|n| (n * scale).round() as i8).collect()
}

/// Adds vectors of one model. Those of pieces that are no longer in use go when
/// there are more of them than of the others.
pub fn save(
    store: &Store,
    model: &str,
    new: &[(Key, Vec<f32>)],
    in_use: &HashSet<Key>,
) -> Result<()> {
    let Some((_, first)) = new.first() else {
        return Ok(());
    };
    let length = first.len();
    let is_fine = |vector: &[f32]| {
        vector.len() == length
            && vector.iter().all(|n| n.is_finite())
            && vector.iter().any(|n| *n != 0.0)
    };
    if length > LARGEST || !new.iter().all(|(_, vector)| is_fine(vector)) {
        bail!("The vectors are not all of the same length, or not all numbers");
    }
    let mut rows = Vec::with_capacity(new.len() * (size_of::<Key>() + length));
    for (key, vector) in new {
        rows.extend_from_slice(key);
        rows.extend_from_slice(bytemuck::cast_slice(&to_bytes(vector)));
    }
    let _lock = lock(store).context("Cannot save the vectors")?;
    let path = path_of(store, model);
    let old = Vectors::open(store, model).filter(|old| old.length == length);
    let used = |old: &Vectors| {
        old.by_key
            .keys()
            .filter(|key| in_use.contains(*key))
            .count()
    };
    if let Some(old) = &old
        && used(old) * 2 >= old.by_key.len()
    {
        let mut file = OpenOptions::new().write(true).open(&path)?;
        // After a batch that was cut short, if there is one.
        file.set_len(old.bytes)?;
        file.seek(SeekFrom::End(0))?;
        file.write_all(&encode_batch(&rows, new.len()))?;
        return Ok(());
    }
    let mut data = MAGIC.to_vec();
    data.extend_from_slice(&(length as u32).to_le_bytes());
    if let Some(old) = &old {
        let row = size_of::<Key>() + length;
        let kept: Vec<_> = old
            .rows
            .chunks_exact(row)
            .filter(|row| row.first_chunk().is_some_and(|key| in_use.contains(key)))
            .collect();
        data.extend(encode_batch(&kept.concat(), kept.len()));
    }
    data.extend(encode_batch(&rows, new.len()));
    let tmp = fs::temporary_name(&store.tmp_dir());
    fs::write(&tmp, &data, Mode::File, Sync::None)
        .and_then(|()| fs::rename(&tmp, &path, Sync::None))
        .context("Cannot save the vectors")
}

fn encode_batch(rows: &[u8], count: usize) -> Vec<u8> {
    let mut batch = Vec::with_capacity(BATCH_HEAD + rows.len());
    batch.extend_from_slice(&(count as u32).to_le_bytes());
    batch.extend_from_slice(&xxh3_64(rows).to_le_bytes());
    batch.extend_from_slice(rows);
    batch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_vectors_are_found_and_a_torn_batch_is_left_out() {
        let row = |key: u8, vector: &[f32]| {
            let numbers = to_bytes(vector);
            [&[key; 16][..], bytemuck::cast_slice(&numbers)].concat()
        };
        let mut data = [MAGIC, &3u32.to_le_bytes()[..]].concat();
        let rows = [row(1, &[1.0, 0.0, 0.0]), row(2, &[0.1, 0.1, 0.0])].concat();
        data.extend(encode_batch(&rows, 2));
        let whole = data.len();
        data.extend(encode_batch(&row(3, &[0.0, 0.0, 1.0]), 1));
        data.pop();

        let vectors = Vectors::decode(&data).unwrap();
        assert_eq!(vectors.bytes as usize, whole);
        assert!(!vectors.has(&[3; 16]));
        let near = vectors.compare(
            &[0.5, 0.5, 0.0],
            &[(8, [1; 16]), (9, [2; 16]), (7, [3; 16])],
        );
        assert_eq!(near.len(), 2);
        assert!((near[0].1 - 0.707).abs() < 0.01 && (near[1].1 - 1.0).abs() < 0.01);
        assert!(vectors.compare(&[1.0], &[(8, [1; 16])]).is_empty());
    }
}
