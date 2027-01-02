import * as vscode from 'vscode';
import { log } from '../logger';

/** Says what could not be done, and why. */
export function showFailure(failure: string, error: unknown): void {
  const reason = error instanceof Error ? error.message : String(error);
  log(`${failure}: ${reason}`);
  void vscode.window
    .showErrorMessage(`${failure}: ${reason}`, 'Show Logs')
    ?.then((choice) => {
      if (choice) {
        void vscode.commands.executeCommand('vscode-snapshots.showLogs');
      }
    });
}

/** For what went well: seen, but not in the way. */
export function showDone(message: string): void {
  vscode.window.setStatusBarMessage(`$(check) ${message}`, 5000);
}
