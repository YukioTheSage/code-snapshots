import * as vscode from 'vscode';
import { count, dayOf, shortTime } from './describeSnapshot';
import { showDone, showFailure } from './messages';

/** A worktree or copy that was removed, and can come back until then. */
export interface Kept {
  id: string;
  path: string;
  removedAt: number;
  keptUntil: number;
  onlyHereCount: number;
}

/** What a removal answers. Without `kept` there was nothing to keep. */
export interface Removal {
  kept?: Kept;
}

/** What bringing one back answers. */
export interface Restored {
  path: string;
  message?: string;
  warnings?: string[];
}

/** What the undo brings back is said only if it is nowhere else. */
function undoUntil({ onlyHereCount, keptUntil }: Kept): string {
  const undo = `You can undo that until ${dayOf(keptUntil)}`;
  if (onlyHereCount === 0) {
    return `${undo}.`;
  }
  const were = onlyHereCount === 1 ? 'was' : 'were';
  return `${undo}, with ${count(
    onlyHereCount,
    'file',
  )} that ${were} only there.`;
}

/** Says that it is gone, and offers to undo that. Nothing waits for the answer. */
export function offerUndo(
  text: string,
  kept: Kept | undefined,
  restore: () => Promise<Restored>,
): void {
  if (!kept) {
    showDone(text);
    return;
  }
  void vscode.window
    .showInformationMessage(`${text}. ${undoUntil(kept)}`, 'Undo')
    ?.then(async (choice) => {
      if (choice) {
        try {
          await restoreAndTell(restore);
        } catch (error) {
          showFailure('Could not undo that', error);
        }
      }
    });
}

/** Lets one be picked. Nothing if there is none, or none is picked. */
export async function pickRemoved<T extends Kept>(
  removed: T[],
  title: string,
  nameOf: (one: T) => string,
  none: string,
): Promise<T | undefined> {
  if (removed.length === 0) {
    void vscode.window.showInformationMessage(none);
    return undefined;
  }
  const picked = await vscode.window.showQuickPick(
    removed.map((one) => ({
      label: nameOf(one),
      description: `removed ${shortTime(one.removedAt)}, kept until ${dayOf(
        one.keptUntil,
      )}`,
      detail: one.path,
      one,
    })),
    { title, matchOnDetail: true },
  );
  return picked?.one;
}

export async function restoreAndTell(
  restore: () => Promise<Restored>,
): Promise<void> {
  const {
    path,
    message,
    warnings = [],
  } = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: 'Restoring' },
    restore,
  );
  const more = [message && `${message}.`, ...warnings].filter(Boolean);
  const text = [`Restored to ${path}.`, ...more].join(' ');
  const choice = await (warnings.length > 0
    ? vscode.window.showWarningMessage(text, 'Open')
    : vscode.window.showInformationMessage(text, 'Open'));
  if (choice) {
    await openInNewWindow(path);
  }
}

export async function openInNewWindow(folder: string): Promise<void> {
  await vscode.commands.executeCommand(
    'vscode.openFolder',
    vscode.Uri.file(folder),
    { forceNewWindow: true },
  );
}
