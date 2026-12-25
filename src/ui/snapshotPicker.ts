import * as vscode from 'vscode';
import { isInteractiveUiDisabled } from '../headless';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import {
  changesInWords,
  dayGroup,
  nameOf,
  shortTime,
} from './describeSnapshot';

/** Lets someone choose a snapshot. Undefined means they chose none. */
export async function pickSnapshot(
  manager: SnapshotManager,
  title: string,
  snapshots = manager.getSnapshots(),
): Promise<Snapshot | undefined> {
  await manager.loaded;
  // Nobody can answer it in a test run, and then it never returns.
  if (isInteractiveUiDisabled()) {
    return undefined;
  }
  if (snapshots.length === 0) {
    void vscode.window.showInformationMessage('There are no snapshots yet.');
    return undefined;
  }
  const items: (vscode.QuickPickItem & { snapshot?: Snapshot })[] = [];
  let day = '';
  for (const snapshot of [...snapshots].reverse()) {
    const group = dayGroup(snapshot.timestamp);
    if (group !== day) {
      day = group;
      items.push({ label: day, kind: vscode.QuickPickItemKind.Separator });
    }
    const isCurrent = manager.isSnapshotActive(snapshot.id);
    const icon = isCurrent
      ? '$(circle-filled)'
      : snapshot.isFavorite
      ? '$(star-full)'
      : '$(circle-outline)';
    const facts = [
      isCurrent && 'current',
      shortTime(snapshot.timestamp),
      changesInWords(manager.getSnapshotChangeSummary(snapshot.id)),
      snapshot.tags?.map((tag) => `#${tag}`).join(' '),
      snapshot.taskReference,
    ];
    items.push({
      label: `${icon} ${nameOf(snapshot)}`,
      description: facts.filter(Boolean).join(' · '),
      detail: snapshot.notes?.split('\n')[0],
      snapshot,
    });
  }
  const chosen = await vscode.window.showQuickPick(items, {
    title,
    placeHolder: 'Search by description, time, tag or note',
    matchOnDescription: true,
    matchOnDetail: true,
  });
  return chosen?.snapshot;
}
