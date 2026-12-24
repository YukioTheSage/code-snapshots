# Rust comparison

An experiment, not part of CodeLapse: saving a snapshot and restoring a full
one, written in Rust to compare with the Odin engine (`native/codelapse` at
`b0e3b6f`) and git. These two take the most time in the Odin engine.

## Result

10,000 source files, 15 rounds, Linux, 4 cores, ext4. Middle time in ms. The
raw times are in `bench/results-linux.json`.

|                       | Rust | Odin | Odin, two fixes | git  | git, fast settings |
| --------------------- | ---- | ---- | --------------- | ---- | ------------------ |
| First save            | 121  | 152  | 127             | 1289 | 1217               |
| Save, nothing changed | 14.7 | 14.0 | 12.9            | 34   | 35                 |
| Save, 100 changed     | 20.8 | 21.3 | 21.6            | 89   | 83                 |
| Restore, 100 edited   | 21.1 | 23.4 | 21.5            | 56   | 54                 |
| Restore, all edited   | 189  | 238  | 206             | 1346 | 925                |
| Restore, all deleted  | 137  | 145  | 138             | 508  | 202                |

Ratio of Rust to the others, middle of the 15 rounds with its 95% range:

|                       | to Odin          | to Odin with two fixes |
| --------------------- | ---------------- | ---------------------- |
| First save            | 0.80 (0.78-0.83) | 0.97 (0.93-0.99)       |
| Save, nothing changed | 1.06 (1.03-1.14) | 1.10 (0.99-1.18)       |
| Save, 100 changed     | 0.97 (0.87-1.00) | 0.98 (0.89-1.01)       |
| Restore, 100 edited   | 0.90 (0.83-0.95) | 0.98 (0.88-1.04)       |
| Restore, all edited   | 0.75 (0.73-0.78) | 0.91 (0.85-0.95)       |
| Restore, all deleted  | 0.98 (0.83-1.00) | 0.97 (0.92-1.08)       |

Most of the difference comes from two libraries. The fixes are in
`bench/odin-fixes`, as tried on a copy of the Odin engine:

- **Compression.** libdeflate packs to the same size as Odin's own library in
  less time. It is a C library, which Rust uses through a crate.
- **The restore journal.** Turning 10,000 changes into JSON took 59 ms with
  Odin's `core:encoding/json` and 3 ms with serde_json. Odin can use the
  engine's own JSON writer instead.

## What is the same

The store format, so each program reads what the other wrote. The steps, the
number of worker threads, the locks, the flushes to the drive, the journal, the
backup of unsaved work, and the check of every content against its hash.
`strace` counts nearly the same system calls for both.

## What differs

- The Rust version stops when a restore fails half way and leaves the journal.
  The next command of the Odin program undoes it. Odin undoes it at once.
- It does not free space from pruned snapshots, restore single files, or read
  snapshots of older versions.
- Threads take work from each other (rayon) where Odin has a shared queue, and
  buffers are used again for the next file.

git does not flush restored files to the drive; both programs here do.

## Crates

libdeflater (libdeflate), sha2, xxhash-rust, rayon, mimalloc, rustix, hashbrown,
memchr, serde_json, bytemuck, compact_str. ring and aws-lc-rs hashed no faster
than sha2. zlib-rs, which is all Rust, was slower than libdeflate at the same
size.

## Run

```sh
cargo build --release
node bench/race.mjs --dir /tmp/race --rounds 15 \
  odin=path/to/codelapse rust=target/release/codelapse-rs
```

The tests of the Odin engine also run on this one, with
`bench/run-odin-tests-on-rust.sh` as the program to test. Of `keep`, `correct`,
`ignore`, `parallel` and `crash`, 56 pass, 3 are skipped for root, and one fails
because of the missing undo above.
