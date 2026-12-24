import { listSelectableFiles } from '../ui/snapshotContextInput';
import { registerCommands } from '../commands';
import * as vscode from 'vscode';
import * as path from 'path';

const ROOT = process.platform === 'win32' ? 'C:\\ws' : '/ws';

describe('listSelectableFiles', () => {
  it('offers the files the program would save', async () => {
    const ask = jest.fn().mockResolvedValue({ matches: ['README.md', 'a.ts'] });
    expect(await listSelectableFiles({ ask })).toEqual(['README.md', 'a.ts']);
    expect(ask).toHaveBeenCalledWith('testAutoSnapshotRule', { pattern: '**' });
  });
});

/**
 * The conflict dialog exists to protect unsaved work, so the two branches that
 * matter are "no snapshot was taken" and "a snapshot was taken". Both are
 * driven through the registered command handler with stubs, because the value
 * of the guard is entirely in whether the restore runs afterwards.
 */
describe('Take Snapshot & Restore', () => {
  function buildHarness(
    takeOutcome: unknown,
    options: {
      visibleTextEditors?: unknown[];
      backupId?: string;
      onProgress?: (message: string) => void;
    } = {},
  ) {
    const handlers: Record<string, (arg?: unknown) => Promise<unknown>> = {};
    (
      vscode.commands as unknown as { registerCommand: jest.Mock }
    ).registerCommand = jest.fn((id: string, fn: never) => {
      handlers[id] = fn;
      return { dispose: jest.fn() };
    });

    const executeCommand = jest.fn(async (id: string) =>
      id === 'vscode-snapshots.takeSnapshot' ? takeOutcome : undefined,
    );
    (
      vscode.commands as unknown as { executeCommand: jest.Mock }
    ).executeCommand = executeCommand;

    (vscode.window as unknown as { withProgress: jest.Mock }).withProgress =
      jest.fn(
        async (_options: unknown, task: (p: unknown, t: unknown) => unknown) =>
          task(
            {
              report: jest.fn((status: { message?: string }) => {
                if (status?.message) options.onProgress?.(status.message);
              }),
            },
            {
              isCancellationRequested: false,
              onCancellationRequested: jest.fn(() => ({ dispose: jest.fn() })),
            },
          ),
      );

    // Both prompts are answered with the protective branch.
    (
      vscode.window as unknown as { showWarningMessage: jest.Mock }
    ).showWarningMessage = jest
      .fn()
      .mockResolvedValue('Take Snapshot & Restore');
    (vscode.window as unknown as { showQuickPick: jest.Mock }).showQuickPick =
      jest.fn().mockResolvedValue(undefined);
    (
      vscode.window as unknown as { showInformationMessage: jest.Mock }
    ).showInformationMessage = jest.fn();

    (vscode.workspace.getConfiguration as jest.Mock).mockReturnValue({
      get: (key: string, fallback?: unknown) =>
        // Skip the routine confirmation; the data-loss prompt is not gated.
        key === 'ux.confirmRestoreOperations' ? false : fallback,
    });

    (vscode.workspace as any).workspaceFolders = [
      { uri: vscode.Uri.file(ROOT) },
    ];
    (
      vscode.window as unknown as { visibleTextEditors: unknown[] }
    ).visibleTextEditors = options.visibleTextEditors ?? [
      {
        document: {
          isDirty: true,
          uri: vscode.Uri.file(path.join(ROOT, 'a.ts')),
        },
      },
    ];

    const applySnapshotRestore = jest.fn().mockResolvedValue({
      restored: 1,
      deleted: 0,
      skipped: [],
      backupId: 'backupId' in options ? options.backupId : 'snapshot-backup',
      divergentBuffers: [],
      selective: false,
    });

    const snapshot = {
      id: 'snap-1',
      timestamp: 1000,
      description: 'one',
    };

    const snapshotManager = {
      getSnapshotById: () => snapshot,
      getWorkspaceRoot: () => ROOT,
      calculateRestoreChanges: async () => [
        { label: 'a.ts', description: '', relativePath: 'a.ts', status: 'M' },
      ],
      applySnapshotRestore,
      getSnapshots: () => [snapshot],
      isSnapshotActive: () => false,
      getActiveSnapshot: () => undefined,
      getCurrentSnapshotIndex: () => -1,
      getNavigationTargetIndex: () => -1,
    };

    registerCommands({
      context: { subscriptions: [] },
      snapshotManager,
      snapshotQuickPick: {},
      snapshotTreeDataProvider: {},
      autoSnapshotTreeDataProvider: {},
      changeNotifier: { resetNotificationState: jest.fn() },
      semanticSearchService: {},
      gitApi: null,
      semanticSearchWebview: {},
    } as never);

    return {
      handlers,
      applySnapshotRestore,
      executeCommand,
      warning: vscode.window.showWarningMessage as jest.Mock,
    };
  }

  it('does not restore when the protective snapshot was not created', async () => {
    const { handlers, applySnapshotRestore, warning } = buildHarness({
      created: false,
      reason: 'no-changes',
    });

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    // The previous code assumed success and restored anyway, overwriting the
    // unsaved changes this prompt exists to protect.
    expect(applySnapshotRestore).not.toHaveBeenCalled();
    expect(
      warning.mock.calls.some((call) =>
        String(call[0]).includes('No snapshot was taken'),
      ),
    ).toBe(true);
  });

  it('does not restore when the snapshot prompt was cancelled', async () => {
    const { handlers, applySnapshotRestore } = buildHarness(undefined);

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    expect(applySnapshotRestore).not.toHaveBeenCalled();
  });

  it('restores once the protective snapshot exists', async () => {
    const { handlers, applySnapshotRestore } = buildHarness({
      created: true,
      snapshot: { id: 'snap-2' },
    });

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    expect(applySnapshotRestore).toHaveBeenCalledWith('snap-1', {
      backup: true,
    });
  });

  it('treats a dismissed dialog as cancel, not as consent', async () => {
    const { handlers, applySnapshotRestore } = buildHarness({
      created: true,
      snapshot: { id: 'snap-2' },
    });
    // Dismissing a modal resolves with undefined.
    (
      vscode.window as unknown as { showWarningMessage: jest.Mock }
    ).showWarningMessage = jest.fn().mockResolvedValue(undefined);

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    // Closing the dialog used to match neither branch, so the restore ran and
    // overwrote the unsaved changes the prompt exists to protect.
    expect(applySnapshotRestore).not.toHaveBeenCalled();
  });

  it('restores when the user explicitly accepts the overwrite', async () => {
    const { handlers, applySnapshotRestore } = buildHarness({
      created: true,
      snapshot: { id: 'snap-2' },
    });
    (
      vscode.window as unknown as { showWarningMessage: jest.Mock }
    ).showWarningMessage = jest
      .fn()
      .mockResolvedValue('Restore (Overwrite Unsaved)');

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    // Failing closed must not fail always.
    expect(applySnapshotRestore).toHaveBeenCalledWith('snap-1', {
      backup: true,
    });
  });
  it('asks for a backup, and names it afterwards', async () => {
    const { handlers, applySnapshotRestore } = buildHarness(undefined, {
      visibleTextEditors: [],
    });

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    expect(applySnapshotRestore).toHaveBeenCalledWith('snap-1', {
      backup: true,
    });
    const information = vscode.window.showInformationMessage as jest.Mock;
    expect(
      information.mock.calls.some(([message]) =>
        String(message).includes('snapshot-backup'),
      ),
    ).toBe(true);
  });

  it('undo restore restores the backup snapshot', async () => {
    const { handlers, executeCommand } = buildHarness(undefined, {
      visibleTextEditors: [],
    });
    (
      vscode.window as unknown as { showInformationMessage: jest.Mock }
    ).showInformationMessage = jest.fn().mockResolvedValue('Undo restore');

    await handlers['vscode-snapshots.jumpToSnapshot']('snap-1');
    // The notification handler is fire-and-forget, so yield once to let the
    // selection it resolved with reach its dispatch.
    await Promise.resolve();

    // The action now routes through the dedicated command rather than opening
    // the backup snapshot directly.
    expect(executeCommand).toHaveBeenCalledWith('vscode-snapshots.undoRestore');

    await handlers['vscode-snapshots.undoRestore']();

    // Undo re-enters the guarded restore flow targeting the backup that was
    // taken before the restore above.
    expect(executeCommand).toHaveBeenCalledWith(
      'vscode-snapshots.jumpToSnapshot',
      'snapshot-backup',
    );
  });

  it('undoRestore reports nothing to undo after a restore that made no backup', async () => {
    // A restore without a backup has no undo of its own. Answering with
    // the backup an *earlier* restore left behind would send the user to an
    // unrelated snapshot.
    const first = buildHarness(undefined, { visibleTextEditors: [] });
    await first.handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    const second = buildHarness(undefined, {
      visibleTextEditors: [],
      backupId: undefined,
    });
    await second.handlers['vscode-snapshots.jumpToSnapshot']('snap-1');

    await second.handlers['vscode-snapshots.undoRestore']();

    const information = vscode.window.showInformationMessage as jest.Mock;
    expect(information).toHaveBeenCalledWith('No restore to undo.');
    expect(
      second.executeCommand.mock.calls.filter(
        ([id]) => id === 'vscode-snapshots.jumpToSnapshot',
      ),
    ).toEqual([]);
  });

  it('undoRestore reports when there is nothing to undo', async () => {
    // `lastRestoreBackup` is module state that the restores above have already
    // populated, so a fresh module registry is the only way to reach the
    // no-restore-yet branch. `import()` rather than a static import because the
    // test is deliberately exercising the module-loading boundary: the imports
    // at the top of this file would hand back the instance the restores
    // already populated.
    jest.resetModules();
    const freshVscode = await import('vscode');
    const freshHandlers: Record<string, () => Promise<unknown>> = {};
    (
      freshVscode.commands as unknown as { registerCommand: jest.Mock }
    ).registerCommand = jest.fn((id: string, fn: never) => {
      freshHandlers[id] = fn;
      return { dispose: jest.fn() };
    });
    const executeCommand = jest.fn().mockResolvedValue(undefined);
    (
      freshVscode.commands as unknown as { executeCommand: jest.Mock }
    ).executeCommand = executeCommand;
    const information = jest.fn();
    (
      freshVscode.window as unknown as { showInformationMessage: jest.Mock }
    ).showInformationMessage = information;
    (
      freshVscode.workspace as unknown as { workspaceFolders: unknown[] }
    ).workspaceFolders = [{ uri: freshVscode.Uri.file(ROOT) }];

    const freshRegisterCommands = (await import('../commands'))
      .registerCommands as typeof registerCommands;
    freshRegisterCommands({
      context: { subscriptions: [] },
      snapshotManager: {
        getWorkspaceRoot: () => ROOT,
        getSnapshotById: () => undefined,
        getSnapshots: () => [],
        getActiveSnapshot: () => undefined,
        getCurrentSnapshotIndex: () => -1,
        getNavigationTargetIndex: () => -1,
        isSnapshotActive: () => false,
      },
      snapshotQuickPick: {},
      snapshotTreeDataProvider: {},
      autoSnapshotTreeDataProvider: {},
      changeNotifier: { resetNotificationState: jest.fn() },
      semanticSearchService: {},
      gitApi: null,
      semanticSearchWebview: {},
    } as never);

    await freshHandlers['vscode-snapshots.undoRestore']();

    expect(information).toHaveBeenCalledWith('No restore to undo.');
    expect(executeCommand).not.toHaveBeenCalled();
  });
});
