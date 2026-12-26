# Contributing to CodeLapse

Thank you for helping. Bug reports, ideas, better texts and code are all welcome. Please follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

- **Something is wrong, or you have an idea:** look for it in the
  [issues](https://github.com/YukioTheSage/code-snapshots/issues), and open one if it is not there.
- **A security problem:** do not open an issue. See the [Security Policy](SECURITY.md).
- **A larger change:** open an issue first, so that nobody works on something that will not fit.

If you work with an AI agent, it finds its rules in [AGENTS.md](AGENTS.md). You are responsible for
what it writes: read it, and run it, before you send it.

## Set up

You need:

- [Node.js](https://nodejs.org) 22 or higher (the npm package itself runs on 18.15.0)
- [Rust](https://rustup.rs) 1.95 or higher, and a C compiler
- VS Code 1.85.0 or higher
- Git

```bash
git clone https://github.com/YOUR_NAME/code-snapshots.git
cd code-snapshots
npm ci
cargo build --release --manifest-path native/codelapse/Cargo.toml
```

Open the folder in VS Code and press `F5`. A second window opens with your version of the extension,
which runs the program you have just built. The command line is
`native/codelapse/target/release/codelapse`.

The [Developer Guide](docs/DEVELOPER_GUIDE.md) shows how the parts fit together, and
[the README of the program](native/codelapse/README.md) how snapshots are stored.

## Test

The extension:

```bash
npm run check-types
npm run lint:budget      # the number of warnings may only fall
npm run format:check
npx jest --runInBand --forceExit
npm run test:integration # inside a real VS Code
```

The program and the npm package:

```bash
cd native/codelapse
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
node --test test/*.test.mjs
cd ../../cli && npm test
```

The checks on GitHub use Rust 1.97.0. A newer `clippy` can complain about code you did not touch; use
`cargo +1.97.0 clippy` then.

If you change how files are saved, restored or deleted, also run the
[crash tests](native/codelapse/README.md#test). They stop the program at every step and look for lost
files.

If you change a command or its help, write the pages about it again:

```bash
node cli/docs.mjs native/codelapse/target/release/codelapse
```

`npm run format` and `npm run lint:fix` correct most style problems in TypeScript, and `cargo fmt` in
Rust.

## Send a change

1. Make a branch: `git checkout -b fix/short-name`.
2. Change one thing, with a test that fails without it.
3. Change the guide that describes it, and add a line under "Unreleased" in `CHANGELOG.md` if users
   will notice. [Writing for CodeLapse](docs/STYLE_GUIDE.md) says how.
4. Open a pull request. Say what changes for users, and what you tested on which system.

Keep in mind:

- Nobody may lose files because of CodeLapse. What a restore replaces is saved first.
- Everything about snapshots belongs in the program, so that the extension and the command line stay
  the same.
- Nothing may be sent over the network without a clear yes from the user, and no key may be logged.

Maintainers release new versions with the [release guide](docs/RELEASING.md).
