import * as vscode from 'vscode';
import { log } from './logger';
import type { SnapshotManager } from './snapshotManager';

/** Takes a snapshot every so many minutes, if the setting says so. */
export class IntervalSnapshots implements vscode.Disposable {
  private timer?: NodeJS.Timeout;
  private readonly settings: vscode.Disposable;

  constructor(private readonly manager: SnapshotManager) {
    this.start();
    this.settings = vscode.workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration('vscode-snapshots.autoSnapshotInterval')) {
        this.start();
      }
    });
  }

  dispose(): void {
    clearInterval(this.timer);
    this.settings.dispose();
  }

  private start(): void {
    clearInterval(this.timer);
    const minutes = vscode.workspace
      .getConfiguration('vscode-snapshots')
      .get<number>('autoSnapshotInterval', 0);
    if (minutes > 0) {
      log(`Automatic snapshots every ${minutes} minutes`);
      this.timer = setInterval(() => void this.take(minutes), minutes * 60_000);
    }
  }

  private async take(minutes: number): Promise<void> {
    const now = new Date();
    try {
      // The program decides whether there is anything new to save.
      const { created } = await this.manager.takeSnapshot(
        `Auto snapshot at ${now.toLocaleTimeString()}`,
        {
          tags: ['auto', 'timed', 'scheduled'],
          notes: `Automatically created snapshot from the ${minutes}-minute interval setting on ${now.toLocaleDateString()} at ${now.toLocaleTimeString()}`,
        },
      );
      log(
        created ? 'Automatic snapshot taken' : 'Automatic snapshot: no changes',
      );
    } catch (error) {
      log(`Automatic snapshot failed: ${error}`);
    }
  }
}
