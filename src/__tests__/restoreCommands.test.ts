import * as path from 'path';
import * as vscode from 'vscode';
import { registerCommands } from '../commands';

const ROOT = process.platform === 'win32' ? 'C:\\ws' : '/ws';

/**
 * Restoring overwrites files, so what matters is when it must not happen. This
 * runs the registered commands, with a fake manager.
 */
function harness({
  answers = [] as (string | undefined)[],
  unsaved = [] as string[],
  confirm = true as unknown,
  backupId = 'backup' as string | undefined,
  saves = true,
} = {}) {
  const run: Record<string, (argument?: unknown) => Promise<unknown>> = {};
  Object.assign(vscode.commands, {
    registerCommand: jest.fn((id: string, handler: never) => {
      run[id.replace('vscode-snapshots.', '')] = handler;
      return { dispose: jest.fn() };
    }),
    executeCommand: jest.fn(),
  });
  const warning = jest.fn();
  answers.forEach((answer) => warning.mockResolvedValueOnce(answer));
  const documents = unsaved.map((file) => ({
    isDirty: true,
    uri: vscode.Uri.file(path.join(ROOT, file)),
    save: jest.fn().mockResolvedValue(saves),
  }));
  Object.assign(vscode.window, {
    withProgress: jest.fn((_options: unknown, task: () => unknown) => task()),
    showWarningMessage: warning,
    showInformationMessage: jest.fn().mockResolvedValue(undefined),
    showErrorMessage: jest.fn().mockResolvedValue(undefined),
    setStatusBarMessage: jest.fn(),
  });
  Object.assign(vscode.workspace, {
    textDocuments: documents,
    getConfiguration: jest.fn(() => ({
      get: (key: string, fallback?: unknown) =>
        key === 'ux.confirmRestoreOperations' ? confirm : fallback,
    })),
  });
  const snapshots = [
    { id: 'one', timestamp: 1000, description: 'one' },
    { id: 'two', timestamp: 2000, description: 'two' },
    { id: 'backup', timestamp: 3000, description: 'backup' },
  ];
  const manager = {
    getSnapshotById: (id: string) => snapshots.find((s) => s.id === id),
    getSnapshots: () => snapshots,
    getWorkspaceRoot: () => ROOT,
    getNavigationTargetIndex: jest.fn(() => 0),
    calculateRestoreChanges: jest.fn(async () => [
      { label: '~ a.ts', description: '', relativePath: 'a.ts', status: 'M' },
    ]),
    applySnapshotRestore: jest.fn().mockResolvedValue({
      restored: 1,
      deleted: 0,
      skipped: [],
      backupId,
      divergentBuffers: [],
      selective: false,
    }),
    restoreSingleFile: jest.fn().mockResolvedValue({ backupId: 'two' }),
    ask: jest.fn().mockResolvedValue({}),
  };
  registerCommands({
    context: { subscriptions: [] },
    snapshotManager: manager,
    panel: { reveal: jest.fn() },
    gitApi: { getRepository: () => ({}) },
  } as never);
  return { run, manager, warning, documents };
}

const messages = (name: 'showInformationMessage' | 'showErrorMessage') =>
  (vscode.window[name] as jest.Mock).mock.calls.map(([message]) => message);

afterAll(() => {
  Object.assign(vscode.workspace, { textDocuments: [] });
});

describe('Restore Snapshot', () => {
  it('says what will change, and restores with a backup', async () => {
    const { run, manager, warning } = harness({ answers: ['Restore'] });
    await run.jumpToSnapshot('one');
    const [question, { modal, detail }] = warning.mock.calls[0];
    expect(question).toBe('Restore "one"?');
    expect(modal).toBe(true);
    expect(detail).toContain('Change a.ts');
    expect(manager.applySnapshotRestore).toHaveBeenCalledWith('one', {
      backup: true,
    });
    expect(messages('showInformationMessage')).toEqual([
      'Restored "one": 1 file changed.',
    ]);
  });

  it.each([undefined, 'Review Changes'])(
    'restores nothing after %j',
    async (answer) => {
      const { run, manager } = harness({ answers: [answer] });
      await run.jumpToSnapshot('one');
      expect(manager.applySnapshotRestore).not.toHaveBeenCalled();
      expect(vscode.commands.executeCommand).toHaveBeenCalledTimes(
        answer ? 1 : 0,
      );
    },
  );

  it('does not ask when that is turned off', async () => {
    const { run, manager, warning } = harness({ confirm: false });
    await run.jumpToSnapshot('one');
    expect(warning).not.toHaveBeenCalled();
    expect(manager.applySnapshotRestore).toHaveBeenCalled();
  });

  it('asks when the setting has a value that makes no sense', async () => {
    const { run, manager } = harness({ confirm: 'nope' });
    await run.jumpToSnapshot('one');
    expect(manager.applySnapshotRestore).not.toHaveBeenCalled();
  });

  it('always asks about unsaved edits, and closing the question means no', async () => {
    const { run, manager, warning, documents } = harness({
      confirm: false,
      unsaved: ['a.ts'],
      answers: [undefined],
    });
    await run.jumpToSnapshot('one');
    expect(warning.mock.calls[0][1].detail).toContain('a.ts');
    expect(documents[0].save).not.toHaveBeenCalled();
    expect(manager.applySnapshotRestore).not.toHaveBeenCalled();
  });

  it('saves unsaved edits first, so that the backup has them', async () => {
    const { run, manager, documents } = harness({
      unsaved: ['a.ts'],
      answers: ['Restore', 'Save and Continue'],
    });
    await run.jumpToSnapshot('one');
    expect(documents[0].save).toHaveBeenCalled();
    expect(manager.applySnapshotRestore).toHaveBeenCalled();
  });

  it('restores nothing when an open file could not be saved', async () => {
    const { run, manager } = harness({
      unsaved: ['a.ts'],
      answers: ['Restore', 'Save and Continue'],
      saves: false,
    });
    await run.jumpToSnapshot('one');
    expect(manager.applySnapshotRestore).not.toHaveBeenCalled();
    expect(messages('showErrorMessage')).toEqual([
      'Could not restore the snapshot: an open file could not be saved',
    ]);
  });

  it('does not ask about unsaved edits in files it leaves alone', async () => {
    const { run, manager, warning } = harness({
      unsaved: ['b.ts'],
      answers: ['Restore'],
    });
    await run.jumpToSnapshot('one');
    expect(warning).toHaveBeenCalledTimes(1);
    expect(manager.applySnapshotRestore).toHaveBeenCalled();
  });

  it('says so when the snapshot is gone', async () => {
    const { run } = harness();
    await run.jumpToSnapshot('nine');
    expect(messages('showErrorMessage')[0]).toContain('does not exist anymore');
  });
});

describe('Undo Last Restore', () => {
  it('goes back to the backup, and undoing twice brings the files back', async () => {
    const { run, manager } = harness({ confirm: false });
    await run.jumpToSnapshot('one');
    manager.applySnapshotRestore.mockResolvedValue({
      skipped: [],
      divergentBuffers: [],
      backupId: 'two',
    });
    await run.undoRestore();
    await run.undoRestore();
    expect(manager.applySnapshotRestore.mock.calls.map(([id]) => id)).toEqual([
      'one',
      'backup',
      'two',
    ]);
  });

  it('never uses the backup of an earlier restore', async () => {
    const { run, manager } = harness({ confirm: false });
    await run.jumpToSnapshot('one');
    manager.applySnapshotRestore.mockResolvedValue({
      skipped: [],
      divergentBuffers: [],
    });
    await run.jumpToSnapshot('two');
    await run.undoRestore();
    expect(manager.applySnapshotRestore).toHaveBeenCalledTimes(2);
    expect(messages('showInformationMessage')).toContain(
      'There is no restore to undo.',
    );
  });

  it('undoes the restore of one file, and only that file', async () => {
    const { run, manager } = harness({ confirm: false });
    await run.jumpToSnapshot('one');
    await run.restoreFileFromSnapshot({
      snapshotId: 'one',
      relativePath: 'a.ts',
    });
    await run.undoRestore();
    await run.undoRestore();
    const file = { backup: true, selectedFiles: ['a.ts'] };
    expect(manager.applySnapshotRestore.mock.calls.slice(1)).toEqual([
      ['two', file],
      ['backup', file],
    ]);
  });

  it('undoes the restore that Commit Snapshot did', async () => {
    const { run, manager } = harness({ confirm: false });
    Object.assign(vscode.window, {
      showInputBox: jest.fn().mockResolvedValue('message'),
    });
    await run.createGitCommitFromSnapshot('one');
    expect(manager.ask).toHaveBeenCalled();
    await run.undoRestore();
    expect(manager.applySnapshotRestore.mock.calls.map(([id]) => id)).toEqual([
      'one',
      'backup',
    ]);
  });

  it('asks about unsaved edits too', async () => {
    const { run, manager } = harness({ confirm: false });
    await run.jumpToSnapshot('one');
    const uri = vscode.Uri.file(path.join(ROOT, 'a.ts'));
    Object.assign(vscode.workspace, {
      textDocuments: [{ isDirty: true, uri, save: jest.fn() }],
    });
    await run.undoRestore();
    expect(manager.applySnapshotRestore).toHaveBeenCalledTimes(1);
  });
});

describe('the other ways to go back', () => {
  it('asks about unsaved edits before it goes to the previous snapshot', async () => {
    const { run, manager } = harness({
      unsaved: ['a.ts'],
      answers: [undefined, 'Save and Continue'],
    });
    await run.previousSnapshot();
    expect(manager.applySnapshotRestore).not.toHaveBeenCalled();
    await run.previousSnapshot();
    expect(manager.applySnapshotRestore).toHaveBeenCalledWith('one', {
      backup: true,
    });
  });

  it('can undo going to the previous snapshot', async () => {
    const { run, manager } = harness();
    await run.previousSnapshot();
    await run.undoRestore();
    expect(manager.applySnapshotRestore.mock.calls.map(([id]) => id)).toEqual([
      'one',
      'backup',
    ]);
  });

  it('restores one file only after a yes', async () => {
    const { run, manager } = harness({ answers: [undefined, 'Restore'] });
    const row = { snapshotId: 'one', relativePath: 'a.ts' };
    await run.restoreFileFromSnapshot(row);
    expect(manager.restoreSingleFile).not.toHaveBeenCalled();
    await run.restoreFileFromSnapshot(row);
    expect(manager.restoreSingleFile).toHaveBeenCalledWith('one', 'a.ts');
  });
});
