# CodeLapse for AI agents

`codelapse` saves and restores snapshots of a project folder. An agent that takes
one before it changes files can undo all of a change that went wrong, including
new files and edits that Git does not have yet.

- **You use an AI agent:** paste [the short prompt](#a-prompt-to-paste) into the
  file with your agent's instructions, such as `AGENTS.md` or `CLAUDE.md`.
- **You want every step saved without asking the agent:** run
  [`codelapse agent setup`](README.md#save-every-step-of-an-agent). It works with Claude
  Code, Codex, GitHub Copilot CLI and Grok Build, which was called Cursor.
- **You are the agent:** follow [the guide](#the-guide). It holds everything the
  short prompt says, and more.

## A prompt to paste

```markdown
## Snapshots with CodeLapse

Use `codelapse` in the project folder to make your changes easy to undo.

- Before you change files, run
  `codelapse snapshot create "Before: <task>" --tags agent --if-changed` and keep
  `snapshot.id` from the answer. If `snapshot` is null, nothing changed since the
  last one: keep `currentSnapshot` from `codelapse status`.
- Go on only if the command exits with 0. If it does not, tell me what it printed.
- When the task is done and tested, run
  `codelapse snapshot create "After: <task>" --tags agent --if-changed`.
- To undo, run `codelapse snapshot restore <id> --dry-run` first. It lists what
  would change. If files are in it that you did not touch, they may be my edits:
  ask me. Otherwise run it again without `--dry-run`.
- To find old or deleted code, run `codelapse search query "<question>"`.
- Ask me before you delete snapshots, change settings, use `--force`, or run
  `codelapse search index`, which can send code to Google.
- `codelapse <command> --help` shows the options. Do not guess them.
```

## The guide

### Rules

1. **Run it inside the project you are editing.** `workspace` in the answer of
   `codelapse status` is the folder it uses. Check it once before you start. File
   names you type count from the folder you are in; those in answers from `workspace`.
2. **Take a snapshot before you change files**, and do not start if it failed.
3. **Take ids from an answer.** Never make one up.
4. **Look before you restore.** A restore of a whole snapshot replaces changed
   files and removes files added since, also those that the user or another agent
   made. Use `--dry-run`, and ask if there are files in it that you do not know.
5. **Ask the user first** before you delete snapshots, change settings, clean up the
   store with `--to-limit`, or use `--force`. No command asks for confirmation.
6. **Do not run `search index` without the user's yes.** It sends code to Google if
   they gave VS Code a Gemini key. Search does not need it.
7. **A snapshot is not a commit.** It stays on this computer. Commit when the user
   wants a commit.

### Reading the answers

- Standard output has one JSON object. You do not need `--json`; it is the default. Only `why` and
  `check` answer people at a terminal in words, so give them `--json` if yours is one.
  Do not use `--silent`, which prints nothing.
- The exit code is 0 when `success` is `true`, and 1 when it is `false`. Then
  `error` says why.
- A mistyped command or option is the exception: it exits with 1 and prints plain
  text such as `error: unknown option '--mode'` on standard error, and no JSON.
- `warning` and `skipped` can be there when `success` is `true`. `skipped` names files
  that were left out and why. Tell the user if one of them matters for the task.
- `timestamp` is in milliseconds since 1970.

### The loop

```sh
# 1. Before the change
codelapse snapshot create "Before: rename session" --tags agent --if-changed
```

```json
{ "success": true, "snapshot": { "id": "snapshot-1798271466516-0b642021" } }
```

Keep `snapshot.id`. If `snapshot` is `null`, your files are already saved, and the
snapshot to go back to is `currentSnapshot` in the answer of `codelapse status`.

```sh
# 2. Change files and run the tests.

# 3a. It worked: keep the result.
codelapse snapshot create "After: rename session" --tags agent --if-changed

# 3b. It did not: look, then go back.
codelapse snapshot restore <id> --dry-run
codelapse snapshot restore <id>
```

The dry run answers with the files in `changes.added`, `changes.modified` and
`changes.deleted`.

- **Undo a restore:** if a restore would lose something that is in no snapshot, it
  saves it first. The answer names that snapshot in `backupSnapshot`. Restore it to
  undo the restore.
- **Undo only your files:** `codelapse snapshot restore <id> --files src/a.ts,src/b`
  puts these files and folders back and touches nothing else. It removes nothing, so
  delete the files you added yourself.
- **Undo one step:** if the user ran `codelapse agent setup`, every step of yours is saved.
  `codelapse agent steps` lists them, and `codelapse agent undo <id> --dry-run`, then
  without `--dry-run`, takes one back and keeps all later edits. Prefer this to a restore
  when others work in the folder too. If it answers with `conflicts`, nothing was changed:
  tell the user, and do not add `--skip-conflicts` on your own.
- **Before you change code that looks odd**, run `codelapse why <file>:<line>`. If an agent wrote
  it and the user saves requests, `requests` holds what the user wanted and what the agent
  answered. That is what the user asked for, and it still holds.
- **When the tests fail**, a note that begins with `[CodeLapse]` can come with the answer, or
  you run `codelapse check` with the same test command, in the same folder. It ends with the
  exit code of the tests. The note lists what changed since the tests
  last passed, who changed it and what each of them was asked. The user wanted every request.
  Repair the code so that each still holds. A test from before a request can be what is out of
  date. If two requests contradict each other, ask the user. Undo your own wrong attempt with
  `codelapse agent undo`. Do not undo the work of others. If the author is still at work, leave
  its edits alone. Once that agent has finished, repair it so that both requests hold.
- **In a long task**, take a snapshot after each step that works. Unchanged files take
  no more space.

### Commands

| To | Run |
| --- | --- |
| See the project folder and the current snapshot | `codelapse status` |
| List the newest snapshots | `codelapse snapshot list --limit 10` |
| Find snapshots by their text or a file | `codelapse snapshot list --search <text>` or `--file <path>` |
| Compare two snapshots, with the changed lines | `codelapse snapshot compare <id1> <id2>` |
| List only the files that differ | `codelapse snapshot compare <id1> <id2> --files` |
| Read a file as it was | `codelapse files show <id> <path>` |
| See when a file changed | `codelapse files history <path>` |
| Find code in all snapshots, also deleted code | `codelapse search query "<question>" --limit 5` |
| List the saved steps of agents | `codelapse agent steps --limit 10` or `--file <path>` |
| Undo one step and keep later edits | `codelapse agent undo <id>` |
| See who wrote a line, and for which request | `codelapse why <file>:<line>` |
| Run the tests, and if they fail see what changed since they last passed | `codelapse check npm test` |
| List what the user asked agents for | `codelapse agent requests --limit 10` or `--file <path>` |
| Make a copy of the project for another agent | `codelapse copy add <name>` |
| See what was changed in a copy | `codelapse copy compare <name>` |
| Bring the work in a copy into the project | `codelapse copy merge <name>` |
| Bring the work in another copy into yours | `codelapse copy take <name>` |
| Bring the work on another computer into the project | `codelapse link take <name>` |
| Commit a snapshot, if the user asked for a commit | `codelapse git commit <id> -m "<message>"` |
| Check that nothing is damaged | `codelapse store verify` |

- A part of an id is enough if it fits only one snapshot.
- To put one file back, use `snapshot restore <id> --files <path>`. `files restore`
  also works, but leaves a copy of the replaced file next to it.
- In search results, `isGone` means that the newest version does not have this code
  any more. `startLine` and `endLine` count from 1.
- `git commit` refuses if there are other changes that are not committed, unless your
  files are already as in the snapshot. Files that are new to Git need
  `--include-untracked`.

[HELP.md](HELP.md) has all commands and options.

### Others in the same folder

If `codelapse agent setup` was run, a note that begins with
`[CodeLapse] Others work in this folder` tells what other agents change there. Do this:

1. Build on their lines, also if something there is not ready yet. Do not take them back.
2. If your edit was held, look at the file as it is now, and make an edit that keeps both works.
   Make the same edit again only if it is still right.
3. If a command was held, name only your own files, such as `git restore <file>`. Commit with
   `git add <file>` and then `git commit -m <message> -- <file>`: a plain `git commit` also takes what
   others have staged. If another agent changed the same file, take back your own steps with `codelapse agent undo <id>`,
   which keeps the rest.
4. If the note says that your step took out what others did, put it back, or undo your step
   with the command in the note.

Do your own task only. Once another agent has finished, you may repair what it left broken, so
that both requests hold.

### Several agents at once

Agents that share a folder also share its snapshots, and a full restore by one undoes
the work of the others. Give each its own copy of the project:

```sh
codelapse copy add login      # then let the agent work in "path"
codelapse copy list           # "changedInSeveral" names files that several copies changed
codelapse copy compare login  # what was changed in it, and by which agent
codelapse copy merge login    # when its work is done and tested
codelapse copy remove login
```

**You hear of the work of others.** If `codelapse agent setup` was run, a note that begins with
`[CodeLapse]` can come with the answer of a tool, or an edit is not made and the note is the
reason. It tells what another agent changed in its copy. The user set this up. Do this:

1. Run the command in the note: `codelapse copy take <name>`, or `codelapse link take <name>` if
   the other agent is on another computer. It brings the work of the other
   agent into your folder and keeps yours. If the answer has `conflicts`, do what `settle` says.
2. Read the file again and make your edit fit.
3. If your edit was right as it was, make it again. It is held only once.
4. The other agent may be in the middle of its work. If something that you took is broken, do not
   repair it. Go on with your task and run the command again later, at the latest before you merge.
   Once that agent has finished, repair it so that both requests hold.

Do your own task only. What the other agent was asked is there to explain its changes.

**You work in a copy.** Change files only there. The answer of `codelapse copy list` has
`"current": true` for it. When you are done:

1. Run `codelapse copy update`. It brings the work of others into your copy.
2. If the answer has `conflicts`, do what `settle` says for each file. Keep the intent of
   both versions. If one version is right as it is, `codelapse copy settle <file> --keep copy`
   or `--keep project` takes it. If you cannot tell, ask the user.
3. Run the tests.
4. Run `codelapse copy merge`. If it fails with `conflicts`, begin again with step 1.
5. If the answer has `alsoFrom`, the merge also brought work that you took from other copies.
   Tell the user, above all if `isAtWork` is `true` for one, as that may be half done.

**You give out the work.** Give each agent files that no other one changes, where you can.
Merge one copy after the other, and run the tests in the project after each merge. To take
a merge back, run `codelapse agent undo <snapshot.id>`.

- If your helpers work in copies while you stay in the project, tell each to name files with
  their full path and to begin commands with `cd <path of the copy> &&`. Then their steps are
  saved in the copy.
- `remove` refuses if there is work that is not in the project. Do not add `--force`; tell the
  user what it says. If the answer has `kept`, `codelapse copy restore <name>` brings
  the copy back for 30 days. Never add `--no-backup`, which deletes it for good.
- Start servers on the `port` that `copy list` has for your copy, so that agents do not take
  each other's.
- If the answer of `copy add` has `setup` with `"ok": false`, read the file in `setup.log`, solve
  the problem, and run `codelapse setup --run` in the copy. Do not change the command of the user.
- A copy has no `.git`. Commit in the project after a merge, if the user wants a commit.
- Installed packages in `node_modules` are copied by `copy add` and `worktree add`, so do not
  install them again. If `packages.upToDate` in the answer is `false`, run the installation in the
  new folder, for example `npm install`, because its lock file asks for others.
- Other ignored files are not copied, and none are merged. `copy add <name> --include .env` copies
  them, and so does a `.worktreeinclude` in the project. Ask the user before you include
  secrets such as `.env`.
- `codelapse copy prepare --count 3` keeps copies ready, so that `copy add` takes almost no
  time. Each takes as much room as the files of the project, so ask the user first.
- **Other computers.** `codelapse link status` says if the project is linked, and what is new on the
  others. If `link take` answers with `twoVersionsIn`, settle those files first. If it has
  `missing`, run it again after a few seconds. Do not run `link create`, `join`, `code` or `leave`
  unless the user asks: the code opens the project to whoever has it, so never show it or write
  it to a file.
- If each agent needs a branch of its own, use `codelapse worktree add ../app-login
  feature/login` instead, and `codelapse worktree remove ../app-login` when all is committed. `codelapse worktree list
  --details` says which ones are merged.

This is a prompt for an agent in a copy:

```markdown
You work in a copy of the project, made by CodeLapse. Other agents work in other copies.

- Change files only in this folder.
- If a note from CodeLapse says what another agent changed, run the command in it at once, and
  build on that work.
- When the task is done, run `codelapse copy update`. If the answer has `conflicts`, settle
  each as `settle` says and keep the intent of both versions. Ask me if you cannot.
- Run the tests, then `codelapse copy merge`. If it fails with `conflicts`, begin again with
  `codelapse copy update`.
- Do not use `--force`, and do not remove the copy. Tell me what you changed.
```

### Many calls

`codelapse batch calls.json` runs a list of calls, and `codelapse serve` stays running
and answers one JSON call a line. [API.md](API.md) has the methods. In a batch, one
failed call does not stop the next, so do not put a restore after a call that has to
work first. `api` answers with a `result` in which `success` can be `false`: check both.

### When it fails

| What you see | What to do |
| --- | --- |
| `codelapse` is not found | Ask the user to run `npm install -g codelapse-cli`, or go on without snapshots if they agree |
| `Snapshot … not found` | List the snapshots and use an id from there |
| `… matches 4 snapshots` | Type more of the id |
| `This needs VS Code …` | Use another command. It means `analyze`, `chunk`, `workspace state`, `workspace files` and search options that judge code, such as `--quality-min` |
| `The snapshot store is busy …` | Wait and try again, or wait longer with `--timeout <ms>` |
| `Refusing to write the snapshot over a dirty working tree …` | Do not stash or commit the user's changes yourself. Ask |
| `keptAboveLimit` in an answer | The snapshot was saved. Pass the `warning` on to the user |
| A restore fails | Stop changing files. It is undone, now or by the next command. Tell the user what it says |
| Anything else | Tell the user what it says. Never delete or edit `.snapshots` |
