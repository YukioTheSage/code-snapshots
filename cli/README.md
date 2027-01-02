# CodeLapse CLI

Save snapshots of a project folder from the terminal, compare them, and go back
to one. It works on its own, without VS Code, an account or a network
connection, and shares its snapshots with the
[CodeLapse extension](https://marketplace.visualstudio.com/items?itemName=YukioTheSage.vscode-snapshots).

```sh
npm install -g codelapse-cli
cd my-project
codelapse snapshot create "Before refactoring login"
```

## Requirements

- **Node.js**: Version 18.15.0 or higher
- Windows (x64), macOS (Intel or Apple silicon) or Linux (x64 or ARM64)
- Git, only for the `git` commands

This package starts a program written in Rust, which npm installs next to it. If npm
was told to leave out optional packages (`--omit=optional`), the program is missing and
`codelapse` says so.

In the terminals of VS Code, `codelapse` works without this package, because the
extension brings the program with it. On Windows that is also quicker, because a command
from npm has to start Node first.

## Everyday use

```sh
codelapse snapshot create "Before refactoring login" --tags wip,login
codelapse snapshot list
codelapse snapshot compare <id1> <id2>
codelapse snapshot restore <id> --dry-run    # only shows what would change
codelapse snapshot restore <id>
codelapse snapshot restore <id> --files src/login.ts,src/session
codelapse files history src/login.ts
```

A part of an id is enough, as long as it fits one snapshot only.

A restore makes the folder what it was: changed files are replaced and files
added since are removed. If something would be lost that is in no snapshot, a
backup snapshot is taken first, and the answer names it. Files that are ignored,
too large to save or unreadable are left alone. A restore that fails or is
stopped is undone by the next command.

With `--files`, only these files are written, and nothing is removed.

File names count from the folder you are in, as for other programs: in `src`, type
`login.ts` or `../package.json`. Answers name files from the top of the project.

[HELP.md](HELP.md) lists every command and option, as `codelapse <command> --help`
does.

## In scripts

- The answer is one JSON object on standard output, with or without `--json`. In a terminal, `why`
  answers in words unless you give it `--json`. `check` always does.
  `--silent` prints nothing. `watch` and `diagnostics logs --follow` print one a line.
- The exit code is 0 when `success` in it is `true`, and 1 when it is `false`.
- An unknown command or option also exits with 1, but prints plain text on standard
  error and no JSON.
- Files that could not be saved are in `skipped`, with the reason.
- No command asks a question, so none waits for an answer.
- `snapshot create --if-changed` makes no snapshot when nothing changed, and
  answers with `"snapshot": null`.

```sh
id=$(codelapse snapshot create "Before tests" | jq -r .snapshot.id)
npm test || codelapse snapshot restore "$id"
```

`codelapse batch <file>` runs a list of calls, and `codelapse serve` stays
running and answers one call a line, which saves starting a program each time.
[API.md](API.md) explains both.

## With an AI agent

[AI_GUIDE.md](AI_GUIDE.md) has a [short prompt](AI_GUIDE.md#a-prompt-to-paste) to paste
into your `AGENTS.md` or `CLAUDE.md`, and a full guide for the agent.

### Save every step of an agent

```sh
codelapse agent setup claude,codex,copilot,grok   # or only those you use
```

Run it in the folder where you start the agent, then start the agent again. From then on
CodeLapse takes a snapshot around every step that changes files, also around commands
such as `npm install`. The agent does not have to do anything for it.

```sh
codelapse agent steps                  # what the agents did, the newest last
codelapse agent undo last              # take back the last step
codelapse agent undo <id>              # or any other one
codelapse agent undo last --turn       # all steps since your last message
codelapse agent undo last --dry-run    # only show what would change
```

An undo takes out what this step changed and leaves the rest: later edits by you, by the
same agent or by another one stay, also in the same file. If the same lines were changed
since, nothing is undone and `conflicts` names the files. `--skip-conflicts` undoes the
others. An undo is a step too, so `codelapse agent undo <its id>` brings the work back.

| Agent | Hooks are in | Before it works |
| --- | --- | --- |
| Claude Code | `.claude/settings.local.json` | Start it again |
| Codex | `.codex/hooks.json` | Trust the hooks with `/hooks` |
| GitHub Copilot CLI | `.github/hooks/codelapse.json` | Trust the folder when it asks |
| Grok Build, once Cursor | `.cursor/hooks.json` | Trust the project. In its terminal app, type `/hooks-trust` |

Good to know:

- What you change while a command of the agent runs, or waits for your permission, counts
  as part of that command. An edit counts only for the files that it names.
- What a program changes after its step has ended, such as a server in the background, is
  saved with the next step but belongs to none.
- Files that snapshots leave out, such as ignored ones, cannot be brought back.
- Steps count towards `maxSnapshots`. They are deleted before snapshots that you took
  yourself.
- The text of commands is not kept, because it can hold a password. The description that
  the agent gives, or else the name of the program, is.
- If a snapshot fails, the agent goes on without it.

`codelapse agent remove all` takes the hooks out again and leaves other hooks alone.

### Agents in the same folder

If several agents work in one folder, each one hears what the others do there, as soon as it
matters to it. Nothing is locked, so an agent that crashed or thinks for long stops nobody.
[`codelapse agent setup`](#save-every-step-of-an-agent) is all it takes.

- **When an agent gets a task**, it hears who else is at work, on what, and in which files.
- **When it comes to a file** that another agent is changing, it hears who that is, what that
  agent was asked, and which lines are new. This goes for reading, editing and commands such as `cat`.
- **An edit is held once** if the agent cannot know what it would change: another agent
  changed the same lines since it last saw them, the file would be written over with an old version,
  the old text or the file is gone, or the new code uses a name that another agent has renamed or
  removed. The answer shows what is new. If the agent makes the same edit again, it goes through.
- **A command is held once** if it would take the work of others with it: `git stash`,
  `git reset --hard`, `git checkout -- <file>`, `git restore`, `git clean`, `git add -A`,
  `git commit -a`, a change of the branch, or deleting and replacing files. So is a plain
  `git commit` while files are staged that another agent is working on, as a folder has one list of
  staged files for everybody. If you run a command yourself, nothing stops you.
- **After any other command** that took out what others did, such as a script with old text, the
  agent hears which lines are gone, and how to take back its step.

Good to know:

- Only what is new to an agent is told, and once. Its own changes, and what it has read since, are not.
- If two edits of one file begin at the same moment, the second one waits up to 0.6 seconds for
  the first. If one still writes over the other, the agent whose edit is lost hears it.
- What you change in the editor counts too: an agent that would write a whole file over it is
  held. If no snapshot has the version that the agent had read, it hears that the file changed, but not
  which lines.
- An agent counts as at work until it gives its answer, or does nothing for 10 minutes. If a
  command of it has not ended, it is 30 minutes, as nobody tells a long build from an agent that was
  closed. What it did is remembered for two days.
- Helpers of Claude Code are told apart. Codex does not say which of its helpers runs a tool, so
  they count as one agent.
- It works in Claude Code, Codex and GitHub Copilot CLI. An agent in the desktop
  app of Grok Build hears nothing, but others hear of its work.
- Names are found by reading lines. Some uses are missed, and now and then an edit is held for
  nothing. A search does not count as reading a file.
- The first 300 characters of your message are kept for this, without passwords and keys as far as they are found.
  `codelapse agent forget all` deletes them, and `codelapse config set agentAlerts false` turns all
  of this off.

With 10 other agents that had changed 20 files each, among 10,000 files on Linux with 4 cores, a
hook took 0.3 to 1.2 ms longer than before (medians of 41). Reading a file with news took 1.7 ms longer. Claude
Code 2.1.358 and Codex 0.180.0 showed the notes and kept to the held steps, with a stand-in for the
model. It has not been tried with real models, on Windows or on macOS.

For work that takes long or goes in different directions, [a copy for each
agent](#several-agents-at-once) is still better: their tests then do not see each other's
half-done work.

### When the tests fail

```sh
codelapse check npm test
```

It runs the tests in this folder and shows their output. If they fail, it says what changed
since they last passed, who changed it and what each of them was asked. It ends with the
exit code of the tests, so it can stand in front of them in a script. If they end with 0
although their output says that some failed, it ends with 1. After `codelapse agent setup`,
Claude Code, Codex and GitHub Copilot CLI get the same note by themselves. The user wanted
every request. Repair the code so that each still holds. `codelapse agent undo` takes one
edit back. `codelapse config set agentAlerts false` turns the notes off, also from
`codelapse check`.

What to know about the note:

- It compares with the last pass of the same tests. That `npm test cart` passed says nothing
  about `npm test`, but a pass of `npm test` counts for both.
- Each change is followed from snapshot to snapshot. So each agent is shown with its own lines,
  and what you or another program changed is shown as that.
- A test that never passed here is not news. If the output names the tests, one that is new
  among those that fail is still found.
- Only a run that ended and whose output fits counts as a pass. One that was stopped or goes on
  in the background does not. For Claude Code, a background run counts once it has ended.
- If the files are as they were when the tests passed, the note says that, and not to change
  good code for it.
- The snapshot of the last pass is kept for as long as it is needed, also above the limit.

`codelapse check --json npm test` answers with JSON. `--silent` prints nothing. Put
options of CodeLapse before the test command. Arguments of the test command keep their
quoting: `codelapse check npm test -- --grep "gift wrap"`.

### Why a line is there

```sh
codelapse config set saveAgentRequests true   # once in each project
```

From then on, CodeLapse saves what you ask an agent for, and its final answer, if files
changed. It needs the hooks from [the part above](#save-every-step-of-an-agent).

```sh
codelapse why src/cart.js:12           # who wrote this line, and what you had asked for
codelapse why src/cart.js:12-20        # or these, or the whole file without a number
codelapse agent requests               # what you asked for and what changed, newest last
codelapse agent undo <request-id>      # take back everything that was done for one request
codelapse agent forget <request-id>    # delete the text of one, or of "all"
```

In a terminal, `why` says it in words:

```text
src/cart.js

Line 12: Claude Code wrote this at 14:02, 3 minutes ago, for request 1
    12 |   return total + gift;

Request 1, to Claude Code at 14:01, 4 minutes ago:
  Add gift cards
  It answered: Gift cards count towards the total now.
  To take back all that was done for it: codelapse agent undo request-6a98a455c238
```

With `--json`, and for scripts and agents, it answers with parts of the file. `by` says who wrote
each part:

| `by` | Who wrote it |
| --- | --- |
| `agent` | An agent. `requestId` leads to your message in `requests`, and `session` tells two agents of the same program apart. If `isCertain` is `false`, several agents were at work at that moment, and it could have been another one |
| `copy` | It came with a merge from a copy, and no agent there is known to have written it |
| `other` | You or another program. If `isCertain` is `false`, older snapshots were deleted or an agent was at work at that moment, and it could have been an agent |
| `older` | It is in the oldest snapshot there is |
| `unsaved` | It is in no snapshot yet |

Good to know:

- A line keeps its request when you undo, restore or rename, and when the snapshot of the step
  is deleted by the limit.
- Agents can work in one folder at the same time. An edit keeps its agent, whatever others write
  meanwhile. Of two commands that ran at once, nobody can tell which one wrote a line. Then the answer
  is "probably", or `isCertain` is `false`.
- It also keeps it when a copy is merged, and when that copy is deleted. `stepInCopy` is the step
  there. Such a request cannot be undone alone in the project. `agent undo` names the merge that
  brought it, which can. To delete the text of a request, do it in the copies as well, or the next
  merge brings it again.
- An agent that only changes the indentation of a line, or moves it, counts as the one that
  wrote it. For a line such as `}`, the answer can be wrong.
- The texts are in `.snapshots`. CodeLapse sends them nowhere, but an agent that runs these
  commands gives the answer to its model.
- Passwords and keys that CodeLapse knows by their form are replaced by `[hidden]`. It cannot
  find all of them, so use `codelapse agent forget` if you wrote one.
- Of a long message, the first 4,000 characters are kept. The rest of the chat is not saved.
- The setting is in `.vscode/codelapse.json`. If you commit that file, it counts for everyone
  in the project who ran `agent setup`.
- Codex and Claude Code give the final answer. GitHub Copilot CLI and Grok Build do not, so for
  them only your request is saved. This was not tried with those two.

On Linux with 4 cores and 10,000 files, saving requests made no step measurably slower. `why`
took 0.4 seconds for a file of 3,000 lines that each of 900 steps had changed.

### Several agents at once

```sh
codelapse copy add login            # a copy for one agent, in ../<project>-copies/login
codelapse copy add search           # and one for another
codelapse copy list                 # what was done in each, and files that several changed
codelapse copy compare login        # what was changed in one, and by which agent
codelapse copy merge login          # bring the work into the project
codelapse copy update search        # bring what is new in the project into a copy
codelapse copy take login           # in copy search: bring what was done in login so far
codelapse copy remove login         # refuses if there is work that is not in the project
codelapse copy restore login        # undo that, for 30 days
```

Each copy is an ordinary folder with the files of a snapshot, so agents do not get in each
other's way. Start one agent in each folder. This works without Git, and nothing leaves
your computer.

`merge` brings only what was changed in the copy, and keeps what was changed in the project
meanwhile, also in the same file. If both changed the same or neighbouring lines, it changes
nothing and names the files in `conflicts`. Then run `copy update`: it puts both versions
into the copy, where you or the agent choose what counts. The project never gets a file with
two versions in it.

- In a text file the versions stand between `<<<<<<<` and `>>>>>>>`. Of another file, such as
  a picture, the version of the project is put beside it, as `logo.from-project.png`. If one
  side deleted the file, the other version stays in the copy.
- `codelapse copy settle <file> --keep copy` solves the conflicts in a file with what the copy
  has, and `--keep project` with what the project has. Changes that are not in conflict stay.
  Run it in the copy, or name the copy with `--copy login`.
- If one side renamed a file and the other side changed it, the changes go into the renamed
  file, and `followedRenames` names it. At least half of its lines must still be the same.
  If both renamed it, each in its own way, you get both files.
- A merge is saved as a step. `codelapse agent undo <id>` with `snapshot.id` from the answer
  takes it back and keeps later edits.
- If Git takes merged work out of the project again, such as with `git reset --hard`, `git stash`
  or a checkout of an older commit, that work counts as not merged. It stays in the copy, and the
  next merge brings it again. `takenBackByGit` names the files. Git does not note everything: after
  `git checkout -f`, `git restore` or `git clean`, work that was in no commit looks as if you had
  deleted it. Then `copy update` deletes it in the copy too, which `codelapse agent undo last`
  takes back there.
- A copy has no `.git`, so commit in the project after a merge. For a branch for each agent,
  use [worktrees](#worktrees).
- Installed packages in `node_modules` come along, unless you use `--no-packages`. See
  [Packages without installing them again](https://github.com/YukioTheSage/code-snapshots/blob/main/docs/WORKTREES.md#packages-without-installing-them-again).
- Other ignored files, such as `.env`, do not. Name them with
  `--include .env` if the agent needs them, or once for all copies and worktrees
  in a file `.worktreeinclude`, which has the format of `.gitignore`. Think before you add
  secrets. Changes to ignored files are not merged.
- A removed copy is kept for 30 days if something in it is nowhere else, also an ignored file.
  Only what can surely be made again, such as installed packages, is not. `copy forget <name>` deletes it now, and
  `copy remove --no-backup` keeps nothing.
- `copy list --details` also says how much room each copy takes, and which ignored files are
  only there.
- Each copy has a `port` of its own, and a command can run in each new one. See
  [Ports and a command for each new one](https://github.com/YukioTheSage/code-snapshots/blob/main/docs/WORKTREES.md#ports-and-a-command-for-each-new-one).
- `--from <snapshot>` begins with an older snapshot, and `--path <folder>` puts the copy
  somewhere else. `merge` and `update` have `--dry-run`.
- `codelapse copy prepare` keeps a copy ready, so that the next one takes almost no time.
  It takes as much room as the files of the project. When it is used, the next one is made
  in the background. It may be older than your project, as each new copy is brought up to
  date first. `--count 3` keeps more, `--count 0` stops it, and `--include .env` has
  that ready as well.
- The same is in the panel of the [VS Code extension](../docs/USER_GUIDE.md#copies-for-several-agents).
- If an agent took the work of another copy, a merge brings that too, finished or not. `message`
  says so, and `alsoFrom` names the copies and whether their agents are still at work. To take
  it back, undo the merge.
- One agent can also stay in the project and send helpers into the copies. Their steps are saved
  there, and they hear of each other, if the helpers name files with their full path and begin
  commands with `cd <copy> &&`. This was only tried with imitated calls so far.
- A merge puts lines together, but does not know what they mean. Run your tests after it.

With 10,000 small files on Linux with 4 cores, making a copy took 177 ms, or 23 ms with one
kept ready, and `git worktree add` 455 ms (medians of 11). With 10 files changed since the
one kept ready was made, it took 49 ms. Merging 100 changed files took 51 ms (median of 21). Copies have not been run on Windows and macOS yet.

#### Agents that know of each other

This is about agents in different copies. For those in one folder, see
[Agents in the same folder](#agents-in-the-same-folder).

Two agents in two copies can change the same lines, or one renames a function that the other
is about to call. A merge at the end is late for that. If you ran
[`codelapse agent setup`](#save-every-step-of-an-agent), CodeLapse tells them while they work:

- **After an agent reads a file** that another one changed, it gets a note with the change and
  what the other agent was asked to do. The same goes for a file that it edits or names in a command.
- **Before an agent makes an edit that will not fit**, the edit is held. That is so if another
  one changed the same lines, or if new code uses a name that another one renamed, removed or
  defined in another way. The agent hears why. If it makes the same edit again, it goes
  through. Nothing is ever locked.
- **To get the work of the other one**, the agent runs `codelapse copy take login` in its own
  copy. This brings what is new there and keeps what is new here. Later merges know what
  came from where. Conflicts are settled as after an update; `--keep project` then
  stands for what the other copy has.

Good to know:

- An agent hears of a change when the step that made it has ended, and of each change once.
- An agent in the project itself hears of the copies too, but nothing is taken from a copy for
  it. That is what `merge` is for, and you decide on it.
- It works in Claude Code, Codex and GitHub Copilot CLI. The desktop app of Grok Build
  does not pass on such notes, so an agent there hears nothing, but others hear of its work.
- Names are found by reading the lines, not by understanding the language. Some uses are missed,
  and now and then an edit is held for nothing. Run your tests after a merge.
- At most the first 300 characters of your message to an agent are kept in `.snapshots` for these notes. They stay on
  your computer, but the program of the other agent sends them to its model, as it
  does with all that the agent reads.
- If you ran `agent setup` with an older version, run it again to get the notes after reads.
- `codelapse config set agentAlerts false` turns all of this off. Then no message is kept,
  unless you [save your requests](#why-a-line-is-there).

With three copies of 10,000 small files on Linux with 4 cores, and 20 files changed in two of
them in each round, a read took 9 ms longer and an edit 35 ms (medians of 11). In all three
programs the notes were seen, and held edits stayed out, with a stand-in for the model.

Six real Claude agents, three at a time, also worked on the Python library Click with it, on tasks that
overlap. All of the work fit together at the end. They called CodeLapse through a script that does
what Claude Code does, not through Claude Code itself. It has not been tried on Windows and macOS.

### Agents on several computers

If you work on one project with someone else, or on two computers of your own, link them. Then
an agent on one hears what an agent on the other changes, as in
[copies](#agents-that-know-of-each-other), and can bring that work into its own project.

The computers meet on a small server that you run yourself. It is this same program. It can be
one of the two computers, if the other one reaches it, or any machine that is always on. What
is sent is encrypted before it leaves your computer, and the server does not have the key.

1. **Run the server** on one computer, and leave it running:

   ```sh
   codelapse link serve
   ```

   It shows its `address`, such as `http://192.168.1.5:7420/#4f6c...`. The part after `#` lets
   people use the server. [Run your own server](../docs/LINK_SERVER.md) says how to keep it
   running and how to reach it over the internet.

2. **Link the project** on the first computer, with that address:

   ```sh
   cd my-project
   codelapse link create "http://192.168.1.5:7420/#4f6c..."
   ```

   The answer has a `code`. Send it like a password: whoever has it can read your project and
   change what your agents take over.

3. **Join** in the same project on the other computer, for example in a clone of it:

   ```sh
   codelapse link join codelapse1-...
   ```

4. **On both computers**, run [`codelapse agent setup`](#save-every-step-of-an-agent) if you have
   not yet. Agents then keep the link up to date by themselves.

From now on:

```sh
codelapse link status         # who is there, what they changed, and any problem
codelapse link take laptop    # bring what is new on laptop into this project
codelapse link take --dry-run # only show what that would change
codelapse link leave          # end the link on this computer
```

- **An agent hears of a change** after it reads a file that is different on the other computer. An
  edit that would clash is held once, before it is made. The note names the command to run.
- **Nothing in your files changes by itself.** Only `link take` does that. It keeps your changes, and
  if both changed the same lines, you get both versions in the file. Until you have chosen,
  nothing new is sent from you. `codelapse agent undo last` takes a `link take` back.
- **Git goes on as before.** You can commit, push and pull next to it. What came by Git is not
  told as news. Work on the same branch on both computers: files of another branch count as changes.
- **Without a network you just work on.** The rest follows when the server can be reached again. The
  two computers do not have to be on at the same time, only the server does.

What is sent:

- The names of all files, and the content of those that differ. Not sent are files that snapshots
  leave out, files over 10 MB, and files that are there to hold secrets by their name, such as
  `.env` and private keys. A password in other code is sent, encrypted.
- What an agent does is sent after each step. **What you change yourself** is sent with the next
  snapshot, so take one if an agent elsewhere should know.
- The first 300 characters of what you asked your agent, to explain its changes. Use
  `--no-requests` with `create` or `join` to keep them here.

Good to know:

- **Link only with people you trust as much as those who can push to your repository.** Their files
  can hold scripts, and settings that run programs. Look at what a `link take` changed.
- The server sees when each computer sends something, how much, and from which address. It cannot
  read names or content.
- To shut someone out, all others leave the link and make a new one. The code cannot be changed.
- If a computer leaves and joins again, it is not known any more what both had. Without Git, files
  that differ then keep both versions.
- An agent in a [copy](#several-agents-at-once) does not hear of other computers, only one in the
  project itself. Merge the copy to send its work.
- While agents work, a small program runs in the background. It ends when nothing happened for
  two hours. `codelapse link run` keeps the link up to date without an agent.
- The notes work in Claude Code, Codex and GitHub Copilot CLI, not in the desktop app of Grok Build.

In a trial with three separate networks on one Linux computer, and 40 ms each way to the server, an
agent heard of a step 0.5 s after it ended (median of 10). With 10,000 small files, reads and
edits took as long as without a link. **Not tried yet:** two real computers, Windows, macOS, and
real models.

## With Git

```sh
codelapse git install-hooks          # a snapshot before every rebase, merge and push
codelapse git commit <id> -m "Login" # a commit from a snapshot
codelapse git compare <id> "$(git rev-parse HEAD)" # takes a hash, not a name
```

`git commit` commits the files of the snapshot and nothing else. It refuses if there are
other changes that are not committed, unless your files are already as in the snapshot.
Files that are new to Git need `--include-untracked`.

Hooks that are there already are kept and run first. A snapshot that fails never
stops Git. A pull or merge that only moves the branch forward starts no hook.
`codelapse git uninstall-hooks` puts everything back.

## Worktrees

```sh
codelapse worktree prepare                        # keep one ready from now on
codelapse worktree add ../app-login feature/login # takes no time then
codelapse worktree list --details                # size, ignored files, and what is merged
codelapse worktree remove ../app-login            # refuses if something is not committed
codelapse worktree restore ../app-login           # undo that, for 30 days
codelapse setup "npm ci"                          # run this in each new worktree and copy
```

These are ordinary Git worktrees, made faster. Each has a `port` of its own.
[Worktrees](https://github.com/YukioTheSage/code-snapshots/blob/main/docs/WORKTREES.md) has the details.

## Settings

`codelapse config list` shows the settings, and `codelapse config set <key> <value>`
changes one. They are in `.vscode/codelapse.json`, which the extension reads too.
What is left out of snapshots is in `.snapshotignore` or, if there is no such file,
what Git ignores.

A save deletes at most three snapshots above the limit. If there are more, it keeps
them all and answers with `keptAboveLimit` and a `warning`. To delete them, run
`codelapse store cleanup --to-limit`.

The project is the nearest folder above with a `.git`, `package.json`,
`tsconfig.json`, `.snapshots` or `.vscode/codelapse.json`. Your home folder is only
used if you run a command right in it.

## Search

```sh
codelapse search query "where are old sessions removed"
codelapse search query computeTotal --languages typescript --limit 5
```

This finds code in all snapshots, also code that was deleted later, which has
`isGone`. It works on your computer without an account or a key. `startLine` and
`endLine` count from 1.

If VS Code is open on the same folder, the extension answers and adds more about
each result. If you gave it a Gemini API key and let the model read your
snapshots, search also goes by meaning, and your question is sent to Google.
`search index` sends code there too, if there is a key. `metadata.byMeaning` in the
answer says whether the model was used.

## Commands that need VS Code

Analysis and chunks are answered by the extension, so they need VS Code to be
open on the same folder: `analyze`, `chunk`, `workspace state` and `workspace
files`. So do the options of `search` that judge code, such as `--quality-min`.
All others work without it. The log and the timings in
`diagnostics` come from the extension too, and are empty if it does not run.

## Coming from version 2

The commands, options and answers are the same, and snapshots made before are
moved into the new store when it is first used. The old folders are not changed.
What is different:

- `utility validate`, `utility export` and `watch` work without VS Code. `watch`
  tells about snapshots only.
- Lists of snapshots do not hold the files. `snapshot show` and `files list` do.
- `snapshot delete` does not ask before it deletes.

## Help

[Troubleshooting](https://github.com/YukioTheSage/code-snapshots/blob/main/docs/TROUBLESHOOTING.md)
and [issues](https://github.com/YukioTheSage/code-snapshots/issues).
MIT license.
