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
or under **CodeLapse** in the right-click menu of its tab.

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

> **Experimental:** Indexing sends code text to Gemini to create embeddings. Pinecone receives vectors and metadata such as file paths and snapshot IDs. Search queries also use these services. Results may be incomplete or inaccurate, and provider usage may incur charges. Review your providers' data handling and your organization's requirements before indexing sensitive code.

CodeLapse offers experimental semantic search capabilities to find code across all your snapshots using natural language queries:

1. Press `Ctrl+Alt+Shift+F` (or `Cmd+Alt+Shift+F` on Mac), or run the "CodeLapse: Search Code in Snapshots" command from the Command Palette.
2. A search interface will open in the editor area.
3. Enter your natural language query (e.g., "find the login function that uses JWT" or "where is the database connection code").
4. Optionally, use the filters to narrow your search:
   - Date range
   - Programming languages
   - Specific snapshots
   - Relevance threshold
5. Click "Search" or press Enter.
6. Results will display with:
   - Highlighted code snippets with syntax highlighting
   - Source file path and location
   - Snapshot details (timestamp, description)
   - Relevance score
   - Actions to open the file, compare with current version, or jump to the snapshot

### API Key Management and Security for Semantic Search

The feature needs accounts with both providers. Keep the keys private and review usage and costs in each provider account.

**Required API Keys:**
Semantic search requires two API keys from external services:

- **Pinecone API Key**: Used for vector database storage and retrieval
  - Service: Pinecone (vector database provider)
  - Purpose: Stores code embeddings for search functionality
  - Data exposure: Vectors and metadata, including file paths and snapshot IDs, are stored in Pinecone's cloud service

- **Gemini API Key**: Used for semantic code analysis and embeddings
  - Service: Google Gemini AI
  - Purpose: Generates semantic embeddings from your code
  - Data exposure: Code content is processed by Google's AI service

**🛡️ Security Best Practices:**

1. **API Key Security:**
   - Use dedicated API keys with minimal permissions
   - Regularly rotate API keys
   - Monitor API usage and costs
   - Never share API keys or commit them to version control

2. **Data Privacy:**
   - Only use with non-proprietary, non-sensitive code
   - Review API provider terms of service and privacy policies
   - Understand data retention policies of external services
   - Consider geographic data residency requirements

3. **Access Control:**
   - Limit API key permissions to minimum required functionality
   - Use separate API keys for different projects/environments
   - Implement API usage monitoring and alerts

4. **Compliance Considerations:**
   - Verify compliance with organizational security policies
   - Check data protection regulations (GDPR, CCPA, etc.)
   - Obtain necessary approvals before using with work-related code
   - Document API usage for audit purposes

**Managing API Keys:**

Run "CodeLapse: Set AI Search Key..." from the Command Palette for the Gemini
key. The first indexing asks for the keys that are still missing. Keys are kept
in VS Code's SecretStorage.

**Security Features:**
- API keys are encrypted using VS Code's built-in SecretStorage
- Keys are never displayed in plain text in the UI
- Keys are not logged or stored in configuration files
- Secure transmission to external services via HTTPS

**Setup Instructions with Security Considerations:**

1. **Obtain API Keys Securely:**
   - Create dedicated accounts for CodeLapse usage
   - Use strong, unique passwords for API provider accounts
   - Enable two-factor authentication where available
   - Generate API keys with minimal required permissions

2. **Configure Keys Safely:**
   - Use the command above (never put keys in settings files)
   - Verify the key is masked after entry
   - Test with non-sensitive code first
   - Monitor initial API usage for unexpected behavior

3. **Indexing Process:**
   - Before using semantic search, run "CodeLapse: Prepare Code Search". It attempts to index every snapshot in the workspace.
   - Check the reported result and CodeLapse output for failures. Review the workspace before starting; the command does not provide a snapshot selection step.

**🚫 How to Disable Semantic Search:**

If you decide the security risks are too high, you can disable semantic search:

1. Open VS Code Settings (`Ctrl+,`) and search for "semantic search".
2. Set both `vscode-snapshots.semanticSearch.enabled` and `vscode-snapshots.semanticSearch.autoIndex` to `false`. The latter stops automatic indexing after new snapshots.
3. Delete the API keys at the providers if you no longer need them. Disabling the feature does not delete vectors already stored in Pinecone; manage those in your Pinecone account.

**Emergency Procedures:**

If you suspect API key compromise:
1. Immediately disable semantic search in CodeLapse settings
2. Revoke the compromised API keys in the respective service dashboards
3. Generate new API keys with different permissions
4. Review API usage logs for unauthorized activity
5. Update any other applications using the same keys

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
| `vscode-snapshots.semanticSearch.enabled` | Allow semantic search | `true` |
| `vscode-snapshots.semanticSearch.autoIndex` | Prepare new snapshots for it in the background | `false` |
| `vscode-snapshots.semanticSearch.chunkSize` | Most lines in a piece of code | `200` |
| `vscode-snapshots.semanticSearch.chunkOverlap` | Lines that two pieces share | `50` |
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
