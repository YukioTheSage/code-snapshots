# Roadmap

What is not done yet. What is done is in the [changelog](../CHANGELOG.md), and there are no dates.
[Open an issue](https://github.com/YukioTheSage/code-snapshots/issues) if something matters to you
or is missing here.

CodeLapse should stay simple: easy to start with, quick, next to Git and not in place of it.

## Before the next release

- Run all tests on macOS. The program has only been compiled for it.
- Test and time worktrees on Windows and macOS.
- Test and time `codelapse copy` on Windows and macOS.
- Try `codelapse agent` in Grok Build itself, which was called Cursor, and with all agents on Windows and macOS.
- Try the new panel, with copies for agents, and the search page in VS Code itself on Windows and macOS.
- Try the notes between agents in copies with real models, and on Windows and macOS.
- Try `codelapse link` on two real computers, on Windows and macOS, and with real models.

## Next

- Show the link with other computers in VS Code. `codelapse link` does it in a terminal.
- Tell agents in copies what happens on other computers.
- Compare any two snapshots in VS Code. The command line can.
- Compare a snapshot with a commit in VS Code. The command line can.
- Show the steps of agents in VS Code, and undo them there.
- Show the request behind a line in VS Code. `codelapse why` does it in a terminal.
- Keep the requests from a copy when it is merged.
- Hand a task over to another agent, with what was asked, tried and undone.
- Keep the filter of the list when a project is opened again.
- Take a snapshot when you switch to another Git branch.
- Take a snapshot when many lines have changed.
- Read an exported snapshot back in. `codelapse utility export` only writes them.

## Ideas

- Examples for GitLab CI, Azure DevOps and other build services.
- A container image with the command line.
- Webhooks for other tools.
