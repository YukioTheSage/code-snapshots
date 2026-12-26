import * as vscode from 'vscode';
import { SnapshotManager } from './snapshotManager'; // Assuming SnapshotManager is accessible
import { log } from './logger';

export class SnapshotContentProvider
  implements vscode.TextDocumentContentProvider
{
  // Keep a reference to the SnapshotManager instance
  private snapshotManager: SnapshotManager;

  constructor(manager: SnapshotManager) {
    this.snapshotManager = manager;
  }

  // Event emitter for content changes (optional but good practice)
  private _onDidChange = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this._onDidChange.event;

  /**
   * Provides the content for a snapshot file URI.
   * The URI format is expected to be: snapshot-diff://<snapshotId>/<relativePath>
   * @param uri The virtual document URI.
   * @returns The file content as a string, or an empty string if not found/error.
   */
  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    log(
      `SnapshotContentProvider: Providing content for URI: ${uri.toString()}`,
    );

    const snapshotId = uri.authority; // <snapshotId>
    const relativePath =
      new URLSearchParams(uri.query).get('file') ?? uri.path.replace(/^\//, '');

    if (!snapshotId || !relativePath) {
      log(
        `Error: Invalid URI format for SnapshotContentProvider: ${uri.toString()}`,
      );
      vscode.window.showErrorMessage(`Invalid snapshot URI: ${uri.toString()}`);
      return ''; // Return empty content for invalid URIs
    }

    log(
      `SnapshotContentProvider: Requesting content for snapshotId=${snapshotId}, relativePath=${relativePath}`,
    );

    try {
      // Use the public method from SnapshotManager to get the file content
      const content = await this.snapshotManager.getSnapshotFileContentPublic(
        snapshotId,
        relativePath,
      );

      if (content === null) {
        log(
          `Warning: Content for ${relativePath} in snapshot ${snapshotId} is null (possibly deleted or error).`,
        );
        // Return empty string for null content, diff view will show it as empty
        return '';
      }

      log(
        `SnapshotContentProvider: Content retrieved successfully for ${relativePath}`,
      );
      return content;
    } catch (error: unknown) {
      const errMsg = error instanceof Error ? error.message : String(error);
      log(`Error retrieving snapshot content for ${uri.toString()}: ${errMsg}`);
      vscode.window.showErrorMessage(
        `Failed to load snapshot content for ${relativePath}: ${errMsg}`,
      );
      return ''; // Return empty content on error
    }
  }

  /**
   * The address of a file in a snapshot. It is the same each time, because a
   * snapshot never changes, so opening it twice shows the same tab. The path is
   * the one in the project, or VS Code says that the file was renamed.
   */
  static getUri(snapshotId: string, relativePath: string): vscode.Uri {
    const root = vscode.workspace.workspaceFolders?.[0]?.uri;
    return vscode.Uri.joinPath(root ?? vscode.Uri.file('/'), relativePath).with(
      {
        scheme: 'snapshot-diff',
        authority: snapshotId,
        query: new URLSearchParams({ file: relativePath }).toString(),
      },
    );
  }
}
