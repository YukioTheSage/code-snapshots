# CodeLapse commands

<!-- Written by docs.mjs from the program itself. Do not edit. -->

This is what `codelapse --help` and `codelapse <command> --help` print. The
[CLI Guide](README.md) explains how to use them.

```text
Usage: codelapse <command> [options]

Commands:
  status                               Show the workspace and its snapshots
  why <file:line>                      Say which agent wrote a line, and what the user asked for. In a terminal it answers in words, and with --json or in a script as JSON
  check <command>                      Run the tests in this folder and show their output. If they fail, say what changed since they last passed. Ends with their exit code. --json answers with JSON; --silent prints nothing
  setup [command]                      Save a command that runs in each new worktree and copy, such as "npm install"
  api [method]                         Call one method of the API with JSON
  batch <file>                         Run a list of API calls from a JSON file
  serve                                Answer API calls on standard input, one JSON object a line
  watch                                Print a line whenever snapshots are added or removed

Groups, each with its own --help:
  snapshot, snap                       Save, restore, compare and manage snapshots
  files                                Look at, compare, restore and export single files
  filter, f                            Find snapshots and edit their details
  git, g                               Work with git
  worktree, wt                         Git worktrees that are ready at once
  copy                                 Copies of the project in which agents work at the same time, merged when done
  agent                                Steps of AI agents: save each one, and undo one alone
  link                                 Let agents on several computers know of each other's work
  rules, r                             Rules for automatic snapshots
  config, cfg                          Settings
  workspace, ws                        The workspace and what is open in the editor
  utility, util                        Check or export a snapshot
  diagnostics, diag                    Health checks and logs
  store                                The folder all snapshots are kept in
  search                               Search in snapshots
  search-enhanced, se                  Search in snapshots, with more detail
  analyze, an                          Analyse code (needs VS Code)
  chunk, ch                            Split code into parts (needs VS Code)

Options for every command:
  --json                     Print JSON (most commands always do)
  --silent                   Print nothing; only the exit code tells the result
  --verbose                  Print how long the command took
  --timeout <ms>             How long to wait for another CodeLapse command
  -h, --help                 Show help
  -V, --version              Show the version
```

## status

```text
Usage: codelapse status

Show the workspace and its snapshots
```

## why

```text
Usage: codelapse why <file:line>

Say which agent wrote a line, and what the user asked for. In a terminal it answers in words, and with --json or in a script as JSON
```

## check

```text
Usage: codelapse check <command>

Run the tests in this folder and show their output. If they fail, say what changed since they last passed. Ends with their exit code. --json answers with JSON; --silent prints nothing
```

## setup

```text
Usage: codelapse setup [command]

Save a command that runs in each new worktree and copy, such as "npm install"

Options:
  --off                      Run nothing from now on
  --run                      Run it now, in the folder you are in
```

## api

```text
Usage: codelapse api [method]

Call one method of the API with JSON

Options:
  -d, --data <json>          What to give the method
  --list                     Show all methods and the data they take
```

## batch

```text
Usage: codelapse batch <file>

Run a list of API calls from a JSON file
```

## serve

```text
Usage: codelapse serve

Answer API calls on standard input, one JSON object a line

Options:
  --workspace <folder>       Use exactly this folder
  --settings <json>          Settings that win over all others
```

## watch

```text
Usage: codelapse watch

Print a line whenever snapshots are added or removed

Options:
  --events <events>          Only "snapshots" at the moment
```

## snapshot

### snapshot create

```text
Usage: codelapse snapshot create [description]

Create a new snapshot

Options:
  -t, --tags <tags>          Comma-separated tags
  -n, --notes <notes>        Snapshot notes
  -r, --task-ref <ref>       Task reference
  -f, --favorite             Mark as favorite
  -s, --selective            Save only the files named with --files
  --files <files>            Comma-separated files or folders
  --if-changed               Do nothing when the last snapshot already has all of it
```

### snapshot list

```text
Usage: codelapse snapshot list

List all snapshots

Options:
  -t, --tags <tags>          Only snapshots with all these tags
  -f, --favorites            Only favorites
  -l, --limit <number>       Show at most this many, newest kept
  --since <date>             Only since a date (2026-01-31, today, 1h, 2d, 1w)
  --until <date>             Only up to a date
  --search <text>            Only with this in the description, notes or tags
  --file <file>              Only snapshots that hold this file or folder
```

### snapshot show

```text
Usage: codelapse snapshot show <id>

Show a snapshot and its files

Options:
  --files                    Also list what changed since the snapshot before it
  --content <file>           Also show one file
```

### snapshot restore

```text
Usage: codelapse snapshot restore <id>

Restore a snapshot

Options:
  --backup                   Always take a backup snapshot first
  --files <files>            Only these comma-separated files or folders
  --dry-run                  Only show what would change
  -y, --yes                  Accepted for older scripts; there is no question to skip
```

### snapshot delete

```text
Usage: codelapse snapshot delete <id>

Delete a snapshot

Options:
  -y, --yes                  Accepted for older scripts; there is no question to skip
  --force                    Accepted for older scripts; snapshots no longer depend on each other
```

### snapshot compare

```text
Usage: codelapse snapshot compare <id1> <id2>

Compare two snapshots

Options:
  --files                    Leave out the line-by-line differences
```

### snapshot navigate

```text
Usage: codelapse snapshot navigate <direction>

Move to the previous or next snapshot, without changing files
```

### snapshot edit

```text
Usage: codelapse snapshot edit <id>

Change a snapshot's description, tags or notes

Options:
  -d, --description <text>   New description
  -t, --tags <tags>          Comma-separated tags, replacing the old ones
  -n, --notes <notes>        New notes
  -r, --task-ref <ref>       New task reference
  -f, --favorite             Mark as favorite
  --no-favorite              Remove the favorite mark
```

## files

### files list

```text
Usage: codelapse files list <snapshotId>

List the files in a snapshot

Options:
  --changed-only             Only files that changed since the snapshot before it
  --content                  Also show what is in them
  --pattern <text>           Only files with this in their path
  --sort-by <field>          path, size or modified
  --sort-order <order>       asc or desc
```

### files show

```text
Usage: codelapse files show <snapshotId> <filePath>

Show one file from a snapshot

Options:
  --no-content               Leave out what is in it
  --no-metadata              Accepted for older scripts
  --no-syntax                Accepted for older scripts
  --no-line-numbers          Accepted for older scripts
  --context <lines>          Accepted for older scripts
```

### files compare

```text
Usage: codelapse files compare <id1> <id2> <filePath>

Compare one file in two snapshots

Options:
  -c, --context <lines>      Unchanged lines to show around a change (default 3)
  --ignore-whitespace        Lines that differ only in spaces are the same
  --side-by-side             Accepted for older scripts
```

### files restore

```text
Usage: codelapse files restore <snapshotId> <filePath>

Restore one file

Options:
  --to <path>                Write it here instead
  --no-backup                Do not keep a copy of the file that is replaced
  -f, --force                Accepted for older scripts; there is no question to skip
```

### files history

```text
Usage: codelapse files history <filePath>

Show what happened to a file in each snapshot

Options:
  -l, --limit <number>       Show at most this many (default 50)
  --since <date>             Only since a date (2026-01-31, today, 1h, 2d, 1w)
  --content                  Also show what was in it
  --sort-order <order>       asc or desc (default)
```

### files export

```text
Usage: codelapse files export <snapshotId> <filePath> <outputPath>

Write one file from a snapshot somewhere in the workspace

Options:
  --format <format>          original or json
  --metadata                 With json: also its size, date and state
```

## filter

### filter favorites

```text
Usage: codelapse filter favorites

Show the favorites

Options:
  -l, --limit <number>       Show at most this many
  --offset <number>          Leave out this many first
```

### filter tags

```text
Usage: codelapse filter tags <tags>

Show snapshots with all these comma-separated tags

Options:
  -l, --limit <number>       Show at most this many
  --offset <number>          Leave out this many first
```

### filter date

```text
Usage: codelapse filter date <range>

Show snapshots since a date, or in a range such as 2026-01-01..2026-02-01

Options:
  -l, --limit <number>       Show at most this many
  --offset <number>          Leave out this many first
```

### filter file

```text
Usage: codelapse filter file <file-path>

Show snapshots that hold a file or folder

Options:
  -l, --limit <number>       Show at most this many
  --offset <number>          Leave out this many first
```

### filter favorite

```text
Usage: codelapse filter favorite <snapshot-id>

Mark a snapshot as favorite, or remove the mark
```

### filter edit-tags

```text
Usage: codelapse filter edit-tags <snapshot-id> <tags>

Replace a snapshot's tags
```

### filter edit-notes

```text
Usage: codelapse filter edit-notes <snapshot-id> <notes>

Replace a snapshot's notes
```

### filter edit-task

```text
Usage: codelapse filter edit-task <snapshot-id> <task-ref>

Replace a snapshot's task reference
```

## git

### git info

```text
Usage: codelapse git info

Show the branch, commit and remote
```

### git branches

```text
Usage: codelapse git branches

List the branches
```

### git branch

```text
Usage: codelapse git branch <name>

Create a branch

Options:
  -c, --checkout             Also switch to it
```

### git checkout

```text
Usage: codelapse git checkout <name>

Switch to a branch
```

### git delete-branch

```text
Usage: codelapse git delete-branch <name>

Delete a branch

Options:
  -f, --force                Also when it is not merged
```

### git commit

```text
Usage: codelapse git commit <snapshot-id>

Make a git commit from a snapshot

Options:
  -m, --message <message>    Commit message
  -b, --branch <name>        Create a new branch for the commit
  -u, --include-untracked    Also files git does not track yet
  -p, --push                 Push the commit
```

### git auto-commit

```text
Usage: codelapse git auto-commit <operation>

Take a snapshot before a git operation

Options:
  -d, --description <text>   Snapshot description
  -u, --include-untracked    Only recorded in the notes
```

### git compare

```text
Usage: codelapse git compare <snapshot-id> <commit-hash>

Compare a snapshot with a commit

Options:
  -f, --files                Also count lines and list the files by kind of change
```

### git changes

```text
Usage: codelapse git changes

List files that differ from the last commit
```

### git log

```text
Usage: codelapse git log

List the last commits

Options:
  -l, --limit <number>       How many (default 10)
```

### git install-hooks

```text
Usage: codelapse git install-hooks

Take a snapshot before every rebase, merge and push

Options:
  --upgrade                  Only renew the hooks that are installed, after CodeLapse moved
```

### git uninstall-hooks

```text
Usage: codelapse git uninstall-hooks

Remove what install-hooks added
```

## worktree

### worktree add

```text
Usage: codelapse worktree add <path> [branch]

Make a git worktree, on a new branch unless the branch exists

Options:
  --from <commit>            Where a new branch starts (default: here)
  -d, --detach               Use no branch
  -i, --include <paths>      Also copy these, which git does not track, such as .env
  --no-packages              Do not copy the installed packages
  --no-setup                 Do not run the setup command
```

### worktree list

```text
Usage: codelapse worktree list

List the worktrees, and removed ones that can come back

Options:
  -d, --details              Also show the size, ignored files and, for a worktree, whether its work is merged
```

### worktree remove

```text
Usage: codelapse worktree remove <path>

Remove a worktree, but not its branch. What exists only there is kept for 30 days

Options:
  -f, --force                Also with work that is not committed, which is kept too
  --no-backup                Delete it for good, also what exists only there
```

### worktree restore

```text
Usage: codelapse worktree restore [path]

Bring a removed worktree back (default: the last one)

Options:
  --path <folder>            Where to put it (default: where it was)
```

### worktree forget

```text
Usage: codelapse worktree forget <path>

Delete for good what was kept of a removed worktree
```

### worktree prepare

```text
Usage: codelapse worktree prepare

Keep worktrees ready, so that the next ones take no time

Options:
  -c, --count <number>       How many; 0 stops it (default 1)
  -i, --include <paths>      Also copy these, which git does not track, such as .env
  --no-packages              Do not copy the installed packages
```

### worktree tidy

```text
Usage: codelapse worktree tidy

Delete removed worktrees and make missing spares now
```

## copy

### copy add

```text
Usage: codelapse copy add <name>

Make a copy of the project, in which an agent can work alone

Options:
  --from <snapshot>          Begin with this snapshot (default: the files as they are now)
  --path <folder>            Where to put it (default: <project>-copies/<name>, next to the project)
  -i, --include <paths>      Also copy these, which snapshots leave out, such as .env
  --no-packages              Do not copy the installed packages
  --no-setup                 Do not run the setup command
```

### copy list

```text
Usage: codelapse copy list

List the copies, what was done in each, and which files several of them changed

Options:
  -d, --details              Also show the size, ignored files and, for a worktree, whether its work is merged
```

### copy compare

```text
Usage: codelapse copy compare [name]

Show what was changed in a copy, file by file, and by which agent

Options:
  --content                  Also show the text that each file had before
```

### copy merge

```text
Usage: codelapse copy merge [name]

Bring the work in a copy into the project, unless both changed the same lines

Options:
  --dry-run                  Only show what would change
```

### copy update

```text
Usage: codelapse copy update [name]

Bring what is new in the project into a copy, with both versions where they clash

Options:
  --dry-run                  Only show what would change
```

### copy take

```text
Usage: codelapse copy take [name]

Bring what was done in another copy so far into this one, before either is merged

Options:
  --copy <name>              Which copy gets it (default: the one this is run in)
  --dry-run                  Only show what would change
```

### copy settle

```text
Usage: codelapse copy settle <file>

Solve a conflict in a copy by taking the version of one side

Options:
  --keep <side>              "copy" for the version it had, "project" for the other one
  --copy <name>              Which copy (default: the one this is run in)
```

### copy remove

```text
Usage: codelapse copy remove <name>

Remove a copy, unless it has work that is not in the project. What exists only there is kept for 30 days

Options:
  -f, --force                Also with work that is not in the project, which is kept too
  --no-backup                Delete it for good, also what exists only there
```

### copy restore

```text
Usage: codelapse copy restore [name]

Bring a removed copy back (default: the last one)

Options:
  --as <name>                Give it another name
  --path <folder>            Where to put it (default: where it was)
```

### copy forget

```text
Usage: codelapse copy forget <name>

Delete for good what was kept of a removed copy
```

### copy prepare

```text
Usage: codelapse copy prepare

Keep copies ready, so that the next ones take almost no time

Options:
  -c, --count <number>       How many; 0 stops it (default 1)
  -i, --include <paths>      Also copy these, which snapshots leave out, such as .env
  --no-packages              Do not copy the installed packages
```

### copy tidy

```text
Usage: codelapse copy tidy

Delete what stopped commands left, and make missing spare copies now
```

## agent

### agent setup

```text
Usage: codelapse agent setup <agents>

Save every step of claude, codex, copilot or grok in this project
```

### agent remove

```text
Usage: codelapse agent remove <agents>

Stop saving the steps of these agents
```

### agent steps

```text
Usage: codelapse agent steps

List the steps of agents

Options:
  -l, --limit <number>       Show at most this many, newest kept (default 20)
  --session <id>             Only steps of this session
  --file <file>              Only steps that changed this file or folder
```

### agent undo

```text
Usage: codelapse agent undo <step>

Undo a step or a request by its ID, or the "last" step, and keep all other changes

Options:
  --turn                     Also undo the other steps for the same message of the user
  --dry-run                  Only show what would change
  --skip-conflicts           Leave files alone where the step cannot be told from later edits
```

### agent requests

```text
Usage: codelapse agent requests

List what you asked agents for, their answers and what changed

Options:
  -l, --limit <number>       Show at most this many, newest kept (default 20)
  --file <file>              Only requests for which this file or folder changed
```

### agent forget

```text
Usage: codelapse agent forget <request>

Delete a saved request by its ID, or "all" of them, and keep the snapshots
```

### agent hook

```text
Usage: codelapse agent hook <agent>

What the hooks run. It reads JSON, tells agents in copies what others change, and after a failed test what changed since they last passed
```

## link

### link serve

```text
Usage: codelapse link serve

Run the server that the computers meet on, until it is stopped

Options:
  --port <number>            Where it listens (default 7420)
  --bind <address>           Listen only on this address of the computer (default 0.0.0.0)
  --data <folder>            Where it keeps what is encrypted
  --address <url>            How others reach it, if it is behind a proxy, such as https://link.example.com
  --max-mb <number>          Room for each linked project (default 1000)
```

### link create

```text
Usage: codelapse link create <server>

Link this project, with the address that "link serve" shows

Options:
  --name <name>              What the others call this computer (default: its own name)
  --no-requests              Do not send what you ask your agents for, only the files they change
```

### link join

```text
Usage: codelapse link join <code>

Link this project with one on another computer, with the code from there

Options:
  --name <name>              What the others call this computer (default: its own name)
  --no-requests              Do not send what you ask your agents for, only the files they change
```

### link code

```text
Usage: codelapse link code

Show the code again that another computer needs to join
```

### link status

```text
Usage: codelapse link status

Show the other computers, what they changed, and whether the link works
```

### link take

```text
Usage: codelapse link take [computer]

Bring what was done on another computer so far into this project

Options:
  --dry-run                  Only show what would change
```

### link sync

```text
Usage: codelapse link sync

Send and get what is new now, without the program in the background
```

### link run

```text
Usage: codelapse link run

Keep the link up to date until this is stopped (agents start it by themselves)

Options:
  --idle                     Stop after two hours in which nothing changed
```

### link leave

```text
Usage: codelapse link leave

End the link on this computer, and delete what it sent from the server
```

## rules

### rules list

```text
Usage: codelapse rules list

List the rules
```

### rules add

```text
Usage: codelapse rules add <pattern> <interval>

Add a rule; the interval is in minutes

Options:
  -d, --description <text>   What the rule is for
  -t, --tags <tags>          Comma-separated tags
  --disabled                 Do not use it yet
```

### rules update

```text
Usage: codelapse rules update <rule-id>

Change a rule; its id is its pattern

Options:
  -p, --pattern <pattern>    New pattern
  -i, --interval <minutes>   New interval
  -d, --description <text>   New description
  -t, --tags <tags>          New comma-separated tags
  --enabled                  Use the rule
  --disabled                 Stop using the rule
```

### rules remove

```text
Usage: codelapse rules remove <rule-id>

Remove a rule
```

### rules toggle

```text
Usage: codelapse rules toggle <rule-id>

Turn a rule on or off
```

### rules test

```text
Usage: codelapse rules test <pattern>

Show which files a pattern matches

Options:
  --path <path>              Test only this path, which need not exist
```

## config

### config get

```text
Usage: codelapse config get [key]

Show the settings, or one of them
```

### config set

```text
Usage: codelapse config set <key> <value>

Change a setting
```

### config reset

```text
Usage: codelapse config reset [key]

Set everything, or one setting, back to its default
```

### config list

```text
Usage: codelapse config list

List all settings and their defaults
```

### config validate

```text
Usage: codelapse config validate

Check the settings
```

### config export

```text
Usage: codelapse config export <file-path>

Write the settings to a file, without keys and tokens

Options:
  -f, --format <format>      json or yaml
```

### config import

```text
Usage: codelapse config import <file-path>

Read the settings from a file

Options:
  --merge                    Keep the settings the file does not have
```

## workspace

### workspace info

```text
Usage: codelapse workspace info

Show the workspace folder and its settings
```

### workspace state

```text
Usage: codelapse workspace state

Show what is open in the editor (needs VS Code)
```

### workspace files

```text
Usage: codelapse workspace files

List open and unsaved files (needs VS Code)

Options:
  --changed                  Only unsaved files
```

## utility

### utility validate

```text
Usage: codelapse utility validate <id>

Check that a snapshot is complete and undamaged
```

### utility export

```text
Usage: codelapse utility export <id>

Write a whole snapshot to one file

Options:
  -f, --format <format>      json or zip
  -o, --output <path>        Where in the workspace (default: .snapshots/exports)
```

## diagnostics

### diagnostics run

```text
Usage: codelapse diagnostics run

Check the snapshots, the settings and git

Options:
  --no-system                Leave out what system this is
  --no-snapshots             Do not read the snapshots
  --no-git                   Do not look at git
  --no-config                Do not check the settings
```

### diagnostics system

```text
Usage: codelapse diagnostics system

Show the version, the system and the space used
```

### diagnostics health

```text
Usage: codelapse diagnostics health

Give the state of everything as one score

Options:
  --no-performance           Accepted for older scripts
  --no-connectivity          Do not look at git
  --no-storage               Do not read the snapshots
```

### diagnostics performance

```text
Usage: codelapse diagnostics performance

Show timings, from VS Code

Options:
  --no-history               Leave out earlier timings
  --time-range <range>       1h, 6h or 1d
```

### diagnostics logs

```text
Usage: codelapse diagnostics logs

Show the log of the extension

Options:
  -l, --lines <number>       How many (default 100)
  --level <level>            error, warn, info or debug
  --since <time>             Only since a time (1h, 2d)
  -f, --follow               Keep printing new lines
```

### diagnostics clear-logs

```text
Usage: codelapse diagnostics clear-logs

Empty the log of the extension

Options:
  --older-than <time>        Only lines older than this
  --level <level>            Only lines of this level
```

## store

### store stats

```text
Usage: codelapse store stats

Show how many snapshots there are and the space they use
```

### store verify

```text
Usage: codelapse store verify

Check every stored byte
```

### store cleanup

```text
Usage: codelapse store cleanup

Free space no snapshot uses

Options:
  --to-limit                 Also delete old snapshots above the limits in the settings
```

## search

### search query

```text
Usage: codelapse search query <query>

Search the code of all snapshots

Options:
  -l, --limit <number>       Limit results (default 20)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  -m, --mode <text>          semantic, behavioral, pattern or hybrid (default semantic)
  --no-explanations          Leave out why something was found
  --no-relationships         Leave out related code
  --no-quality               Leave out quality metrics
  -c, --context <number>     Lines to show around a result (default 5)
  -r, --ranking <text>       relevance, quality, recency or usage (default relevance)
  --max-per-file <number>    Most results from one file
  --no-diversify             Do not spread results over files
  --complexity-min <number>  Lowest complexity
  --complexity-max <number>  Highest complexity
  --quality-min <number>     Lowest quality
  --semantic-types <text>    Only these kinds of code, such as function,class
  --patterns <text>          Only with these design patterns
  --exclude-smells <text>    Not with these code smells
  --domains <text>           Only from these business domains
```

### search behavioral

```text
Usage: codelapse search behavioral <description>

Search by what code does

Options:
  -l, --limit <number>       Limit results (default 20)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  --no-relationships         Leave out related code
  -c, --context <number>     Lines to show around a result (default 5)
  --complexity-min <number>  Lowest complexity
  --complexity-max <number>  Highest complexity
  --quality-min <number>     Lowest quality
  --semantic-types <text>    Only these kinds of code, such as function,class
  --patterns <text>          Only with these design patterns
  --exclude-smells <text>    Not with these code smells
  --domains <text>           Only from these business domains
```

### search pattern

```text
Usage: codelapse search pattern <pattern-type>

Search for a design pattern

Options:
  -l, --limit <number>       Limit results (default 15)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  -c, --context <number>     Lines to show around a result (default 8)
  --complexity-min <number>  Lowest complexity
  --complexity-max <number>  Highest complexity
  --quality-min <number>     Lowest quality
  --semantic-types <text>    Only these kinds of code, such as function,class
  --patterns <text>          Only with these design patterns
  --exclude-smells <text>    Not with these code smells
  --domains <text>           Only from these business domains
```

### search batch

```text
Usage: codelapse search batch <queries-file>

Run several searches from a JSON file

Options:
  --no-parallel              One after the other
  --concurrency <number>     How many at once (default 3)
```

### search index

```text
Usage: codelapse search index

Prepare snapshots for search

Options:
  --all                      Every snapshot (the default)
  --snapshots <text>         Only these comma-separated snapshot ids
  --force                    Has no effect any more
  --purge                    Has no effect any more
```

## search-enhanced

### search-enhanced query

```text
Usage: codelapse search-enhanced query <query>

Search the code of all snapshots

Options:
  -l, --limit <number>       Limit results (default 20)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  -m, --mode <text>          semantic, behavioral, pattern or hybrid (default semantic)
  --no-explanations          Leave out why something was found
  --no-relationships         Leave out related code
  --no-quality               Leave out quality metrics
  -c, --context <number>     Lines to show around a result (default 5)
  -r, --ranking <text>       relevance, quality, recency or usage (default relevance)
  --max-per-file <number>    Most results from one file
  --no-diversify             Do not spread results over files
  --complexity-min <number>  Lowest complexity
  --complexity-max <number>  Highest complexity
  --quality-min <number>     Lowest quality
  --semantic-types <text>    Only these kinds of code, such as function,class
  --patterns <text>          Only with these design patterns
  --exclude-smells <text>    Not with these code smells
  --domains <text>           Only from these business domains
```

### search-enhanced behavioral

```text
Usage: codelapse search-enhanced behavioral <description>

Search by what code does

Options:
  -l, --limit <number>       Limit results (default 20)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  --no-relationships         Leave out related code
  -c, --context <number>     Lines to show around a result (default 5)
```

### search-enhanced pattern

```text
Usage: codelapse search-enhanced pattern <pattern-type>

Search for a design pattern

Options:
  -l, --limit <number>       Limit results (default 15)
  -t, --threshold <number>   Lowest score, from 0 to 1
  --snapshots <text>         Only these comma-separated snapshot ids
  --languages <text>         Only these comma-separated languages
  -c, --context <number>     Lines to show around a result (default 8)
```

### search-enhanced batch

```text
Usage: codelapse search-enhanced batch <queries-file>

Run several searches from a JSON file

Options:
  --no-parallel              One after the other
  --concurrency <number>     How many at once (default 3)
```

## analyze

### analyze chunk

```text
Usage: codelapse analyze chunk <chunk-id>

Analyse a chunk of code

Options:
  -s, --snapshot <text>      Snapshot id
  -t, --type <text>          full, quick or quality (default full)
  --no-relationships         Leave out related code
  --no-quality               Leave out quality metrics
  --no-context               Leave out the surroundings
```

### analyze file

```text
Usage: codelapse analyze file <file-path>

Analyse a file in a snapshot

Options:
  -s, --snapshot <text>      Snapshot id
  -t, --type <text>          full, quick or quality (default full)
  --no-chunks                Leave out its chunks
  --no-metrics               Leave out metrics
  --no-suggestions           Leave out suggestions
```

### analyze quality

```text
Usage: codelapse analyze quality <target>

Measure the quality of code

Options:
  -s, --snapshot <text>      Snapshot id
  -m, --metrics <text>       Only these comma-separated metrics
  --no-recommendations       Leave out recommendations
  --no-trends                Leave out trends
  --threshold <number>       Lowest quality, from 0 to 1 (default 0.7)
```

### analyze relationships

```text
Usage: codelapse analyze relationships <chunk-id>

Show what a chunk depends on and what depends on it

Options:
  --no-transitive            Only direct ones
  -d, --depth <number>       How far to follow them (default 3)
  --no-strength              Do not work out how strong they are
  --types <text>             Only these comma-separated kinds
```

### analyze batch

```text
Usage: codelapse analyze batch <input-file>

Run several analyses from a JSON file

Options:
  --no-parallel              One after the other
  --concurrency <number>     How many at once (default 5)
```

## chunk

### chunk file

```text
Usage: codelapse chunk file <file-path>

Split a file of a snapshot into chunks

Options:
  -s, --snapshot <text>      Snapshot id
  --strategy <text>          semantic, hierarchical or contextAware (default semantic)
  --no-context               Leave out the surroundings
```

### chunk snapshot

```text
Usage: codelapse chunk snapshot <snapshot-id>

Split a whole snapshot into chunks

Options:
  --strategy <text>          semantic, hierarchical or contextAware (default semantic)
  --patterns <text>          Only files that match these comma-separated patterns
  --exclude-tests            Leave out tests
```

### chunk list

```text
Usage: codelapse chunk list <snapshot-id>

List the chunks of a snapshot

Options:
  -f, --file <text>          Only from this file
  --types <text>             Only these kinds of code
  --quality-min <number>     Lowest quality
  --complexity-min <number>  Lowest complexity
  --complexity-max <number>  Highest complexity
  --patterns <text>          Only with these design patterns
  --exclude-smells <text>    Not with these code smells
  -p, --page <number>        Page number (default 1)
  -l, --limit <number>       Results on a page (default 50)
  --sort <text>              startLine, quality, complexity or type (default startLine)
  --order <text>             asc or desc (default asc)
```

### chunk metadata

```text
Usage: codelapse chunk metadata <chunk-id>

Show the details of a chunk

Options:
  --no-relationships         Leave out related code
  --no-quality               Leave out quality metrics
  --no-context               Leave out the surroundings
  --context-radius <number>  Lines to show around it (default 5)
```

### chunk context

```text
Usage: codelapse chunk context <chunk-id>

Show what is around a chunk

Options:
  -r, --radius <number>      Lines to show around it (default 5)
  --no-file-context          Leave out the file
  --no-architectural         Leave out the architecture
  --no-business              Leave out the business side
```

### chunk dependencies

```text
Usage: codelapse chunk dependencies <chunk-id>

Show what a chunk depends on

Options:
  --no-transitive            Only direct ones
  -d, --depth <number>       How far to follow them (default 3)
  --no-strength              Do not work out how strong they are
  --types <text>             Only these comma-separated kinds
```
