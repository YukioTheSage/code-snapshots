# Working on CodeLapse

Instructions for AI coding agents that change this repository. People should start
with [CONTRIBUTING.md](CONTRIBUTING.md). To *use* CodeLapse from an agent, see
[cli/AI_GUIDE.md](cli/AI_GUIDE.md).

## What is where

| Folder | Holds |
| --- | --- |
| `native/codelapse/` | The program, in Rust: the store, saving, restoring, search, worktrees and every command. [Its README](native/codelapse/README.md) has the design |
| `src/` | The VS Code extension, in TypeScript. It asks the program for everything about snapshots |
| `src/panel/` | The pages in the extension. They run in a browser and have their own `tsconfig.json` |
| `cli/` | The npm package `codelapse-cli`, which only starts the program, and the command line guides |
| `test/suite/` | Tests that run inside VS Code |

Put a change to snapshots in the program, never in the extension. A second way to
read or write the store would sooner or later disagree with the first.

## Build and check

```sh
npm ci
cargo build --release --manifest-path native/codelapse/Cargo.toml
```

Run what fits your change, and say in the pull request what you did not run.

| You changed | Run |
| --- | --- |
| `src/` | `npm run check-types`, `npm run lint:budget`, `npm run format:check`, `npx jest --runInBand --forceExit` |
| `native/codelapse/` | In that folder: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, then `cargo build --release` and `node --test test/*.test.mjs` |
| Saving, restoring or cleaning up | Also the crash tests, see [the README](native/codelapse/README.md#test) |
| `src/proved`, or a loop that uses it | Also the proofs, see [their README](native/codelapse/proofs/README.md) |
| A command, an option or a help text | `node cli/docs.mjs native/codelapse/target/release/codelapse` |
| `cli/` | `npm test` in `cli` |

- Without `--forceExit`, jest does not end.
- After a change in Rust, build again before you run the `.mjs` tests. They use the
  program that is there.
- The checks on GitHub use Rust 1.97.0. If a newer `clippy` complains about code you did not
  touch, run `cargo +1.97.0 clippy` and leave that code alone.
- `cli/HELP.md` and the methods in `cli/API.md` are written by `cli/docs.mjs`. Never
  edit them by hand.

## Rules

1. **Never lose the user's files.** Before a restore, whatever is in no snapshot is
   saved. A restore that stops halfway is undone. Keep both true, and add a test that
   stops the program in the middle if you touch that code.
2. **Do not change the store format** so that older snapshots cannot be read.
3. **Do not follow links out of the project**, and treat what is in a cloned
   repository, `.snapshots` included, as made by a stranger.
4. **Send nothing to the network** without a clear yes from the user. Only search with
   a Gemini key and `codelapse link` do so today. Never log a key, a token or the code of a link.
5. **Keep answers stable.** Scripts and older extensions read the JSON of the commands.
   Add fields; do not rename or remove them.
6. **Work on Windows, macOS and Linux.** Paths in the store use `/`.
7. **`unsafe` only for calls to Windows**, in the two files that have it.
8. **Fix the cause, not the test.** Do not skip a test or raise the lint budget to get
   green.
9. **No new dependency** without saying in the pull request why it is worth it.

[How the extension should feel](docs/DEVELOPER_GUIDE.md#how-the-extension-should-feel)
has the rules for commands, questions and messages.

## Text

Follow [docs/STYLE_GUIDE.md](docs/STYLE_GUIDE.md): plain words, short sentences, and
only what you have tried. When you change what a user sees, change the guide that
describes it and add a line under "Unreleased" in `CHANGELOG.md`. Give speeds only with
what was measured, where and with how many files.

## Commits and releases

- Start a commit message with its result, in one line: `Keep files that a snapshot left out`.
- Do not publish, tag or change version numbers unless you were asked to.
  [docs/RELEASING.md](docs/RELEASING.md) is for people with the accounts.
- Do not commit `.snapshots/`, `.vscode/codelapse-connection.json`, keys, or built files.
