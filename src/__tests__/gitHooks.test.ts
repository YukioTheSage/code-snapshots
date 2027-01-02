import * as vscode from 'vscode';
import * as engine from '../engine';
import type { SnapshotManager } from '../snapshotManager';
import { registerGitHooksCommands, renewGitHooks } from '../gitHooks';
import { addCommandToTerminals } from '../terminalCommand';

const KEY = 'gitHooks.program';

function setUp(stored?: string) {
  const state = new Map<string, unknown>(stored ? [[KEY, stored]] : []);
  const appended: string[][] = [];
  const context = {
    subscriptions: [],
    workspaceState: {
      get: (key: string) => state.get(key),
      update: async (key: string, value: unknown) => {
        state.set(key, value);
      },
    },
    environmentVariableCollection: {
      clear: jest.fn(() => appended.splice(0)),
      append: (...change: string[]) => appended.push(change),
    },
  } as unknown as vscode.ExtensionContext;
  const ask = jest.fn().mockResolvedValue({
    results: [{ hook: 'pre-push', action: 'installed' }],
  });
  const snapshotManager = {
    ask,
    getWorkspaceRoot: () => '/w',
  } as unknown as SnapshotManager;
  return { state, appended, context, ask, snapshotManager };
}

describe('Git hooks and the terminal command', () => {
  beforeEach(() => {
    jest.restoreAllMocks();
    jest.spyOn(engine, 'findProgram').mockReturnValue('/ext-2/bin/codelapse');
  });

  async function runCommand(
    id: string,
    deps: ReturnType<typeof setUp>,
  ): Promise<void> {
    const register = jest
      .spyOn(vscode.commands, 'registerCommand')
      .mockReturnValue({ dispose: () => undefined });
    registerGitHooksCommands(deps);
    const found = register.mock.calls.find(([name]) => name === id);
    await found?.[1]();
  }

  it('installs through the program and remembers which one', async () => {
    const deps = setUp();
    const tell = jest.spyOn(vscode.window, 'showInformationMessage');
    await runCommand('vscode-snapshots.installGitHooks', deps);
    expect(deps.ask).toHaveBeenCalledWith('installGitHooks');
    expect(deps.state.get(KEY)).toBe('/ext-2/bin/codelapse');
    expect(tell).toHaveBeenCalledWith(
      'Git hooks installed: pre-push installed.',
    );
  });

  it('forgets the program when the hooks are removed', async () => {
    const deps = setUp('/ext-1/bin/codelapse');
    await runCommand('vscode-snapshots.uninstallGitHooks', deps);
    expect(deps.ask).toHaveBeenCalledWith('uninstallGitHooks');
    expect(deps.state.get(KEY)).toBeUndefined();
  });

  it('shows why it failed, and remembers nothing', async () => {
    const deps = setUp();
    deps.ask.mockRejectedValue(new Error('Not a Git repository'));
    const tell = jest.spyOn(vscode.window, 'showErrorMessage');
    await runCommand('vscode-snapshots.installGitHooks', deps);
    expect(tell).toHaveBeenCalledWith(
      'Could not install Git hooks: Not a Git repository',
    );
    expect(deps.state.has(KEY)).toBe(false);
  });

  it('points its hooks to the program of an updated extension', async () => {
    const deps = setUp('/ext-1/bin/codelapse');
    await renewGitHooks(deps);
    expect(deps.ask).toHaveBeenCalledWith('installGitHooks', { upgrade: true });
    expect(deps.state.get(KEY)).toBe('/ext-2/bin/codelapse');
  });

  it.each([undefined, '/ext-2/bin/codelapse'])(
    'has nothing to renew when the program was %s',
    async (stored) => {
      const deps = setUp(stored);
      await renewGitHooks(deps);
      expect(deps.ask).not.toHaveBeenCalled();
    },
  );

  it('adds the folder of the program to PATH, and drops an old one', () => {
    const { context, appended } = setUp();
    appended.push(['PATH', ':/ext-1/bin']);
    addCommandToTerminals(context, () => '/ext-2/bin/codelapse');
    expect(appended).toEqual([
      ['PATH', `${process.platform === 'win32' ? ';' : ':'}/ext-2/bin`],
    ]);
  });
});
