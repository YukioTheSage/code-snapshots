import * as vscode from 'vscode';
import * as path from 'path';
import { promises as fsPromises } from 'fs';
import type { Engine } from './engine';
import { log, logVerbose } from './logger';
import { getSnapshotLocation } from './config';
import {
  ACTIVE_NONE,
  resolveActiveIndex,
  resolveNavigationTarget,
  type NavigationDirection,
} from './snapshotSelection';

/** One file of a snapshot, compared with the snapshot before it. */
export interface SnapshotFile {
  status: 'added' | 'modified' | 'deleted' | 'unchanged';
  /** Only set for a file that went away with this snapshot. */
  deleted?: boolean;
  size?: number;
  linesAdded?: number;
  linesRemoved?: number;
}

/** By path from the workspace folder, always with forward slashes. */
export type SnapshotFiles = Record<string, SnapshotFile>;

export interface Snapshot {
  id: string;
  timestamp: number;
  description: string;
  gitBranch?: string;
  gitCommitHash?: string;
  tags?: string[];
  notes?: string;
  taskReference?: string;
  isFavorite?: boolean;
  /** Whether it has only the files in `selectedFiles`. */
  isSelective?: boolean;
  selectedFiles?: string[];
}

export interface SnapshotWithFiles extends Snapshot {
  files: SnapshotFiles;
}

/** A file a restore left as it was, and why. */
export interface SkippedFile {
  path: string;
  reason: string;
}

export interface RestoreResult {
  /** How many files were written. */
  restored: number;
  /** How many files were deleted. */
  deleted: number;
  skipped: SkippedFile[];
  /** The snapshot to go back to, if there was something to keep. */
  backupId?: string;
  /**
   * Paths whose content on disk was replaced while an editor still holds other,
   * unsaved text.
   */
  divergentBuffers: string[];
  /**
   * Whether only the files this snapshot has were written. The workspace is
   * then only partly in the state of the snapshot, so callers must not say that
   * it matches.
   */
  selective: boolean;
}

export interface RestoreChange {
  label: string;
  description: string;
  relativePath: string;
  status: 'A' | 'M' | 'D';
  isDirty?: boolean;
}

/**
 * What a call to `takeSnapshot` actually did.
 *
 * A snapshot is skipped when an auto-snapshot finds nothing has changed, so
 * "a snapshot exists afterwards" is not the same as "this call created one".
 * Callers must narrow on `created` before reading `snapshot`.
 */
export type TakeSnapshotOutcome =
  | { created: true; snapshot: Snapshot }
  | { created: false; reason: 'no-changes' };

export interface ChangeSummary {
  added: number;
  modified: number;
  deleted: number;
}

/** How many snapshots' file lists are kept in memory. */
const FILE_LISTS_KEPT = 8;

/** In which full snapshots each path changed, as positions in ids. */
interface FileChanges {
  ids: string[];
  files: Record<string, number[]>;
}

/** Lines count from 0. */
export interface ChangedLines {
  /** New lines, from the first to before the second. */
  added: [start: number, end: number][];
  /** Lines after which others are gone. */
  goneAfter: number[];
}

/** Changes by the command line come as several file events. */
const STORE_EVENT_DELAY_MS = 150;

const NO_CHANGES: ChangeSummary = { added: 0, modified: 0, deleted: 0 };

/** A path as snapshots write it, on every system. */
export function toSnapshotPath(workspaceRoot: string, file: string): string {
  return withSlashes(path.relative(workspaceRoot, file));
}

/** On Windows other callers may still write a path with backslashes. */
function withSlashes(file: string): string {
  return file.split(path.sep).join('/');
}

/**
 * The snapshots of the open folder.
 *
 * The CodeLapse program does the work and owns the store. This class keeps the
 * list of snapshots in memory, because the views read it without waiting, and
 * does what only VS Code can: ask, tell, and reload open editors.
 */
export class SnapshotManager implements vscode.Disposable {
  private snapshots: Snapshot[] = [];
  /**
   * The snapshot the workspace reflects, or null when it is at none. Identity
   * is stored and the position derived, because the list changes.
   */
  private activeSnapshotId: string | null = null;
  private summaries = new Map<string, ChangeSummary>();
  /** The list is shown, but what its snapshots changed is not known yet. */
  private countsAreMissing = false;
  private fileLists = new Map<string, Promise<SnapshotFiles>>();
  private fileChanges?: Promise<FileChanges>;
  private damagedFiles: Record<string, string[]> = {};
  /** Done when the list was read for the first time, or could not be. */
  public readonly loaded: Promise<void>;
  /** Why the list could not be read when the window opened. */
  public loadError?: string;
  /** Once for each window is enough, as automatic snapshots go on. */
  private hasAskedAboutLimit = false;
  private refreshing: Promise<void> = Promise.resolve();
  private storeWatcher?: vscode.Disposable;
  private storeEventTimer?: NodeJS.Timeout;
  private readonly workspaceRoot: string | null;
  private readonly _onDidChangeSnapshots = new vscode.EventEmitter<void>();
  public readonly onDidChangeSnapshots: vscode.Event<void> =
    this._onDidChangeSnapshots.event;

  /** @param engine The program, or null when no folder is open. */
  constructor(private readonly engine: Engine | null) {
    this.workspaceRoot =
      vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? null;
    if (engine) {
      this.watchStore();
      // Counting changes takes longer than the list, so the list is enough.
      const listed = new Promise<void>((resolve) => {
        const first = this.onDidChangeSnapshots(() => {
          first.dispose();
          resolve();
        });
      });
      const read = this.refresh().catch((error) => {
        this.loadError = describe(error);
        log(`Could not read the snapshots: ${this.loadError}`);
        this._onDidChangeSnapshots.fire();
        vscode.window.showErrorMessage(
          `CodeLapse could not read the snapshots: ${this.loadError}`,
        );
      });
      this.loaded = Promise.race([listed, read]);
    } else {
      this.loaded = Promise.resolve();
    }
  }

  public dispose(): void {
    this.storeWatcher?.dispose();
    if (this.storeEventTimer) {
      clearTimeout(this.storeEventTimer);
    }
    this.engine?.dispose();
    this._onDidChangeSnapshots.dispose();
  }

  public getWorkspaceRoot(): string | null {
    return this.workspaceRoot;
  }

  /** Asks the program something this class has no method for. */
  public async ask<T = unknown>(method: string, data?: object): Promise<T> {
    if (!this.engine) {
      throw new Error('No workspace folder open');
    }
    return await this.engine.call<T>(method, data);
  }

  /** The same for what can take long, so that nothing else has to wait. */
  public async askAside<T = unknown>(
    method: string,
    data?: object,
  ): Promise<T> {
    if (!this.engine) {
      throw new Error('No workspace folder open');
    }
    return await this.engine.callAside<T>(method, data);
  }

  // ---- The list of snapshots ----

  /** Reads the list again, and tells the views if it changed. */
  public refresh(): Promise<void> {
    const run = this.refreshing.then(() => this.readList());
    this.refreshing = run.catch(() => undefined);
    return run;
  }

  private async readList(): Promise<void> {
    const { snapshots, currentSnapshot: active } = await this.ask<{
      snapshots: Snapshot[];
      currentSnapshot: string | null;
    }>('getHistory');
    const before = this.snapshots;
    const activeBefore = this.activeSnapshotId;
    const changed =
      this.loadError !== undefined ||
      this.countsAreMissing ||
      active !== activeBefore ||
      JSON.stringify(snapshots) !== JSON.stringify(before);
    if (!changed) {
      return;
    }

    // What a snapshot changed depends on the snapshot before it.
    const pair = (list: Snapshot[], index: number) =>
      `${list[index - 1]?.id} ${list[index].id}`;
    const pairsBefore = new Set(before.map((_, index) => pair(before, index)));
    const summaries = new Map<string, ChangeSummary>();
    const unknown: string[] = [];
    snapshots.forEach(({ id }, index) => {
      const known = this.summaries.get(id);
      if (known && pairsBefore.has(pair(snapshots, index))) {
        summaries.set(id, known);
      } else {
        unknown.push(id);
        this.fileLists.delete(id);
      }
    });
    if (unknown.length > 0) {
      this.countsAreMissing = true;
      if (before.length === 0) {
        // Counting reads every snapshot. The list does not have to wait.
        this.show(snapshots, active, summaries);
      }
      // One question for all of them, because there can be a thousand.
      const { counts } = await this.ask<{
        counts: Record<string, ChangeSummary | { error: string }>;
      }>('getChangeCounts', { ids: unknown });
      for (const [id, count] of Object.entries(counts)) {
        if ('error' in count) {
          // A damaged snapshot must not hide the others.
          log(`Could not compare snapshot ${id}: ${count.error}`);
        } else {
          summaries.set(id, count);
        }
      }
      this.countsAreMissing = false;
    }
    this.show(snapshots, active, summaries);

    // Deleted here, by the limits, or by the command line.
    const present = new Set(snapshots.map(({ id }) => id));
    for (const { id } of before) {
      if (!present.has(id)) {
        this.fileLists.delete(id);
      }
    }
  }

  private show(
    snapshots: Snapshot[],
    active: string | null,
    summaries: Map<string, ChangeSummary>,
  ): void {
    this.loadError = undefined;
    this.snapshots = snapshots;
    this.activeSnapshotId = active;
    this.summaries = summaries;
    this.fileChanges = undefined;
    this._onDidChangeSnapshots.fire();
  }

  /** After a change that is already done, so a failure here can only be told. */
  private async refreshAfterChange(): Promise<void> {
    try {
      await this.refresh();
    } catch (error) {
      log(`Could not read the snapshots again: ${describe(error)}`);
    }
  }

  /** The command line, or another window, can change the store too. */
  private watchStore(): void {
    this.storeWatcher?.dispose();
    const location = getSnapshotLocation();
    if (!this.workspaceRoot || typeof location !== 'string') {
      return;
    }
    const store = path.resolve(this.workspaceRoot, location, 'store');
    const watcher = vscode.workspace.createFileSystemWatcher(
      new vscode.RelativePattern(
        vscode.Uri.file(store),
        '{current,snapshots/*.json}',
      ),
    );
    const changed = () => {
      if (this.storeEventTimer) {
        clearTimeout(this.storeEventTimer);
      }
      this.storeEventTimer = setTimeout(
        () => void this.refreshAfterChange(),
        STORE_EVENT_DELAY_MS,
      );
    };
    watcher.onDidCreate(changed);
    watcher.onDidChange(changed);
    watcher.onDidDelete(changed);
    this.storeWatcher = watcher;
  }

  /** Call this when a setting of the program changed. */
  public async reloadSettings(): Promise<void> {
    this.engine?.restart();
    // The store can be another one now. Its snapshots are not deleted ones.
    this.snapshots = [];
    this.activeSnapshotId = null;
    this.summaries.clear();
    this.fileLists.clear();
    this.damagedFiles = {};
    this._onDidChangeSnapshots.fire();
    this.watchStore();
    if (this.engine) {
      await this.refresh();
    }
  }

  /** All snapshots, oldest first. */
  public getSnapshots(): Snapshot[] {
    return [...this.snapshots];
  }

  public getSnapshotById(snapshotId: string): Snapshot | undefined {
    return this.snapshots.find((s) => s.id === snapshotId);
  }

  public getCurrentSnapshotIndex(): number {
    return resolveActiveIndex(this.snapshots, this.activeSnapshotId);
  }

  /** The snapshot the workspace reflects, or undefined when it is at none. */
  public getActiveSnapshot(): Snapshot | undefined {
    const index = this.getCurrentSnapshotIndex();
    return index === ACTIVE_NONE ? undefined : this.snapshots[index];
  }

  /**
   * Callers that mark a snapshot must use this rather than compare positions:
   * the list changes, so an earlier position can name another snapshot.
   */
  public isSnapshotActive(snapshotId: string): boolean {
    return this.activeSnapshotId === snapshotId;
  }

  /**
   * Where a previous/next navigation would land, or `ACTIVE_NONE`. Public so
   * the commands that name the snapshot they move to use the same answer.
   */
  public getNavigationTargetIndex(direction: NavigationDirection): number {
    return resolveNavigationTarget(
      this.snapshots,
      this.getCurrentSnapshotIndex(),
      direction,
    );
  }

  // ---- What is in a snapshot ----

  /** How many files changed since the snapshot before it. */
  public getSnapshotChangeSummary(snapshotId: string): ChangeSummary {
    return this.summaries.get(snapshotId) ?? NO_CHANGES;
  }

  /**
   * The ids of the full snapshots in which a file that matches was added,
   * changed or deleted.
   */
  public async findSnapshotsChanging(
    matches: (file: string) => boolean,
  ): Promise<Set<string>> {
    const asked = (this.fileChanges ??=
      this.ask<FileChanges>('getFileChanges'));
    try {
      const { ids, files } = await asked;
      const found = new Set<number>();
      for (const [file, positions] of Object.entries(files)) {
        if (found.size === ids.length) {
          break;
        }
        if (matches(file)) {
          positions.forEach((position) => found.add(position));
        }
      }
      return new Set([...found].map((position) => ids[position]));
    } catch (error) {
      if (this.fileChanges === asked) {
        this.fileChanges = undefined;
      }
      throw error;
    }
  }

  /**
   * The snapshot that the changes of this one are counted from. One with only
   * some files says nothing about the others, so it is passed over.
   */
  public getSnapshotBefore(snapshotId: string): Snapshot | undefined {
    const index = this.snapshots.findIndex(({ id }) => id === snapshotId);
    return this.snapshots
      .slice(0, Math.max(index, 0))
      .reverse()
      .find(({ isSelective }) => !isSelective);
  }

  /** The files of a snapshot, and the ones that went away with it. */
  public async getSnapshotFiles(snapshotId: string): Promise<SnapshotFiles> {
    const known = this.fileLists.get(snapshotId);
    // Last used, last out.
    this.fileLists.delete(snapshotId);
    const files = known ?? this.readFiles(snapshotId);
    this.fileLists.set(snapshotId, files);
    if (this.fileLists.size > FILE_LISTS_KEPT) {
      this.fileLists.delete(this.fileLists.keys().next().value as string);
    }
    try {
      return await files;
    } catch (error) {
      this.fileLists.delete(snapshotId);
      throw error;
    }
  }

  private async readFiles(snapshotId: string): Promise<SnapshotFiles> {
    const { files } = await this.ask<{
      files: (SnapshotFile & { path: string })[];
    }>('listSnapshotFiles', { id: snapshotId });
    return Object.fromEntries(
      files.map(({ path: file, status, size, linesAdded, linesRemoved }) => [
        file,
        {
          status,
          size,
          linesAdded,
          linesRemoved,
          ...(status === 'deleted' ? { deleted: true } : {}),
        },
      ]),
    );
  }

  /**
   * The text of a file in a snapshot. Null means the snapshot does not have
   * it, or that it is not text. Damaged content is an error.
   */
  public async getSnapshotFileContentPublic(
    snapshotId: string,
    relativePath: string,
  ): Promise<string | null> {
    return await this.ask<string | null>('getSnapshotFileContent', {
      snapshotId,
      filePath: withSlashes(relativePath),
    });
  }

  /**
   * What changed in a text since a snapshot. Null means the snapshot does not
   * have the file, or that it is not text there.
   */
  public async getChangedLines(
    snapshotId: string,
    relativePath: string,
    text: string,
  ): Promise<ChangedLines | null> {
    return await this.ask<ChangedLines | null>('getChangedLines', {
      snapshotId,
      filePath: withSlashes(relativePath),
      text,
    });
  }

  /**
   * Files of a snapshot whose content is damaged, as far as the last
   * diagnostics found. Checking reads the whole store, so nothing does it
   * unasked; a restore refuses damaged content by itself.
   */
  public getUnrecoverableFilesFor(snapshotId: string): string[] {
    return this.damagedFiles[snapshotId] ?? [];
  }

  /** Keeps what diagnostics found, for the views. */
  public setDamagedFiles(damaged: Record<string, string[]>): void {
    this.damagedFiles = damaged;
    this._onDidChangeSnapshots.fire();
  }

  // ---- Saving ----

  /**
   * Take a snapshot of the current workspace. One with the tag "auto" is only
   * made if something changed.
   */
  public async takeSnapshot(
    description = '',
    contextOptions: {
      tags?: string[];
      notes?: string;
      taskReference?: string;
      isFavorite?: boolean;
      isSelective?: boolean;
      selectedFiles?: string[];
    } = {},
  ): Promise<TakeSnapshotOutcome> {
    const { snapshot, skipped, deletedByLimit, keptAboveLimit } =
      await this.ask<{
        snapshot: Snapshot | null;
        skipped?: SkippedFile[];
        deletedByLimit?: number;
        keptAboveLimit?: number;
      }>('takeSnapshot', {
        ...contextOptions,
        // Nothing was chosen, so all of it is meant.
        isSelective:
          contextOptions.isSelective && !!contextOptions.selectedFiles?.length,
        description,
        skipUnchanged: contextOptions.tags?.includes('auto') ?? false,
      });
    if (!snapshot) {
      log('No snapshot taken: nothing changed.');
      return { created: false, reason: 'no-changes' };
    }
    log(`Snapshot ${snapshot.id} taken.`);
    for (const { path: file, reason } of skipped ?? []) {
      log(`Not in snapshot ${snapshot.id}: ${file} (${reason})`);
    }
    if (deletedByLimit) {
      log(`Deleted ${deletedByLimit} old snapshots above the limit.`);
    }
    await this.refreshAfterChange();
    if (keptAboveLimit && !this.hasAskedAboutLimit) {
      this.hasAskedAboutLimit = true;
      // The snapshot is there, so nobody has to wait for an answer.
      void this.askAboutLimit();
    }
    return { created: true, snapshot };
  }

  /**
   * The program keeps old snapshots when a save would delete many at once: the
   * limit may only be different because of another branch.
   */
  private async askAboutLimit(): Promise<void> {
    const remove = 'Delete the Oldest';
    const change = 'Open Settings';
    const choice = await vscode.window.showWarningMessage(
      'There are far more snapshots than the limit in the settings allows. None was deleted, in case the limit was changed by mistake.',
      remove,
      change,
    );
    if (choice === change) {
      await vscode.commands.executeCommand(
        'workbench.action.openSettings',
        'vscode-snapshots.maxSnapshot',
      );
    }
    if (choice !== remove) {
      return;
    }
    try {
      const { deletedByLimit } = await this.ask<{ deletedByLimit?: number }>(
        'cleanUpStore',
        { toLimit: true },
      );
      log(`Deleted ${deletedByLimit ?? 0} old snapshots above the limit.`);
    } catch (error) {
      void vscode.window.showErrorMessage(
        `The old snapshots were not deleted: ${describe(error)}`,
      );
    }
    await this.refreshAfterChange();
  }

  public async updateSnapshotContext(
    snapshotId: string,
    contextUpdate: {
      tags?: string[];
      notes?: string;
      taskReference?: string;
      isFavorite?: boolean;
      description?: string;
    },
  ): Promise<boolean> {
    await this.ask('updateSnapshotMetadata', {
      id: snapshotId,
      updates: contextUpdate,
    });
    await this.refreshAfterChange();
    return true;
  }

  public async deleteSnapshot(
    snapshotId: string,
    options?: { skipConfirm?: boolean },
  ): Promise<boolean> {
    const snapshot = this.getSnapshotById(snapshotId);
    if (!snapshot) {
      vscode.window.showErrorMessage(`Snapshot ${snapshotId} not found.`);
      return false;
    }
    const name = snapshot.description || snapshotId;

    // `skipConfirm` is for callers that cannot answer a dialog.
    if (!options?.skipConfirm) {
      const confirmation = await vscode.window.showWarningMessage(
        `Delete "${name}"?`,
        { modal: true, detail: 'This cannot be undone.' },
        'Delete',
      );
      if (confirmation !== 'Delete') {
        log(`Deletion cancelled for snapshot ${snapshotId}.`);
        return false;
      }
    }

    await this.ask('deleteSnapshot', { id: snapshotId });
    log(`Snapshot ${snapshotId} deleted.`);
    await this.refreshAfterChange();
    return true;
  }

  // ---- Restoring ----

  /** What restoring a snapshot would do to the workspace now. */
  public async calculateRestoreChanges(
    snapshot: Snapshot,
    workspaceRoot: string,
  ): Promise<RestoreChange[]> {
    const { changes } = await this.ask<{
      changes: { added: string[]; modified: string[]; deleted: string[] };
    }>('previewRestore', { id: snapshot.id });
    const unsaved = new Set(
      vscode.workspace.textDocuments
        .filter(({ isDirty, uri }) => isDirty && uri.scheme === 'file')
        .map(({ uri }) => toSnapshotPath(workspaceRoot, uri.fsPath)),
    );
    const list = (
      files: string[],
      status: RestoreChange['status'],
      sign: string,
      description: string,
    ): RestoreChange[] =>
      [...files]
        .sort((a, b) => a.localeCompare(b))
        .map((relativePath) => {
          const isDirty = unsaved.has(relativePath);
          return {
            label: `${sign} ${relativePath}${isDirty ? ' *' : ''}`,
            description,
            relativePath,
            status,
            isDirty,
          };
        });
    return [
      ...list(changes.added, 'A', '+', 'Added'),
      ...list(changes.modified, 'M', '~', 'Modified'),
      ...list(changes.deleted, 'D', '-', 'Deleted'),
    ];
  }

  /**
   * Restores a snapshot, without asking anything.
   *
   * The program itself never drops content that is in no snapshot: it takes a
   * backup first. With `backup` there is always a snapshot to go back to, and
   * none is made if the last one still matches the workspace.
   */
  public async applySnapshotRestore(
    snapshotId: string,
    options: { backup?: boolean; selectedFiles?: string[] } = {},
  ): Promise<RestoreResult> {
    const snapshot = this.getSnapshotById(snapshotId);
    let answer: {
      restoredFiles: number;
      deletedFiles: number;
      backupSnapshot?: string;
      skipped?: SkippedFile[];
    };
    try {
      answer = await this.ask('restoreSnapshot', { id: snapshotId, options });
    } finally {
      // A restore that failed can still have taken its backup.
      await this.refreshAfterChange();
    }
    const divergentBuffers = await this.refreshOpenEditors();
    const skipped = answer.skipped ?? [];
    log(
      `Restored ${snapshotId}: ${answer.restoredFiles} written, ${answer.deletedFiles} deleted, ${skipped.length} left as they were.`,
    );
    for (const { path: file, reason } of skipped) {
      log(`Not restored: ${file} (${reason})`);
    }
    return {
      restored: answer.restoredFiles,
      deleted: answer.deletedFiles,
      skipped,
      backupId: answer.backupSnapshot,
      divergentBuffers,
      selective:
        snapshot?.isSelective === true || options.selectedFiles !== undefined,
    };
  }

  /** Restores one file, with a snapshot to go back to. */
  public async restoreSingleFile(
    snapshotId: string,
    file: string,
  ): Promise<RestoreResult> {
    const relativePath = withSlashes(file);
    // Restoring a file that is not in the snapshot would delete it, which is
    // not what someone asks for who picks a file to restore.
    const saved = (await this.getSnapshotFiles(snapshotId))[relativePath];
    if (!saved || saved.deleted) {
      throw new Error(
        `Cannot restore file '${relativePath}': the snapshot does not have it.`,
      );
    }
    const result = await this.applySnapshotRestore(snapshotId, {
      backup: true,
      selectedFiles: [relativePath],
    });
    const { skipped } = result;
    if (skipped.length > 0) {
      throw new Error(
        `Cannot restore file '${relativePath}': ${skipped[0].reason}`,
      );
    }
    return result;
  }

  /** With no active snapshot, this moves to the newest one. */
  public async navigateToPreviousSnapshot(): Promise<boolean> {
    return await this.navigateByDirection('previous');
  }

  public async navigateToNextSnapshot(): Promise<boolean> {
    return await this.navigateByDirection('next');
  }

  private async navigateByDirection(
    direction: NavigationDirection,
  ): Promise<boolean> {
    const targetIndex = this.getNavigationTargetIndex(direction);
    if (targetIndex === ACTIVE_NONE) {
      log(`No ${direction} snapshot available to navigate to.`);
      return false;
    }
    // Work that is in no snapshot yet must not be lost by a key press.
    await this.applySnapshotRestore(this.snapshots[targetIndex].id, {
      backup: true,
    });
    return true;
  }

  /**
   * Reloads open editors from disk after a restore, preserving the cursor and
   * scroll position. Returns the paths of editors with unsaved text, which are
   * left alone.
   *
   * Each document is reloaded on its own rather than as one workspace-wide
   * edit, so a single unreadable file cannot abort the refresh for the others.
   */
  private async refreshOpenEditors(): Promise<string[]> {
    const divergentBuffers: string[] = [];
    for (const editor of vscode.window.visibleTextEditors) {
      const document = editor.document;

      try {
        // Only real files on disk have content to re-read. A diff view, an
        // output channel or an untitled buffer has no fsPath to read.
        if (document.uri.scheme !== 'file') {
          continue;
        }

        // Never touch a buffer with unsaved changes: the replacement below is a
        // full-document overwrite, so the user's edits would vanish.
        if (document.isDirty) {
          // The disk copy was just replaced while this buffer still holds text
          // the user has not saved. Skipping the re-sync is what keeps their
          // edits alive; not reporting it is what left them with a workspace
          // that matches no snapshot and no explanation.
          if (this.workspaceRoot) {
            divergentBuffers.push(
              toSnapshotPath(this.workspaceRoot, document.uri.fsPath),
            );
          }
          log(
            `Skipping refresh for ${document.uri.fsPath} due to unsaved changes`,
          );
          continue;
        }

        let content: string;
        try {
          content = await fsPromises.readFile(document.uri.fsPath, 'utf8');
        } catch (error) {
          // A restore can delete the file that is still open, which is an
          // expected outcome rather than a failure to report.
          const code = (error as NodeJS.ErrnoException).code;
          if (code === 'ENOENT') {
            logVerbose(
              `Skipping refresh for ${document.uri.fsPath}: the file no longer exists`,
            );
          } else {
            log(`Failed to read ${document.uri.fsPath} for refresh: ${error}`);
          }
          continue;
        }

        // Nothing changed on disk, so there is no reason to replace the buffer
        // and disturb the user's selection.
        if (content === document.getText()) {
          continue;
        }

        // Save current view state
        const selection = editor.selection;
        const visibleRanges = editor.visibleRanges;

        // Reload the buffer from disk instead of applying an edit: the reload
        // leaves the buffer clean and in step with the restored file, while a
        // full-document `WorkspaceEdit` leaves an unsaved edit behind for
        // content that already matches disk. The `revert` command acts on the
        // active editor, hence the explicit `showTextDocument` first.
        //
        // It does NOT avoid an undo entry: VS Code records the reload, so one
        // Ctrl+Z puts the pre-reload text back and dirties the buffer. That is
        // true of this reload, of `applyEdit`, and of VS Code's own watcher
        // reload of the same file -- all three measured in a real extension
        // host, where closing and reopening the editor did not recreate the
        // document either. What is left to a restore is therefore the
        // protective backup snapshot, not the undo stack.
        await vscode.window.showTextDocument(document, {
          preview: false,
          preserveFocus: true,
        });
        await vscode.commands.executeCommand('workbench.action.files.revert');

        // Restore view state. `visibleRanges` is empty for a document that is
        // not laid out, and `visibleRanges[0]` would then be undefined.
        editor.selection = selection;
        if (visibleRanges.length > 0) {
          editor.revealRange(visibleRanges[0]);
        }
      } catch (error) {
        log(
          `Failed to refresh editor for ${editor.document.uri.fsPath}: ${error}`,
        );
      }
    }
    return divergentBuffers;
  }
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
