import * as vscode from 'vscode';
import {
  toSnapshotPath,
  type RestoreChange,
  type RestoreResult,
  type Snapshot,
} from '../snapshotManager';
import { ACTIVE_NONE } from '../snapshotSelection';
import { getConfirmRestore } from '../config';
import { count, nameOf } from '../ui/describeSnapshot';
import { compareWithCurrent } from './compare';
import { showDone } from '../ui/messages';
import {
  register,
  snapshotFileFor,
  snapshotFor,
  type CommandDependencies,
  type SnapshotArgument,
  type SnapshotFileArgument,
} from './context';

const FILES_LISTED = 8;

/** The snapshot with the files as they were before the last restore. */
let lastBackup: { id: string; file?: string } | undefined;

/** Every restore calls this, or the undo would take back an older one. */
function setBackup(id: string | undefined, file?: string): void {
  lastBackup = id === undefined ? undefined : { id, file };
  void vscode.commands.executeCommand(
    'setContext',
    'vscode-snapshots.canUndoRestore',
    lastBackup !== undefined,
  );
}

export function registerRestoreCommands(deps: CommandDependencies): void {
  const { snapshotManager } = deps;
  lastBackup = undefined;

  const undo = async () => {
    const backup = lastBackup && snapshotManager.getSnapshotById(lastBackup.id);
    if (!lastBackup || !backup) {
      void vscode.window.showInformationMessage('There is no restore to undo.');
      return;
    }
    const { file } = lastBackup;
    const changes = (await changesOf(deps, backup)).filter(
      ({ relativePath }) => file === undefined || relativePath === file,
    );
    if (await saveOpenFiles(deps, changes, 'Undo the restore')) {
      const result = await apply(deps, backup, file);
      // Undoing twice brings the restored files back.
      setBackup(result.backupId, file);
      tellWhatWasLeft(result);
      showDone('Restore undone');
    }
  };

  register(deps, {
    jumpToSnapshot: [
      'Could not restore the snapshot',
      async (argument?: SnapshotArgument | string) => {
        const snapshot = await snapshotFor(deps, argument, 'Restore Snapshot');
        if (snapshot) {
          await restoreSnapshot(deps, snapshot);
        }
      },
    ],
    undoRestore: ['Could not undo the restore', undo],
    previousSnapshot: [
      'Could not go to the previous snapshot',
      () => navigate(deps, 'previous'),
    ],
    nextSnapshot: [
      'Could not go to the next snapshot',
      () => navigate(deps, 'next'),
    ],
    restoreFileFromSnapshot: [
      'Could not restore the file',
      (argument?: SnapshotFileArgument | vscode.Uri) =>
        restoreFile(deps, argument),
    ],
  });
}

/**
 * Asks, restores, and offers to undo it.
 * @returns whether the files are now as in the snapshot.
 */
export async function restoreSnapshot(
  deps: CommandDependencies,
  snapshot: Snapshot,
): Promise<boolean> {
  const name = nameOf(snapshot);
  const changes = await changesOf(deps, snapshot);
  if (changes.length === 0) {
    showDone(`Your files are already as in "${name}"`);
    return true;
  }
  if (getConfirmRestore()) {
    const choice = await vscode.window.showWarningMessage(
      `Restore "${name}"?`,
      { modal: true, detail: describeChanges(changes) },
      'Restore',
      'Review Changes',
    );
    if (choice === 'Review Changes') {
      await compareWithCurrent(deps, snapshot);
    }
    if (choice !== 'Restore') {
      return false;
    }
  }
  if (!(await saveOpenFiles(deps, changes, `Restore "${name}"`))) {
    return false;
  }

  const result = await apply(deps, snapshot);
  setBackup(result.backupId);
  tellWhatWasLeft(result);
  const done = `Restored "${name}": ${count(changes.length, 'file')} changed.`;
  if (result.backupId) {
    void vscode.window.showInformationMessage(done, 'Undo')?.then((choice) => {
      if (choice) {
        void vscode.commands.executeCommand('vscode-snapshots.undoRestore');
      }
    });
  } else {
    showDone(done);
  }
  return result.skipped.length === 0;
}

async function changesOf(
  { snapshotManager }: CommandDependencies,
  snapshot: Snapshot,
): Promise<RestoreChange[]> {
  const root = snapshotManager.getWorkspaceRoot();
  if (!root) {
    throw new Error('no folder is open');
  }
  return await snapshotManager.calculateRestoreChanges(snapshot, root);
}

/** The program makes the backup in the same step, so nothing can come between. */
async function apply(
  { snapshotManager }: CommandDependencies,
  snapshot: Snapshot,
  file?: string,
): Promise<RestoreResult> {
  return await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: 'Restoring files' },
    () =>
      snapshotManager.applySnapshotRestore(snapshot.id, {
        backup: true,
        ...(file !== undefined && { selectedFiles: [file] }),
      }),
  );
}

function describeChanges(changes: RestoreChange[]): string {
  const verbs = { A: 'Bring back', M: 'Change', D: 'Delete' };
  const lines = changes
    .slice(0, FILES_LISTED)
    .map(({ status, relativePath }) => `${verbs[status]} ${relativePath}`);
  if (changes.length > FILES_LISTED) {
    lines.push(`and ${count(changes.length - FILES_LISTED, 'more file')}`);
  }
  return `${lines.join(
    '\n',
  )}\n\nYour files as they are now are saved as a snapshot first, so you can undo this.`;
}

/**
 * Edits that are only in the editor would be in no backup, so they are saved
 * first. This is always asked: the setting is about routine, not about losing
 * work. Closing the question means no.
 */
async function saveOpenFiles(
  { snapshotManager }: CommandDependencies,
  changes: RestoreChange[],
  action: string,
): Promise<boolean> {
  const root = snapshotManager.getWorkspaceRoot() ?? '';
  const affected = new Set(changes.map(({ relativePath }) => relativePath));
  return await saveUnsaved(
    (file) => affected.has(toSnapshotPath(root, file)),
    action,
    'The edits are saved first, so they are in the snapshot you can go back to.',
  );
}

/** Asks to save the open files that `isAffected` picks by their full path. */
export async function saveUnsaved(
  isAffected: (file: string) => boolean,
  action: string,
  why: string,
): Promise<boolean> {
  const unsaved = vscode.workspace.textDocuments.filter(
    ({ isDirty, uri }) =>
      isDirty && uri.scheme === 'file' && isAffected(uri.fsPath),
  );
  if (unsaved.length === 0) {
    return true;
  }
  const names = unsaved.map(({ uri }) => vscode.workspace.asRelativePath(uri));
  const choice = await vscode.window.showWarningMessage(
    `${action} with unsaved edits in ${count(unsaved.length, 'file')}?`,
    {
      modal: true,
      detail: `${names.join('\n')}\n\n${why}`,
    },
    'Save and Continue',
  );
  if (choice !== 'Save and Continue') {
    return false;
  }
  const saved = await Promise.all(unsaved.map((document) => document.save()));
  if (saved.includes(false)) {
    throw new Error('an open file could not be saved');
  }
  return true;
}

function tellWhatWasLeft({ skipped, divergentBuffers }: RestoreResult): void {
  if (skipped.length > 0) {
    const [{ path: file, reason }] = skipped;
    const others =
      skipped.length > 1 ? ` The log names ${skipped.length - 1} more.` : '';
    void vscode.window.showWarningMessage(
      `Not restored: ${file} (${reason}).${others}`,
    );
  }
  if (divergentBuffers.length > 0) {
    void vscode.window.showWarningMessage(
      `These files have unsaved edits, which were kept: ${divergentBuffers.join(
        ', ',
      )}.`,
    );
  }
}

async function navigate(
  deps: CommandDependencies,
  direction: 'previous' | 'next',
): Promise<void> {
  const { snapshotManager } = deps;
  const index = snapshotManager.getNavigationTargetIndex(direction);
  if (index === ACTIVE_NONE) {
    showDone(`There is no ${direction} snapshot`);
    return;
  }
  const before = snapshotManager.getSnapshots();
  const target = before[index];
  if (vscode.workspace.textDocuments.some(({ isDirty }) => isDirty)) {
    const changes = await changesOf(deps, target);
    if (!(await saveOpenFiles(deps, changes, `Go to "${nameOf(target)}"`))) {
      return;
    }
  }
  const result = await apply(deps, target);
  setBackup(result.backupId);
  tellWhatWasLeft(result);
  // Without changes the backup is the snapshot that the files were at.
  const isSaved =
    !!result.backupId && before.every(({ id }) => id !== result.backupId);
  showDone(
    `${index + 1} of ${snapshotManager.getSnapshots().length}: ${nameOf(
      target,
    )}${isSaved ? '. Your changes were saved as a snapshot first' : ''}`,
  );
  await deps.panel.reveal(target);
}

async function restoreFile(
  deps: CommandDependencies,
  argument?: SnapshotFileArgument | vscode.Uri,
): Promise<void> {
  const chosen = await snapshotFileFor(deps, argument, 'Restore File From');
  if (!chosen) {
    return;
  }
  const { snapshot, file } = chosen;
  if (getConfirmRestore()) {
    const choice = await vscode.window.showWarningMessage(
      `Restore ${file} from "${nameOf(snapshot)}"?`,
      {
        modal: true,
        detail:
          'Your files as they are now are saved as a snapshot first, so you can undo this.',
      },
      'Restore',
    );
    if (choice !== 'Restore') {
      return;
    }
  }
  const change: RestoreChange = {
    relativePath: file,
    status: 'M',
    label: file,
    description: '',
  };
  if (!(await saveOpenFiles(deps, [change], `Restore ${file}`))) {
    return;
  }
  const { snapshotManager } = deps;
  const { backupId } = await snapshotManager.restoreSingleFile(
    snapshot.id,
    file,
  );
  setBackup(backupId, file);
  showDone(`Restored ${file}`);
  const root = snapshotManager.getWorkspaceRoot();
  if (root) {
    await vscode.window.showTextDocument(
      vscode.Uri.joinPath(vscode.Uri.file(root), file),
    );
  }
}
