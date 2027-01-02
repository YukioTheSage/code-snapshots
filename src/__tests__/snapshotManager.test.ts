import * as path from 'path';
import * as vscode from 'vscode';
import { SnapshotManager } from '../snapshotManager';
import { fakeEngine, snapshot, type FakeEngine } from './fakeEngine';

const ROOT = path.resolve('/ws');

async function managerFor(engine: FakeEngine): Promise<SnapshotManager> {
  const manager = new SnapshotManager(engine);
  await manager.refresh();
  return manager;
}

const asked = (engine: FakeEngine, method: string) =>
  engine.call.mock.calls.filter(([name]) => name === method);

beforeEach(() => {
  (vscode.workspace as any).workspaceFolders = [{ uri: vscode.Uri.file(ROOT) }];
  (vscode.window as any).visibleTextEditors = [];
});

describe('the list of snapshots', () => {
  it('has what the program has, with the active one', async () => {
    const manager = await managerFor(
      fakeEngine({}, [snapshot('a', 1), snapshot('b', 2)], 'a'),
    );
    expect(manager.getSnapshots().map(({ id }) => id)).toEqual(['a', 'b']);
    expect(manager.getCurrentSnapshotIndex()).toBe(0);
    expect(manager.getActiveSnapshot()?.id).toBe('a');
    expect(manager.isSnapshotActive('b')).toBe(false);
  });

  it('is at no snapshot when the program says so', async () => {
    const manager = await managerFor(fakeEngine({}, [snapshot('a', 1)]));
    expect(manager.getActiveSnapshot()).toBeUndefined();
  });

  it('tells the views only when something changed', async () => {
    const engine = fakeEngine({}, [snapshot('a', 1)]);
    const manager = await managerFor(engine);
    const told = jest.fn();
    manager.onDidChangeSnapshots(told);
    await manager.refresh();
    expect(told).not.toHaveBeenCalled();
    engine.store.current = 'a';
    await manager.refresh();
    expect(told).toHaveBeenCalledTimes(1);
  });

  it('asks for the changes of a snapshot again only if the one before it changed', async () => {
    const engine = fakeEngine(
      {
        getChangeCounts: ({ ids }: { ids: string[] }) => ({
          counts: Object.fromEntries(
            ids.map((id) => [id, { added: 1, modified: 2, deleted: 0 }]),
          ),
        }),
      },
      [snapshot('a', 1), snapshot('b', 2), snapshot('c', 3)],
    );
    const manager = await managerFor(engine);
    expect(manager.getSnapshotChangeSummary('b')).toEqual({
      added: 1,
      modified: 2,
      deleted: 0,
    });
    engine.call.mockClear();
    engine.store.snapshots = [snapshot('a', 1), snapshot('c', 3)];
    await manager.refresh();
    expect(asked(engine, 'getChangeCounts')).toEqual([
      ['getChangeCounts', { ids: ['c'] }],
    ]);
  });

  it('still lists the others when one snapshot is damaged', async () => {
    const engine = fakeEngine(
      {
        getChangeCounts: {
          counts: {
            a: { error: 'damaged' },
            b: { added: 1, modified: 0, deleted: 0 },
          },
        },
      },
      [snapshot('a', 1), snapshot('b', 2)],
    );
    const manager = await managerFor(engine);
    expect(manager.getSnapshots()).toHaveLength(2);
    expect(manager.getSnapshotChangeSummary('b').added).toBe(1);
  });

  it('finds the snapshots with a file, and asks once until the list changes', async () => {
    const engine = fakeEngine(
      {
        getFileChanges: {
          ids: ['a', 'b', 'c'],
          files: {
            'src/x.ts': [0, 2],
            'y.md': [1, 2],
          },
        },
      },
      [snapshot('a', 1), snapshot('b', 2), snapshot('c', 3)],
    );
    const manager = await managerFor(engine);
    const find = async (text: string) => [
      ...(await manager.findSnapshotsChanging((file) => file.includes(text))),
    ];
    expect(await find('.ts')).toEqual(['a', 'c']);
    expect(await find('y')).toEqual(['b', 'c']);
    expect(await find('z')).toEqual([]);
    expect(asked(engine, 'getFileChanges')).toHaveLength(1);
    engine.store.snapshots = [snapshot('a', 1)];
    await manager.refresh();
    await find('y');
    expect(asked(engine, 'getFileChanges')).toHaveLength(2);
  });

  it('reads another store after the settings changed', async () => {
    const engine = fakeEngine({}, [snapshot('a', 1)]);
    const manager = await managerFor(engine);
    engine.store.snapshots = [];
    await manager.reloadSettings();
    expect(engine.restart).toHaveBeenCalled();
    expect(manager.getSnapshots()).toEqual([]);
  });

  it('works without a folder, and says so when asked to do something', async () => {
    const manager = new SnapshotManager(null);
    expect(manager.getSnapshots()).toEqual([]);
    await expect(manager.takeSnapshot()).rejects.toThrow(
      'No workspace folder open',
    );
  });
});

describe('saving', () => {
  const save = (engine: FakeEngine) => () => {
    engine.store.snapshots = [snapshot('new', 5)];
    engine.store.current = 'new';
    return { snapshot: snapshot('new', 5) };
  };

  it('returns the snapshot that was made, which is then the active one', async () => {
    const engine = fakeEngine({ takeSnapshot: () => save(engine)() });
    const manager = await managerFor(engine);
    const outcome = await manager.takeSnapshot('x', { tags: ['manual'] });
    expect(outcome).toEqual({ created: true, snapshot: snapshot('new', 5) });
    expect(manager.isSnapshotActive('new')).toBe(true);
    expect(asked(engine, 'takeSnapshot')[0][1]).toEqual({
      description: 'x',
      tags: ['manual'],
      skipUnchanged: false,
    });
  });

  it('says that no automatic snapshot was made when nothing changed', async () => {
    const engine = fakeEngine({ takeSnapshot: { snapshot: null } });
    const manager = await managerFor(engine);
    const outcome = await manager.takeSnapshot('x', { tags: ['auto'] });
    expect(outcome).toEqual({ created: false, reason: 'no-changes' });
    expect(asked(engine, 'takeSnapshot')[0][1].skipUnchanged).toBe(true);
  });

  it('asks before it deletes', async () => {
    const engine = fakeEngine({ deleteSnapshot: {} }, [snapshot('a', 1)]);
    const manager = await managerFor(engine);
    (vscode.window.showWarningMessage as jest.Mock).mockResolvedValueOnce(
      undefined,
    );
    expect(await manager.deleteSnapshot('a')).toBe(false);
    expect(asked(engine, 'deleteSnapshot')).toEqual([]);
    expect(await manager.deleteSnapshot('a', { skipConfirm: true })).toBe(true);
    expect(asked(engine, 'deleteSnapshot')).toHaveLength(1);
  });
});

describe('restoring', () => {
  const editor = (file: string, isDirty: boolean) => ({
    document: {
      uri: vscode.Uri.file(path.join(ROOT, file)),
      isDirty,
      getText: () => 'unsaved',
    },
    visibleRanges: [],
  });

  it('previews what would change and marks unsaved files', async () => {
    const engine = fakeEngine({
      previewRestore: {
        changes: {
          added: ['b', 'a'],
          modified: ['src/m.ts'],
          deleted: ['d'],
        },
      },
    });
    const manager = await managerFor(engine);
    // Its tab can be behind another one.
    Object.assign(vscode.window, { visibleTextEditors: [] });
    Object.assign(vscode.workspace, {
      textDocuments: [editor('src/m.ts', true).document],
    });
    const changes = await manager.calculateRestoreChanges(
      snapshot('a', 1),
      ROOT,
    );
    expect(
      changes.map(({ label, status, isDirty }) => [label, status, isDirty]),
    ).toEqual([
      ['+ a', 'A', false],
      ['+ b', 'A', false],
      ['~ src/m.ts *', 'M', true],
      ['- d', 'D', false],
    ]);
    Object.assign(vscode.workspace, { textDocuments: [] });
  });

  it('reports what the program did and which editors differ', async () => {
    const engine = fakeEngine(
      {
        restoreSnapshot: {
          restoredFiles: 3,
          deletedFiles: 1,
          backupSnapshot: 'backup',
          skipped: [{ path: 'x', reason: 'a folder is in the way' }],
        },
      },
      [snapshot('a', 1)],
    );
    const manager = await managerFor(engine);
    (vscode.window as any).visibleTextEditors = [editor('src/m.ts', true)];
    expect(await manager.applySnapshotRestore('a', { backup: true })).toEqual({
      restored: 3,
      deleted: 1,
      skipped: [{ path: 'x', reason: 'a folder is in the way' }],
      backupId: 'backup',
      divergentBuffers: ['src/m.ts'],
      selective: false,
    });
    expect(asked(engine, 'restoreSnapshot')[0][1]).toEqual({
      id: 'a',
      options: { backup: true },
    });
  });

  it('shows the backup of a restore that failed', async () => {
    const engine = fakeEngine(
      {
        restoreSnapshot: () => {
          engine.store.snapshots = [snapshot('a', 1), snapshot('backup', 2)];
          throw new Error('disk full');
        },
      },
      [snapshot('a', 1)],
    );
    const manager = await managerFor(engine);
    await expect(manager.applySnapshotRestore('a')).rejects.toThrow(
      'disk full',
    );
    expect(manager.getSnapshotById('backup')).toBeDefined();
  });

  it('restores one file, and never deletes one instead', async () => {
    const engine = fakeEngine(
      {
        listSnapshotFiles: {
          files: [
            { path: 'a.txt', status: 'unchanged', size: 1 },
            { path: 'gone.txt', status: 'deleted', size: 0 },
          ],
        },
        restoreSnapshot: { restoredFiles: 1, deletedFiles: 0 },
      },
      [snapshot('a', 1)],
    );
    const manager = await managerFor(engine);
    await manager.restoreSingleFile('a', 'a.txt');
    expect(asked(engine, 'restoreSnapshot')[0][1]).toEqual({
      id: 'a',
      options: { backup: true, selectedFiles: ['a.txt'] },
    });
    for (const file of ['gone.txt', 'other.txt']) {
      await expect(manager.restoreSingleFile('a', file)).rejects.toThrow(
        'does not have it',
      );
    }
    expect(asked(engine, 'restoreSnapshot')).toHaveLength(1);
  });

  it('starts from the newest snapshot when it is at none', async () => {
    const engine = fakeEngine(
      { restoreSnapshot: { restoredFiles: 0, deletedFiles: 0 } },
      [snapshot('a', 1), snapshot('b', 2)],
    );
    const manager = await managerFor(engine);
    expect(await manager.navigateToPreviousSnapshot()).toBe(true);
    expect(asked(engine, 'restoreSnapshot')[0][1].id).toBe('b');
    engine.store.current = 'b';
    await manager.refresh();
    expect(await manager.navigateToNextSnapshot()).toBe(false);
  });
});

describe('the files of a snapshot', () => {
  it('are read once, and again after a failure', async () => {
    const listSnapshotFiles = jest
      .fn()
      .mockRejectedValueOnce(new Error('damaged'))
      .mockResolvedValue({
        files: [
          { path: 'm', status: 'modified', size: 2, linesAdded: 1 },
          { path: 'd', status: 'deleted', size: 0 },
        ],
      });
    const manager = await managerFor(
      fakeEngine({ listSnapshotFiles }, [snapshot('a', 1)]),
    );
    await expect(manager.getSnapshotFiles('a')).rejects.toThrow('damaged');
    const [files] = await Promise.all([
      manager.getSnapshotFiles('a'),
      manager.getSnapshotFiles('a'),
    ]);
    expect(files.m).toMatchObject({ status: 'modified', linesAdded: 1 });
    expect(files.m.deleted).toBeUndefined();
    expect(files.d.deleted).toBe(true);
    expect(listSnapshotFiles).toHaveBeenCalledTimes(2);
  });
});

describe('more snapshots than the limit allows', () => {
  const warn = vscode.window.showWarningMessage as jest.Mock;
  const take = (keptAboveLimit?: number) => ({
    snapshot: snapshot('new', 9),
    keptAboveLimit,
  });
  const settle = () => new Promise((resolve) => setImmediate(resolve));

  beforeEach(() => warn.mockReset());

  it('says nothing at the limit', async () => {
    const manager = await managerFor(fakeEngine({ takeSnapshot: take() }));
    await manager.takeSnapshot('new');
    expect(warn).not.toHaveBeenCalled();
  });

  it('asks once, and deletes nothing without a yes', async () => {
    const engine = fakeEngine({ takeSnapshot: take(17) });
    const manager = await managerFor(engine);
    warn.mockResolvedValue(undefined);
    expect((await manager.takeSnapshot('new')).created).toBe(true);
    await manager.takeSnapshot('newer');
    await settle();
    expect(warn).toHaveBeenCalledTimes(1);
    expect(asked(engine, 'cleanUpStore')).toEqual([]);
  });

  it('deletes the oldest after a yes', async () => {
    const engine = fakeEngine({
      takeSnapshot: take(17),
      cleanUpStore: { deletedByLimit: 17 },
    });
    const manager = await managerFor(engine);
    warn.mockResolvedValue('Delete the Oldest');
    await manager.takeSnapshot('new');
    await settle();
    expect(asked(engine, 'cleanUpStore')).toEqual([
      ['cleanUpStore', { toLimit: true }],
    ]);
  });
});
