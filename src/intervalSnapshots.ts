import * as vscode from 'vscode';
import { log } from './logger';
import type { SnapshotManager } from './snapshotManager';

/** The longest `setTimeout` can wait; it fires at once for more. */
const LONGEST_WAIT_MS = 2 ** 31 - 1;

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
    clearTimeout(this.timer);
    this.timer = undefined;
    this.settings.dispose();
  }

  private start(): void {
    clearTimeout(this.timer);
    const minutes = vscode.workspace
      .getConfiguration('vscode-snapshots')
      .get<number>('autoSnapshotInterval', 0);
    if (minutes > 0) {
      log(`Automatic snapshots every ${minutes} minutes`);
      this.wait(minutes, Date.now() + minutes * 60_000);
    }
  }

  /** Waits in steps if it has to, and starts anew only after the snapshot. */
  private wait(minutes: number, until: number): void {
    const left = Math.max(0, until - Date.now());
    const timer = setTimeout(() => {
      if (left > LONGEST_WAIT_MS) {
        this.wait(minutes, until);
        return;
      }
      void this.take(minutes).then(() => {
        // Not after a change of the setting, which has its own timer.
        if (this.timer === timer) {
          this.wait(minutes, Date.now() + minutes * 60_000);
        }
      });
    }, Math.min(left, LONGEST_WAIT_MS));
    this.timer = timer;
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
