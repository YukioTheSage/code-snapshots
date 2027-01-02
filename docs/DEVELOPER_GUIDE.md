# CodeLapse developer guide

How the parts fit together and where to change what. For setting up, testing and
sending a change, see [CONTRIBUTING.md](../CONTRIBUTING.md). AI agents get their rules
from [AGENTS.md](../AGENTS.md).

## The parts

```text
VS Code extension (src/, TypeScript)      codelapse-cli (cli/, starts the program)
        │  one line of JSON per call               │  arguments
        ▼                                          ▼
      the codelapse program (native/codelapse, Rust)
                        │
                        ▼
               .snapshots/store in the project
```

One program does everything that reads or writes snapshots. The extension and
the command line therefore cannot disagree about what a snapshot is, and a fix
in the program fixes both. [Its README](../native/codelapse/README.md) explains
the store, saving, restoring and the crash safety.

| Folder | Holds |
| --- | --- |
| `src/` | The extension |
| `native/codelapse/` | The program |
| `cli/` | The npm package that starts the program, and the command line guides |
| `native/vsix/` | Makes the extension's packages, one per system |
| `test/suite/` | Tests that run inside VS Code |

## The extension

| File | Does |
| --- | --- |
| `extension.ts` | Starts and connects everything |
| `engine.ts` | Finds the program, runs one per workspace and asks it things |
| `snapshotManager.ts` | Snapshots for the rest of the extension, with an event when they change |
| `commands/` | The commands, by what they are for. `register()` in `context.ts` names them and shows what fails |
| `editorDecorator.ts`, `statusBarController.ts` | The marks in the editor, and the status bar item |
| `changeNotifier.ts`, `intervalSnapshots.ts` | The reminder, and automatic snapshots |
| `gitHooks.ts` | Installs the Git hooks and renews them after an update |
| `terminalCommand.ts` | Makes `codelapse` work in the terminals of VS Code |
| `config.ts`, `configSource.ts` | Settings, and where each value comes from |
| `ui/snapshotPanel.ts`, `snapshotList.ts`, `pendingChanges.ts` | The panel in the sidebar: the view, what is in its list, and which files are in no snapshot yet |
| `ui/copies.ts`, `commands/copy.ts` | Copies for agents: what is in each, kept up to date while the panel is open, and the commands for them |
| `panel/` | The page in that panel. It runs in a browser and is bundled into `dist/panel` |
| `ui/describeSnapshot.ts` | How names, times and changes are written, the same everywhere |
| `ui/snapshotInput.ts`, `filterPicker.ts` and other pickers | What the commands ask |
| `ui/semanticSearchWebview.ts` | The search page |
| `services/semanticSearchService.ts` and others | Search, chunks and analysis (experimental) |
| `services/cliConnectorService.ts` | Answers `codelapse search` and the other commands that need VS Code |

**Asking the program.** `ProgramEngine` starts `codelapse serve` with the first
question. It is started again if it stops, and stops with the extension. Use
`snapshotManager.ask(method, data)`; `codelapse api --list` shows the methods and
their data. A new method is a line in the table in
`native/codelapse/src/cli/api.rs`.

**Which program.** `findProgram()` takes the first of `CODELAPSE_BIN`, `bin/` in
the extension, and `native/codelapse/target/release/`. So after `cargo build
--release`, F5 runs your own build.

**Restoring.** The program compares and writes files. The extension shows the
preview, asks for confirmation, refuses to overwrite unsaved editors without a
yes, and reloads open editors afterwards.

### How the extension should feel

These keep it consistent:

- A command about a snapshot uses the row it was started from, or lets people
  pick one. So all of them work from the Command Palette.
- Ask at most one question, and only before something that is hard to undo. Closing
  a question always means no.
- What went well is said in the status bar (`showDone`). A pop-up is only for a
  failure, or when there is a choice to make.
- Colors and icons are the ones of VS Code, and everything they say is also in
  words for screen readers.
- A snapshot has at most three buttons, and the last one opens its menu. They never
  cover its name.
- What people do most is always in sight: saving a snapshot, and what is in none.

### More about the extension

**Settings.** What is set in VS Code wins, then `.vscode/codelapse.json`, then the
default. The program gets the settings of VS Code when it starts, and is started
again when they change.

**API keys** are only kept in the `SecretStorage` of VS Code
(`services/credentialsManager.ts`). They are never logged or put in a snapshot.

**The panel.** The page in the sidebar only draws. The extension sends it what to
show, and a click sends back the name of a command, which must be in
`PAGE_COMMANDS`. `panel/messages.ts` has the types of both. Text goes in as text,
never as HTML, and all colors come from the theme. We use a page and not a tree of
VS Code, because a tree has one line for each row, and cuts off the time and tags.
The price is that the first look at it takes about a quarter of a second longer.

**Search in the page.** The search view is a webview with a content security
policy. Everything shown in it is escaped, and it only takes messages with a known
name.

## The connector

When it starts, the extension opens a named pipe or socket and writes its address
and a new key to `.vscode/codelapse-connection.json`. The program reads that file
for the commands that need VS Code. Command line versions before 3 use the same
connector for everything, so its methods for snapshots stay. The file is never put
in a snapshot, and must not be committed.

## Tests

| Run | Checks |
| --- | --- |
| `npx jest --runInBand --forceExit` | The extension, with a stand-in for VS Code |
| `npm run test:integration` | The extension inside a real VS Code |
| `node --test test/*.test.mjs` in `native/codelapse` | The program |
| `npm test` in `cli` | The npm package |

`npm run lint:budget` fails when there are more lint warnings than before. Lower
the number in `src/__tests__/deadCodeBudget.test.ts` when you remove some.
