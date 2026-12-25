import * as vscode from 'vscode';
import { registerCommands } from '../commands';

function harness() {
  const run: Record<string, (...args: unknown[]) => Promise<unknown>> = {};
  Object.assign(vscode.commands, {
    registerCommand: jest.fn((id: string, handler: never) => {
      run[id.replace('vscode-snapshots.', '')] = handler;
      return { dispose: jest.fn() };
    }),
    executeCommand: jest.fn(),
  });
  Object.assign(vscode.window, {
    withProgress: jest.fn((_options: unknown, task: () => unknown) => task()),
    showWarningMessage: jest.fn(),
    showInformationMessage: jest.fn(),
    showErrorMessage: jest.fn(),
    showInputBox: jest.fn(),
    setStatusBarMessage: jest.fn(),
  });
  const snapshots = [
    { id: 'one', timestamp: 1000, description: 'one', tags: ['ui'] },
    { id: 'two', timestamp: 2000, description: 'two', isFavorite: true },
  ];
  const manager = {
    getWorkspaceRoot: (): string | null => '/ws',
    getSnapshotById: (id: string) => snapshots.find((s) => s.id === id),
    takeSnapshot: jest.fn().mockResolvedValue({
      created: true,
      snapshot: snapshots[0],
    }),
    updateSnapshotContext: jest.fn(),
    deleteSnapshot: jest.fn(),
  };
  const view = { reveal: jest.fn(), selected: [] as unknown[] };
  const changeNotifier = { resetNotificationState: jest.fn() };
  registerCommands({
    context: { subscriptions: [] },
    snapshotManager: manager,
    view,
    changeNotifier,
  } as never);
  const rows = snapshots.map((snapshot) => ({ snapshot }));
  return { run, manager, view, changeNotifier, rows, snapshots };
}

const answer = (
  name: 'showWarningMessage' | 'showInputBox',
  value: string | undefined,
) => (vscode.window[name] as jest.Mock).mockResolvedValueOnce(value);

describe('Take Snapshot', () => {
  it('asks nothing when a keyboard shortcut gives the description', async () => {
    const { run, manager, view, changeNotifier } = harness();
    const outcome = await run.takeSnapshot({ description: 'wip', tags: ['a'] });
    expect(manager.takeSnapshot).toHaveBeenCalledWith('wip', {
      tags: ['a'],
      isFavorite: undefined,
      isSelective: false,
      selectedFiles: undefined,
    });
    expect(outcome).toMatchObject({ created: true });
    expect(changeNotifier.resetNotificationState).toHaveBeenCalled();
    expect(view.reveal).toHaveBeenCalled();
    // That it went well is no reason for a pop-up.
    expect(vscode.window.showInformationMessage).not.toHaveBeenCalled();
  });

  it('says so when nothing changed', async () => {
    const { run, manager, view } = harness();
    manager.takeSnapshot.mockResolvedValue({ created: false });
    await run.takeSnapshot({ description: '' });
    expect(vscode.window.setStatusBarMessage).toHaveBeenCalledWith(
      expect.stringContaining('Nothing changed'),
      expect.any(Number),
    );
    expect(view.reveal).not.toHaveBeenCalled();
  });

  it('needs a folder', async () => {
    const { run, manager } = harness();
    manager.getWorkspaceRoot = () => null;
    await run.takeSnapshot({ description: 'x' });
    expect(manager.takeSnapshot).not.toHaveBeenCalled();
  });

  it('says why it failed, with a way to the log', async () => {
    const { run, manager } = harness();
    manager.takeSnapshot.mockRejectedValue(new Error('the drive is full'));
    await run.takeSnapshot({ description: 'x' });
    expect(vscode.window.showErrorMessage).toHaveBeenCalledWith(
      'Could not take a snapshot: the drive is full',
      'Show Logs',
    );
  });
});

describe('Delete', () => {
  const ids = (manager: { deleteSnapshot: jest.Mock }) =>
    manager.deleteSnapshot.mock.calls.map(([id]) => id);

  it('deletes nothing without a yes', async () => {
    const { run, manager, rows } = harness();
    answer('showWarningMessage', undefined);
    await run.deleteSnapshot(rows[0]);
    expect(manager.deleteSnapshot).not.toHaveBeenCalled();
  });

  it('asks once for all selected ones, and names favorites', async () => {
    const { run, manager, rows } = harness();
    answer('showWarningMessage', 'Delete');
    await run.deleteSnapshot(rows[0], rows);
    const { calls } = (vscode.window.showWarningMessage as jest.Mock).mock;
    expect(calls).toHaveLength(1);
    expect(calls[0][0]).toBe('Delete 2 snapshots?');
    expect(calls[0][1].detail).toContain('1 favorite among them');
    expect(ids(manager)).toEqual(['one', 'two']);
  });

  it('takes the selected ones when a key was pressed', async () => {
    const { run, manager, view, snapshots } = harness();
    view.selected = [snapshots[1]];
    answer('showWarningMessage', 'Delete');
    await run.deleteSnapshot();
    expect(ids(manager)).toEqual(['two']);
  });

  it('does not delete a snapshot for a selected file of it', async () => {
    const { run, manager, rows, snapshots } = harness();
    const file = { snapshot: snapshots[1], relativePath: 'a.ts' };
    answer('showWarningMessage', 'Delete');
    await run.deleteSnapshot(rows[0], [rows[0], file]);
    expect(ids(manager)).toEqual(['one']);
  });
});

describe('Edit', () => {
  it('shows the tags of now, and takes them with or without #', async () => {
    const { run, manager, rows } = harness();
    answer('showInputBox', '#cart, ui ,, ');
    await run.editSnapshotTags(rows[0]);
    expect(
      (vscode.window.showInputBox as jest.Mock).mock.calls[0][0].value,
    ).toBe('ui');
    expect(manager.updateSnapshotContext).toHaveBeenCalledWith('one', {
      tags: ['cart', 'ui'],
    });
  });

  it('can empty a text, and changes nothing when it is closed', async () => {
    const { run, manager, rows } = harness();
    answer('showInputBox', '');
    await run.editSnapshotNotes(rows[0]);
    answer('showInputBox', undefined);
    await run.renameSnapshot(rows[0]);
    expect(manager.updateSnapshotContext.mock.calls).toEqual([
      ['one', { notes: '' }],
    ]);
  });
});
