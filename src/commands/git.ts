import * as vscode from 'vscode';
import { count, nameOf } from '../ui/describeSnapshot';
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
  const message = await vscode.window.showInputBox({
    title: 'Commit Snapshot',
    prompt: 'Commit message. Your files are first restored to this snapshot.',
    value: nameOf(snapshot),
    validateInput: (text) => (text.trim() ? undefined : 'Type a message.'),
  });
  if (!message || !(await restoreSnapshot(deps, snapshot))) {
    return;
  }
  const commit = (withNew: boolean) =>
    commitFiles(snapshotManager, snapshot.id, message, withNew);
  let offer = '';
  try {
    const left = await commit(false);
    if (left.length > 0) {
      offer = `Committed without ${count(left.length, 'new file')}: ${listSome(
        left,
      )}`;
    }
  } catch (error) {
    if (!/git has not tracked/.test(String(error))) {
      throw error;
    }
    offer = 'Nothing committed: the snapshot only has new files';
  }
  if (offer) {
    const choice = await vscode.window.showInformationMessage(
      `${offer}. Git does not track new files until they are added.`,
      'Commit New Files Too',
    );
    if (!choice) {
      return;
    }
    await commit(true);
  }
  showDone(`Committed: ${message}`);
}

/**
 * Commits the files of a snapshot that was just restored. The program sees to
 * it that nothing else gets in, such as changes of files the snapshot does not
 * have, or what was staged before.
 * @returns new files of the snapshot that are not in the commit
 */
async function commitFiles(
  snapshotManager: CommandDependencies['snapshotManager'],
  snapshotId: string,
  commitMessage: string,
  includeUntracked: boolean,
): Promise<string[]> {
  const { skipped } = await snapshotManager.ask<{
    skipped?: { path: string; reason: string }[];
  }>('createGitCommitFromSnapshot', {
    snapshotId,
    commitMessage,
    includeUntracked,
  });
  return (skipped ?? [])
    .filter(({ reason }) => reason.startsWith('git does not track'))
    .map(({ path }) => path);
}

function listSome(paths: string[]): string {
  const shown = paths.slice(0, 3).join(', ');
  return paths.length > 3 ? `${shown} and ${paths.length - 3} more` : shown;
}
