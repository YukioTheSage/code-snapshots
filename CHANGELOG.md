# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security

- The extension sent its events, and its log while a client followed it, also to programs that
  had connected to it without the key from the connection file.
- A cloned repository could write files outside its own folder as soon as any
  command ran in it, through links and a made-up record of a stopped restore.
- Files that are there to hold secrets, such as `.env` and private keys, are never
  given to Gemini, also if snapshots have them. A project can no longer turn on
  `semanticSearch.autoIndex`; only your own settings can.
- Snapshots leave out what Git leaves out because of `.git/info/exclude`, your
  own ignore file for all repositories, and `.gitignore` files above the project
  folder. The snapshot store keeps itself out of Git.
- On Windows a path from a stored file or another computer can no longer have a folder named
  only with dots and spaces, such as `...`. Windows drops those, so it could mean another folder.

### Added

- Agents that work in the same folder now know of each other. Each one hears who is changing
  the file that it comes to, which lines are new and what the other agent was asked. An edit is
  held once if it would write over something that the agent has not seen, or uses a name that
  another agent took away. So is a command such as `git stash` or `git reset --hard` that would
  take the work of others with it. If a script took out the lines of another agent, the agent
  hears how to put them back. Nothing is locked. It works after `codelapse agent setup` in Claude Code,
  Codex and GitHub Copilot CLI, and `agentAlerts` turns it off. See
  [Agents in the same folder](cli/README.md#agents-in-the-same-folder).
- When tests fail, CodeLapse tells the agent what changed since they last passed, who changed
  it and what each of them was asked. `codelapse check npm test` does the same for you and for
  agents without hooks. After `codelapse agent setup`, Claude Code, Codex and GitHub Copilot
  CLI get the note by themselves. `agentAlerts` turns it off. The note goes by each change
  since the pass, so nobody is named for the lines of another. A run that did not end, was
  stopped, or ran only other tests does not count as a pass.
- When a background command of Claude Code ends, its notice is no longer saved as your
  request. `why` and the notes of other agents keep the task you gave. The note after a
  failed background test reads the output file of that command.
- `codelapse copy` lets several AI agents work at once, each in a copy of the project, also
  without Git. `copy merge` brings the changes together line by line, and `copy update` puts
  both versions into the copy where two changed the same lines. `copy prepare` keeps a copy
  ready, so that the next one takes 23 instead of 177 ms for 10,000 files on Linux. See
  [Several agents at once](cli/README.md#several-agents-at-once).
- Copies for agents in the panel of VS Code: make, open, compare, merge, update and remove
  them with a click, and see which agent changed what. Conflicts are listed and solved there,
  also for pictures and deleted files. A merge asks first if an agent may still be working,
  and can be undone. See [Copies for several agents](docs/USER_GUIDE.md#copies-for-several-agents).
- Agents in copies of one project hear what the others change while they work. Whoever reads
  a file gets a note if another agent changed it, and an edit that would clash is held once,
  before it is made. `codelapse copy take <name>` brings the work of another copy into
  this one before either is merged. It works with Claude Code, Codex and GitHub Copilot CLI
  on one computer. Run `codelapse agent setup` again to get the notes after reads, and set
  `agentAlerts` to `false` to turn it off. See
  [Agents that know of each other](cli/README.md#agents-that-know-of-each-other).
- `codelapse link` tells agents on several computers what the others change, and
  `codelapse link take <name>` brings the work from another computer into the project. The
  computers meet on a small server that you run yourself with `codelapse link serve`, and which
  cannot read what is sent. Nothing is sent before you run `link create` or `link join`. It has not been tried on two
  real computers, Windows or macOS yet. See
  [Agents on several computers](cli/README.md#agents-on-several-computers).
- `codelapse why src/cart.js:12` says which agent wrote a line and what you had asked for. If
  you turn on `saveAgentRequests`, CodeLapse saves each message to an agent after which files
  changed, and its final answer. `codelapse agent undo` also takes back a whole request by its
  ID, `codelapse agent requests` lists them, and `codelapse agent forget` deletes them. In a
  terminal, `why` answers in words; scripts and `--json` get JSON. If agents worked at the same
  moment, each line still leads to its own agent, and the answer says when that is not certain.
  See [Why a line is there](cli/README.md#why-a-line-is-there).
- Lines keep their request when a copy is merged, also after the copy is deleted. A merge says
  if it also brings work of other copies, and whether agents are still at work there.
- One agent can send helpers into copies. Their steps are saved there, and they hear of each other.
- `codelapse copy compare` shows what was changed in a copy, and `codelapse copy settle` solves
  the conflicts in a file with one of the two versions.
- A merge follows renames: if one side renamed a file and the other changed it, the changes go
  into the renamed file.
- `codelapse agent setup` saves every step of Claude Code, Codex, GitHub Copilot CLI and
  Grok Build, which was called Cursor, also commands. Both `grok` and `cursor` set it up. `codelapse agent undo` takes back one step, or all since your last
  message, and keeps later edits. See
  [Save every step of an agent](cli/README.md#save-every-step-of-an-agent).
- `codelapse worktree` makes Git worktrees faster than Git: 70 instead of 451 ms for
  10,000 files on Linux, or 11 ms with one kept ready. It can bring `node_modules`
  along, and does not remove a worktree that has work in it. VS Code has the commands
  **New**, **Open** and **Remove Worktree** and **Keep Worktrees Ready**. See
  [Worktrees](docs/WORKTREES.md).
- A removed worktree or copy can come back for 30 days, with changes and ignored files:
  `codelapse worktree restore` and `codelapse copy restore`. In VS Code, the message after
  removing one has **Undo**, and there are **Restore Removed Worktree** and **Restore Removed
  Copy**. Files that you edited in installed packages come back too, also if something was
  installed after that. `--no-backup` keeps nothing. See [Clean up safely](docs/WORKTREES.md#clean-up-safely).
- `codelapse worktree list --details` shows size, ignored files that are nowhere else, and
  whether the work is merged, also after a squash or rebase. `codelapse copy list` has
  `--details` too.
- Each worktree and copy gets a port of its own, and `codelapse setup "npm ci"` runs a command in
  each new one. See
  [Ports and a command for each new one](docs/WORKTREES.md#ports-and-a-command-for-each-new-one).
- New worktrees and copies have the installed packages of the project, for all parts of a
  monorepo, without `--include`. With `codelapse setup "npm ci"`, npm only runs if the lock file
  asks for other packages, and installs only the difference. `--no-packages` or
  `codelapse config set copyPackages false` turns it off. See
  [Packages without installing them again](docs/WORKTREES.md#packages-without-installing-them-again).
- Rename a snapshot, delete several at once, and find the snapshots that changed
  the open file.
- **CodeLapse** in the right-click menu of tabs and files.
- A walkthrough (**CodeLapse: Get Started**), and help in the panel while it is empty.
- `vscode-snapshots.editor.showChanges` turns the marks in the editor off.
- `codelapse` works in the terminals of VS Code without installing it.
- `codelapse api --list` shows every method and the data it takes.
- `codelapse serve` answers many calls without starting again, and
  `codelapse git install-hooks --upgrade` only renews hooks that are there.

### Changed

- The extension has a new design. One panel has the box to save a snapshot, the
  files that are in none yet, and all snapshots on a line of time, with how much
  changed in each and their tags. The separate views for automatic snapshots and
  settings are gone; settings are on the page of VS Code, in groups.
- **Take Snapshot** asks everything in one box, in the panel or with a shortcut:
  `#words` become tags, and buttons make it a favorite or choose files.
- **Restore** shows the files it changes in one question, can open the differences
  first, and offers to undo it. Unsaved edits are saved first, so they are in the
  backup.
- Going to the previous or next snapshot saves your work in a snapshot first, and
  can be undone. Before, saved changes that were in no snapshot were lost.
- **Compare** opens all changed files in one editor. Clicking a file shows what
  the snapshot changed in it.
- Type above the list to filter by name, tag, note or task. The file filter shows the snapshots that changed a
  file, not all that have it.
- Fewer pop-ups: what went well, and the reminder to take a snapshot, are in the
  status bar, which has one item with links.
- The marks in the editor are thin bars. They compare with the snapshot your files
  are at, and show where lines are gone.
- All commands start with "CodeLapse", and all of them work from the Command
  Palette. `Ctrl+Alt+V` opens **Restore Snapshot**.
- The extension and the command line now run the same program, written in Rust,
  in place of two separate engines. It keeps snapshots in `.snapshots/store` and
  moves older ones in by itself, without changing the old folders.
- The extension comes in one package per system, with the program inside.
- `codelapse-cli` 3.0.0 only starts that program. npm installs the one for your
  system with it. Commands, options and answers are the same as in 2.x.
- **Snapshots: Install Git Hooks** no longer needs `codelapse-cli`. After an
  update of the extension, the hooks it made start the new program.
- A restore reads each edited file once, not again for the backup.
- Restores of many files are faster, by a quarter to a third in our tests on Linux.
- Commands stay quick with a long history, and the health check no longer reads
  what snapshots share again for each of them.
- CodeLapse keeps 1,000 snapshots by default, not 50. A limit you set stays as it
  is. Large files that change often are stored whole each time: ignore them, or
  set `maxSnapshotStoreBytes`.
- Comparing with a commit and listing branches are faster, and a command on a
  long history no longer opens a file for every snapshot.
- The extension starts faster: libraries for search load when you search, and the
  snapshots no longer wait for the Git extension.
- Marking changed lines no longer holds up VS Code after a big rewrite. With more
  than 2,000 lines added and removed, it marks all from the first to the last.
- On Linux and macOS, `codelapse` from npm starts without Node, unless install
  scripts are off or Yarn installed it.
- The Snapshots view opens quickly with a long history, also with a file filter.
  Snapshots from before last week are grouped by month and show their day.
- Search works on your own computer, without an account or a key, and in the command
  line without VS Code. It finds names, parts of names and words in any order, looks
  at code that snapshots share once, and marks code that was deleted later.
- A Gemini API key is optional now. With it, search also goes by meaning. Each piece
  of code is sent once, not again for every snapshot, and the default size of a
  vector is 768, not 3072.
- Search no longer uses Pinecone, and CodeLapse forgets the key. You can delete the
  index `codelapse-snapshots` in your Pinecone account.
- The search page looks like the panel. Results come while you type, a click opens
  the file at the right line, or the saved version if the code is gone, and you can
  compare or restore from there.
- Lines in search results count from 1, and there is no lowest score by default.
  `search index --force` and `--purge` have no effect any more.
- The guides are written again to fit this version. New are a prompt to paste for your AI
  agent, in [the guide for AI agents](cli/AI_GUIDE.md#a-prompt-to-paste), and rules for
  agents that work on this repository, in `AGENTS.md`.

### Removed

- Options of `codelapse chunk` that never did anything: `--max-size`, `--min-size`,
  `--overlap`, `--no-preserve-structure` and `--no-exclude-binary`, and `--no-context`
  of `chunk snapshot`. An unknown `--strategy` is now an error; there are `semantic`,
  `hierarchical` and `contextAware`.
- The settings `ux.showWelcomeOnStartup`, `ux.showKeyboardShortcutHints` and
  `ux.useAnimations`, with the pop-ups and effects they were for.
- The shortcut `Ctrl+Alt+D`. **CodeLapse: Check Snapshots for Damage** is in the
  Command Palette and in the menu of the list.
- `codelapse-core`, the old engine, and the old Node command line. They stay on
  npm as they are.

### Fixed

- In a folder of the project, a file name on the command line meant a file at the top. So
  `codelapse files restore <id> a.txt` in `src` replaced `a.txt` and not `src/a.txt`. Names now
  count from the folder you are in. Scripts that type names from the top while they run
  in another folder need `../` or the full path. The API still counts from the top.
- **Undo Last Restore** after the restore of one file undid an older restore of everything.
  Now it takes back that file. After **Commit Snapshot to Git...** it works too.
- A restore asked for through VS Code by a script, such as an AI tool, overwrote unsaved edits
  in a tab behind another one. It now refuses, as it did for a tab in view.
- More than ten folders below the top of a project, a command did not find its snapshots and
  started a second store.
- `chunk` and `analyze` left out code that is in no function or class, such as
  imports and the body of a script, and in JavaScript the rest of a function after an inner
  block.
- With the same folder open in two windows, closing one cut the command line off from the
  other. Now the window that is left answers, and so does the one you go to.
- Git showed `.vscode/codelapse-connection.json`, which holds a key, as a new file. CodeLapse
  now adds it to `.git/info/exclude`.
- Agents in the same folder: a command after `(cd src && ls);` was taken to run in `src`, so it
  was not held. `truncate`, `cp -t`, `mv -t` and `find` with `-delete` or `-exec rm` are
  held too if they would take the work of others.
- After a snapshot of a few files, the change marks went away in all other files.
- `analyze` and `chunk` no longer call each `../` a risk, `medieval` a use of `eval`, or `createUser` a
  factory, and they count `a && b` as a branch. A `TODO` is `Unfinished Code`, not `Dead Code`.
- `chunk` and `analyze` are faster for long files: 0.1 to 0.2 instead of 2.4 s for one file with
  3,000 functions on Linux. VS Code had to wait for it.
- `codelapse check` answered up to 4 s late if the tests left a program running.
- `codelapse config set snapshotLocation` refuses a folder inside `.git`.
- Newer versions of lodash and minimatch, without the known weaknesses.
- On Windows, a path with `.` or `..` is opened as that place. Before, `worktree add ../name`
  and `git install-hooks` in a folder of the repository could fail, because Windows then
  looked for a folder named `..`.
- A program started in the background on Windows no longer keeps the pipes of the command
  that started it, so that command can end.
- On Windows a junction is deleted as a link, not as a file, so a folder that holds one
  can be tidied. Tidying a removed worktree no longer stops at a junction in `node_modules`.
- A copy made of one that was kept ready points its package links at its own folders
  before those packages can be used.
- Work that was merged from a copy is no longer lost if Git takes it out of the project again,
  such as with `git reset --hard`. Before, `copy update` then deleted it in the copy, and
  `copy remove` deleted the copy without keeping it. Now it counts as not merged.
- If a merge was undone after a second copy had got its work, merging that copy brings the new
  files again too, and not only the changed ones.
- `copy remove` keeps a copy for 30 days if it has merged files that the project lacks by now.
- An edit written in place into a package of pnpm is named in the list of removed worktrees,
  also if Windows still showed the old time of the file when the worktree was removed.
- `copy add` works on a Dev Drive. Windows refused to give the new folder its name there.
- On Windows, a worktree or copy no longer gets a port that another program has for all
  addresses.
- Command line versions before 3 let a running VS Code answer. There, a Git commit from a
  snapshot kept files that the snapshot had deleted, added new files without being asked to,
  and first restored your files to the snapshot. Now the program makes the commit and says
  what it left out. `codelapse git auto-commit` no longer fails there if nothing changed.
- "Save All" could take several snapshots for one rule at once.
- **Save Snapshot** kept showing "Saving..." if the panel was hidden before the snapshot was done.
- **Prepare Code Search** stopped with an error if a snapshot was taken while Gemini read the code.
- Removing a worktree or copy deleted ignored files in it without a word, such as an edited
  `.env`, a database, or a Git repository in an ignored folder. They are kept now.
- `codelapse worktree remove` also removed a worktree in the middle of a rebase, merge,
  cherry-pick, revert or bisect. Now it refuses.
- Copies did not read `.worktreeinclude`, which names the ignored files to bring along.
- `.worktreeinclude`: a pattern such as `.env` brought single files out of `node_modules`, and
  a folder that is not ignored itself was passed over, with the ignored files in it.
- A lower limit, for example on another branch, deleted most of the history at the
  next save without a word. Now a save deletes at most three snapshots. If there
  are more above the limit, it keeps them and says so, and
  `codelapse store cleanup --to-limit` deletes them.
- A restore deleted files that the snapshot had left out because of a
  `.snapshotignore` that is gone or has changed. Snapshots now remember their
  ignore rules. Those made before this do not have them.
- A restore could lose the files of a folder that had been replaced by a link.
- Above the limit, automatic snapshots now go before those you made yourself. A day
  of automatic ones could push out everything you had saved on purpose.
- **Commit Snapshot to Git** committed every changed file Git knows, and all that
  was staged. Now it commits the files of the snapshot, and offers to add its new
  files. `codelapse git commit` also does this when the files are already as in the
  snapshot, where it used to refuse.
- Git hooks: they are no longer installed in a folder that other repositories use
  too, they know the project when it is a folder in a larger repository (install
  them again there), and they make no snapshot if nothing changed.
- `codelapse git compare` shows files that only became, or no longer are, a program.
- Files such as `app.backup-plan.md` were in no snapshot. Only the copies that
  `codelapse files restore` makes are left out now. `codelapse diagnostics run`
  names files that Git tracks and an ignore rule keeps out of snapshots.
- `snapshotLocation` could name a folder with code in it, such as `src`, which then
  was in no snapshot. It must be new or empty now. A store that is in use stays.
- `autoSnapshotInterval` above 35,791 minutes took a snapshot every millisecond, and
  a slow snapshot could overlap the next one.
- Rules for automatic snapshots with `"enabled": false` were used all the same.
- For tools that connect to VS Code: a request could run twice, and letters outside
  ASCII could be damaged, when data came in pieces; a batch counted a failed retry
  as a success; exporting, checking and comparing snapshots gave made-up or empty
  answers instead of errors.
- Splitting a large file into chunks could stop VS Code for seconds. It is about
  seven times faster, and lets others work in between.
- `codelapse chunk`: sorting by quality, complexity or type, patterns such as
  `*.ts`, `--exclude-tests`, `--no-context` and indirect dependencies did nothing.
- In a terminal, the home folder was taken for the project if none was found on
  the way up, because VS Code has a `.vscode` folder there.
- A worktree inside the project was saved in snapshots, and a restore deleted its
  files. It is now left alone.
- Making the backup before a restore can no longer remove the snapshot that is
  being restored.
- Restoring some files over the connector restored all of them.
- `.vscode/codelapse-connection.json`, which holds a key, is no longer saved in
  snapshots, and closing VS Code deletes it again.

## [0.10.0] - 2026-09-26

The VS Code extension at 0.10.0 and `codelapse-cli` at 2.1.0. `codelapse-core`
is unchanged at 0.9.6, so it is not re-released and both manifests keep the
`^0.9.6` range; the CLI is published before the extension, because the
extension's hook commands drive the CLI's new hook commands.

### VS Code extension (0.10.0)

#### Added

- **Snapshots: Undo Last Restore** — every restore takes a protective
  `['backup', 'auto']` snapshot before it writes anything, and the restore
  notification now offers **Undo restore**. The command re-applies that backup
  through the normal guarded restore flow, so the confirmation prompt and a
  fresh protective snapshot still apply and an undo can itself be undone. A
  restore that created no backup reports `No restore to undo.` instead of
  offering an older restore's backup.
- **Snapshots: Install Git Hooks** and **Snapshots: Uninstall Git Hooks**, which
  run the CLI's new hook commands against the open workspace folder. They report
  the CLI's own output, and name the install command when no CLI is found.

#### Fixed

- A restore no longer leaves an unsaved edit in the buffer for content that
  already matches disk. Open editors are reloaded from disk
  (`workbench.action.files.revert`) instead of being rewritten with a
  full-document `WorkspaceEdit`, which also means an editor no longer looks
  dirty after a restore.
- Note, measured in a real extension host rather than assumed: VS Code records
  the reload itself as an undoable change, so one `Ctrl+Z` after a restore
  restores the pre-restore text and dirties the buffer. That is equally true of
  VS Code's own file-watcher reload and of `WorkspaceEdit`, and it survives
  closing and reopening the editor, so the undo stack is not a route the
  extension can use. The protective snapshot and **Undo Last Restore** are the
  way back; the README and the User Guide say so.
- The retry classifier fails closed. Only positively identified transient
  failures are retried — HTTP 408, 429 or 5xx, the socket codes `ETIMEDOUT`,
  `ECONNRESET`, `ECONNREFUSED`, `EPIPE` and `EAI_AGAIN`, or a message naming a
  timeout, network, temporary, rate-limit or service-unavailable condition.
  Anything else surfaces immediately instead of being retried the maximum number
  of times and then reported as `(failed after N retries)`.

### codelapse-cli (2.1.0)

#### Added

- `codelapse git install-hooks` and `codelapse git uninstall-hooks`: per-repository
  `pre-rebase`, `pre-merge-commit` and `pre-push` hooks that take a snapshot
  before the operation runs. A hook that already exists is preserved as
  `<hook>.codelapse-original` and chained first, its exit status is honoured, and
  a snapshot failure prints one line to stderr and never blocks the Git
  operation. Install validates all three hooks before writing any of them.
  Documented gaps: a fast-forward `pull`/`merge` creates no merge commit, so
  `pre-merge-commit` does not fire for it, and `--no-verify` bypasses hooks.

#### Fixed

- `codelapse git commit <snapshot-id>` explains its failure instead of printing
  Node's wrapper text. When every path the snapshot adds is untracked it names
  them and points at `-u, --include-untracked`; when the snapshot matches the
  working tree it says that. Nothing is written, staged or committed before that
  decision: branch creation moved after it, identical content is not rewritten,
  and the run's own excluded writes are removed again, so a refused run leaves
  the repository as it found it and the documented `-u` retry succeeds.

## [0.9.6] - 2026-09-14

The VS Code extension and `codelapse-core` 0.9.6, with `codelapse-cli` 2.0.0.
The three artifacts are versioned and released independently, so the notes
below are grouped by artifact.

`codelapse-cli` 2.0.0 reaches `codelapse-core` through a semver range, so the
core is published first. npm does not rewrite `file:` specifiers when it packs,
so a `file:` link that reached the registry would produce a package no consumer
could install.

### VS Code extension and codelapse-core (0.9.6)

#### Added

- Result ranking and quality scoring for search results.
- Snapshot retention by total store size (`maxSnapshotStoreBytes`).

#### Fixed

- Snapshots are no longer silently lost when the storage directory cannot be
  written; the failure is reported instead of swallowed.
- Semantic-search cleanup no longer reports success when nothing was removed.
- Restoring over IPC no longer overwrites files with unsaved editor changes
  without being told to: the restore is refused and the affected files are
  named, with no dialog raised, so a headless caller cannot hang. The CLI's
  `-y/--yes` accepts the loss.
- `codelapse-core` no longer writes its storage notices to stdout: the
  fresh-store notice, the uninitialized-storage notice and the retention-trim
  report go to stderr, so a first run no longer corrupts `--json` output with
  a prose line.
- The packaged extension no longer ships the repository's internal planning
  documents, agent review diffs and local editor settings, all of which the
  0.9.5 VSIX included and the Marketplace served for download.

#### Changed

- The `git.autoSnapshotBeforeOperation` setting was removed. Nothing ever
  invoked the interception it configured, so no setting takes a snapshot before
  a Git operation; take the snapshot explicitly.
- `codelapse-core` moves from a `file:` link to a semver range, so the
  published manifests resolve the core from the registry. After that change
  `npm ci` installs the published core instead of linking `shared/`.

### codelapse-cli (2.0.0)

#### Added

- Standalone mode: the CLI runs without the VS Code extension for snapshot
  create, list, restore, compare, delete, config, git and `workspace info`.

#### Fixed

- The CLI exits non-zero when a command's payload reports failure, so a script
  that branches on the exit status can no longer read a failure as success.
- `snapshot restore --backup` and `--files` now reach the extension: the CLI
  flattened them to the top level of the IPC payload while the extension reads
  them from `options`, so both were silently dropped.
- `snapshot delete -y/--yes` now reaches the extension: the CLI built the flags
  but its IPC layer forwarded only the id, so the confirmation appeared even
  with the flag.
- `snapshot restore -y/--yes` now has an effect: a restore that would discard
  unsaved editor changes is refused with the file list unless the flag is
  passed; previously the flag was accepted and ignored.
- Test-only helpers no longer ship in the package. `cli/tsconfig.json` excluded
  `**/*.test.ts` but not `src/**/__tests__/**`, so `setup.ts` and `realFs.ts`
  were compiled into `dist/__tests__/` and published; `setup.js` calls
  `jest.mock` and `beforeEach` at module scope and throws when loaded.
- `minimatch` is a declared dependency. The standalone rules handler imported
  it without declaring it, so the version it received depended on the
  consumer's hoisting: the development tree resolved an unrelated major
  through jest rather than the one the core uses.

#### Changed

- The CLI build hook is `prepack` rather than `prepublish`: npm runs
  `prepublish` on a local install, which broke `npm ci` before the linked core
  existed, and no longer runs it on publish.
- `codelapse-core` moves from a `file:` link to a semver range. npm does not
  rewrite `file:` specifiers at publish time, so the previous form would have
  shipped a manifest that no consumer could install.
- The CLI build removes `dist/` before compiling, so a removed or renamed
  source file can no longer keep shipping in the package.
- The unused `inquirer` and `ws` dependencies were removed. The IPC transport
  is a plain `net` socket, and neither package was imported anywhere in the
  CLI's shipped output.

## [0.9.5] - 2025-08-07

Released: the VS Code extension and `codelapse-core` 0.9.5. No version tag was
made for either release and no per-change record was kept, so this entry is not
reconstructed from guesswork. The extension reached the VS Code Marketplace on
2025-08-07; `codelapse-core` 0.9.5 reached npm later, on 2026-02-21.
`package.json` declared 0.9.5 from `ad4a26e` (2025-08-07) until the next
version was declared.

## [codelapse-cli 1.0.1] - 2025-07-17

Released: `codelapse-cli` 1.0.1. No per-change record was kept, so this entry
lists no changes rather than inventing them. It reached npm on 2025-07-17
(1.0.0 was published 2025-07-12). The CLI in this repository is already ahead
of it, at 2.0.0.

## [0.9.4] - 2025-07-18

### Added

- The `codelapse-cli` package, a terminal client that drives the extension over
  its IPC connector.
