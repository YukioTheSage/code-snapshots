import * as path from 'path';
import * as vscode from 'vscode';
import { registerWorktreeCommands, worktreePath } from '../commands/worktree';

function harness(answers: Record<string, unknown>) {
  const run: Record<string, () => Promise<unknown>> = {};
  Object.assign(vscode.commands, {
    registerCommand: jest.fn((id: string, handler: never) => {
      run[id.replace('vscode-snapshots.', '')] = handler;
      return { dispose: jest.fn() };
    }),
    executeCommand: jest.fn(),
  });
  Object.assign(vscode.window, {
    showWarningMessage: jest.fn(),
    showInformationMessage: jest.fn(),
    showErrorMessage: jest.fn(),
    showInputBox: jest.fn(),
    showQuickPick: jest.fn(async (items: unknown[]) => (await items)[0]),
    setStatusBarMessage: jest.fn(),
    withProgress: jest.fn((_: unknown, work: () => unknown) => work()),
  });
  const ask = jest.fn((method: string, data?: object) => {
    const answer = answers[method];
    return Promise.resolve(
      typeof answer === 'function' ? answer(data) : answer,
    );
  });
  registerWorktreeCommands({
    context: { subscriptions: [] },
    snapshotManager: { ask, askAside: ask },
  } as never);
  const asked = (method: string) =>
    ask.mock.calls.filter(([name]) => name === method).map(([, data]) => data);
  return { run, ask, asked };
}

const main = { path: '/code/app', branch: 'main', main: true, current: true };
const other = { path: '/code/x', branch: 'x', main: false, current: false };
const listWorktrees = {
  worktrees: [main, other],
  removed: [] as object[],
  spares: { ready: 0, wanted: 0, included: ['node_modules'] },
};
const kept = {
  id: 'id-1',
  path: '/code/x',
  branch: 'x',
  removedAt: Date.now(),
  keptUntil: new Date(2030, 0, 25).getTime(),
  onlyHereCount: 2,
};
const pressing = (kind: 'Warning' | 'Information', choice: string) =>
  jest
    .mocked(vscode.window[`show${kind}Message`])
    .mockResolvedValueOnce(choice as never);
const settled = () => new Promise((resolve) => setImmediate(resolve));

describe('worktree commands', () => {
  it('puts a new one next to the project and offers to open it', async () => {
    const { run, ask } = harness({
      listWorktrees,
      createWorktree: { path: '/code/app.worktrees/feature-a' },
    });
    jest.mocked(vscode.window.showInputBox).mockResolvedValue('feature/a');
    jest
      .mocked(vscode.window.showInformationMessage)
      .mockResolvedValue('Open' as never);
    await run.newWorktree();
    expect(ask).toHaveBeenCalledWith('createWorktree', {
      path: worktreePath('/code/app', 'feature/a'),
      branch: 'feature/a',
    });
    expect(vscode.commands.executeCommand).toHaveBeenCalledWith(
      'vscode.openFolder',
      expect.anything(),
      { forceNewWindow: true },
    );
    expect(worktreePath('/code/app', 'feature/a')).toBe(
      path.join('/code/app.worktrees', 'feature-a'),
    );
  });

  it('gives two branches with alike names a folder each', () => {
    const taken = ['/code/app', worktreePath('/code/app', 'a-b')];
    expect(worktreePath('/code/app', 'A/b', taken)).toBe(
      path.join('/code/app.worktrees', 'A-b-2'),
    );
    expect(worktreePath('/code/app', 'c', taken)).toBe(
      path.join('/code/app.worktrees', 'c'),
    );
  });

  it('asks before work is removed, and never offers the open one', async () => {
    const removeWorktree = ({ force }: { force: boolean }) => {
      if (!force) {
        throw new Error(
          '/code/x has changes that are not committed: a.txt. Commit them, or use --force, which you can undo for 30 days',
        );
      }
      return { kept };
    };
    const { run, asked } = harness({ listWorktrees, removeWorktree });
    await run.removeWorktree();
    expect(
      await jest.mocked(vscode.window.showQuickPick).mock.calls[0][0],
    ).toEqual([expect.objectContaining({ label: 'x' })]);
    expect(vscode.window.showWarningMessage).toHaveBeenCalledWith(
      expect.stringContaining('You can undo that for 30 days'),
      {
        modal: true,
        detail: '/code/x has changes that are not committed: a.txt.',
      },
      'Remove',
    );
    expect(asked('removeWorktree')).toHaveLength(1);

    pressing('Warning', 'Remove');
    await run.removeWorktree();
    expect(asked('removeWorktree').pop()).toEqual({
      path: '/code/x',
      force: true,
    });
  });

  it('shows what there is to know before one is picked', async () => {
    const details = {
      merged: false,
      uncommitted: 1,
      size: 120 * 1024 * 1024,
      ignored: { onlyHereCount: 2 },
    };
    const { run } = harness({
      listWorktrees: (data?: { details: boolean }) => ({
        ...listWorktrees,
        worktrees: [
          main,
          data?.details ? { ...other, ...details } : other,
          { ...other, branch: null, commit: '0123456789', missing: true },
        ],
      }),
      removeWorktree: {},
    });
    await run.removeWorktree();
    const items = await jest.mocked(vscode.window.showQuickPick).mock
      .calls[0][0];
    expect(items).toEqual([
      expect.objectContaining({
        label: 'x',
        description:
          'not merged · 1 uncommitted file · 2 ignored files only there · 120 MB',
      }),
      expect.objectContaining({
        label: '01234567',
        description: 'the folder is gone',
      }),
    ]);
  });

  it('can still remove one when the details cannot be read', async () => {
    const { run, asked } = harness({
      listWorktrees: (data?: { details: boolean }) => {
        if (data?.details) {
          throw new Error('git is too old');
        }
        return listWorktrees;
      },
      removeWorktree: {},
    });
    await run.removeWorktree();
    expect(asked('removeWorktree')).toHaveLength(1);
  });

  it('offers to undo a removal', async () => {
    const { run, asked } = harness({
      listWorktrees,
      removeWorktree: { kept },
      restoreWorktree: { path: '/code/x', message: 'Not kept: node_modules' },
    });
    pressing('Information', 'Undo');
    await run.removeWorktree();
    await settled();
    const said = jest.mocked(vscode.window.showInformationMessage).mock.calls;
    expect(said[0]).toEqual([
      expect.stringMatching(
        /branch x is still there\. You can undo that until .*25.*, with 2 files that were only there\.$/,
      ),
      'Undo',
    ]);
    expect(asked('restoreWorktree')).toEqual([{ id: 'id-1' }]);
    expect(said[1][0]).toBe('Restored to /code/x. Not kept: node_modules.');
  });

  it('says why an undo did not work', async () => {
    const { run } = harness({
      listWorktrees,
      removeWorktree: { kept },
      restoreWorktree: () => {
        throw new Error('/code/x exists already');
      },
    });
    pressing('Information', 'Undo');
    await run.removeWorktree();
    await settled();
    expect(
      jest.mocked(vscode.window.showErrorMessage).mock.calls[0][0],
    ).toContain('/code/x exists already');
  });

  it('restores a removed one that is picked, and opens it', async () => {
    const empty = harness({ listWorktrees });
    await empty.run.restoreWorktree();
    expect(empty.asked('restoreWorktree')).toEqual([]);
    const { run, asked } = harness({
      listWorktrees: { ...listWorktrees, removed: [kept] },
      restoreWorktree: { path: '/code/x', warnings: ['The port is new.'] },
    });
    pressing('Warning', 'Open');
    await run.restoreWorktree();
    expect(asked('restoreWorktree')).toEqual([{ id: 'id-1' }]);
    expect(vscode.commands.executeCommand).toHaveBeenCalledWith(
      'vscode.openFolder',
      expect.anything(),
      { forceNewWindow: true },
    );
  });

  it('shows a refusal that cannot be forced', async () => {
    const { run, asked } = harness({
      listWorktrees,
      removeWorktree: () => {
        throw new Error('/code/x is locked (usb)');
      },
    });
    await run.removeWorktree();
    expect(vscode.window.showWarningMessage).not.toHaveBeenCalled();
    expect(vscode.window.showErrorMessage).toHaveBeenCalled();
    expect(asked('removeWorktree')).toHaveLength(1);
  });
});
