# CodeLapse for AI agents

`codelapse` saves and restores snapshots of a project folder. Take one before you
change files, so that a change that goes wrong can be undone completely.

## Rules

1. Run it inside the project you are editing.
2. Every command prints one JSON object on standard output. The exit code is 0
   when its `success` is `true`, and 1 when it is `false` and `error` says why.
3. Take ids from an answer. Never make one up.
4. A restore replaces changed files and removes files added since the snapshot.
   Look first with `--dry-run`, and name files with `--files` if only some should
   go back.
5. Do not delete snapshots, or change settings, unless you were asked to. No
   command asks for confirmation.
6. To find code, also deleted code, use `codelapse search query "<question>"`. It
   works on this computer. Do not use `search index` unless the user agreed: if
   they gave VS Code a Gemini key, it sends code to Google.

## The loop

```sh
# 1. Before the change. Nothing new makes no snapshot, and "snapshot" is null.
codelapse snapshot create "Before: rename session" --tags agent --if-changed

# 2. Change files and run the tests.

# 3a. It worked: keep the result.
codelapse snapshot create "After: rename session" --tags agent

# 3b. It did not: go back to the first one.
codelapse snapshot restore <id> --dry-run
codelapse snapshot restore <id>
```

With `--if-changed`, the snapshot to go back to is the new one, or else
`currentSnapshot` of `codelapse status`.

A restore that would lose something first takes a backup. Its answer then names
it in `backupSnapshot`, so a restore can be undone by restoring that.

## Commands you need

| To                                   | Run                                                                                 |
| ------------------------------------ | ----------------------------------------------------------------------------------- |
| See where you are                    | `codelapse status`                                                                  |
| Find snapshots                       | `codelapse snapshot list --limit 10`                                                |
| See what changed between two         | `codelapse snapshot compare <id1> <id2>`                                            |
| Read a file as it was                | `codelapse files show <id> <path>`                                                  |
| Put one file back                    | `codelapse files restore <id> <path>`                                               |
| See when a file changed              | `codelapse files history <path>`                                                    |
| Work in a folder of your own         | `codelapse worktree add ../<name> <branch>`, then work in `path`                    |
| Remove it when the work is committed | `codelapse worktree remove ../<name>`, never with `--force` unless the user says so |
| Commit a snapshot                    | `codelapse git commit <id> -m "<message>"`                                          |

[HELP.md](HELP.md) has all commands, and [API.md](API.md) the same as JSON calls:
`batch` for a list of them and `serve` for a program that stays running.

## When it fails

| `error` says                       | Do                                                     |
| ---------------------------------- | ------------------------------------------------------ |
| A snapshot is not found            | List the snapshots and use an id from there            |
| It needs VS Code                   | Use another command; only the user can open VS Code    |
| Another command is using the store | Wait and try again, or give `--timeout <ms>`           |
| Anything else                      | Tell the user what it says. Do not delete `.snapshots` |
