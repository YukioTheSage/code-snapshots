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
    showQuickPick: jest.fn((items: unknown[]) => items[0]),
    setStatusBarMessage: jest.fn(),
  });
  const ask = jest.fn((method: string, data?: object) => {
    const answer = answers[method];
    return Promise.resolve(
      typeof answer === 'function' ? answer(data) : answer,
    );
  });
  registerWorktreeCommands({
    context: { subscriptions: [] },
    snapshotManager: { ask },
  } as never);
  return { run, ask };
}

const main = { path: '/code/app', branch: 'main', main: true, current: true };
const other = { path: '/code/x', branch: 'x', main: false, current: false };
const listWorktrees = {
  worktrees: [main, other],
  spares: { ready: 0, wanted: 0, included: ['node_modules'] },
};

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

  it('asks before work is lost, and never offers the open one', async () => {
    const removeWorktree = ({ force }: { force: boolean }) => {
      if (!force) {
        throw new Error(
          '/code/x has changes that are not committed: a.txt. Commit them, or use --force to lose them',
        );
      }
    };
    const { run, ask } = harness({ listWorktrees, removeWorktree });
    await run.removeWorktree();
    expect(jest.mocked(vscode.window.showQuickPick).mock.calls[0][0]).toEqual([
      expect.objectContaining({ label: 'x' }),
    ]);
    expect(vscode.window.showWarningMessage).toHaveBeenCalledWith(
      expect.any(String),
      {
        modal: true,
        detail: '/code/x has changes that are not committed: a.txt.',
      },
      'Remove',
    );
    expect(ask).toHaveBeenCalledTimes(2);

    jest
      .mocked(vscode.window.showWarningMessage)
      .mockResolvedValue('Remove' as never);
    await run.removeWorktree();
    expect(ask).toHaveBeenLastCalledWith('removeWorktree', {
      path: '/code/x',
      force: true,
    });
  });

  it('shows a refusal that cannot be forced', async () => {
    const { run, ask } = harness({
      listWorktrees,
      removeWorktree: () => {
        throw new Error('/code/x is locked (usb)');
      },
    });
    await run.removeWorktree();
    expect(vscode.window.showWarningMessage).not.toHaveBeenCalled();
    expect(vscode.window.showErrorMessage).toHaveBeenCalled();
    expect(ask).toHaveBeenCalledTimes(2);
  });
});
