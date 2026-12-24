# CodeLapse's basics in Blood

An experiment beside the Rust version: saving, listing and restoring snapshots,
written in [Blood](https://github.com/anomalyco/blood) 0.0.22. It is not a
replacement and nothing else in the repository uses it.

```
codelapse snapshot create [<description>] [--if-changed]
codelapse snapshot list
codelapse snapshot restore <id> [--dry-run]
```

It uses the same `.snapshots/store` as the Rust version in `native/codelapse`,
so either program can read, restore and check what the other one saved.

## Results

Middle of 9 rounds in ms, with 10,000 files on Linux (4 cores). "git, fast" is
git with its speed settings on. Both programs write to the drive before they
answer.

| | Rust | Blood | git, fast |
|---|---|---|---|
| First save | 115 | 102 | 1142 |
| Save, nothing changed | 13.6 | 13.2 | 33.4 |
| Save, 100 files changed | 18.4 | 19.4 | 85.9 |
| Restore, 100 files edited | 19.7 | 19.9 | 53.8 |
| Restore, all files edited | 193 | 118 | 1017 |
| Restore, all files deleted | 141 | 160 | 213 |

The large difference in "all files edited" is design, not language: the Rust
version reads every edited file twice, once to compare and once for the backup,
and this one does both at once. The Rust version could do the same. In the first
save the packed data is 1.3% larger than Rust's, so the two compress slightly
differently.

Tests: the Rust version's suites `correct`, `keep`, `ignore` and `parallel`
give 50 passed and 4 failed. The 4 need things that were left out: removing old
snapshots (2), the git branch, and restoring selected files. A restore and a
save were each started 60 times and killed at different moments; no restore left
a mix of old and new files, and the store was sound every time.

## What it does

- Saves are incremental: unchanged files are recognised by size, times and
  inode, and equal content is stored once, checked by SHA-256.
- `.gitignore` and `.snapshotignore` are followed as git does.
- A file that cannot be read is reported, and its last saved version is kept.
- A restore that would lose unsaved work makes a backup snapshot first. If it is
  cut short, the next command of either program undoes it.

## What it does not do

- It runs on Linux only.
- It does not remove old snapshots at `maxSnapshots` and does not record the git
  branch. It refuses to restore selected files and snapshots that an older
  version made. `snapshotLocation` must be `.snapshots`.
- If the Rust version was stopped in the middle of its own restore, this
  program may ask you to run the Rust version, which can undo it.

## Building and testing

Blood 0.0.22 and clang 16 or newer are needed.

```
blood check && blood lint && blood test
blood build --opt 3 -o codelapse
BLOOD_PROGRAM=$PWD/codelapse RUST_PROGRAM=<rust codelapse> node --test test/kill.test.mjs
```

`test/both.mjs` runs the Rust version's own tests against this program. It
passes the three commands above to Blood and all others to Rust:

```
cd ../codelapse/test    # on the branch with the Rust version
BLOOD_PROGRAM=... RUST_PROGRAM=... CODELAPSE_BIN=.../blood-comparison/test/both.mjs \
  node --test correct.test.mjs keep.test.mjs ignore.test.mjs parallel.test.mjs
```

The race is `bench/race.mjs` of the Rust version:

```
node race.mjs --dir /tmp/race --files 10000 --rounds 9 rust=<program> blood=<program>
```

## What Blood is like today

- The compiler checks who owns files and locks, which errors a function can
  give and which system services it uses. Most mistakes were found before the
  first run.
- The standard library had nearly everything: deflate, SHA-256, JSON, threads,
  folder listing and file locks. Only XXH3 (`src/xxh3.blood`) and `syncfs` had
  to be added.
- It is an early pre-alpha. Its authors promise no compatibility before 1.0 and
  say that its cryptography, which includes the SHA-256 used here, has not been
  audited.
- Windows support is called experimental. It was not tried.
