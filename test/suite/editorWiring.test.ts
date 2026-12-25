import * as assert from "assert";
import * as fs from "fs";
import * as path from "path";
import * as vscode from "vscode";
import { detachWorkspace } from "./detach";

const EXPECTED_ID = process.env.CODELAPSE_EXPECTED_ID as string;
const FIXTURE_ROOT = process.env.CODELAPSE_FIXTURE_ROOT as string;
const APP_REL = "src/app.ts";
const APP_FILE = path.join(FIXTURE_ROOT ?? "", APP_REL);
/** How long the marks in the editor wait for someone to stop typing. */
const TYPING_PAUSE_MS = 500;

const delay = (ms: number) =>
  new Promise<void>((resolve) => setTimeout(resolve, ms));

async function waitFor(check: () => boolean, what: string): Promise<void> {
  const deadline = Date.now() + 15000;
  while (!check()) {
    assert.ok(Date.now() < deadline, `waited too long: ${what}`);
    await delay(50);
  }
}

/**
 * The status bar and the marks in the editor follow what happens. VS Code tells
 * nobody which marks an editor has, so this looks at what the program is asked:
 * the snapshot, the file and the text. A person has to look at the colors.
 */
suite("editor wiring", function () {
  this.timeout(60000);

  let api: any;
  let manager: any;
  let statusBarItem: any;
  /** What the program was asked for the marks. */
  let asked: { id: string; file: string; text: string }[];

  async function take(description: string): Promise<string> {
    const outcome = await api.takeSnapshot({ description, silent: true });
    assert.ok(outcome.success, JSON.stringify(outcome));
    return outcome.snapshot.id;
  }

  async function deleteAll(): Promise<void> {
    for (const { id } of await api.getSnapshots()) {
      await api.deleteSnapshot(id, { skipConfirm: true });
    }
  }

  suiteSetup(async () => {
    await (vscode.extensions.getExtension(EXPECTED_ID) as any).activate();
    api = await vscode.commands.executeCommand("vscode-snapshots.getApi");
    manager = api.testHooks.snapshotManager;
    statusBarItem = api.testHooks.statusBarController.statusBarItem;
    // A restore of an earlier suite can have deleted it.
    fs.mkdirSync(path.dirname(APP_FILE), { recursive: true });
    fs.writeFileSync(APP_FILE, "one\ntwo\n");
    await vscode.commands.executeCommand("workbench.action.closeAllEditors");
    await deleteAll();
    const original = manager.getChangedLines;
    manager.getChangedLines = (id: string, file: string, text: string) => {
      asked.push({ id, file, text });
      return original.call(manager, id, file, text);
    };
  });

  setup(() => {
    asked = [];
  });

  suiteTeardown(async () => {
    delete manager.getChangedLines;
    await vscode.commands.executeCommand("workbench.action.closeAllEditors");
    await deleteAll();
  });

  test("the status bar offers a first snapshot, and then says how old it is", async () => {
    assert.strictEqual(statusBarItem.text, "$(history) Take Snapshot");
    assert.strictEqual(statusBarItem.command, "vscode-snapshots.takeSnapshot");
    await take("wiring-1");
    assert.strictEqual(statusBarItem.text, "$(history) now");
    assert.strictEqual(statusBarItem.command, "codelapseSnapshots.focus");
  });

  test("the hover text says which snapshot the files are at", async () => {
    const [{ id: first }] = manager.getSnapshots();
    await take("wiring-2");
    const says = (text: string) =>
      assert.ok(
        statusBarItem.tooltip.value.includes(text),
        statusBarItem.tooltip.value,
      );
    says("(2 of 2)");
    await detachWorkspace(manager);
    says("at no snapshot");
    await manager.applySnapshotRestore(first);
    says("(1 of 2)");
  });

  test("the marks compare the open file with the snapshot the files are at", async () => {
    const document = await vscode.workspace.openTextDocument(APP_FILE);
    const editor = await vscode.window.showTextDocument(document);
    const current = manager.getActiveSnapshot().id;
    await waitFor(() => asked.length > 0, "the marks of an opened file");
    assert.deepStrictEqual(asked[0], {
      id: current,
      file: APP_REL,
      text: document.getText(),
    });

    // The restore before this can still cause marks, which are not for the edit.
    await delay(TYPING_PAUSE_MS);
    asked = [];
    const editedAt = Date.now();
    await editor.edit((edit) =>
      edit.insert(new vscode.Position(0, 0), "new\n"),
    );
    await waitFor(() => asked.length > 0, "the marks of an edited file");
    assert.ok(Date.now() - editedAt >= TYPING_PAUSE_MS - 100);
    assert.ok(asked[0].text.startsWith("new"), "it compared an older text");

    asked = [];
    await document.save();
    const id = await take("wiring-3");
    await waitFor(() => asked.length > 0, "the marks after a snapshot");
    assert.strictEqual(asked[asked.length - 1].id, id);
  });

  test("the marks can be turned off, and then the program is not asked", async () => {
    const settings = vscode.workspace.getConfiguration("vscode-snapshots");
    const turn = (on: boolean | undefined) =>
      settings.update(
        "editor.showChanges",
        on,
        vscode.ConfigurationTarget.Global,
      );
    await turn(false);
    asked = [];
    await take("wiring-4");
    await delay(TYPING_PAUSE_MS);
    assert.deepStrictEqual(asked, []);
    await turn(undefined);
    await waitFor(() => asked.length > 0, "the marks after turning them on");
  });

  test("nothing is compared without an open file", async () => {
    await vscode.commands.executeCommand("workbench.action.closeAllEditors");
    await waitFor(() => !vscode.window.activeTextEditor, "a closed editor");
    asked = [];
    await take("wiring-5");
    await delay(TYPING_PAUSE_MS);
    assert.deepStrictEqual(asked, []);
  });
});
