# CodeLapse and Git

Use Git for the history you share, and CodeLapse for the steps in between.

| | Snapshot | Commit |
| --- | --- | --- |
| For | Yourself: "it works now, let me try something" | Your team: one finished change with a message |
| Has | All files that are not ignored, also those new to Git | What you staged |
| Is kept | On this computer, until it is deleted by you or by the limit | In the history, and on the server once you push |
| Going back | One step, and your work is saved first | `git restore`, `git reset`, `git revert` |

Snapshots do not change your commits, branches or staged files, unless you ask for a
commit or a branch.

On a Mac, press `Cmd` where this guide says `Ctrl`.

## A day with both

1. Start a branch, and take a snapshot with `Ctrl+Alt+S`: `Start of the widget`.
2. Work. Take a snapshot when something works, and before you try something you may
   regret: `List works, no paging yet`.
3. A try fails? Restore the last good snapshot. The failed try is saved first if it is
   in no snapshot yet, so you can still look at it.
4. When the change is done, commit it with Git as always. The snapshots stay with you,
   so the history has one clean commit.

**Debugging** goes the same way: take a snapshot before you add log lines. When you have
found the cause, restore it and write only the fix.

## A snapshot before Git changes your files

Install the hooks once in each repository:

```sh
codelapse git install-hooks
```

In VS Code, run **CodeLapse: Install Git Hooks**. Git then takes a snapshot itself before
each `rebase`, `merge` and `push`, whichever tool starts them. The snapshots have the tags
`auto` and `git`.

**Not covered:** a `pull` or `merge` that only moves the branch forward, `--no-verify`,
`stash apply`, `reset` and `checkout`. Git has no hook for these, or skips it. Take a
snapshot yourself first, with `Ctrl+Alt+S` or in a terminal:

```sh
codelapse git auto-commit pull   # only takes a snapshot; it does not pull or commit
```

Good to know:

- Hooks you have already are kept. They run first, and if one refuses, Git stops as
  before.
- If the snapshot fails, Git goes on and one line says so.
- If nothing changed since the last snapshot, no new one is made.
- If your project is a folder in a larger repository, install the hooks in that folder.
  Each such project needs it once.
- The hooks are refused if `core.hooksPath` names a folder outside the repository, as
  other repositories may use it too.
- `codelapse git uninstall-hooks`, or **CodeLapse: Remove Git Hooks**, puts everything back.

## Make a commit from a snapshot

In VS Code, right-click a snapshot and choose **Commit Snapshot to Git...**. It restores the
snapshot, after the usual question, and commits its files. If some of them are new to Git,
CodeLapse names them and offers to commit them too.

In a terminal:

```sh
codelapse git commit <id> -m "Add the widget"
```

- Only files of the snapshot are in the commit. Other changes stay as they were, also
  staged ones.
- Files that are new to Git are left out unless you add `--include-untracked`.
- `--branch <name>` makes a new branch for the commit, and `--push` pushes it.
- In a terminal it refuses if you have changes that are not committed, unless your files
  are already as in the snapshot.

Look at the commit before you push it.

## Compare a snapshot with a commit

```sh
codelapse git compare <id> "$(git rev-parse HEAD)" --files
```

It takes the hash of a commit, not a name such as `HEAD` or `main`.

## Work on two branches at once

`codelapse worktree add ../my-project-fix fix/login` makes a second folder on a branch of its
own, faster than Git does. [Worktrees](WORKTREES.md) explains it.

## What Git sees of CodeLapse

- **The snapshots:** nothing. The store in `.snapshots` has its own `.gitignore`.
- **Exports:** files in `.snapshots/exports`, which `codelapse utility export` writes, are
  not ignored. Add the folder to your `.gitignore` if you use it.
- **`.vscode/codelapse.json`:** the settings of the project. Commit it if your team should
  share them.
- **`.vscode/codelapse-connection.json`:** never commit this. It has a key to your running
  VS Code. CodeLapse adds it to `.git/info/exclude`, so Git does not offer it. That list is
  only on your computer.
