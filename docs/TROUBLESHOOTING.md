# Troubleshooting

Find what you see, and try what is next to it. First check these two:

- In VS Code, run **CodeLapse: Check Snapshots for Damage** and **CodeLapse: Show Logs**.
- In a terminal, run `codelapse diagnostics run` in your project folder.

**If you are afraid to lose work:** do not delete or change anything in `.snapshots`. Copy
the whole folder somewhere else first, then go on reading.

- [Snapshots](#snapshots)
- [Restoring](#restoring)
- [VS Code](#vs-code)
- [The command line](#the-command-line)
- [Git and worktrees](#git-and-worktrees)
- [Search](#search)
- [Report a problem](#report-a-problem)

## Snapshots

### A file is not in a snapshot

1. Save the file. Snapshots have what is on the disk.
2. See if it is ignored: `git check-ignore -v <file>` names the rule. If your project has a
   `.snapshotignore`, only that file counts, and Git's ignore files do not.
3. See if it is larger than 100 MB. `maxFileBytes` in `.vscode/codelapse.json` changes the
   limit.

`codelapse snapshot create` names files it could not save in `skipped`, and
`codelapse diagnostics run` names files that Git tracks but an ignore rule keeps out.

On Windows, links are not saved.

### Older snapshots are gone

CodeLapse keeps 1,000 snapshots. Above that, a save deletes the oldest: first automatic ones,
then those you made. Raise `vscode-snapshots.maxSnapshots`, or make the important ones a
favorite. Favorites are never deleted by a limit.

### "There are far more snapshots than the limit …"

A save deletes at most three snapshots. If more are above the limit, it keeps all of them,
because the limit may have been changed by mistake, for example on another branch. Raise the
limit, or delete the oldest with the button in the message or with
`codelapse store cleanup --to-limit`.

### Snapshots take much space

`codelapse store stats` shows how much. The usual reason is a large file that changes often,
such as a database or a video. Add it to your ignore file, or set
`vscode-snapshots.maxSnapshotStoreBytes`. Deleting snapshots by hand frees their space too.

### A snapshot is damaged

`codelapse store verify` reads every stored byte and names what is damaged. Copy `.snapshots`
to a safe place, and [report it](#report-a-problem). The other snapshots can still be used:
none depends on another.

### The snapshots of an older version are missing

They are moved in when the store is first used, and the old folders stay as they were. If one
could not be read, a warning names it. In VS Code, the warning is in the log.

## Restoring

### I restored the wrong snapshot

Run **CodeLapse: Undo Last Restore**. In a terminal, the answer of the restore names a
`backupSnapshot`; restore that one. It also has the tag `backup` in the list. If there is no
backup, everything you had was already in another snapshot.

### A restore failed or was stopped

What it had changed is put back, at once or by the next command. Files that you edited in
between are left as they are. Close programs that hold the files open, look at the message, and
try again.

### A file was not restored or not deleted

Restores leave alone what is ignored, too large or unreadable, and list it. A restore of only
some files, or of a snapshot of only some files, deletes nothing.

### An open file still shows the old text

It has unsaved edits, which CodeLapse keeps. Save it, or close it without saving to see the
restored version.

## VS Code

### The panel is empty

- Open a folder, not a single file.
- If the line below the filter says that something is filtered, click **Clear**.
- If you changed `vscode-snapshots.snapshotLocation`, the snapshots are still in the old folder.

### Every command fails and names the CodeLapse program

The package for another system is installed. Install the extension from the Marketplace, which
picks the right one, or take the `.vsix` for your system.

### A shortcut does nothing

Another extension may use it. Open the Keyboard Shortcuts of VS Code and search for `CodeLapse`.

### Automatic snapshots do not come

- They are off until you turn them on with **CodeLapse: Automatic Snapshots...**.
- Nothing is saved when nothing changed.
- To see which files a pattern matches, run `codelapse rules test "src/**/*.ts"`.
- The log says what was checked. `vscode-snapshots.verboseLogging` adds more.

### A setting has no effect

What is set in VS Code wins over `.vscode/codelapse.json`, and a workspace setting wins over
your user setting. `codelapse` in a terminal does not see the settings of VS Code, only the
file.

## The command line

### `codelapse` is not found

Run `npm install -g codelapse-cli`. If it is still not found, the folder of npm's programs is not
in your `PATH`: it is `$(npm config get prefix)/bin`, or `%APPDATA%\npm` on Windows.

### "The package codelapse-cli-… is missing"

npm was told to leave out optional packages, and the program is in one. Install again with
`npm install -g codelapse-cli --include=optional`.

### The wrong folder is used

`codelapse status` shows the folder. It is the nearest one above you with a `.git`,
`package.json`, `tsconfig.json`, `.snapshots` or `.vscode/codelapse.json`.

### "This needs VS Code"

`analyze`, `chunk`, `workspace state`, `workspace files`, and search options that judge code, such
as `--quality-min`, are answered by the extension. Open the same folder in VS Code. If it is open,
run **Developer: Reload Window**.

### "The snapshot store is busy"

Another command is still running. Wait and try again, or give it more time with
`--timeout 60000`, in milliseconds.

### The steps of an agent are not saved

- Start the agent again after `codelapse agent setup`.
- Codex runs hooks only after you trust them: type `/hooks` in it. Copilot and Grok Build run
  them only in a folder that you trust. In the terminal app of Grok Build, type `/hooks-trust`.
- The hooks have to be in the folder where you start the agent. `workspace` in the answer
  of `codelapse agent setup` shows where they are.
- Steps that change no file, or only files that snapshots leave out, are not listed.
- After a restore to a snapshot from before the setup, run the setup again.

### A script cannot read the answer

- Leave out `--silent`. It prints nothing, also with `--json`.
- An unknown command or option prints plain text on standard error and no JSON. Check the exit
  code first.

## Git and worktrees

### No snapshot before a pull, merge or rebase

Install the hooks with `codelapse git install-hooks`. Git runs no hook for a `pull` or `merge` that
only moves the branch forward, and none with `--no-verify`. Take a snapshot yourself then.

If your project is a folder in a larger repository, install them in that folder.

### "Refusing to write the snapshot over a dirty working tree"

`codelapse git commit` would touch changes that are not committed. Commit or stash them first.

### "Invalid commit hash"

`codelapse git compare` takes a hash, not a name: `"$(git rev-parse main)"`.

### A worktree cannot be removed

The message says what is only there. Commit it first, or use `--force`. For 30 days,
`codelapse worktree restore <path>` brings a removed one back. See
[Worktrees](WORKTREES.md#clean-up-safely).

### A new worktree or copy says that the setup command failed

The worktree is complete, and only your command did not work. The file in `setup.log` has what it
wrote. Solve the problem and run `codelapse setup --run` in that folder.

### Removed worktrees take room

They are kept for 30 days. `codelapse worktree list` and `codelapse copy list` show them in `removed`.
`codelapse worktree forget <path>` and `codelapse copy forget <name>` delete one now.

## Search

### Something is not found

- Try a name from the code, or other words. Without a Gemini API key, search only finds words that
  are in the code or its path.
- Remove the language filter.
- Binary files, and files that are in no snapshot, are not searched.
- If the index seems wrong, delete `store/search` in the snapshot folder. The next search makes it
  again. What an AI model made is deleted too, and it then has to read the code again.

### "Search works by words only for now"

Google did not answer, and the message says why. Results are still shown.

| Code | Do |
| --- | --- |
| 400 or 403 | The key is wrong or not allowed. Enter it again with **CodeLapse: Set AI Search Key...** |
| 404 | The model is retired. Change `vscode-snapshots.semanticSearch.embedding.model`, see [Google's list](https://ai.google.dev/gemini-api/docs/deprecations) |
| 429 | The limit of your Google account is reached. Wait, or raise it there |

### Preparing the code takes long or stops

This is only about the Gemini model. What it has read is kept. Run **CodeLapse: Prepare Code Search**
again to go on.

## Report a problem

[Open an issue](https://github.com/YukioTheSage/code-snapshots/issues) with:

- what you did, what you expected and what happened
- the version of CodeLapse, VS Code and your system
- the log from **CodeLapse: Show Logs**, or the answer of `codelapse diagnostics run`

Look through them before you post: they can have names of your folders and files. Report a security
problem [in private](../SECURITY.md) instead.
