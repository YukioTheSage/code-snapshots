# CodeLapse user guide

CodeLapse saves your whole project as a snapshot, so you can compare with it or
go back to it at any time. It sits next to Git: snapshots are your own private
checkpoints, and commits are the history you share.

- [First steps](#first-steps)
- [The list of snapshots](#the-list-of-snapshots)
- [Taking snapshots](#taking-snapshots)
- [Comparing](#comparing)
- [Restoring](#restoring)
- [Finding a snapshot](#finding-a-snapshot)
- [Keeping snapshots in order](#keeping-snapshots-in-order)
- [Automatic snapshots](#automatic-snapshots)
- [In the editor and the status bar](#in-the-editor-and-the-status-bar)
- [Working with Git](#working-with-git)
- [Using Semantic Search](#using-semantic-search)
- [What is in a snapshot](#what-is-in-a-snapshot)
- [Settings reference](#settings-reference)
- [Shortcuts and commands](#shortcuts-and-commands)
- [When something is wrong](#when-something-is-wrong)

On a Mac, press `Cmd` where this guide says `Ctrl`.

## First steps

1. Open a project folder.
2. Press `Ctrl+Alt+S`, type what you are about to do, and press Enter.
3. Change something and save it.
4. Click the history icon in the Activity Bar. Your snapshot is in the list.
   Rest the mouse on it and click **Compare with Current Files** to see what you
   changed, or **Restore Snapshot** to go back.

**CodeLapse: Get Started** in the Command Palette shows the same in four short
steps with buttons.

## The list of snapshots

All snapshots are in one list, newest first, grouped by day, and by month for
older ones. The icon says what kind it is:

| Icon | Means |
| --- | --- |
| Blue dot | Your files are at this snapshot |
| Yellow star | A favorite |
| Clock | Taken automatically |
| Empty circle | Any other |
| Warning sign | Some of its files are damaged. The hover text names them |

Next to the name are the time and the tags. Rest the mouse on a row for the rest:
what changed, the Git branch and commit, the task and the notes.

Open a snapshot to see the files that changed in it, marked **A** (added), **M**
(modified) or **D** (deleted). Click a file to see what changed. **Show All Files
of Snapshots** in the **...** menu of the list also shows the files that stayed
the same.

Rest the mouse on a row for its two main actions, or right-click it for all of
them.

## Taking snapshots

Press `Ctrl+Alt+S`, or click **+** above the list. One box opens:

- Type what changed, or leave it empty. Words with `#` become tags: `Fix the
  total #cart`. Numbers such as `#42` stay in the text, because they are issues.
- The star button makes it a favorite.
- The list button lets you choose files, if you do not want to save all.
- If open files are not saved yet, the box says so, and a button saves them. A
  snapshot has the files as they are on the disk.

Press Enter to save, or Escape to stop.

To save without the box, give a shortcut the text in `keybindings.json`:

```json
{
  "key": "ctrl+alt+q",
  "command": "vscode-snapshots.takeSnapshot",
  "args": { "description": "Quick checkpoint", "tags": ["wip"] }
}
```

## Comparing

- **A snapshot with your files of now:** **Compare with Current Files** on the
  snapshot opens all differences in one editor.
- **What a snapshot changed:** **Show Changes in Snapshot** in its right-click
  menu, or click one of its files.
- **The file you have open:** right-click its tab, or the file in the Explorer,
  and choose **CodeLapse**, then **Compare File with Snapshot...**.

## Restoring

Choose **Restore Snapshot...** on a snapshot, or press `Ctrl+Alt+V` and pick one.
CodeLapse lists the files it will change, and **Review Changes** opens them before
you decide.

- **You can always undo it.** If your files are in no snapshot yet, CodeLapse
  takes one before it changes anything. Click **Undo** in the message afterwards,
  or run **CodeLapse: Undo Last Restore** later. Undoing twice brings the restored
  files back.
- **Unsaved edits are safe.** If a restore would change a file with unsaved
  edits, CodeLapse asks, and saves them first, so they are in the snapshot you can
  go back to. It asks this even if you turned the other question off.
- **`Ctrl+Z` is not the undo of a restore.** It only changes the text of one open
  file.

`Ctrl+Alt+B` goes to the previous snapshot and `Ctrl+Alt+N` to the next one,
without a question. These too save your work in a snapshot first, and can be
undone.

**One file:** choose **Restore File...** on the file in the list,
or under **CodeLapse** in the right-click menu of its tab.

## Finding a snapshot

Click the filter icon above the list and tick what you want to see: favorites,
made by you or automatic, the last days, tags. Type part of a path to see only
the snapshots that changed those files; patterns such as `src/**/*.ts` work too.
The line above the list says what is filtered. The same icon clears the filter
again.

**Show Snapshots That Changed This File**, under **CodeLapse** in the right-click
menu of a tab, does this for one file.

`Ctrl+Alt+V` searches in descriptions, times, tags, tasks and notes. To search in
the code itself, see [Using Semantic Search](#using-semantic-search).

## Keeping snapshots in order

Right-click a snapshot to rename it, to change its tags, notes or task, or to make
it a favorite. Press Delete to delete the selected snapshots. `Ctrl` and `Shift`
select more than one.

CodeLapse keeps 1,000 snapshots and deletes the oldest ones above that. Favorites
are never deleted by a limit. Files that did not change are stored only once, so
many snapshots take little space. Large files that change often are stored whole
each time: [leave them out](#file-exclusion), or set
`vscode-snapshots.maxSnapshotStoreBytes`.

## Automatic snapshots

**Automatic Snapshots...** in the **...** menu of the list has two kinds:

- **All files, every so many minutes.**
- **Some files, when they change.** You give a pattern, such as `src/**/*.ts`, and
  how many minutes to leave between two snapshots. It is checked when you save and
  once a minute. The snapshot has only the files that match.

Nothing is saved when nothing changed. Patterns:

| Pattern | Files |
| --- | --- |
| `src/**/*.ts` | TypeScript files in `src` and the folders in it |
| `*.{json,yaml}` | JSON and YAML files in the project folder itself |
| `docs/**` | Everything in `docs` |

## In the editor and the status bar

Thin bars next to the line numbers show what changed since the snapshot your files
are at: green for new lines, blue for changed ones, and a red mark where lines are
gone. `vscode-snapshots.editor.showChanges` turns them off.

The status bar says how long ago the last snapshot was. When you have worked for
a while without one, it says so in words. Rest the mouse on it to see where your
files are and for links to the main actions, and click it to open the list.

## Working with Git

**Commit Snapshot to Git...** restores a snapshot, after the usual questions, and
commits all changes of files that Git knows. New files are not in the commit: add
them yourself.

**CodeLapse: Install Git Hooks** makes Git take a snapshot before each `rebase`,
`merge` and `push`, whichever tool starts them. A `pull` or `merge` that only
moves the branch forward runs no hook, and neither does `--no-verify`: take a
snapshot yourself then. The [Git Companion Guide](GIT_COMPANION.md) has more.

## Using Semantic Search

Search finds code in all snapshots at once, also code that you have deleted since.

1. Press `Ctrl+Alt+Shift+F` (or `Cmd+Alt+Shift+F` on Mac), or run **CodeLapse: Search Code in Snapshots** from the Command Palette.
2. Type a question in your own words ("find the login function that uses JWT") or a name from the code (`computeTotal`).
3. Under "Search Options" you can choose languages, how many results to show, and the lowest match.

Each result shows the file, the lines, and the newest snapshot that has this code. "Not in the newest version" means that the code was changed or deleted later. The percentage says how much of your question is in the code. The order also depends on other things: a definition comes before its uses, and tests come after other code.

This works on your computer without an account. The first search prepares the index, which takes about a second for some thousand files. After that only new code is added. It is kept in `store/search` in the snapshot folder. You can delete that folder at any time, and the next search makes it again.

In a terminal, use `codelapse search query "<question>"`. VS Code does not have to be open.

### Search by Meaning (Optional)

Words alone do not find code that calls the same thing by another name. An AI model can help with that:

1. Get a Gemini API key from Google, and enter it with **CodeLapse: Set AI Search Key...**.
2. Run **CodeLapse: Prepare Code Search**. The model reads each piece of code once, however many snapshots have it.
3. Search as before. If Google cannot be reached, search goes by words.

What to know first:

- **The text of your code is sent to Google**, and so is each question you type after that. Check that this is allowed for the code you work on.
- Google may charge for it. What the model made of the code is kept on your computer and not sent anywhere else.
- Files that snapshots leave out are not sent.
- With `vscode-snapshots.semanticSearch.autoIndex`, new code is sent after every snapshot. This is off by default.
- To stop, run **CodeLapse: Set AI Search Key...** again and leave the box empty. To remove what the model made, delete the `.vectors` files in `store/search`.

Earlier versions kept vectors in an index called `codelapse-snapshots` in your Pinecone account. CodeLapse does not use it any more and has forgotten the key. You can delete the index there.

## What is in a snapshot

All files of the project folder as they are on the disk, binary ones too. They
are kept in `.snapshots/store` in your project. Do not change that by hand.
Snapshots of older versions are moved in when the store is first used, and the old
folders stay as they are.

### File exclusion

These are left out:

- `.git`, `.snapshots`, `node_modules`, `venv` and `.venv`
- what `.snapshotignore` names, or `.gitignore` if there is no `.snapshotignore`.
  The two are not combined
- files over 100 MB. `maxFileBytes` in `.vscode/codelapse.json` changes that

## Settings reference

**Open Settings** in the **...** menu of the list shows them all.

| Setting | What it does | Default |
| --- | --- | --- |
| `vscode-snapshots.maxSnapshots` | How many snapshots to keep. Favorites always stay | `1000` |
| `vscode-snapshots.maxSnapshotStoreBytes` | How many bytes they may take together. `0` is no limit | `0` |
| `vscode-snapshots.snapshotLocation` | Their folder, seen from the project | `.snapshots` |
| `vscode-snapshots.showOnlyChangedFiles` | List only the files that changed in a snapshot | `true` |
| `vscode-snapshots.editor.showChanges` | Mark changed lines in the editor | `true` |
| `vscode-snapshots.ux.confirmRestoreOperations` | Ask before a restore. Unsaved edits are always asked about | `true` |
| `vscode-snapshots.autoSnapshotInterval` | Minutes between automatic snapshots of all files. `0` is off | `0` |
| `vscode-snapshots.autoSnapshot.rules` | Automatic snapshots of some files | `[]` |
| `vscode-snapshots.git.addCommitInfo` | Save the Git branch and commit with a snapshot | `true` |
| `vscode-snapshots.git.commitFromSnapshotEnabled` | Offer to commit a snapshot | `true` |
| `vscode-snapshots.semanticSearch.enabled` | Search the code of all snapshots | `true` |
| `vscode-snapshots.semanticSearch.autoIndex` | Prepare new snapshots for search in the background | `false` |
| `vscode-snapshots.semanticSearch.chunkSize` | Most lines in a chunk, for the chunk commands | `200` |
| `vscode-snapshots.semanticSearch.chunkOverlap` | Lines that two chunks share | `50` |
| `vscode-snapshots.loggingEnabled` | Write a log | `true` |
| `vscode-snapshots.verboseLogging` | Write more into it | `false` |

A rule in `settings.json` looks like this:

```json
{
  "vscode-snapshots.autoSnapshot.rules": [
    { "pattern": "src/**/*.{ts,tsx}", "intervalMinutes": 15 }
  ]
}
```

## Shortcuts and commands

| Shortcut | Command |
| --- | --- |
| `Ctrl+Alt+S` | Take Snapshot |
| `Ctrl+Alt+V` | Restore Snapshot |
| `Ctrl+Alt+B` | Go to Previous Snapshot |
| `Ctrl+Alt+N` | Go to Next Snapshot |
| `Ctrl+Alt+Shift+F` | Search Code in Snapshots |
| `Delete`, in the list | Delete Snapshot |

Type `CodeLapse` in the Command Palette for all commands. The ones about a
snapshot let you pick it.

`codelapse` does the same from a terminal or a script. It works at once in the
terminals of VS Code. For other terminals, run `npm install -g codelapse-cli`, and
see the [CLI Guide](../cli/README.md).

## When something is wrong

| Problem | Try |
| --- | --- |
| The list is empty | Open a folder, not a single file. If the list says so, clear the filter |
| A file is missing in a snapshot | Save it before. See [what is left out](#file-exclusion) |
| Snapshots take much space | Leave out large files that change often, such as databases and videos |
| An automatic snapshot does not come | Nothing changed, or the pattern does not match. The log says what was checked |
| You want to know if all snapshots are intact | Run **CodeLapse: Check Snapshots for Damage** |

**CodeLapse: Show Logs** opens the log. The [Troubleshooting Guide](TROUBLESHOOTING.md)
goes further. If you [report a problem](https://github.com/YukioTheSage/code-snapshots/issues),
add the log, the steps, and the versions of VS Code and your system.
