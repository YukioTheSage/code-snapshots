import * as vscode from 'vscode';
import type { SnapshotManager } from './snapshotManager';
import { asMarkdown, count, nameOf, timeAgo } from './ui/describeSnapshot';
import { VIEW_ID } from './ui/snapshotPanel';

/** "5m ago" changes by itself, so the text is written again this often. */
const CLOCK_MS = 60_000;

const LINKS = {
  takeSnapshot: 'Take Snapshot',
  previousSnapshot: 'Previous',
  nextSnapshot: 'Next',
  jumpToSnapshot: 'Restore...',
};

/** One item: how long ago the last snapshot was. The rest is in its hover text. */
export class StatusBarController implements vscode.Disposable {
  private readonly statusBarItem = vscode.window.createStatusBarItem(
    'codelapse',
    vscode.StatusBarAlignment.Left,
    100,
  );
  private readonly subscription: vscode.Disposable;
  private readonly clock = setInterval(() => this.updateStatusBar(), CLOCK_MS);
  private unsavedSince?: number;

  constructor(private readonly snapshotManager: SnapshotManager) {
    this.statusBarItem.name = 'CodeLapse';
    this.subscription = snapshotManager.onDidChangeSnapshots(() =>
      this.updateStatusBar(),
    );
    this.updateStatusBar();
    if (snapshotManager.getWorkspaceRoot()) {
      this.statusBarItem.show();
    }
  }

  /** Since when files were changed that are in no snapshot, or undefined. */
  setReminder(unsavedSince: number | undefined): void {
    if (this.unsavedSince !== unsavedSince) {
      this.unsavedSince = unsavedSince;
      this.updateStatusBar();
    }
  }

  private updateStatusBar(): void {
    const item = this.statusBarItem;
    const snapshots = this.snapshotManager.getSnapshots();
    const last = snapshots[snapshots.length - 1];
    if (!last) {
      item.text = '$(history) Take Snapshot';
      item.tooltip = 'Save all files of this project as they are now';
      item.command = 'vscode-snapshots.takeSnapshot';
      item.accessibilityInformation = {
        label: 'CodeLapse: no snapshots yet. Take one.',
      };
      return;
    }

    const active = this.snapshotManager.getActiveSnapshot();
    const age = timeAgo(last.timestamp);
    const position = active
      ? `at snapshot ${
          snapshots.findIndex(({ id }) => id === active.id) + 1
        } of ${snapshots.length}`
      : `not at a snapshot, ${count(snapshots.length, 'snapshot')} available`;
    const reminder = this.unsavedSince
      ? `Changes from ${timeAgo(this.unsavedSince)} are in no snapshot yet.`
      : '';

    item.text = this.unsavedSince
      ? `$(history) Last snapshot ${age}`
      : `$(history) ${age}`;
    item.command = `${VIEW_ID}.focus`;
    item.accessibilityInformation = {
      label: `CodeLapse: last snapshot ${age}, project is ${position}. ${reminder}`,
    };
    const tooltip = new vscode.MarkdownString('', true);
    tooltip.isTrusted = {
      enabledCommands: Object.keys(LINKS).map((id) => `vscode-snapshots.${id}`),
    };
    const where = active
      ? `Your files are at ${asMarkdown(nameOf(active))} (${position.replace(
          'at snapshot ',
          '',
        )})`
      : `Your files are at no snapshot (${count(
          snapshots.length,
          'snapshot',
        )})`;
    tooltip.appendMarkdown(
      [`**${asMarkdown(nameOf(last))}**`, `Last snapshot, ${age}`, where].join(
        '\n\n',
      ),
    );
    if (reminder) {
      tooltip.appendMarkdown(`\n\n$(info) ${reminder}`);
    }
    const links = Object.entries(LINKS).map(
      ([id, label]) => `[${label}](command:vscode-snapshots.${id})`,
    );
    tooltip.appendMarkdown(`\n\n---\n\n${links.join(' | ')}`);
    item.tooltip = tooltip;
  }

  dispose(): void {
    clearInterval(this.clock);
    this.subscription.dispose();
    this.statusBarItem.dispose();
  }
}
