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
- [Working with an AI agent](#working-with-an-ai-agent)
- [What is in a snapshot](#what-is-in-a-snapshot)
- [Settings reference](#settings-reference)
- [Shortcuts and commands](#shortcuts-and-commands)
- [When something is wrong](#when-something-is-wrong)

On a Mac, press `Cmd` where this guide says `Ctrl`.

## First steps

1. Open a project folder.
2. Click the history icon in the Activity Bar.
3. Type what you are about to do and press Enter, or click **Save Snapshot**.
4. Change something and save it. The panel now says which files changed.
5. Rest the mouse on your snapshot and click **Compare with Current Files** to see
   what you changed, or **Restore...** to go back.

**CodeLapse: Get Started** in the Command Palette shows the same in four short
steps with buttons.

## The list of snapshots

The panel has three parts, from top to bottom: the box to save a snapshot, the
filter, and all snapshots, newest first. They are grouped by day, and by month for
older ones.

A line runs through the snapshots, with a mark for each:

| Mark | Means |
| --- | --- |
| Blue dot, or a blue ring | Your files are at this snapshot |
| Yellow star | A favorite |
| Clock | Taken automatically. These take one line, so your own stand out |
| Empty circle | Any other |

Below the name are how many files changed, a bar, and the tags. More blocks of the
bar are filled when more files changed, in the colors of Source Control: added,
modified and deleted.

Click a snapshot to open it. It shows its files with the lines that were added and
removed, and the notes, the task and the Git branch if it has them. Click a file to
see what changed, or **Open all changes** to see all of them in one editor. **Show
All Files of Snapshots** in the **...** menu of the panel also shows the files that
stayed the same.

Rest the mouse on a row for its main actions. **...** or a right-click has all of
them.

With the keyboard, the arrow keys go through the list and open and close rows,
Enter does what a click does, `F2` renames, and Delete deletes.

## Taking snapshots

Type what changed in the box at the top of the panel and press Enter. Or press
`Ctrl+Alt+S` anywhere: the same box opens above the editor.

- You can leave it empty. Words with `#` become tags: `Fix the total #cart`.
  Numbers such as `#42` stay in the text, because they are issues.
- The star makes it a favorite.
- A snapshot has the files as they are on the disk. If open files are not saved
  yet, the box says so, and a button saves them.
- To save only some files, press `Ctrl+Alt+S` and click the list button.

Below the box, the panel says how many files changed since the snapshot your files
are at. Open that line to see them, and click one to see what changed.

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
or under **CodeLapse** in the right-click menu of its tab. **CodeLapse: Undo Last
Restore** then takes back only that file.

## Finding a snapshot

Type in the filter above the list to search in names, tags, notes and tasks. With
several words, all of them must be there; `#cart` finds the tag. The buttons in it
show only favorites, or hide the automatic ones.

The last button has more: the last days, tags, and the snapshots that changed a
file. Type part of a path for that; patterns such as `src/**/*.ts` work too. The
line below says what is filtered, and **Clear** shows everything again.

**Show Snapshots That Changed This File**, under **CodeLapse** in the right-click
menu of a tab, does this for one file.

`Ctrl+Alt+V` searches in descriptions, times, tags, tasks and notes. To search in
the code itself, see [Using Semantic Search](#using-semantic-search).

## Keeping snapshots in order

Right-click a snapshot to rename it, to change its tags, notes or task, or to make
it a favorite. Press Delete to delete the selected snapshots. `Ctrl` and `Shift`
select more than one.

CodeLapse keeps 1,000 snapshots and deletes older ones above that. Those that a
timer, a rule or a Git hook made go first, then those you made. Favorites are never
deleted by a limit. Files that did not change are stored only once, so many
snapshots take little space. Large files that change often are stored whole each time: [leave them out](#file-exclusion), or set
`vscode-snapshots.maxSnapshotStoreBytes`.

A save deletes at most three snapshots. If more are above the limit, somebody has
probably changed it, or another branch has a different one in
`.vscode/codelapse.json`. Then all are kept, and CodeLapse asks what to do. In a
terminal, `codelapse store cleanup --to-limit` deletes them.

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
commits its files. Other changes stay out of the commit, also if you had staged
them. If the snapshot has files that are new to Git, CodeLapse names them and offers
to commit them too.

**CodeLapse: Install Git Hooks** makes Git take a snapshot before each `rebase`,
`merge` and `push`, whichever tool starts them. A `pull` or `merge` that only
moves the branch forward runs no hook, and neither does `--no-verify`: take a
snapshot yourself then. The [Git Companion Guide](GIT_COMPANION.md) has more.

**CodeLapse: New Worktree** makes a second folder of the project, on a branch of its
own, next to the first. **Keep Worktrees Ready** makes them in advance, so that a new
one takes no time.

**CodeLapse: Remove Worktree** shows which ones are merged, how much room they take, and
whether they have files that are nowhere else. The message afterwards has **Undo**, and
**CodeLapse: Restore Removed Worktree** brings one back for 30 days.
[Worktrees](WORKTREES.md) has more, also about a command that runs in each new one.

## Using Semantic Search

Search finds code in all snapshots at once, also code that you have deleted since.

1. Press `Ctrl+Alt+Shift+F` (or `Cmd+Alt+Shift+F` on Mac), or run **CodeLapse: Search Code in Snapshots** from the Command Palette.
2. Type a question in your own words ("find the login function that uses JWT") or a name from the code (`computeTotal`).
3. Results come while you type. The arrow keys go through them, and Enter opens one. The filter button chooses languages.

Each result shows the file, the lines, and the newest snapshot that has this code. "Not in the newest version" means that the code was changed or deleted later. The best results are first: a definition comes before its uses, and tests come after other code.

Click a line to open the file there. If your file does not have this code any more, the version from the snapshot opens. The buttons on a result open the saved version, compare it with the current file, or restore the file.

This works on your computer without an account. The first search prepares the index, which takes about a second for some thousand files. After that only new code is added. It is kept in `store/search` in the snapshot folder. You can delete that folder at any time, and the next search makes it again.

In a terminal, use `codelapse search query "<question>"`. VS Code does not have to be open.

### Search by Meaning (Optional)

Words alone do not find code that calls the same thing by another name. An AI model can help with that:

1. Get a Gemini API key from Google, and enter it with **CodeLapse: Set AI Search Key...**.
2. Run **CodeLapse: Prepare Code Search**. The model reads each piece of code once, however many snapshots have it.
3. Type your question and press Enter. Results while you type go by words only, so that not every letter is sent to Google. If Google cannot be reached, search goes by words.

What to know first:

- **The text of your code is sent to Google**, and so is each question you type after that. Check that this is allowed for the code you work on.
- Google may charge for it. What the model made of the code is kept on your computer and not sent anywhere else.
- Files that snapshots leave out are not sent. Neither are files that are there to hold secrets, by their names: `.env`, private keys and certificates, `credentials.json` and the like. A password inside other code is sent with it.
- With `vscode-snapshots.semanticSearch.autoIndex`, new code is sent after every snapshot. This is off by default, and only your own settings can turn it on, not those of a project.
- To stop, run **CodeLapse: Set AI Search Key...** again and leave the box empty. To remove what the model made, delete the `.vectors` files in `store/search`.

Earlier versions kept vectors in an index called `codelapse-snapshots` in your Pinecone account. CodeLapse does not use it any more and has forgotten the key. You can delete the index there.

## Working with an AI agent

An AI agent can change many files at once, and Git does not have them yet. With a
snapshot you can look at all it did, and take it back.

- **By yourself:** press `Ctrl+Alt+S` before you give the agent a task. Afterwards,
  **Compare with Current Files** shows everything it changed.
- **By the agent:** paste [this prompt](../cli/AI_GUIDE.md#a-prompt-to-paste) into the
  file with its instructions, such as `AGENTS.md` or `CLAUDE.md`. It then takes the
  snapshots itself.
- **Every step, by itself:** run `codelapse agent setup claude` in a terminal, or `codex`,
  `copilot` or `cursor`. Then you can
  [take back a single step](../cli/README.md#save-every-step-of-an-agent) and keep
  everything that came after it.
- **Why is this line here?** After `codelapse config set saveAgentRequests true`, CodeLapse also
  saves what you ask for. `codelapse why src/cart.js:12` then shows the request behind a line. See
  [Why a line is there](../cli/README.md#why-a-line-is-there).
- **When the tests fail:** `codelapse check npm test` runs them and, if they fail, says what
  changed since they last passed. After agent setup, the agent hears the same. See
  [When the tests fail](../cli/README.md#when-the-tests-fail).
- **Several agents at once:** give each [a copy of the project](#copies-for-several-agents).
  If each needs a Git branch of its own, use **CodeLapse: New Worktree**. If they work in the same
  folder, they hear of each other's edits after agent setup. See
  [Agents in the same folder](../cli/README.md#agents-in-the-same-folder).

### Copies for several agents

A copy is a folder next to your project with the files as they are now. An agent that works
in it does not get in the way of you or of other agents.

1. Press **+** next to **Copies for Agents** in the CodeLapse panel and name the task.
2. Choose **Open Terminal** and start the agent there, or open the copy in a new window.
3. Click the copy in the panel to see the files that were changed in it. Click a file to see
   the change. If agents [save their steps](../cli/README.md#save-every-step-of-an-agent),
   you see which agent works at the moment, and who changed which file if there were several.
   **also in ...** marks a file that was changed in another copy too.
4. Press the merge button of the copy. The message afterwards has **Undo** and **Run Tests**.
5. Remove the copy with **...** or a right click. If it has work that is not in your project,
   you are asked first. The message afterwards has **Undo**, and **CodeLapse: Restore Removed
   Copy** brings it back for 30 days.

**Run your tests after a merge.** Two changes can fit together line by line and still break
the program, for example if one agent renames a function and another one calls it by its old
name. CodeLapse cannot see that.

**Agents can know of each other while they work.** If they
[save their steps](../cli/README.md#save-every-step-of-an-agent), an agent that reads a file
hears what another one changed in it, and an edit that would clash is held once, before it is
made. [Agents that know of each other](../cli/README.md#agents-that-know-of-each-other) has
the details, and how to turn it off.

#### Conflicts

If the copy and your project changed the same or neighbouring lines, a merge changes nothing
and offers **Solve Conflicts**. That brings both versions into the copy. Your project stays as
it is until you merge again. The panel lists what is left to solve:

| What happened | How to solve it |
| --- | --- |
| Both changed the same lines | Click the file and choose for each place, or edit it and save. **Keep copy's** and **Keep project's** do it for the whole file, and keep all changes that are not in conflict |
| Both changed a picture or another file that is not text | Click it to see both, then **Keep copy's** or **Keep project's** |
| One deleted the file, the other one changed it | **Keep file** or **Delete file** |
| One renamed the file, the other one changed it | Nothing to do: the changes go into the renamed file, if at least half of its lines are still the same |
| An agent took the work of another copy, and both changed the same | The same choices, but the other version is from that copy. The panel names it |
| Both renamed the same file, each in its own way | It is not a conflict. You get both files, so delete one |

- **An agent is still working:** if a step is under way, or a file in the copy was changed in
  the last 20 seconds, you are asked before a merge. What is not merged yet can be merged later.
- **Edits that are not saved** in this window are saved first, if you agree. CodeLapse does
  not see edits that are not saved in another window.
- **Ignored files** are not merged. Every `node_modules` is brought into a new copy, unless you
  take it out of `vscode-snapshots.copies.include`. Add other files there that agents need. Think before you add files with secrets.
- **CodeLapse: Keep Copies Ready** makes copies in advance, so that a new one takes almost no
  time. Each takes as much room as your files.

All of this also works [in a terminal](../cli/README.md#several-agents-at-once).

## What is in a snapshot

All files of the project folder as they are on the disk, binary ones too. They
are kept in `.snapshots/store` in your project. Do not change that by hand.
Snapshots of older versions are moved in when the store is first used, and the old
folders stay as they are.

### File exclusion

These are left out:

- `.git`, `.snapshots`, `node_modules`, `venv` and `.venv`
- what `.snapshotignore` names. If there is no such file, what Git ignores:
  `.gitignore` files, also those above the project folder, `.git/info/exclude`,
  and your own ignore file for all repositories. The two are not combined
- files over 100 MB. `maxFileBytes` in `.vscode/codelapse.json` changes that

A snapshot remembers the rules it was made with. A restore keeps the files that
they left out, and lists them. Snapshots made before this version do not know what
their `.snapshotignore` said.

The store has a `.gitignore` of its own, so it does not get into a commit. If you
do want it in Git, leave an empty `.gitignore` in `.snapshots/store`. Exports in
`.snapshots/exports` are not ignored.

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
| `vscode-snapshots.copies.include` | Ignored files and folders that a new copy for an agent gets as well | `["node_modules"]` |
| `vscode-snapshots.git.addCommitInfo` | Save the Git branch and commit with a snapshot | `true` |
| `vscode-snapshots.git.commitFromSnapshotEnabled` | Offer to commit a snapshot | `true` |
| `vscode-snapshots.semanticSearch.enabled` | Search the code of all snapshots | `true` |
| `vscode-snapshots.semanticSearch.autoIndex` | Prepare new snapshots for search in the background | `false` |
| `vscode-snapshots.semanticSearch.embedding.model` | The Gemini model that reads the code. Only used with a key. After a change it reads all code again | `gemini-embedding-2` |
| `vscode-snapshots.semanticSearch.embedding.dimension` | How many numbers it describes a piece of code with. After a change it reads all code again | `768` |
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
