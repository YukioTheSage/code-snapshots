# CodeLapse

[![VS Code Marketplace](https://img.shields.io/visual-studio-marketplace/v/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)
[![Downloads](https://img.shields.io/visual-studio-marketplace/d/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)
[![Rating](https://img.shields.io/visual-studio-marketplace/r/YukioTheSage.vscode-snapshots)](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots)

CodeLapse saves your whole project as a snapshot, so you can try things and go back.
Take one before a risky change, see what changed since, and restore everything or a
single file. Use snapshots for your own checkpoints, and Git for the history you share.

![The CodeLapse panel in VS Code: a box to save a snapshot, the files that changed since, and all snapshots by time. Next to it are the changes of one snapshot.](docs/images/panel.png)

- **Safe to restore.** You see what will change first. Work that is in no snapshot is
  saved before anything is replaced, so you can undo a restore.
- **Private.** Snapshots stay in your project folder. No account, and no network unless you turn it on.
- **Small and quick.** Files that did not change are stored once, so a long history
  takes little space.
- **For people, scripts and AI agents.** The VS Code extension and the `codelapse`
  command run the same program and share the same snapshots.

## Get started in VS Code

1. Install **CodeLapse** from the [Marketplace](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots), or run
   `code --install-extension YukioTheSage.vscode-snapshots`.
2. Open a project folder and click the history icon in the Activity Bar.
3. Type what you are about to do, such as `Before the login change #auth`, and press
   Enter. Words with `#` become tags.
4. Change and save some files. The panel lists what is in no snapshot yet.
5. Rest the mouse on a snapshot and choose **Compare with Current Files** or
   **Restore Snapshot...**.

| Shortcut (`Cmd` for `Ctrl` on a Mac) | Does |
| --- | --- |
| `Ctrl+Alt+S` | Take a snapshot |
| `Ctrl+Alt+V` | Pick a snapshot to restore |
| `Ctrl+Alt+B` / `Ctrl+Alt+N` | Restore the previous or next snapshot, without a question |
| `Ctrl+Alt+Shift+F` | Search the code of all snapshots |

Snapshots have the files as they are on the disk, so save your files first. To go back
after a restore, run **CodeLapse: Undo Last Restore**. `Ctrl+Z` does not do that.

## Get started in a terminal

```sh
npm install -g codelapse-cli
cd my-project
codelapse snapshot create "Before the login change"
codelapse snapshot list
codelapse snapshot restore <id> --dry-run   # only shows what would change
codelapse snapshot restore <id>
```

VS Code is not needed. In its own terminals, `codelapse` works without installing it.
Every command answers with JSON, for scripts. The [CLI Guide](cli/README.md) has more.

## Use it with an AI agent

An agent that takes a snapshot before it starts can undo all it did, also what Git does
not have yet. Paste [the prompt from the agent guide](cli/AI_GUIDE.md#a-prompt-to-paste)
into your `AGENTS.md`, `CLAUDE.md` or the rules of your editor. The rest of
[the guide](cli/AI_GUIDE.md) is written for the agent itself.

With `codelapse agent setup claude`, CodeLapse saves every step of the agent by itself, and
`codelapse agent undo last` takes back one step and keeps all later edits. It works with
Claude Code, Codex, GitHub Copilot CLI and Grok Build, which was called Cursor.
[Save every step](cli/README.md#save-every-step-of-an-agent) has the details.

If several agents work at once, give each its own copy of the project: with **+** next to
**Copies for Agents** in the panel, or with `codelapse copy add <name>`. You see what each one
changed, and bring the work together with a click or with `codelapse copy merge <name>`.
If two changed the same lines, you get both versions and choose. It works without Git. See the guide for [VS Code](docs/USER_GUIDE.md#copies-for-several-agents) or for
[the command line](cli/README.md#several-agents-at-once).

Agents on several computers can know of each other too, if you
[link the computers](cli/README.md#agents-on-several-computers) over a server that you run yourself.

## What else it does

- **Automatic snapshots**, every so many minutes or when some files change. They are off
  until you turn them on with **CodeLapse: Automatic Snapshots...**.
- **Search** in the code of all snapshots, also code you have deleted. Ask in your own
  words or type a name. It works on your computer, without a key.
- **Git.** Commit a snapshot, or let Git take one before each `rebase`, `merge` and
  `push`. See [CodeLapse and Git](docs/GIT_COMPANION.md).
- **Worktrees** that are ready faster than with `git worktree add`: 70 instead of 451 ms
  for 10,000 files on Linux, or 11 ms with one kept ready. Windows and macOS are not
  measured yet. See [Worktrees](docs/WORKTREES.md).

## What is saved, and where

Snapshots are in `.snapshots` in your project, and Git ignores the store in it. They do
not replace a backup on another drive.

Left out are `.git`, `node_modules`, `venv`, `.venv`, files over 100 MB, and what Git
ignores. If you add a `.snapshotignore`, it is used instead of Git's ignore files.

CodeLapse keeps 1,000 snapshots, and favorites forever. As an example, the last 1,000
commits of Django take 70 MB. Large files that change often are stored whole each time:
leave them out, or set `vscode-snapshots.maxSnapshotStoreBytes`.

**Nothing leaves your computer, with two exceptions that you turn on yourself.** If you link
computers, files go to the others over your own server, [encrypted](cli/README.md#agents-on-several-computers).
With a Gemini API key, search also finds code by its meaning. The text of your code and your
questions then go to Google, which may charge for it. See
[Search by meaning](docs/USER_GUIDE.md#search-by-meaning-optional) first.

## Requirements

- **VS Code**: version 1.85.0 or higher (declared as `engines.vscode: ^1.85.0`)
- **CLI only**: Node.js 18.15.0 or higher
- Windows (x64), macOS (Intel or Apple silicon) or Linux (x64 or ARM64)
- Git, only for the Git features

## Learn more

| To use it | To work on it |
| --- | --- |
| [User Guide](docs/USER_GUIDE.md) | [Contributing](CONTRIBUTING.md) |
| [CLI Guide](cli/README.md) and [all commands](cli/HELP.md) | [Developer Guide](docs/DEVELOPER_GUIDE.md) |
| [Guide for AI agents](cli/AI_GUIDE.md) | [How the program works](native/codelapse/README.md) |
| [CodeLapse and Git](docs/GIT_COMPANION.md), [Worktrees](docs/WORKTREES.md) | [Roadmap](docs/ROADMAP.md), [Changelog](CHANGELOG.md) |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | [Security](SECURITY.md) |

Something wrong or missing? [Open an issue](https://github.com/YukioTheSage/code-snapshots/issues).

[MIT license](LICENSE). The icons in the panel are
[Codicons](https://github.com/microsoft/vscode-codicons) by Microsoft, under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
