# CodeLapse

CodeLapse saves local snapshots of your project so you can compare work, recover a file, or return to an earlier state. It fits between ordinary saves and Git commits: use snapshots for personal checkpoints and Git for versioned, shareable history.

CodeLapse has a VS Code extension and a command-line tool. Both run the same small program, so they save and restore in the same way. Basic snapshots work without an account or network connection. So does search. An AI model from Google can improve search, but only if you add a key for it.

[![VS Code Marketplace](https://img.shields.io/visual-studio-marketplace/v/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)
[![Downloads](https://img.shields.io/visual-studio-marketplace/d/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)
[![Rating](https://img.shields.io/visual-studio-marketplace/r/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)

## Choose how to use it

| Interface             | Best for                                                                                      | What you need                                                                              |
| --------------------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| **VS Code extension** | Creating and browsing snapshots in the editor, comparing files, and restoring with a preview | VS Code 1.85.0 or later and an open workspace folder                                       |
| **CLI**               | Snapshots in a terminal, scripts, or CI                                                       | Node.js 18.15.0 or later to install it with npm, and a project folder; VS Code is optional  |

The extension and CLI can work with the same snapshot store. Some CLI features, such as analysis and chunking, need the running extension. See the [CLI mode table](cli/API.md#mode-availability) before using those commands in automation.

## Requirements

- **VS Code**: version 1.85.0 or higher (declared as `engines.vscode: ^1.85.0`)
- **CLI only**: Node.js 18.15.0 or higher
- An open workspace folder. Snapshots, restores and the snapshot store are all
  workspace-relative, so a window without a folder open has nowhere to put them.
- Git is optional. CodeLapse keeps its own snapshot store; the Git features only
  read commit metadata and write commits when you ask for one.

## Get started in VS Code

1. Install **CodeLapse** from the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots), or run:

   ```sh
   code --install-extension YukioTheSage.vscode-snapshots
   ```

2. Open a project folder in VS Code and **save the files** you want to capture. Snapshots read files from disk, so unsaved editor text is not included.
3. Open **CodeLapse** in the Activity Bar, type what you are about to do, such as `Before refactoring login`, and press Enter. Words with `#` become tags. `Ctrl+Alt+S` (`Cmd+Alt+S` on macOS) does the same from anywhere.
4. Edit and save a file. The panel shows which files are in no snapshot yet.
5. Click a snapshot to see its files, and click a file to see what changed in it. **Compare with Current Files** and **Restore...** are on the row; the other actions are in its right-click menu.

**CodeLapse: Get Started** in the Command Palette walks through this with buttons, and the [User Guide](docs/USER_GUIDE.md) has the rest.

### Restore safely

A restore changes files in your workspace. CodeLapse first shows which ones, and **Review Changes** opens the differences. If your files are in no snapshot yet, it takes one before it changes anything, so you can always go back: click **Undo** afterwards, or run **CodeLapse: Undo Last Restore** later. If open files with unsaved edits would change, it asks and saves them first.

`Ctrl+Alt+B` / `Ctrl+Alt+N` (`Cmd+Alt+B` / `Cmd+Alt+N` on macOS) go to the previous or next snapshot **by restoring it**, without a question. They also save your work in a snapshot first.

`Ctrl+Z` does not undo a restore: it only changes the text of one open file. Snapshots live in the workspace and are not a substitute for an external backup.

## Get started with the CLI

Install the CLI and run it from a project folder, such as one containing `.git` or `package.json`:

```sh
npm install -g codelapse-cli
codelapse status --json
codelapse snapshot create "Before refactoring login" --json
codelapse snapshot list --json
```

In the terminals of VS Code, `codelapse` works without installing it: the extension brings the program with it.

Use an actual ID from `snapshot list` for commands that take a snapshot ID:

```sh
codelapse snapshot show YOUR_SNAPSHOT_ID --json
codelapse snapshot create "Before restoring" --json
codelapse snapshot restore YOUR_SNAPSHOT_ID --json
```

Confirm the checkpoint command succeeded and record its returned ID so you can return to it if needed. Restore changes workspace files, so review the target snapshot first. For commands, output shapes, and mode requirements, see the [CLI Guide](cli/README.md), [CLI API Reference](cli/API.md), and [AI Agent Guide](cli/AI_GUIDE.md).

## Everyday workflows

### Automatic snapshots

They are **off by default**. Run **CodeLapse: Automatic Snapshots...** to take one of all files every so many minutes, or of some files when they change. In the list they have a clock.

CodeLapse keeps up to 1,000 snapshots by default, and deletes older ones above that: first those made automatically, then those you made. The `maxSnapshots` setting changes the limit. Snapshots marked as a favorite are never deleted by a limit. If you lower the limit by a lot, the next save keeps the older snapshots and asks first.

Files that did not change are stored once, so a long history of source code stays small: the last 1,000 commits of Django, saved as 1,000 snapshots, take about 70 MB. Large files that change often are stored whole each time. If your project has some, ignore them or set a size limit with `maxSnapshotStoreBytes`.

### Find and compare work

Type above the list to filter by name, tag, note or task. The buttons next to it show only favorites, hide automatic snapshots, or filter by day, tag or changed file. **Compare with Current Files** opens all differences in one editor without restoring. Right-click the tab of a file and choose **CodeLapse** to compare or restore only that file.

### Work alongside Git

Take a snapshot before a risky refactor or Git operation, then make normal Git commits for history you want to share. Install the Git hooks (`codelapse git install-hooks`, or **CodeLapse: Install Git Hooks**) and Git itself takes a snapshot before `rebase`, `merge` and `push`, whichever tool starts them. Two gaps remain: a fast-forward `pull` or `merge` creates no merge commit, so nothing fires for it, and `--no-verify` bypasses hooks. Without the hooks, take the snapshot yourself; `codelapse git auto-commit <operation>` records a checkpoint and does not run the Git operation.

The extension's **Commit Snapshot to Git** command restores the chosen snapshot and commits its files. Other changes stay out, staged or not. Files Git has never tracked are left out too, until you say otherwise: the extension offers to commit them, and the CLI has `-u, --include-untracked`. Review the result before pushing. See the [Git Companion Guide](docs/GIT_COMPANION.md) for the full workflow.

## Search in snapshots

Ask for code in your own words, such as “where are old sessions removed”, or type a name such as `computeTotal`. CodeLapse looks through all snapshots at once, so it also finds code you deleted.

- In VS Code, run **CodeLapse: Search Code in Snapshots** or press `Ctrl+Alt+Shift+F` (`Cmd+Alt+Shift+F` on macOS).
- In a terminal, run `codelapse search query "where are old sessions removed"`. VS Code does not have to be open.

This works on your computer, without an account or a key. Code that many snapshots share is looked at once and shown in its newest version. The index is made when you first search, and kept in the snapshot store.

**Optional: search by meaning.** With a Gemini API key, search also finds code that uses other words than your question. Enter the key with **CodeLapse: Set AI Search Key...**. Then run **CodeLapse: Prepare Code Search**. This **sends the text of your code to Google**, and later the questions you type, which may cost money. Each piece of code is sent once. The result is kept on your computer. Without that command, or `semanticSearch.autoIndex`, nothing is sent.

See the [User Guide](docs/USER_GUIDE.md#using-semantic-search) for more.

## Storage, exclusions, and privacy

- Snapshots are stored in `.snapshots/` inside the workspace by default. You can change the location with `vscode-snapshots.snapshotLocation`.
- Snapshot contents come from saved files, binary ones included. Files over 100 MB are left out and reported; `maxFileBytes` in `.vscode/codelapse.json` changes that limit.
- Default exclusions include the snapshot store, `.git`, `node_modules`, and Python virtual environments. If a `.snapshotignore` file exists, its patterns take the place of `.gitignore` patterns for snapshots; otherwise CodeLapse leaves out what Git ignores: `.gitignore` files, also those above the project folder, `.git/info/exclude`, and your own ignore file for all repositories.
- Snapshots and search are local. Only with a Gemini API key, code and questions are sent to Google. The key is held in VS Code SecretStorage.
- When the extension starts, it writes `.vscode/codelapse-connection.json` for CLI communication. That file contains a session token. Keep it out of version control and treat a committed copy as a leaked credential.

## Common settings

Set these in VS Code Settings. **CodeLapse: Open Settings** goes there:

| Setting                                     | Default      | Purpose                                                    |
| ------------------------------------------- | ------------ | ---------------------------------------------------------- |
| `vscode-snapshots.snapshotLocation`         | `.snapshots` | Workspace snapshot directory                               |
| `vscode-snapshots.maxSnapshots`             | `1000`       | Maximum snapshot count; favorites are always kept          |
| `vscode-snapshots.maxSnapshotStoreBytes`    | `0`          | Maximum store size in bytes; `0` disables the size limit   |
| `vscode-snapshots.autoSnapshotInterval`     | `0`          | Minutes between automatic snapshots; `0` disables them     |
| `vscode-snapshots.showOnlyChangedFiles`     | `true`       | Show changed files rather than all files in snapshot views |
| `vscode-snapshots.semanticSearch.enabled`   | `true`       | Make search available in the extension                     |
| `vscode-snapshots.semanticSearch.autoIndex` | `false`      | Prepare new snapshots for search in the background         |

The [User Guide](docs/USER_GUIDE.md#settings-reference) covers the remaining settings and the [CLI Guide](cli/README.md#settings) explains CLI configuration.

## Troubleshooting

- **No snapshots appear:** Check that a workspace folder is open, clear the filter, and inspect your ignore patterns.
- **A file is missing from a snapshot:** Save it, check `.snapshotignore` or `.gitignore`, and confirm that it is not over the size limit.
- **A restore did not produce the expected workspace:** Read any skipped-file or unsaved-editor warning. Compare the snapshot with the workspace and locate the protective snapshot if you need the prior saved state.
- **A CLI command needs the extension:** Open the project in VS Code and check the [mode table](cli/API.md#mode-availability).

Run **CodeLapse: Check Snapshots for Damage** and **CodeLapse: Show Logs** for more detail. See the [Troubleshooting Guide](docs/TROUBLESHOOTING.md) or [report an issue](https://github.com/YukioTheSage/code-snapshots/issues).

## More documentation

| For users                                    | For contributors                           |
| -------------------------------------------- | ------------------------------------------ |
| [User Guide](docs/USER_GUIDE.md)             | [Contributing](CONTRIBUTING.md)            |
| [CLI Guide](cli/README.md)                   | [Developer Guide](docs/DEVELOPER_GUIDE.md) |
| [Git Companion Guide](docs/GIT_COMPANION.md) | [Releasing](docs/RELEASING.md)             |
| [Troubleshooting](docs/TROUBLESHOOTING.md)   | [Changelog](CHANGELOG.md)                  |
| [Security Policy](SECURITY.md)               | [Roadmap](docs/ROADMAP.md)                 |

The icons in the panel are [Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

CodeLapse supports Windows, macOS, and Linux. The extension requires VS Code 1.85.0 or later. The CLI requires Node.js 18.15.0 or later.
