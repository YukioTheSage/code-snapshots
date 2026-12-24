# CodeLapse in Odin

One program that holds both the snapshot engine and the command line. It
replaces `codelapse-core` and the Node CLI, and needs nothing installed next to
it.

It has every command of the Node CLI. The extension in this repository runs it
too. Neither is published yet: `native/npm` makes the npm packages and
`native/vsix` those of the extension.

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

| File                 | Checks                                                            |
| -------------------- | ----------------------------------------------------------------- |
| `keep.test.mjs`      | What scripts rely on in today's CLI                               |
| `correct.test.mjs`   | The problems found in today's core                                |
| `ignore.test.mjs`    | Ignore rules, against git itself                                  |
| `crash.test.mjs`     | Stopping, or failing, at any moment of a restore, save or cleanup |
| `parallel.test.mjs`  | Several commands at once                                          |
| `legacy.test.mjs`    | Reading snapshots made by older versions                          |
| `settings.test.mjs`  | The `config` commands                                             |
| `git.test.mjs`       | The `git` commands                                                |
| `commands.test.mjs`  | Single files, filters, rules, checks, exports, git hooks and help |
| `api.test.mjs`       | `api`, `batch`, `serve` and `watch`                               |
| `extension.test.mjs` | What is passed on to the extension, with a stand-in for it        |

With `CODELAPSE_CLI=path/to/cli.js`, `keep` also runs on today's CLI, which must
pass, and `correct` too, where it must fail. `legacy` then also makes random
histories with today's core and reads them back, and `settings` and `git`
compare the answers of both programs. Tests about files that cannot be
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

**Older snapshots** (`legacy.odin`, `legacy_patch.odin`). When a command finds
snapshots of an older version next to the store, it moves them in. Every record
is read once, in order. The files of the snapshots it builds on are known by
hash by then, so an unchanged file is a lookup and a difference is applied once.
The old folders are not changed, so an older version can still use them, and
what it adds later is moved in as well. Today's core reads some of its own
differences back wrong, mostly at the end of a file without a line break, and
makes the next one from that. The import follows this and stores what the file
really held. What cannot be read is reported with the snapshot.

**Settings** (`settings.odin`). A change writes only that key into
`.vscode/codelapse.json`. Values from the environment, such as an API key, are
used but never written.

**Git** (`git.odin`, `git_commands.odin`). Every command starts a fixed number
of git processes, however many files there are. `git compare` works out git's
own hash of each stored file and compares that with the commit. `git commit`
changes the files like a restore and removes the journal once the commit is
made, so a hook that refuses, or a crash, leaves the files, the index and the
branch as they were.

**API** (`api.odin`). `api`, `batch` and `serve` run the same code as the
commands: a table says which command answers a method, and where in the JSON its
arguments are. `serve` stays running and answers one line of JSON with another,
which saves starting a program each time. Each request has its own memory.
`serve --workspace <folder> --settings <json>` is how the extension starts it;
those settings win over the file. If it cannot start, it says why in one line
without an id and stops.

**Extension** (`extension.odin`, `extension_commands.odin`, `channel_*.odin`).
Search, analysis and chunks need VS Code. Those commands are tables as well:
which option goes where in the question, and what is shown of the answer.

**Locks**. Commands that write have the store to themselves. Commands that only
read can run together.

## What restore does with other files

| File                                        | Full restore                       |
| ------------------------------------------- | ---------------------------------- |
| Changed since the snapshot                  | Replaced, after a backup if needed |
| Added since the snapshot                    | Removed, after a backup if needed  |
| Ignored now, or by the snapshot's own rules | Left alone                         |
| Too large to save, or unreadable            | Left alone and reported            |

An old snapshot did not say what it left out. Restoring one removes a file only
if another old snapshot has it, and reports the others.

A restore with `--files`, or of a selective snapshot, only writes the files it
names and removes nothing.

## Different from the Node CLI

- New: `snapshot restore --dry-run` only says what would change, and `snapshot create
  --if-changed` makes none if nothing did.
- `--backup` names the last snapshot, and makes no new one, if nothing changed
  since.
- `getSnapshotFileContent` gives `null` for a file that is not text. Damaged
  content is an error.
- `.vscode/codelapse-connection.json`, with the key to a running VS Code, is
  never saved or restored.
- Lists of snapshots, and `takeSnapshot`, do not hold the files. They used to
  show how each file was stored, which was often a difference to another
  snapshot. `getSnapshot`, `listSnapshotFiles` and `getSnapshotFile` have them.
- `getSnapshot` with an unknown id is an error, not `null`.
- `files list` counts and shows added files as changed. Sizes and line counts
  are those of the file, not of the stored difference.
- `utility validate`, `utility export` and `watch` no longer need VS Code.
  `watch` tells about snapshots only.
- `rules remove` with an unknown rule is an error.
- There is no `nodeVersion` in the system information.

## Not tested yet

- Power cuts. The order of writes is meant to survive one, but the tests only
  stop the program.
- Windows, for everything but saving and restoring, which passed there before the
  rest was added.
- macOS. The code compiles for it, but has only run on Linux and Windows.
