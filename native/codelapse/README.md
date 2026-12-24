# CodeLapse in Odin

One program that holds both the snapshot engine and the command line. It
replaces `codelapse-core` and the Node CLI step by step, and needs nothing
installed next to it.

Done so far: saving, restoring, comparing and managing snapshots. `search`,
`git`, `config`, `batch`, `utility`, `tag`, `filter`, `workspace` and `auto`
answer that they are not part of the program yet, and snapshots made by today's
core are not read yet. The extension and the published CLI do not use this
program.

## Build

Needs [Odin](https://odin-lang.org) `dev-2026-12`.

```sh
odin build native/codelapse -o:speed -out:native/codelapse/codelapse
```

On Windows the output is `codelapse.exe`. On Linux, add
`-extra-linker-flags:"-static"` for a program that runs on any distribution.

## Test

Needs Node 22 or newer and git.

```sh
cd native/codelapse
odin build . -out:codelapse
odin build . -define:CODELAPSE_TEST=true -out:codelapse-test
CODELAPSE_TEST_BIN=codelapse-test node --test test/*.test.mjs
odin test .
```

| File                | Checks                                                            |
| ------------------- | ----------------------------------------------------------------- |
| `keep.test.mjs`     | What scripts rely on in today's CLI                               |
| `correct.test.mjs`  | The problems found in today's core                                |
| `ignore.test.mjs`   | Ignore rules, against git itself                                  |
| `crash.test.mjs`    | Stopping, or failing, at any moment of a restore, save or cleanup |
| `parallel.test.mjs` | Several commands at once                                          |

With `CODELAPSE_CLI=path/to/cli.js`, `keep` also runs on today's CLI, which must
pass, and `correct` too, where it must fail. Tests about files that cannot be
read are skipped for root.

`bench/race.mjs` races the program against git; how to run it is at its top.

## How it works

**Store** (`store.odin`). Everything is in `.snapshots/store`. The content of a
file is stored once, compressed, under the hash of its bytes. Contents are kept
in packs: files that are never changed after they are written, each with a
sorted table of what is in it. A folder is a listing of names and hashes,
stored the same way, so two equal folders have the same hash. A snapshot is a
small record that points to the listing of the top folder, and never depends on
another snapshot.

**Saving** (`scan.odin`, `manifest.odin`). The workspace is read folder by
folder on several threads. `manifest` remembers each file's size, times and
hash, in folder order, so only files that changed are read. A folder with no
changes keeps its hash, so its listing is not built again. A file or folder that cannot
be read keeps its last saved version and is reported.

**Restoring** (`restore.odin`). The snapshot and the workspace are compared
from the top, and folders with equal hashes are stepped over. If content that
is about to disappear is in no snapshot, a backup snapshot is taken first. Then
the list of changes is written to `restore.journal`, and files are created and
overwritten where they are, on several threads. If that fails or is cut short,
the next command undoes it from the journal and the store, but leaves any file
that was edited in between.

Restored files are made permanent all at once at the end, just before the
journal is removed. Until then a power cut is undone like any other stop. On
Windows, restoring 2,000 edited files was slower when the drive confirmed each
file on its own, and with more than 8 threads.

This is faster than writing every file elsewhere and moving it into place, but
for a moment another program can see a file that is only partly written.

**Locks**. Commands that write have the store to themselves. Commands that only
read can run together.

## What restore does with other files

| File                                        | Full restore                       |
| ------------------------------------------- | ---------------------------------- |
| Changed since the snapshot                  | Replaced, after a backup if needed |
| Added since the snapshot                    | Removed, after a backup if needed  |
| Ignored now, or by the snapshot's own rules | Left alone                         |
| Too large to save, or unreadable            | Left alone and reported            |

A restore with `--files`, or of a selective snapshot, only writes the files it
names and removes nothing.

## Not tested yet

- Power cuts. The order of writes is meant to survive one, but the tests only
  stop the program.
- macOS. The code compiles for it, but has only run on Linux and Windows.
