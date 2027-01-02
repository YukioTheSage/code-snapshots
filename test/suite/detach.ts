import * as assert from "assert";

/**
 * Leaves the workspace at no snapshot: that is what restoring one of only some
 * files does. The files themselves are not changed.
 */
export async function detachWorkspace(manager: any): Promise<void> {
  const { snapshot } = await manager.takeSnapshot("detach", {
    isSelective: true,
    selectedFiles: ["src/app.ts"],
  });
  await manager.applySnapshotRestore(snapshot.id);
  await manager.deleteSnapshot(snapshot.id, { skipConfirm: true });
  assert.strictEqual(
    manager.getActiveSnapshot(),
    undefined,
    "the workspace should be at no snapshot",
  );
}
