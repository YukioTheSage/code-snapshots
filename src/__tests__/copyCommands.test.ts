import * as vscode from 'vscode';
import { registerCopyCommands } from '../commands/copy';
import { Copies, type Copy } from '../ui/copies';

const login: Copy = {
  name: 'login',
  path: '/code/app-copies/login',
  current: false,
  changedCount: 1,
};
const changes = { added: [], modified: ['src/a.ts'], deleted: [] };
const snapshot = { id: 'step-1' };

const kept = {
  id: 'id-1',
  name: 'login',
  path: login.path,
  removedAt: Date.now(),
  keptUntil: new Date(2030, 0, 25).getTime(),
  onlyHereCount: 0,
};

type Answer = unknown | ((data: never) => unknown);

function harness(answers: Record<string, Answer> = {}, copy: object = {}) {
  const run: Record<string, (argument?: object) => Promise<unknown>> = {};
  const started: unknown[][] = [];
  Object.assign(vscode.commands, {
    registerCommand: jest.fn((id: string, handler: never) => {
      run[id.replace('vscode-snapshots.', '')] = handler;
      return { dispose: jest.fn() };
    }),
    executeCommand: jest.fn(async (...args: unknown[]) => {
      started.push(args);
    }),
  });
  const terminal = { show: jest.fn() };
  Object.assign(vscode.window, {
    showWarningMessage: jest.fn(),
    showInformationMessage: jest.fn(),
    showErrorMessage: jest.fn(),
    showInputBox: jest.fn(),
    showQuickPick: jest.fn((items: unknown[]) => items[0]),
    setStatusBarMessage: jest.fn(),
    createTerminal: jest.fn(() => terminal),
    withProgress: jest.fn((_: unknown, work: () => unknown) => work()),
  });
  Object.assign(vscode.workspace, { textDocuments: [] });
  const all: Record<string, Answer> = {
    listProjectCopies: {
      project: '/code/app',
      copies: [{ ...login, ...copy }],
      changedInSeveral: [],
      spares: { ready: 0, wanted: 0, included: [] },
      removed: [kept],
    },
    removeProjectCopy: {},
    ...answers,
  };
  const ask = jest.fn(async (method: string, data?: object) => {
    const answer = all[method];
    return typeof answer === 'function' ? answer(data) : answer;
  });
  const snapshotManager = {
    ask,
    askAside: ask,
    getWorkspaceRoot: () => '/code/app',
  };
  const panel = { revealCopy: jest.fn() };
  registerCopyCommands({
    context: { subscriptions: [] },
    snapshotManager,
    copies: new Copies(snapshotManager as never),
    panel,
  } as never);
  const asked = (method: string) =>
    ask.mock.calls.filter(([name]) => name === method).map(([, data]) => data);
  return { run, asked, started, terminal, panel };
}

const answerWith = (kind: 'Warning' | 'Information', choice: string) =>
  jest
    .mocked(vscode.window[`show${kind}Message`])
    .mockResolvedValueOnce(choice as never);
const row = { copyName: 'login' };

describe('copies for agents', () => {
  it('makes one with a name that is free, and opens a terminal there', async () => {
    const { run, asked, terminal } = harness({
      addProjectCopy: { path: '/code/app-copies/cart' },
    });
    jest.mocked(vscode.window.showInputBox).mockResolvedValue(' cart ');
    answerWith('Information', 'Open Terminal');
    await run.newCopy();
    expect(asked('addProjectCopy')).toEqual([
      expect.objectContaining({ name: 'cart' }),
    ]);
    expect(vscode.window.createTerminal).toHaveBeenCalledWith({
      name: 'Copy: cart',
      cwd: '/code/app-copies/cart',
    });
    expect(terminal.show).toHaveBeenCalled();
    const [{ validateInput, value }] = jest.mocked(vscode.window.showInputBox)
      .mock.calls[0] as [vscode.InputBoxOptions];
    expect(value).toBe('agent-1');
    expect(validateInput?.('LOGIN')).toMatch(/already/);
    expect(validateInput?.('a/b')).toMatch(/Use letters/);
    expect(validateInput?.('cart')).toBeUndefined();
  });

  it('makes one again without what snapshots have anyway', async () => {
    const { run, asked } = harness({
      addProjectCopy: ({ include }: { include?: string[] }) => {
        if (include) {
          throw new Error(
            'Cannot include node_modules: snapshots have it, so the copy gets it anyway',
          );
        }
        return { path: '/x' };
      },
    });
    Object.assign(vscode.workspace, {
      fs: { stat: jest.fn(async () => ({})) },
    });
    jest.mocked(vscode.window.showInputBox).mockResolvedValue('cart');
    await run.newCopy();
    expect(asked('addProjectCopy')).toEqual([
      { name: 'cart', include: ['node_modules'] },
      { name: 'cart' },
    ]);
    expect(vscode.window.showErrorMessage).not.toHaveBeenCalled();
  });

  it('merges, says what to look at, and can undo it', async () => {
    const { run, asked } = harness({
      mergeProjectCopy: { changes, mergedByLine: ['src/a.ts'], snapshot },
      undoAgentStep: { changes },
    });
    answerWith('Information', 'Undo');
    await run.mergeCopy(row);
    await new Promise(process.nextTick);
    expect(asked('mergeProjectCopy')).toEqual([
      { name: 'login', dryRun: true },
      { name: 'login' },
    ]);
    expect(
      jest.mocked(vscode.window.showInformationMessage).mock.calls[0][0],
    ).toBe(
      'Merged copy "login": 1 file changed. 1 file had changes on both sides, so check that they work together.',
    );
    expect(asked('undoAgentStep')).toEqual([{ id: 'step-1' }]);
  });

  it.each([
    ['is at work', { underWay: ['Codex: Edit a.ts'] }],
    ['wrote just now', { changedAt: Date.now() }],
  ])('asks first when an agent %s', async (_, copy) => {
    const { run, asked } = harness({ mergeProjectCopy: { changes } }, copy);
    await run.mergeCopy(row);
    expect(vscode.window.showWarningMessage).toHaveBeenCalledTimes(1);
    expect(asked('mergeProjectCopy')).toEqual([]);
  });

  it('saves open files that a merge changes, if one agrees', async () => {
    const { run, asked } = harness({ mergeProjectCopy: { changes, snapshot } });
    const document = (fsPath: string) => ({
      isDirty: true,
      uri: { scheme: 'file', fsPath },
      save: jest.fn(async () => true),
    });
    const inProject = document('/code/app/src/a.ts');
    const inCopy = document('/code/app-copies/login/b.ts');
    const other = document('/code/app/other.ts');
    Object.assign(vscode.workspace, {
      textDocuments: [inProject, inCopy, other],
    });
    await run.mergeCopy(row);
    // Closing the question means no.
    expect(asked('mergeProjectCopy')).toEqual([
      { name: 'login', dryRun: true },
    ]);
    answerWith('Warning', 'Save and Continue');
    await run.mergeCopy(row);
    expect(inProject.save).toHaveBeenCalled();
    expect(inCopy.save).toHaveBeenCalled();
    expect(other.save).not.toHaveBeenCalled();
    expect(asked('mergeProjectCopy').pop()).toEqual({ name: 'login' });
  });

  it('brings a conflict into the copy only when asked to, and shows it', async () => {
    const conflicts = [{ path: 'src/a.ts', deletedIn: 'project' }];
    const { run, asked, started, panel } = harness({
      mergeProjectCopy: { success: false, error: 'no', changes, conflicts },
      updateProjectCopy: { changes, conflicts },
    });
    await run.mergeCopy(row);
    expect(asked('updateProjectCopy')).toEqual([]);
    answerWith('Warning', 'Solve Conflicts');
    await run.mergeCopy(row);
    expect(asked('updateProjectCopy')).toEqual([{ name: 'login' }]);
    expect(panel.revealCopy).toHaveBeenCalledWith('login');
    expect(started.pop()?.[0]).toBe('vscode.open');
  });

  it('does not offer to solve what is in no snapshot', async () => {
    const conflicts = [{ path: 'notes', leftOutOfSnapshots: true }];
    const { run } = harness({
      mergeProjectCopy: {
        success: false,
        error: 'Move it away there',
        changes,
        conflicts,
      },
    });
    await run.mergeCopy(row);
    expect(vscode.window.showWarningMessage).not.toHaveBeenCalled();
    expect(
      jest.mocked(vscode.window.showErrorMessage).mock.calls[0][0],
    ).toContain('Move it away there');
  });

  it('never merges a copy with open conflicts', async () => {
    const conflicts = [{ path: 'src/a.ts', projectVersion: 'src/b.ts' }];
    const { run, asked, started } = harness({}, { conflicts });
    await run.mergeCopy(row);
    expect(asked('mergeProjectCopy')).toEqual([]);
    expect(started.pop()?.[0]).toBe('vscode.diff');
  });

  it('takes the version of one side, and then offers the merge', async () => {
    const { run, asked, started } = harness(
      { settleProjectCopy: { conflictsLeft: 0 } },
      { conflicts: [{ path: 'src/a.ts' }] },
    );
    answerWith('Information', 'Merge');
    await run.keepProjectVersion({ ...row, relativePath: 'src/a.ts' });
    expect(asked('settleProjectCopy')).toEqual([
      { name: 'login', filePath: 'src/a.ts', keep: 'project' },
    ]);
    await new Promise(process.nextTick);
    expect(started.pop()).toEqual(['vscode-snapshots.mergeCopy', row]);
  });

  it('asks before the work in a copy is lost', async () => {
    const { run, asked } = harness({
      removeProjectCopy: ({ force }: { force: boolean }) => {
        if (!force) {
          throw new Error(
            'Copy login has work that is not in the project: a.ts. Merge it first with: codelapse copy merge login. Or use --force to lose it',
          );
        }
      },
    });
    await run.removeCopy(row);
    expect(vscode.window.showWarningMessage).toHaveBeenCalledWith(
      'Remove copy "login" anyway? You can undo that for 30 days.',
      {
        modal: true,
        detail: 'Copy login has work that is not in the project: a.ts.',
      },
      'Remove',
    );
    expect(asked('removeProjectCopy')).toHaveLength(1);
    answerWith('Warning', 'Remove');
    await run.removeCopy(row);
    expect(asked('removeProjectCopy').pop()).toEqual({
      name: 'login',
      force: true,
    });
  });

  it('offers to undo a removal, and restores one later', async () => {
    const { run, asked } = harness({
      removeProjectCopy: { kept },
      restoreProjectCopy: { path: login.path },
    });
    answerWith('Information', 'Undo');
    await run.removeCopy(row);
    await new Promise((resolve) => setImmediate(resolve));
    expect(
      jest.mocked(vscode.window.showInformationMessage).mock.calls[0][0],
    ).toMatch(/^Copy "login" removed\. You can undo that until .*25.*\.$/);
    expect(asked('restoreProjectCopy')).toEqual([{ name: 'id-1' }]);

    await run.restoreCopy();
    expect(asked('restoreProjectCopy')).toHaveLength(2);
  });

  it('can remove a copy whose folder is gone, and do nothing else with it', async () => {
    const { run, asked } = harness({}, { problem: 'The folder is gone' });
    await run.mergeCopy(row);
    expect(
      jest.mocked(vscode.window.showErrorMessage).mock.calls[0][0],
    ).toContain('The folder is gone');
    await run.removeCopy(row);
    expect(asked('removeProjectCopy')).toEqual([
      { name: 'login', force: false },
    ]);
  });

  it('opens the changes against the files that both had', async () => {
    const files = [
      { path: 'src/a.ts', status: 'modified', before: 'old\n' },
      { path: 'new.ts', status: 'added', before: '' },
    ];
    const { run, started } = harness({
      compareProjectCopy: { path: login.path, files, total: 2 },
    });
    await run.compareCopy(row);
    const [command, title, shown] = started.pop() as [
      string,
      string,
      never[][],
    ];
    expect([command, title]).toEqual([
      'vscode.changes',
      'Changes in copy login',
    ]);
    expect(shown.map(([, before]) => before !== undefined)).toEqual([
      true,
      false,
    ]);
  });
});
