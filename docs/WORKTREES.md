# Worktrees

A worktree is a second folder of the same Git repository, on a branch of its own.
Several people, or several AI agents, can work on one project that way without
changing each other's files. `codelapse worktree` makes them faster than
`git worktree add`, can bring `node_modules` along, and is careful when it removes
one. Git registers them, so they are ordinary worktrees for every other tool.

It needs Git 2.36 or newer. If you do not need a branch for each agent, or the project does
not use Git, [`codelapse copy`](../cli/README.md#several-agents-at-once) also brings the
changes together again.

```sh
codelapse worktree prepare --include node_modules   # once: keep one ready
codelapse worktree add ../app-login feature/login   # takes the one that is ready
codelapse worktree list --details                   # size, ignored files, and what is merged
codelapse worktree remove ../app-login
codelapse worktree restore ../app-login             # undo that
codelapse worktree prepare --count 0                # stop keeping one ready
```

In VS Code, the commands are **CodeLapse: New Worktree**, **Open Worktree**,
**Remove Worktree**, **Restore Removed Worktree** and **Keep Worktrees Ready**.

- Without a branch, `add` uses the name of the folder. A branch that does not exist
  is made, from the last commit or from `--from <commit>`.
- Edits that are not committed stay where they are.
- `--include` takes paths from the folder you are in, also in a project that is only a
  part of the repository.
- After `add`, the next spare is made in the background. For several agents at once,
  keep several ready: `prepare --count 4`. Each needs as much room as your files.
- Ignored files can also be named in `.worktreeinclude`, which has the format of
  `.gitignore`. Only files that Git ignores are copied. Think before you add secrets
  such as `.env`.

- Your project can have a command that runs in each new worktree, such as `npm ci`. See
  [Ports and a command for each new one](#ports-and-a-command-for-each-new-one).

## Clean up safely

`codelapse worktree list --details` says for each worktree:

| Field         | Says                                                                  |
| ------------- | --------------------------------------------------------------------- |
| `merged`      | Whether its work is in the main branch, also after a squash or rebase |
| `mergedBy`    | How it got there: `merge`, `rebase` or `squash`                       |
| `uncommitted` | How many files have changes that are not committed                    |
| `size`        | How many bytes its files take                                         |
| `ignored`     | Files that Git ignores: how many, and which of them are nowhere else  |

A branch without commits of its own counts as merged. `merged` is `null` if there is no main
branch to look in.

If something in a worktree is nowhere else, `codelapse worktree remove` moves the worktree
aside and keeps it for 30 days. So an edited `.env`, a local database or notes that Git
ignores are not lost. `kept` in the answer names them. If its branch has everything, there
is nothing to keep, and `worktree add` makes it again.

```sh
codelapse worktree restore                   # bring back the one that was removed last
codelapse worktree restore ../app-login      # or this one
codelapse worktree restore ../app-login --path ../elsewhere
codelapse worktree forget ../app-login       # delete it for good now
```

- It comes back with its branch or commit, its staged and unstaged changes, new and ignored
  files. Its commits stay too, also if they are in no branch.
- To save room, what can surely be made again is not kept: files that are as in the commit,
  packages in `node_modules` and Python environments as they were installed, and folders
  that a tool marks as a cache. After a restore, `missing` names them. Install them again.
- Everything else is kept. If you edited a file inside `node_modules`, that file comes back and
  the rest of the folder is in `missing`. Copy the file before you install, as `npm ci` deletes
  the folder first.
- After 30 days the next `worktree` command deletes it. `list` shows what is kept, and until
  when, in `removed`.
- `--no-backup` deletes the worktree at once. That cannot be undone.
- What is kept takes room. `git worktree remove` keeps nothing.

## Ports and a command for each new one

Each worktree and each copy gets a port of its own, so that two servers do not get in each
other's way. It is `port` in the answers of `add` and `list`. The nine numbers after it are free for it
too. The same folder gets the same port again if nothing else has it.

Give the project a command, and it runs in each new worktree and copy:

```sh
codelapse setup "npm ci"            # run this from now on
codelapse setup                     # show it
codelapse setup --run               # run it again, in the worktree you are in
codelapse setup --off               # stop
codelapse worktree add ../quick --no-setup
```

- It runs in the new folder. `PORT` and `CODELAPSE_PORT` have its port, and
  `CODELAPSE_PROJECT` the main folder. For a tool that reads a file, on Linux and macOS:
  `codelapse setup 'npm ci && echo PORT=$PORT >> .env.local'`.
- The command is kept in your home folder, in `.codelapse/setup.json`, for this project only.
  It is **never read from the files of the project**. So a repository that you clone cannot
  run anything this way.
- `add` waits for it, and answers with `setup`. If it fails, the worktree stays, and
  `warnings` says why. All that it wrote is in the file that `setup.log` names.
- It has 15 minutes and gets no input. For a server that goes on running, end the command with `&`.
- The program only gives out numbers. Your server has to use them, and databases and global
  caches are still shared.

## How fast

10,000 files, medians in milliseconds on Linux with 4 cores and files in memory:

|                                               | ext4 | Btrfs | XFS |
| --------------------------------------------- | ---: | ----: | --: |
| `git worktree add`                            |  451 |   783 | 643 |
| Git with 4 `checkout.workers`                 |  196 |   636 | 315 |
| `codelapse worktree add`, nothing ready       |   70 |   245 | 159 |
| `codelapse worktree add`, one ready           |   11 |    13 |  12 |
| The same, with 10,000 files in `node_modules` |   22 |       |     |

With 50,000 files on ext4 (one round): Git 2,162, Git with 4 workers 958, copied 321,
and still 12 with one ready.

The first `git status` in the new folder takes about 70 instead of 120 to 220 ms.

These are 5 rounds (XFS 3) of `native/codelapse/bench/worktree.mjs`. `git` on that computer was
started through a script, which adds a few milliseconds each time.

**Not measured: Windows and macOS.** An earlier prototype, which copied files, lost
to Git with several workers on NTFS with a virus scanner. So on Windows Git writes
the files, with one worker per core, and the gain is expected from the spare alone.

## How it works

**A spare** is a folder with all files, and the list Git keeps of them
(`.git/index`), in `.git/codelapse`. To use one, Git registers an empty worktree, and
the folder is renamed to take its place. A rename takes as long for ten files as for a
million. If the branch has another commit, Git then writes only the files that
differ. Included folders are compared with the originals first, by the size, times
and number of every file, and copied again if anything was installed since.

**Without a spare**, files are copied from the worktree you are in, on several
threads. That is faster than Git, which unpacks each one. Btrfs, XFS and APFS let both
copies share their room until one changes. Only files that Git's list proves to be
unchanged are copied; Git writes the others. Copies keep their time of change, so
build tools do not start over, and Git does not have to read them again.

## What can go wrong with worktrees

What we found in Git's documentation and in the bug reports of similar tools, and
what is done about it.

| Danger                                                                                                                                                                      | What CodeLapse does                                                                                                                                                                                                 |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Removing one deletes files outside it.** On Windows, `git worktree remove` is reported to follow junctions, such as a linked `node_modules`, and empty the original ([1]) | Deletes links, never what they lead to                                                                                                                                                                              |
| **Removing one loses work.** Other tools missed new files, or commits that are in no branch ([2])                                                                           | Refuses for changed and new files, also those Git was told not to look at, commits in no branch, submodules, snapshots, a lock, or another worktree inside. `--force` is needed, and does not override the last two |
| **Removing one loses ignored files**, such as an edited `.env`, without a word                                                                                              | Keeps them for 30 days, and names them                                                                                                                                                                              |
| **Removing one stops a rebase, merge or bisect** halfway, and its steps are lost                                                                                            | Refuses. With `--force` they are kept, and come back with `restore`                                                                                                                                                 |
| **A repository inside an ignored folder** goes with it, with commits that are nowhere else                                                                                  | Keeps it as a whole                                                                                                                                                                                                 |
| **A stop in the middle of removing or restoring one**                                                                                                                       | The next command goes on from there. Tests stop it at every moment                                                                                                                                                  |
| **Something else is in the folder by now**, because the worktree was moved by hand                                                                                          | Never deletes it, not even with `--force`                                                                                                                                                                           |
| **A pool gives away a worktree in use** ([3])                                                                                                                               | A spare is used once. A worktree never goes back                                                                                                                                                                    |
| **Several at once fail** on `config.lock` or a half-written `commondir`, and leave branches behind ([4])                                                                    | One is registered at a time. If another program is in the way, it tries again. After a failure the folder and the branch are taken back                                                                             |
| **A stop in the middle leaves half a worktree** that looks finished                                                                                                         | It stays locked, and `list` shows `unfinished`, until all files are there                                                                                                                                           |
| **An edit slips into the copy**                                                                                                                                             | Copies only what is unchanged by size, times and number, and checks again after reading                                                                                                                             |
| **Git trusts a wrong list of files** and hides changes                                                                                                                      | The list has the state of the new files. Tests compare the result with what Git makes                                                                                                                               |
| **A power cut** leaves empty files in a spare that is used much later                                                                                                       | On Linux and macOS, a spare is on the drive before it counts as ready. Not on Windows                                                                                                                               |
| **Old packages** in a spare                                                                                                                                                 | Compared each time, see above                                                                                                                                                                                       |
| **Hooks, sparse checkouts, line endings, LFS and filters** are skipped                                                                                                      | `post-checkout` runs. Whatever changes how files are written is left to Git. A spare made under other rules, or files older than the rules, are not used                                                            |
| **Snapshots of a project with a worktree inside it.** CodeLapse saved those files, and a restore deleted them                                                               | Fixed: another worktree is never saved, changed or deleted                                                                                                                                                          |

What stays for you to know:

- `git worktree remove` still deletes ignored files without a word. Only `codelapse worktree
remove` keeps them.
- An edit in installed packages is not seen if you make it while the installation still runs.
  The same goes if you replace a whole package, or files of three or more packages at once, and
  then install something else. A file that you put into a folder which a tool marks as a cache
  (`CACHEDIR.TAG`), such as `target` of Rust, goes with that cache.
- A worktree on another drive than the repository is kept next to its old place, in
  `.codelapse-removed`.
- A Python environment knows the folder it was made in. It is copied with a warning;
  make it again. Other build folders may hold full paths too.
- On Windows, folders with links in them, such as those of pnpm, cannot be included.
  Run the installation in the new worktree.
- A worktree separates files only. Databases and global caches are shared, and ports are only
  separate if your server uses the one that the worktree has.
- On Windows, a `post-checkout` hook runs with `GIT_DIR` set, which `git worktree add`
  does not do.
- Not checked, because it takes those systems: how Windows behaves when a program or a
  virus scanner has files of a worktree open, and copying on macOS.
- Git advises against several worktrees of a project with submodules.

[1]: https://github.com/git-for-windows/git/issues/6545
[2]: https://github.com/anthropics/claude-code/issues/35862
[3]: https://github.com/anthropics/claude-code/issues/77268
[4]: https://github.com/anthropics/claude-code/issues/104026
