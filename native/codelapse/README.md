# CodeLapse in Rust

One program that holds both the snapshot engine and the command line. It
replaces `codelapse-core` and the Node CLI, and needs nothing installed next to
it.

It has every command of the Node CLI. The extension in this repository runs it
too. Neither is published yet: `cli` holds the npm package and `native/vsix`
makes those of the extension.

## Build

Needs [Rust](https://rustup.rs) 1.95 or newer and a C compiler.

```sh
cd native/codelapse
cargo build --release
```

The program is `target/release/codelapse`, or `codelapse.exe` on Windows. For a
Linux program that runs on any distribution, set
`RUSTFLAGS="-C target-feature=+crt-static"` and name the system with
`--target x86_64-unknown-linux-gnu`.

## Test

Needs Node 22 or newer and git.

```sh
cd native/codelapse
cargo test
cargo build --release
cargo build --features crash-test --target-dir target/crash
CODELAPSE_TEST_BIN=target/crash/debug/codelapse node --test test/*.test.mjs
```

| File                    | Checks                                                            |
| ----------------------- | ----------------------------------------------------------------- |
| `keep.test.mjs`         | What scripts rely on in the Node CLI                              |
| `correct.test.mjs`      | The problems found in the old core                                |
| `ignore.test.mjs`       | Ignore rules, against git itself                                  |
| `crash.test.mjs`        | Stopping, or failing, at any moment of a restore, save or cleanup |
| `parallel.test.mjs`     | Several commands at once                                          |
| `history.test.mjs`      | Stores with many snapshots                                        |
| `legacy.test.mjs`       | Reading snapshots made by older versions                          |
| `settings.test.mjs`     | The `config` commands                                             |
| `git.test.mjs`          | The `git` commands                                                |
| `commands.test.mjs`     | Single files, filters, rules, checks, exports, git hooks and help |
| `api.test.mjs`          | `api`, `batch`, `serve` and `watch`                               |
| `worktree.test.mjs`     | Worktrees, against what git makes, also when stopped midway       |
| `listed.test.mjs`       | Lists with `--details`: size, ignored files, what is merged       |
| `removed.test.mjs`      | Removing worktrees and bringing them back, and what is kept       |
| `edited.test.mjs`       | Edits in installed packages stay, whatever was installed later    |
| `removed-copy.test.mjs` | The same for copies, and `.worktreeinclude` in both               |
| `stopped.test.mjs`      | Stopping at any moment of removing and bringing back              |
| `setup.test.mjs`        | Ports, and the command for new worktrees and copies               |
| `packages.test.mjs`     | Installed packages in new worktrees and copies, also when stopped |
| `agent.test.mjs`        | Steps of AI agents, their hooks, and undoing one step             |
| `folder.test.mjs`       | What agents in one folder hear of each other, and what is held    |
| `copy.test.mjs`         | Copies of a project, and bringing changes together                |
| `copy-git.test.mjs`     | Merged work that git takes out of the project again               |
| `spare.test.mjs`        | Copies made in advance, against others, also when stopped midway  |
| `mixed.test.mjs`        | Copies that take, merge, go and come back, in random histories     |
| `reasons.test.mjs`      | Requests that come with merges of copies, and helpers in copies   |
| `why.test.mjs`          | Saved requests, and who wrote a line, in random histories         |
| `repair.test.mjs`       | The note after failed tests, 102 breaks, and the background notice |
| `suspects.test.mjs`     | That the note blames nobody for another's change, and what counts as a pass, in random histories too |
| `link.test.mjs`         | Linked computers, each a folder here, with a real server, in random histories too |
| `extension.test.mjs`    | What is passed on to the extension, with a stand-in for it        |

The Node CLI is still on npm (`npm install codelapse-cli@2.1.0`). With
`CODELAPSE_CLI=path/to/its/dist/cli.js`, `keep` also runs on it, which must
pass, and `correct` too, where it must fail. `legacy` then also makes random
histories with the old core and reads them back, and `settings` and `git`
compare the answers of both programs. Tests about files that cannot be
read are skipped for root.

The rules in `src/proved` are also proved, for every input. [proofs/README.md](proofs/README.md)
has what that covers, what not, and how to check it.

`bench/race.mjs` races one or more builds of the program against git; how to run it is at its top.
`bench/worktree.mjs` races worktrees and copies against git.
`bench/packages.mjs` compares plain and compressed packages in new worktrees.
`bench/agents.mjs` times the hooks of agents, undoing a step, and copies. With `--requests`, also `why`.
`bench/commands.mjs` times everything else a program answers, with a long history.

## Layout

| Folder         | Holds                                                             |
| -------------- | ----------------------------------------------------------------- |
| `src/fs`       | Files, folders and flushing, with one part per kind of system     |
| `src/engine`   | The store, saving, restoring, comparing. Knows nothing of the CLI |
| `src/worktree` | Making, listing, removing and restoring git worktrees             |
| `src/link`     | The link between computers, and its server                        |
| `src/proved`   | Rules that are proved, without the loops that use them            |
| `src/cli`      | Commands as tables, the API, `serve`, `watch`, talking to VS Code |

`unsafe` is only used in `src/fs/windows.rs` and `src/cli/channel/windows.rs`,
for calls to Windows itself, and each use says why it is right.

## How it works

**Store** (`engine/store.rs`, `engine/objects.rs`). Everything is in `.snapshots/store`. The content of a
file is stored once, compressed, under the hash of its bytes. Contents are kept
in packs: files that are never changed after they are written, each with a
sorted table of what is in it. A folder is a listing of names and hashes,
stored the same way, so two equal folders have the same hash. A snapshot is a
small record that points to the listing of the top folder, and never depends on
another snapshot.

Every save makes a pack, and every command opens them all. When there are more
than 50 packs under 1 MB, the save that notices it puts them together in one.

**Opening** (`engine/store.rs`, `engine/records.rs`). Every snapshot has its own
record, a small file. `records` holds a copy of all of them, so that a command
does not open a thousand files; a record that changed since is read again. It is in
parts, which several threads read while others open the packs.

**Saving** (`engine/scan.rs`, `engine/manifest.rs`). The workspace is read folder by
folder on several threads. `manifest` remembers each file's size, times and
hash, in folder order, so only files that changed are read. A folder with no
changes keeps its hash, so its listing is not built again. A file or folder that cannot
be read keeps its last saved version and is reported. The pack, `current` and `manifest` are
written side by side, and put in place in that order.

**Restoring** (`engine/restore`). The snapshot and the workspace are compared
from the top, and folders with equal hashes are stepped over. Edited files are
put in the store as they are read for this. If content that is about to disappear
is in no snapshot, a backup snapshot is made of them first, without reading them
again. The same content under another path does not count as saved. Only a file that changed within two seconds of being read is read once
more, because its time cannot show a further edit. Then
the list of changes is written to `restore.journal`, and files are created and
overwritten where they are, on several threads. Overwriting goes by inode
number, which is close to the order on the drive: by path it took about 190
instead of 145 ms for 10,000 files on Linux. If that fails or is cut short,
the next command undoes it from the journal and the store, but leaves any file
that was edited in between.

Restored files are made permanent all at once at the end, just before the
journal is removed. Until then a power cut is undone like any other stop. On Linux one
call does that for the whole drive, but it also waits for what other programs have written, so
up to 24 files are each sent on their own. On
Windows, restoring 2,000 edited files was slower when the drive confirmed each
file on its own, and with more than 8 threads.

This is faster than writing every file elsewhere and moving it into place, but
for a moment another program can see a file that is only partly written.

**Older snapshots** (`engine/legacy`). When a command finds
snapshots of an older version next to the store, it moves them in. Every record
is read once, in order. The files of the snapshots it builds on are known by
hash by then, so an unchanged file is a lookup and a difference is applied once.
The old folders are not changed, so an older version can still use them, and
what it adds later is moved in as well. The old core reads some of its own
differences back wrong, mostly at the end of a file without a line break, and
makes the next one from that. The import follows this and stores what the file
really held. What cannot be read is reported with the snapshot.

**Settings** (`settings.rs`). A change writes only that key into
`.vscode/codelapse.json`. Values from the environment, such as an API key, are
used but never written.

**Git** (`git.rs`, `cli/commands/git.rs`). Every command starts a fixed number
of git processes, however many files there are. `git compare` works out git's
own hash of each stored file and compares that with the commit. `git commit`
changes the files like a restore and removes the journal once the commit is
made, so a hook that refuses, or a crash, leaves the files, the index and the
branch as they were.

**API** (`cli/api.rs`, `cli/serve.rs`). `api`, `batch` and `serve` run the same code as the
commands: a table says which command answers a method, and where in the JSON its
arguments are. `serve` stays running and answers one line of JSON with another,
which saves starting a program each time.
`serve --workspace <folder> --settings <json>` is how the extension starts it;
those settings win over the file. If it cannot start, it says why in one line
without an id and stops.

**Extension** (`cli/extension.rs`, `cli/ask.rs`, `cli/channel`).
Analysis and chunks need VS Code. Those commands are tables as well: which option
goes where in the question, and what is shown of the answer. Search asks the
extension if it is there, which can add an AI model, and else answers by itself.

**Search** (`engine/search`). Text is cut into pieces of about 1,000 bytes that end
where a block does. A piece is in the index once, by the hash of its text, however
many snapshots have it. `store/search` holds immutable segments, which are merged
as they grow in number, and the vectors of AI models, one byte per number. All of
it can be made again, so nothing there is backed up or locked against readers. The
score is BM25 over words, parts of names and the path, then the rules in `rank.rs`:
definitions first, files named after the subject up, tests down, one file does not
take all places. With vectors, closeness in meaning is 0.4 of the first score.
`bench/search.mjs` measures it on questions with known answers.

**Steps of AI agents** (`engine/steps.rs`, `cli/agents`). The programs of agents run
`codelapse agent hook` before and after a tool, with JSON on standard input. Before it,
what is new is saved, so that it does not count as the agent's. After it, a snapshot is
taken whose record also points to two listings: the files that the step changed, as they
were and as they are. So a step can be undone when the snapshot before it is gone. What
other steps did in the meantime is taken out, and an edit only counts for the files it
names. Which steps are under way is in `store/agents`; limits do not delete what those
need. The hook does nothing in a project that was not set up. It answers only if there is
something to tell, see below. A notice that Claude Code sends when a background command ends
is not saved as the request of the user.

The hook also follows test runs (`engine/repair`). `command.rs` finds the tests in a command,
and `output.rs` reads how they ended, where the agent's program does not say it. `store/last-check`
holds the last runs of each test command with the snapshot from before the run, and the runs
that go on in the background. Limits do not delete these snapshots. When tests fail that passed
before, `blame.rs` goes from snapshot to snapshot since then and follows each line, so that
only what is still there counts, for whoever wrote it. `note.rs` puts that into words: every
change is named first, and the differences get the room that is left.

An undo looks at each of these files as it is now. If it is as the step left it, the old
one comes back. If it was edited since, the two changes are put together line by line, and
the same or neighbouring lines are a conflict. The files are written like a restore, with a
backup and the journal, and the undo is saved as a step.

**Requests** (`engine/requests.rs`, `engine/why.rs`, `secrets.rs`). With `saveAgentRequests`, the
message of the user waits in `store/agents` until a step for it changes files, and then gets a
file in `store/requests`. Its ID is a hash of the session and the message, so that every step
leads to it. Before a step is deleted, its request notes a hash of each line that it wrote.

`why` follows each line back from snapshot to snapshot, for as long as it was in the one before.
After a restore or an undo, it goes on where the files came from. If the snapshots between two
are gone, the notes of the requests say who wrote a line. A test makes random histories in which
each line names its writer. `CODELAPSE_HISTORIES=120` makes more of them than usual.

A merge brings lines, but the steps that wrote them stay in the store of the copy. So
`engine/copies/reasons.rs` asks `why` there, and each request goes along with the hashes of its
lines and the ID of the merge. This is the same note that a deleted step leaves. The answer mostly
comes after the merge, so the hook at the end also writes it to the project.

**Helpers in copies.** An agent can stay in the project and send helpers into copies. The hooks then
name the project as the folder. `elsewhere` in `cli/agents/hook.rs` goes by the file of an edit, or by
the `cd` that a command begins with. The end of the agent, or of the helper, is passed on to the copies.

**Agents in one folder** (`engine/peers`, `cli/agents/here.rs`, `cli/agents/sweep.rs`). Nobody locks a
file: agents think for minutes, wait for their user, or crash. Instead `store/peers` has two files for each
agent and helper. `.seen` lists the version of each file that it knows, by hash, one line for each
time. `.did` has what it changed for its last five requests, with the hashes before and after. What is news for
an agent is the difference between the version that it knows and the file as it is now, so nothing has to
keep track of what was said. If it knows no version, the work of those who are at work now counts,
and before an edit also what changed since the session began.

The hook before an edit works out the new file, as for copies, and merges it with the news. If the merge
gives the same file, the edit goes on. Else it is held, unless the edit had to name the lines that it
replaces and their author has finished: then the agent knows them. To hold an edit marks the
news as known, so the next try goes through. Edits that were sent together within a second are held
together. This happens under the lock of the store. The step that begins then is in
`store/agents`, and the hook for another edit of that file waits for its end, at most 0.6 seconds, without the
lock. The hook after a step merges again, with what the step really did, and so finds what a command took out.

If no snapshot has the version that an agent had read, only the hashes tell that the file changed. Then a
write of the whole file is held, but not for an ignored file: a snapshot is taken first to see whether
the file is in it.

`sweep.rs` reads command lines with the parser for tests (`engine/repair/command.rs`). What it misses is
still found after the command. A read only opens the store if there is news. Times in the future are not believed, as
a project can come with a store that somebody else made.

**Copies for agents** (`engine/copies.rs`, `engine/bring.rs`). A copy is a folder with a
store of its own. The packs of the project's store are hard links there, so that only the
files are written. It is made under a hidden name and renamed when it is complete. Nobody
else knows of the files before that, so they are not read again to get their hashes. They count
as settled if a file written after them gets a later time from the drive. The
project has the list of its copies in `store/copies`, each copy names its project in
`store/copy-of`, and both must agree before anything is read or deleted.

For each copy the project knows the files that both had last. A merge or an update compares
both sides with these and brings over what the other side changed. It is written like a
restore and saved as a step. If it is undone, or its folder goes back to an older snapshot,
what it brought is taken out of the files that both had last. Without this, the next merge
would take the work of others for something that was deleted. `current` in the store notes
for this when a workspace went back, and which merges and updates were undone, as limits can
delete the snapshots that say so. What was undone can come back later, so it stays in the
list as `gone`. A merge or an update can only be undone while it still counts. A merge with a conflict changes nothing; an update keeps
both versions, and until they are settled the copy can neither be merged nor updated. What one
side deleted and the other changed is noted as undecided. It is shown until somebody chooses or
changes the file, but does not stop a merge, as there is only one version.

Git can take merged work out as well, and no snapshot says so (`engine/copies/went_back.rs`). So
before a merge or an update, the log of HEAD since each merge is read, and the files of that
merge are looked up in the commits it names. If the last commit with the work was left by going
back, such as by a reset or a checkout, git took it out. If it was left by a commit, somebody deleted
it on purpose, and that goes on to the copies. Work that was in no commit is gone by git if there
was a reset since. This is noted in `current`, as an undo with an ID that begins with `git-`, or for
single files as a jump with `by_git`, as a reset leaves files alone that git does not track. `without` in an exchange
names such files, so that a third folder does not count as having them. Listing the copies finds
the same but writes nothing down. `git checkout -f`, `git restore` and `git clean` leave no note, and neither does a second reset
in a row without a branch.

A file that is gone on one side and has a new name there gets the changes of the other side, if
at least half of the lines are the same. `moved`, next to the files that both had last, says
which names belong together. Without it, a merge after an undo would lose those changes.

`copy take` (`engine/copies/exchanges.rs`) brings the work of one copy into another. The project
keeps a log of what went from one folder to another, and each entry knows which earlier ones were in
it, and which of them were undone since. From this comes the version of a file that two folders
have in common, also when work went around through a third one. If several entries
count, their versions are put together. An entry that is part of a later one does not count: its
version can hold what was taken back since, and a merge would then take the wrong side
without a conflict. A merge also looks at files that the other folder has as they were before: it
can have taken back what came here through a third one.

If a step that brought work was undone, an entry that holds this work still counts, but without what that
step did: `before` and `after` in its entry are the files around it, and the change between them is taken
out of the file first. `partly` says which entries a folder has only in this way. If that cannot be done for a file,
as later work is in the same lines, the entry does not count for this file.

A folder or a single file can also go back to an older snapshot. For each entry the program knows every
place in the history of a folder that had it, so it still counts for a file that went back to one of them
or to a later one. If a folder gave away its work and then went back part of the way, the snapshot
it went back to is what both have in common, so a merge treats it as an entry too.

What agents hear (`engine/copies/others.rs`, `engine/alerts.rs`, `cli/agents/alert.rs`) comes from
the last snapshot of each other folder, which every step makes. The hook before an edit works out
what the file would be and tries to merge it. Only if this fails, or the new code uses a name
that is gone or defined in another way (`engine/names.rs`), the edit is refused. The hook after a
tool adds notes, as Claude Code, Codex and Copilot CLI show what the hook before it says
only when the edit is made. `store/told` has what was said, so nothing is held or told
twice. A folder that is busy for more than 300 ms, or cannot be read, is left out, and an error never
stops the agent.

A spare (`engine/copies/spares.rs`) is a finished copy with a hidden name. `copy add` takes
one, restores it to the files that the copy begins with, and renames it. So it does not
matter how old the spare is, and what is wrong in it is put right. Files that were in its
snapshot and are ignored by now are deleted first, as a restore would leave them. Until the
rename it stays on the list as a spare or as an unfinished copy, and the next command goes on
from there or deletes it. While one is made, the project is locked only at the start and at
the end. The lock of its own store then shows that somebody is at work on it. What
`--include` names is kept in `.snapshots/included` in the spare, where no scan looks, and is
used only if it is still the same in the project.

**Links between computers** (`link`). Computers never talk to each other directly. Each sends its newest
state to a small server (`link/server.rs`, the same program) and gets those of the others from there. So neither has to be
on at the same time or be reachable, and the server only stores and passes on. A server that somebody
else runs would need nothing more than another way to give out permits. A state (`link/state.rs`) has the list of all files as hashes, what the agent was asked, and which
content can be fetched: that of files which differ on another computer. Requests wait at the server for
up to 25 seconds until there is news.

The computers share a secret of 32 bytes (`link/crypt.rs`). From it come a key for ChaCha20-Poly1305, one that turns the hashes
of content into names, and a pair of keys for signatures. The public one is the name of the link on the server, and every request is signed.
States have numbers that go up and are sealed with them, so an old one cannot pass for a new one. A permit is an HMAC of that
name with the key of the server, so the server keeps no list of links.

For a merge it has to be known what two computers both had. Each gives a number to every version of a
file that it makes, and notes which versions of others it took over (`link/log.rs`). The last version that both know is
where a merge starts, and if there are two, both are merged first (`link/common.rs`). Times alone are not enough: a computer
can take a state that is out of date on the other one by then. If a take is undone, what came with it no longer counts, and
versions made in the meantime are noted as they would have been without it. Work that came by Git or by hand has no
number. There the content, the times and the last commit that both have are used, but only for what is newer than the last
known version. `CODELAPSE_HISTORIES=100` and `CODELAPSE_FIRST=1000` make more and other random histories in the tests.

The server is not trusted. What it sends becomes a file name or part of a command only after a check, and a
server that lost something, or says that it did, is not asked more often for it.

A program in the background (`link/sync.rs`) keeps all of this up to date and writes what is new to a file.
It looks at the files again only if the project or the notes of the link changed since. The hooks read
only that, so an agent never waits for the network. They start the program if none runs. Nothing about a link is in the project, as a cloned project could
otherwise make a computer send its files somewhere. It is in the folder of the user, under the hash of the project's path.
Text is exchanged with `\n` and gets the line ends that the file has here.

**Worktrees** (`worktree`). [docs/WORKTREES.md](../../docs/WORKTREES.md) says how they are
made and what is done about the known dangers.

**Packages** (`packages.rs`). A new worktree or copy gets the `node_modules` next to each
`package.json` that it can have. They are copied like included folders, and then compared
with what the new folder asks for: npm keeps a list of what it installed in
`node_modules/.package-lock.json`, and pnpm a copy of its lock file. That file is copied last, so
half of a copy never looks like a finished installation. In a copy, and when something removed
comes back, they are made in a hidden folder and renamed when complete. If the setup command begins
with `npm ci` or `npm install`, it is left out when npm has nothing to do.
`npm ci` becomes `npm install --no-save` when only some packages differ. The result is compared
with the lock file, and if it is not the same, the command runs as it is.

**Removed worktrees and copies** (`worktree/kept.rs`, `engine/copies/removed.rs`, `at_risk.rs`,
`aside.rs`). Removing one is a rename: the folder goes to `.git/codelapse/kept/<id>`, or to
`.codelapse-removed/<id>` next to it if that is on another drive or it is a copy. So nothing can be
lost if it is stopped, and it takes no longer for many files. `info.json` or the list of copies
says how far it is, and the next command goes on from there. A commit in no branch is held by
`refs/codelapse/removed/<id>`. The snapshots of a copy are moved with it, so it does not matter
what becomes of those of the project.

Only then is it made smaller, and only by what surely comes back. **What is not known is
kept.** A tracked file goes if Git's list proves that it is as in the commit and no filter
changes it. Packages go if the installer's mark is there, the installer lists them, as npm
and pip do, and no file changed after the installation that brought its package. An
installation writes its files without a pause, so the times that programs cannot set back
(`ctime`) show each one as a group, also if more was installed since. A file that was
created by one and written in place later is an edit too.

Times cannot show everything: an edit while something is installed, or many at once, looks
like an installation. So packages that were installed after the folder was made are compared
before anything is deleted (`downloads.rs`): with the archive in npm's cache that the lock file
names, with the files in pnpm's store, whose names are the hashes of their content, or with
the hashes in the `RECORD` of a Python package. Without those, the main folder shows how the
same package was. A package that it does not have is kept. For worktrees this is done in the
background, so `remove` only keeps the folder if there is something to compare. The list names
what was found.

A repository or snapshot store inside is kept as a whole. A file that is also in the main
folder is not reported, but kept, as the one there can change.

Before anything is deleted from packages, it is written down that they are not complete. A
folder leaves in one step and is deleted then, so a stop never leaves half of one that looks
like all of it.

**The setup command** (`setup.rs`) is only read from the home folder of the user, never from the
project, where a stranger could have written it. It runs after the lock is given back.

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
- The hooks in Grok Build itself, which was called Cursor, and of any agent on Windows and macOS. They
  were only compared with its guide and with the source of its terminal app. Claude Code 2.1.358,
  Codex 0.180.0 and Copilot CLI 1.0.129 were run on Linux, with a stand-in for the model.
- Saving requests with Copilot CLI and Grok Build.
- Copies, and notes between agents in them or in one folder, on Windows and macOS. If two agents there write the
  name of one file with other capitals, they do not hear of each other.
- Notes between agents in one folder with real models, and in Copilot CLI itself.
- Real models inside a real Claude Code, Codex or Copilot CLI. Six real Claude agents worked with copies, notes
  and requests, but through a script that calls the hooks as Claude Code does.
- Helpers in copies, apart from tests that imitate the calls.
- Links between two real computers, on Windows and macOS, and with real models. The tests use folders on one computer. A trial
  had a network of its own for each of them on Linux, with 40 ms each way to the server and a cable that was pulled for 8 seconds.
- macOS. The code passes the compiler's checks for it, but has not run there.
