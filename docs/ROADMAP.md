# Roadmap

What is not done yet. What is done is in the [changelog](../CHANGELOG.md), and there are no dates.
[Open an issue](https://github.com/YukioTheSage/code-snapshots/issues) if something matters to you
or is missing here.

CodeLapse should stay simple: easy to start with, quick, next to Git and not in place of it.

## Before the next release

- Run all tests on macOS. The program has only been compiled for it.
- Test and time worktrees on Windows and macOS.
- Test and time `codelapse copy` on Windows and macOS.
- Try `codelapse agent` in Cursor itself, and with all agents on Windows and macOS.
- Try the new panel and the search page in VS Code itself on Windows and macOS.

## Next

- Compare any two snapshots in VS Code. The command line can.
- Compare a snapshot with a commit in VS Code. The command line can.
- Show the steps of agents in VS Code, and undo them there.
- Make, merge and remove copies of a project in VS Code.
- Keep the filter of the list when a project is opened again.
- Take a snapshot when you switch to another Git branch.
- Take a snapshot when many lines have changed.
- Read an exported snapshot back in. `codelapse utility export` only writes them.

## Ideas

- Examples for GitLab CI, Azure DevOps and other build services.
- A container image with the command line.
- Webhooks for other tools.
