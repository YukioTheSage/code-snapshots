# Writing for CodeLapse

For every text that people or AI agents read: guides, messages, help and pull requests.

## Say it plainly

- Write short sentences with common words. Many readers do not have English as their first language.
- Start with what the reader wants to do, then how. Reasons come last, if at all.
- Say "you", and use the present: "CodeLapse saves the file".
- One idea in a paragraph. Use a list for steps and choices, a table for looking things up.
- Leave out praise ("powerful", "seamless"), emoji, and what the reader can see anyway.
- Warn only about real losses: files, money, or private code that leaves the computer. Say what
  happens and how to avoid it.

## Use the same words

| Write | Not |
| --- | --- |
| snapshot | checkpoint, save point, version |
| take or save a snapshot | create, capture |
| restore | revert, roll back |
| project, project folder | workspace, unless it is the VS Code term |
| the program | engine, binary, core |
| the extension, VS Code | plugin, VSCode |
| favorite | starred, pinned |

Write a command of VS Code as in the Command Palette, in bold: **CodeLapse: Undo Last Restore**.
Commands, paths, settings and keys go in backticks: `Ctrl+Alt+S`. Headings are in sentence case.

## Be right

- **Run every example** before you write it down, and copy answers from what it printed. Shorten
  them if you like, but do not make up fields.
- **Give a speed with its conditions:** which system, how many files, against what.
- **Say what is not tested.**
- **Write each fact in one place** and link to it from the others.

| About | Is in |
| --- | --- |
| First steps, what CodeLapse is | `README.md` |
| Using the extension, and its settings | `docs/USER_GUIDE.md` |
| Using the command line | `cli/README.md` |
| All commands and options | `cli/HELP.md`, written by `cli/docs.mjs` |
| JSON calls | `cli/API.md`; its table is written by `cli/docs.mjs` |
| Rules for AI agents that use CodeLapse | `cli/AI_GUIDE.md` |
| Rules for AI agents that change this repository | `AGENTS.md` |
| Running a server for linked computers | `docs/LINK_SERVER.md` |
| Git, worktrees, problems | `docs/GIT_COMPANION.md`, `docs/WORKTREES.md`, `docs/TROUBLESHOOTING.md` |
| How the code is built up | `docs/DEVELOPER_GUIDE.md`, `native/codelapse/README.md` |

`cli/README.md`, `HELP.md`, `API.md` and `AI_GUIDE.md` are also in the npm package. Links from them to
anything outside `cli/` must be full addresses.

## Write for AI agents

- Give a rule and its reason in one line. An agent that knows why does the right thing in a case the
  rule does not name.
- Say what to run, which field of the answer to use, and what to do when it fails.
- Say when to stop and ask the user.
- Keep it short. An agent reads all of it each time.

## Before you send it

- [ ] Every command was run, and every link opened.
- [ ] Settings, defaults and command names are as in `package.json`.
- [ ] `CHANGELOG.md` has a line if users will notice the change.
- [ ] A text that is not true any more is gone, not marked as old.
