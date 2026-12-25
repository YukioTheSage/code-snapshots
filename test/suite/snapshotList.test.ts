import * as assert from "assert";
import * as fs from "fs";
import * as path from "path";
import * as vscode from "vscode";

const EXPECTED_ID = process.env.CODELAPSE_EXPECTED_ID as string;
const FIXTURE_ROOT = process.env.CODELAPSE_FIXTURE_ROOT as string;
const APP_REL = "src/app.ts";
const APP_FILE = path.join(FIXTURE_ROOT ?? "", APP_REL);

const NO_FILTER = {
  days: null,
  tags: [],
  favorites: false,
  madeBy: null,
  file: null,
};

/**
 * The list in the sidebar, with the snapshots of the real program. Each test
 * needs the ones before it: they build one store step by step.
 */
suite("the list of snapshots", function () {
  this.timeout(60000);

  let api: any;
  let tree: any;
  let mine: string;
  let automatic: string;

  /** The rows of the snapshots. They are one level below the days. */
  async function rows(): Promise<any[]> {
    const groups: any[] = await tree.getChildren();
    const found = await Promise.all(
      groups.map((group) => tree.getChildren(group)),
    );
    return found.flat();
  }

  const ids = async () => (await rows()).map(({ snapshot }) => snapshot.id);

  async function take(description: string, tags: string[] = []) {
    fs.appendFileSync(APP_FILE, `// ${description}\n`);
    const outcome = await api.takeSnapshot({
      description,
      tags,
      silent: true,
    });
    assert.ok(outcome.success, JSON.stringify(outcome));
    return outcome.snapshot.id as string;
  }

  suiteSetup(async () => {
    await (vscode.extensions.getExtension(EXPECTED_ID) as any).activate();
    api = await vscode.commands.executeCommand("vscode-snapshots.getApi");
    tree = api.testHooks.tree;
    for (const { id } of await api.getSnapshots()) {
      await api.deleteSnapshot(id, { skipConfirm: true });
    }
  });

  // The other suites use the same list.
  teardown(() => tree?.setFilter(NO_FILTER));

  test("is empty without snapshots, so that VS Code shows the welcome text", async () => {
    assert.deepStrictEqual(await tree.getChildren(), []);
  });

  test("has new snapshots first, both one's own and automatic ones", async () => {
    mine = await take("list-mine", ["list-tag"]);
    automatic = await take("list-automatic", ["auto"]);
    assert.deepStrictEqual(await ids(), [automatic, mine]);
    const [group] = await tree.getChildren();
    assert.strictEqual(group.label, "Today");
    assert.strictEqual(group.description, "2");
    const [newest, older] = await rows();
    assert.strictEqual(newest.label, "list-automatic");
    assert.match(newest.description, /^current · /);
    assert.match(older.description, /#list-tag$/);
  });

  test("shows the files a snapshot changed, and opens what changed in one", async () => {
    const [row] = await rows();
    const files: any[] = await tree.getChildren(row);
    assert.deepStrictEqual(
      files.map(({ relativePath }) => relativePath),
      [APP_REL],
    );
    const { command, arguments: args } = files[0].command;
    await vscode.commands.executeCommand(command, ...args);
    const tab = vscode.window.tabGroups.activeTabGroup.activeTab;
    const input = tab?.input as vscode.TabInputTextDiff;
    assert.strictEqual(tab?.label, "app.ts (list-automatic)");
    assert.strictEqual(input.original.authority, mine);
    assert.strictEqual(input.modified.authority, automatic);
    const text = async (uri: vscode.Uri) =>
      (await vscode.workspace.openTextDocument(uri)).getText();
    assert.ok(!(await text(input.original)).includes("list-automatic"));
    assert.ok((await text(input.modified)).includes("list-automatic"));
    await vscode.commands.executeCommand("workbench.action.closeAllEditors");
  });

  test("filters by who made it, tag and favorite, and forgets it again", async () => {
    const only = async (filter: object) => {
      tree.setFilter({ ...NO_FILTER, ...filter });
      return await ids();
    };
    assert.deepStrictEqual(await only({ madeBy: "me" }), [mine]);
    assert.deepStrictEqual(await only({ madeBy: "codelapse" }), [automatic]);
    assert.deepStrictEqual(await only({ tags: ["list-tag"] }), [mine]);
    assert.deepStrictEqual(await only({ favorites: true }), []);
    const favorite = (isFavorite: boolean) =>
      vscode.commands.executeCommand(
        `vscode-snapshots.${isFavorite ? "add" : "remove"}Favorite`,
        { snapshotId: mine },
      );
    await favorite(true);
    assert.deepStrictEqual(await ids(), [mine]);
    await favorite(false);
    assert.deepStrictEqual(await ids(), []);
    await vscode.commands.executeCommand("vscode-snapshots.clearAllFilters");
    assert.deepStrictEqual(await ids(), [automatic, mine]);
  });

  test("shows only the snapshots that changed the open file", async () => {
    const other = path.join(FIXTURE_ROOT, "src", "list-other.ts");
    fs.writeFileSync(other, "// only this one\n");
    const outcome = await api.takeSnapshot({
      description: "list-other",
      silent: true,
    });
    const otherId = outcome.snapshot.id;
    assert.deepStrictEqual(await ids(), [otherId, automatic, mine]);
    const show = (file: string) =>
      vscode.commands.executeCommand(
        "vscode-snapshots.showFileSnapshots",
        vscode.Uri.file(file),
      );
    await show(APP_FILE);
    assert.deepStrictEqual(await ids(), [automatic, mine]);
    await show(other);
    assert.deepStrictEqual(await ids(), [otherId]);
    fs.rmSync(other);
  });

  test("forgets a snapshot that is deleted", async () => {
    assert.strictEqual(
      await api.deleteSnapshot(mine, { skipConfirm: true }),
      true,
    );
    assert.ok(!(await ids()).includes(mine));
  });
});
