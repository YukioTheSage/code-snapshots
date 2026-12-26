import * as vscode from 'vscode';
import { registerCommands } from '../commands';

/** Runs Commit Snapshot with files that are as in the snapshot already. */
async function commit(options: {
  replies: (object | Error)[];
  choice?: string;
  isSelective?: boolean;
}) {
  let run: (argument: object) => Promise<unknown> = async () => undefined;
  Object.assign(vscode.commands, {
    registerCommand: jest.fn((id: string, handler: never) => {
      if (id === 'vscode-snapshots.createGitCommitFromSnapshot') run = handler;
      return { dispose: jest.fn() };
    }),
    executeCommand: jest.fn(),
  });
  Object.assign(vscode.window, {
    withProgress: jest.fn((_options: unknown, task: () => unknown) => task()),
    showInputBox: jest.fn().mockResolvedValue('my message'),
    showInformationMessage: jest.fn().mockResolvedValue(options.choice),
    showErrorMessage: jest.fn().mockResolvedValue(undefined),
    setStatusBarMessage: jest.fn(),
  });
  Object.assign(vscode.workspace, {
    getConfiguration: jest.fn(() => ({
      get: (_key: string, fallback?: unknown) => fallback,
    })),
  });
  const snapshot = {
    id: 'one',
    timestamp: 1,
    description: 'one',
    isSelective: options.isSelective,
  };
  const replies = [...options.replies];
  const ask = jest.fn<Promise<unknown>, [string, object]>(async () => {
    const reply = replies.shift();
    if (reply instanceof Error) throw reply;
    return reply;
  });
  const repository = { commit: jest.fn(), add: jest.fn() };
  registerCommands({
    context: { subscriptions: [] },
    snapshotManager: {
      getWorkspaceRoot: () => '/ws',
      getSnapshotById: () => snapshot,
      calculateRestoreChanges: async () => [],
      ask,
    },
    gitApi: { getRepository: () => repository },
    panel: {},
    changeNotifier: {},
  } as never);
  await run({ snapshot });
  expect(repository.commit).not.toHaveBeenCalled();
  return ask.mock.calls;
}

const call = (includeUntracked: boolean) => [
  'createGitCommitFromSnapshot',
  { snapshotId: 'one', commitMessage: 'my message', includeUntracked },
];
const newFile = {
  path: 'new.ts',
  reason: 'git does not track this file; use -u to include it',
};
const shown = (name: 'showInformationMessage' | 'showErrorMessage') =>
  (vscode.window[name] as jest.Mock).mock.calls.map(([text]) => text);

describe('Commit Snapshot', () => {
  it('leaves the commit to the program, which takes only the snapshot', async () => {
    expect(await commit({ replies: [{}] })).toEqual([call(false)]);
    expect(shown('showInformationMessage')).toEqual([]);
    expect(await commit({ replies: [{}], isSelective: true })).toHaveLength(1);
  });

  it('tells which new files are not in it, and can add them', async () => {
    const replies = [{ skipped: [newFile] }, {}];
    expect(await commit({ replies })).toEqual([call(false)]);
    expect(shown('showInformationMessage')[0]).toContain(
      'without 1 new file: new.ts',
    );
    const choice = 'Commit New Files Too';
    expect(await commit({ replies, choice })).toEqual([
      call(false),
      call(true),
    ]);
  });

  it('offers to commit a snapshot that only has new files', async () => {
    const replies = [
      new Error('Snapshot one only adds files git has not tracked (new.ts)'),
      {},
    ];
    const choice = 'Commit New Files Too';
    expect(await commit({ replies, choice })).toHaveLength(2);
    expect(shown('showErrorMessage')).toEqual([]);
  });

  it('shows why a commit failed', async () => {
    expect(await commit({ replies: [new Error('lint says no')] })).toHaveLength(
      1,
    );
    expect(shown('showErrorMessage')[0]).toContain('lint says no');
  });
});
