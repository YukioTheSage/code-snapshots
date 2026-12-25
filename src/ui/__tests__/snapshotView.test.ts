import * as vscode from 'vscode';
import { SnapshotManager, type Snapshot } from '../../snapshotManager';
import { SnapshotTree } from '../snapshotTree';
import { SnapshotView } from '../snapshotView';

const nextStep = () => new Promise((resolve) => setImmediate(resolve));

function harness(snapshots: Partial<Snapshot>[], more: object = {}) {
  const treeView = {
    message: undefined as string | undefined,
    visible: false,
    selection: [] as unknown[],
    reveal: jest.fn(),
    dispose: jest.fn(),
  };
  (vscode.window.createTreeView as jest.Mock).mockReturnValueOnce(treeView);
  const context: Record<string, unknown> = {};
  (vscode.commands.executeCommand as jest.Mock).mockImplementation(
    async (_id: string, key: string, value: unknown) => {
      context[key.replace('vscode-snapshots.', '')] = value;
    },
  );
  const manager = new SnapshotManager(null);
  Object.assign(manager, { snapshots, ...more });
  const tree = new SnapshotTree(manager);
  return { treeView, context, tree, view: new SnapshotView(tree, manager) };
}

describe('the view in the sidebar', () => {
  it.each([
    ['empty', [], {}],
    ['ready', [{ id: 'a', timestamp: 1 }], {}],
    ['failed', [], { loadError: new Error('damaged') }],
  ])('chooses the welcome text: %s', async (state, snapshots, more) => {
    const { context } = harness(snapshots, more);
    await nextStep();
    expect(context).toEqual({ state, filtered: false });
  });

  it('says what is filtered out, but not over the text for nothing found', async () => {
    const { treeView, context, tree } = harness([
      { id: 'a', timestamp: 1, isFavorite: true },
      { id: 'b', timestamp: 2 },
    ]);
    tree.setFilter({ favorites: true });
    await nextStep();
    expect(treeView.message).toBe('1 of 2: favorites');
    expect(context.filtered).toBe(true);
    tree.setFilter({ tags: ['none'] });
    await nextStep();
    expect(treeView.message).toBeUndefined();
  });

  it('selects a new snapshot only when the sidebar is open', async () => {
    const { treeView, view } = harness([]);
    const snapshot = { id: 'a', timestamp: 1 } as Snapshot;
    await view.reveal(snapshot);
    expect(treeView.reveal).not.toHaveBeenCalled();
    treeView.visible = true;
    await view.reveal(snapshot);
    expect(treeView.reveal).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'a' }),
      { select: true },
    );
  });
});
