import * as vscode from 'vscode';
import type { CommitOptions } from '../types/git.d';
import { nameOf } from '../ui/describeSnapshot';
import { showDone } from '../ui/messages';
import {
  register,
  snapshotFor,
  type CommandDependencies,
  type SnapshotArgument,
} from './context';
import { restoreSnapshot } from './restore';

export function registerGitCommands(deps: CommandDependencies): void {
  register(deps, {
    createGitCommitFromSnapshot: [
      'Could not commit the snapshot',
      (argument?: SnapshotArgument) => commitSnapshot(deps, argument),
    ],
  });
}

async function commitSnapshot(
  deps: CommandDependencies,
  argument?: SnapshotArgument,
): Promise<void> {
  const { snapshotManager, gitApi } = deps;
  const isEnabled = vscode.workspace
    .getConfiguration('vscode-snapshots.git')
    .get<boolean>('commitFromSnapshotEnabled', true);
  if (!isEnabled) {
    throw new Error('it is turned off in the settings');
  }
  const root = snapshotManager.getWorkspaceRoot();
  const repo = root && gitApi?.getRepository(vscode.Uri.file(root));
  if (!repo) {
    throw new Error('this folder is not a Git repository');
  }
  const snapshot = await snapshotFor(deps, argument, 'Commit Snapshot');
  if (!snapshot) {
    return;
  }
  if (snapshot.isSelective) {
    // The commit has all changed files, so it would have others too.
    throw new Error('it has only some of the files');
  }
  const message = await vscode.window.showInputBox({
    title: 'Commit Snapshot',
    prompt: 'Commit message. Your files are first restored to this snapshot.',
    value: nameOf(snapshot),
    validateInput: (text) => (text.trim() ? undefined : 'Type a message.'),
  });
  if (message && (await restoreSnapshot(deps, snapshot))) {
    await stageAndCommit(repo, message);
    showDone(`Committed: ${message}`);
  }
}

/**
 * Commits all changes of files that Git knows. `add([])` would add nothing, so
 * the commit would only have what was staged before. New files are not in it:
 * they would have to be named.
 */
export async function stageAndCommit(
  repo: { commit: (message: string, opts?: CommitOptions) => Promise<void> },
  message: string,
): Promise<void> {
  await repo.commit(message, { all: true });
}
