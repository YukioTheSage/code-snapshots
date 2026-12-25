import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { findProgram, ProgramEngine } from '../engine';
import { SnapshotManager } from '../snapshotManager';
import { listSelectableFiles } from '../ui/snapshotContextInput';

let root: string;
const engines: ProgramEngine[] = [];

beforeEach(() => {
  root = fs.realpathSync(
    fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-engine-')),
  );
});

afterEach(async () => {
  for (const engine of engines.splice(0)) {
    engine.dispose();
  }
  // A program that is still stopping can hold the folder on Windows.
  await fs.promises.rm(root, { recursive: true, force: true, maxRetries: 9 });
});

function write(file: string, content: string | Buffer): void {
  fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
  fs.writeFileSync(path.join(root, file), content);
}

const read = (file: string) => fs.readFileSync(path.join(root, file), 'utf8');

/** A program that answers with what it was started with. */
const itPosix = process.platform === 'win32' ? it.skip : it;

describe('talking to the program', () => {
  function engineWith(script: string, settings = () => ({})): ProgramEngine {
    const program = path.join(root, 'program');
    // Without permission to run, as after some ways of unpacking.
    fs.writeFileSync(
      program,
      `#!${process.execPath}
      const answer = (id, result) =>
        console.log(JSON.stringify({ id, success: true, result }));
      require('readline')
        .createInterface({ input: process.stdin })
        .on('line', (line) => {
          const { id, method, data } = JSON.parse(line);
          ${script}
        });`,
      { mode: 0o644 },
    );
    const engine = new ProgramEngine(root, settings, () => program);
    engines.push(engine);
    return engine;
  }

  itPosix('matches answers that come in another order', async () => {
    const engine = engineWith(
      'setTimeout(() => answer(id, method), data.wait);',
    );
    expect(
      await Promise.all([
        engine.call('slow', { wait: 60 }),
        engine.call('fast', { wait: 0 }),
      ]),
    ).toEqual(['slow', 'fast']);
  });

  itPosix('passes on errors', async () => {
    const engine = engineWith(
      'console.log(JSON.stringify({ id, success: false, error: "no such snapshot" }));',
    );
    await expect(engine.call('x')).rejects.toThrow('no such snapshot');
  });

  itPosix(
    'fails what a stopped program was asked, and starts it again',
    async () => {
      const engine = engineWith(
        'if (method === "crash") { console.error("out of memory"); process.exit(3); } answer(id, process.pid);',
      );
      const first = await engine.call('pid');
      await expect(engine.call('crash')).rejects.toThrow(
        /stopped \(3\).*out of memory/s,
      );
      expect(await engine.call('pid')).not.toBe(first);
    },
  );

  itPosix(
    'uses new settings after a restart, and finishes the old work',
    async () => {
      let limit = 1;
      const engine = engineWith(
        'setTimeout(() => answer(id, process.argv.at(-1)), 30);',
        () => ({ limit }),
      );
      const before = engine.call('settings');
      limit = 2;
      engine.restart();
      expect(await engine.call('settings')).toBe('{"limit":2}');
      expect(await before).toBe('{"limit":1}');
    },
  );

  it('says so when the program cannot run or is not there', async () => {
    const engine = new ProgramEngine(
      root,
      () => ({}),
      () => path.join(root, 'missing'),
    );
    engines.push(engine);
    await expect(engine.call('x')).rejects.toThrow('could not run');
    const given = process.env.CODELAPSE_BIN;
    delete process.env.CODELAPSE_BIN;
    try {
      expect(() => findProgram(root)).toThrow('has no CodeLapse program');
    } finally {
      if (given !== undefined) process.env.CODELAPSE_BIN = given;
    }
  });
});

function programIsBuilt(): boolean {
  try {
    findProgram(path.join(__dirname, '..', '..'));
    return true;
  } catch {
    return false;
  }
}

// Needs CODELAPSE_BIN, or a release build in native/codelapse.
(programIsBuilt() ? describe : describe.skip)('with the real program', () => {
  async function open(settings: object = {}): Promise<SnapshotManager> {
    (vscode.workspace as any).workspaceFolders = [
      { uri: vscode.Uri.file(root) },
    ];
    (vscode.window as any).visibleTextEditors = [];
    const engine = new ProgramEngine(
      root,
      () => settings,
      () => findProgram(path.join(__dirname, '..', '..')),
    );
    engines.push(engine);
    const manager = new SnapshotManager(engine);
    await manager.refresh();
    return manager;
  }

  async function take(manager: SnapshotManager, name: string, tags?: string[]) {
    const outcome = await manager.takeSnapshot(name, { tags });
    if (!outcome.created) throw new Error('nothing changed');
    return outcome.snapshot.id;
  }

  it('saves, lists, previews and restores', async () => {
    const manager = await open();
    write('src/a.ts', 'one\n');
    write('logo.png', Buffer.from([0, 1, 2]));
    const first = await take(manager, 'first');
    write('src/a.ts', 'two\nthree\n');
    write('new.ts', 'new');
    fs.rmSync(path.join(root, 'logo.png'));
    const second = await take(manager, 'second');

    expect(manager.getSnapshots().map(({ id }) => id)).toEqual([first, second]);
    expect(manager.isSnapshotActive(second)).toBe(true);
    expect(manager.getSnapshotChangeSummary(second)).toEqual({
      added: 1,
      modified: 1,
      deleted: 1,
    });
    const files = await manager.getSnapshotFiles(second);
    expect(files['src/a.ts']).toMatchObject({
      status: 'modified',
      linesAdded: 2,
      linesRemoved: 1,
    });
    expect(files['logo.png']).toMatchObject({ deleted: true });
    const holding = (name: string) =>
      manager.findSnapshotsWithFile((file) => file === name);
    expect(await holding('logo.png')).toEqual(new Set([first, second]));
    expect(await holding('new.ts')).toEqual(new Set([second]));
    expect(await manager.getSnapshotFileContentPublic(first, 'src/a.ts')).toBe(
      'one\n',
    );
    expect(
      await manager.getSnapshotFileContentPublic(first, 'logo.png'),
    ).toBeNull();

    write('src/a.ts', 'not saved\n');
    const target = manager.getSnapshots()[0];
    const changes = await manager.calculateRestoreChanges(target, root);
    expect(changes.map(({ label }) => label)).toEqual([
      '+ logo.png',
      '~ src/a.ts',
      '- new.ts',
    ]);
    const result = await manager.applySnapshotRestore(first, { backup: true });
    expect(result).toMatchObject({ restored: 2, deleted: 1, skipped: [] });
    expect(read('src/a.ts')).toBe('one\n');
    expect(fs.existsSync(path.join(root, 'new.ts'))).toBe(false);
    expect(manager.isSnapshotActive(first)).toBe(true);
    await manager.restoreSingleFile(result.backupId as string, 'src/a.ts');
    expect(read('src/a.ts')).toBe('not saved\n');
  });

  it('makes no automatic snapshot when nothing changed', async () => {
    const manager = await open();
    write('a.txt', 'a');
    await take(manager, 'first', ['auto']);
    expect(await manager.takeSnapshot('again', { tags: ['auto'] })).toEqual({
      created: false,
      reason: 'no-changes',
    });
    expect((await manager.takeSnapshot('manual')).created).toBe(true);
  });

  it('keeps to the settings of VS Code and updates search', async () => {
    const manager = await open({ maxSnapshots: 2, snapshotLocation: '.snaps' });
    const deleteSnapshotIndexing = jest.fn().mockResolvedValue(undefined);
    manager.setSemanticSearchService({ deleteSnapshotIndexing });
    const ids: string[] = [];
    for (const text of ['1', '2', '3']) {
      write('a.txt', text);
      ids.push(await take(manager, text));
    }
    expect(manager.getSnapshots().map(({ id }) => id)).toEqual(ids.slice(1));
    expect(deleteSnapshotIndexing.mock.calls).toEqual([[ids[0]]]);
    expect(fs.existsSync(path.join(root, '.snaps', 'store'))).toBe(true);
  });

  it('refuses an invalid setting instead of guessing', async () => {
    await expect(open({ maxSnapshots: 0 })).rejects.toThrow(
      /^maxSnapshots must be at least 1$/,
    );
  });

  it('edits and deletes', async () => {
    const manager = await open();
    write('a.txt', 'a');
    const id = await take(manager, 'first', ['x']);
    await manager.updateSnapshotContext(id, {
      tags: [],
      notes: 'n',
      isFavorite: true,
    });
    expect(manager.getSnapshotById(id)).toMatchObject({
      tags: [],
      notes: 'n',
      isFavorite: true,
      description: 'first',
    });
    expect(await manager.deleteSnapshot(id, { skipConfirm: true })).toBe(true);
    expect(manager.getSnapshots()).toEqual([]);
  });

  it('offers only files a snapshot can have', async () => {
    const manager = await open();
    write('.gitignore', 'out/\n');
    write('out/a.js', '');
    write('src/deep/a.ts', '');
    await take(manager, 'first');
    expect((await listSelectableFiles(manager)).sort()).toEqual([
      '.gitignore',
      'src/deep/a.ts',
    ]);
    const outcome = await manager.takeSnapshot('part', {
      isSelective: true,
      selectedFiles: ['src/deep/a.ts'],
    });
    expect(outcome.created).toBe(true);
  });
});
