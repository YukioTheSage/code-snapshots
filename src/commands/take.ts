import * as vscode from 'vscode';
import type { TakeSnapshotOutcome } from '../snapshotManager';
import { nameOf } from '../ui/describeSnapshot';
import { askForSnapshot, type SnapshotInput } from '../ui/snapshotInput';
import { showDone } from '../ui/messages';
import { register, type CommandDependencies } from './context';

/** A keyboard shortcut can give these, and then nothing is asked. */
type TakeArguments = Partial<SnapshotInput>;

export function registerTakeCommands(deps: CommandDependencies): void {
  register(deps, {
    takeSnapshot: [
      'Could not take a snapshot',
      (given?: TakeArguments) => takeSnapshot(deps, given),
    ],
  });
}

async function takeSnapshot(
  { snapshotManager, changeNotifier, panel }: CommandDependencies,
  given?: TakeArguments,
): Promise<TakeSnapshotOutcome | undefined> {
  if (!snapshotManager.getWorkspaceRoot()) {
    void vscode.window.showInformationMessage(
      'Open a folder to take snapshots.',
    );
    return undefined;
  }
  const input =
    typeof given?.description === 'string'
      ? given
      : await askForSnapshot(snapshotManager);
  if (!input) {
    return undefined;
  }
  const outcome = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: 'Saving snapshot' },
    () =>
      snapshotManager.takeSnapshot(input.description, {
        tags: input.tags ?? [],
        isFavorite: input.isFavorite,
        isSelective: !!input.files,
        selectedFiles: input.files,
      }),
  );
  if (outcome.created) {
    changeNotifier.resetNotificationState();
    showDone(`Saved: ${nameOf(outcome.snapshot)}`);
    await panel.reveal(outcome.snapshot);
  } else {
    showDone('Nothing changed since the last snapshot');
  }
  return outcome;
}
