import * as vscode from 'vscode';
import { log } from '../logger';
import type { FileState, PendingState } from '../panel/messages';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import { nameOf } from './describeSnapshot';
import { FILES_SHOWN } from './snapshotList';

/** Many files change at once, for example when a branch is checked out. */
const FILE_EVENT_DELAY_MS = 400;

/** Changes in these are never part of a snapshot. */
const IGNORED = /[\\/](\.git|\.snapshots|node_modules)([\\/]|$)/;

const STATUS = { A: 'deleted', M: 'modified', D: 'added' } as const;

/**
 * Finds out which files changed since the snapshot the project is at. Only
 * works while somebody looks, because it makes the program read all files.
 */
export class PendingChanges implements vscode.Disposable {
  private readonly found = new vscode.EventEmitter<PendingState>();
  readonly onDidFind = this.found.event;
  private readonly subscriptions: vscode.Disposable[];
  private timer?: NodeJS.Timeout;
  private isWatched = false;
  private isRunning = false;
  private isOutdated = true;

  constructor(private readonly manager: SnapshotManager) {
    const root = manager.getWorkspaceRoot();
    const watcher = root
      ? vscode.workspace.createFileSystemWatcher(
          new vscode.RelativePattern(vscode.Uri.file(root), '**'),
        )
      : undefined;
    const changed = ({ fsPath }: vscode.Uri) => {
      if (!IGNORED.test(fsPath)) {
        this.update(FILE_EVENT_DELAY_MS);
      }
    };
    this.subscriptions = [
      this.found,
      manager.onDidChangeSnapshots(() => this.update()),
      vscode.workspace.onDidChangeTextDocument(({ document }) => {
        if (document.uri.scheme === 'file') {
          this.update(FILE_EVENT_DELAY_MS);
        }
      }),
      ...(watcher
        ? [
            watcher,
            watcher.onDidCreate(changed),
            watcher.onDidChange(changed),
            watcher.onDidDelete(changed),
          ]
        : []),
    ];
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }

  /** Whether the sidebar is open. */
  watch(isWatched: boolean): void {
    this.isWatched = isWatched;
    if (isWatched && this.isOutdated) {
      this.update();
    }
  }

  /** Looks again, after `delay` ms without another change. */
  update(delay = 0): void {
    this.isOutdated = true;
    clearTimeout(this.timer);
    if (this.isWatched) {
      this.timer = setTimeout(() => void this.run(), delay);
    }
  }

  private async run(): Promise<void> {
    if (this.isRunning) {
      // It looks again when it is done, because it is outdated now.
      return;
    }
    this.isRunning = true;
    this.isOutdated = false;
    try {
      this.found.fire(await this.find());
    } catch (error) {
      log(`Could not find the changed files: ${error}`);
    } finally {
      this.isRunning = false;
    }
    if (this.isOutdated) {
      this.update(FILE_EVENT_DELAY_MS);
    }
  }

  private async find(): Promise<PendingState> {
    const unsaved = vscode.workspace.textDocuments.filter(
      ({ isDirty, uri }) => isDirty && uri.scheme === 'file',
    ).length;
    const base = this.base();
    if (!base) {
      return { files: [], total: 0, unsaved };
    }
    // Restoring the snapshot would undo exactly these changes.
    const changes = await this.manager.calculateRestoreChanges(
      base,
      this.manager.getWorkspaceRoot() ?? '',
    );
    const files = changes
      .map(
        ({ relativePath, status }): FileState => ({
          path: relativePath,
          status: STATUS[status],
        }),
      )
      .sort((a, b) => a.path.localeCompare(b.path));
    return {
      since: { id: base.id, name: nameOf(base) },
      files: files.slice(0, FILES_SHOWN),
      total: files.length,
      unsaved,
    };
  }

  /** One with only some files says nothing about the others. */
  private base(): Snapshot | undefined {
    const active = this.manager.getActiveSnapshot();
    return active && !active.isSelective
      ? active
      : this.manager
          .getSnapshots()
          .reverse()
          .find(({ isSelective }) => !isSelective);
  }
}
