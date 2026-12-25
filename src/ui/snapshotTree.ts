import * as vscode from 'vscode';
import { getShowOnlyChangedFiles } from '../config';
import { log } from '../logger';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import { pathMatchesPattern } from '../utils';
import { dayGroup } from './describeSnapshot';
import {
  matchesFilter,
  NO_FILTER,
  type SnapshotFilter,
} from './snapshotFilter';
import {
  FileRow,
  GroupRow,
  MessageRow,
  SnapshotRow,
  type Row,
} from './snapshotRows';

const STATUS_ORDER = ['added', 'modified', 'deleted', 'unchanged'];

/** The snapshots by day, newest first, with the files that each one changed. */
export class SnapshotTree
  implements vscode.TreeDataProvider<Row>, vscode.Disposable
{
  private readonly changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.changed.event;
  private readonly subscriptions: vscode.Disposable[];
  private filter: SnapshotFilter = { ...NO_FILTER };

  constructor(private readonly manager: SnapshotManager) {
    this.subscriptions = [
      manager.onDidChangeSnapshots(() => this.changed.fire()),
      vscode.workspace.onDidChangeConfiguration((event) => {
        if (
          event.affectsConfiguration('vscode-snapshots.showOnlyChangedFiles')
        ) {
          this.changed.fire();
        }
      }),
    ];
  }

  dispose(): void {
    this.subscriptions.forEach((subscription) => subscription.dispose());
    this.changed.dispose();
  }

  getFilter(): SnapshotFilter {
    return { ...this.filter, tags: [...this.filter.tags] };
  }

  /** Parts that are not given stay as they are. */
  setFilter(change: Partial<SnapshotFilter>): void {
    const next = { ...this.filter, ...change };
    if (JSON.stringify(next) !== JSON.stringify(this.filter)) {
      this.filter = next;
      this.changed.fire();
    }
  }

  /** The snapshots that pass the filter, newest first. */
  async getVisibleSnapshots(): Promise<Snapshot[]> {
    const found = this.manager
      .getSnapshots()
      .filter((snapshot) => matchesFilter(snapshot, this.filter));
    const pattern = this.filter.file;
    // Last, and only for what is left: this one asks the program.
    const matching = pattern ? await this.thatChanged(found, pattern) : found;
    return matching.sort((a, b) => b.timestamp - a.timestamp);
  }

  private async thatChanged(
    snapshots: Snapshot[],
    pattern: string,
  ): Promise<Snapshot[]> {
    const matches = (file: string) =>
      pathMatchesPattern(file, pattern, { allowSubstring: true });
    const chosen = (snapshot: Snapshot) =>
      snapshot.isSelective ? snapshot.selectedFiles : undefined;
    const found = snapshots.every(chosen)
      ? new Set<string>()
      : await this.manager.findSnapshotsChanging(matches);
    return snapshots.filter(
      (snapshot) => chosen(snapshot)?.some(matches) ?? found.has(snapshot.id),
    );
  }

  getTreeItem(row: Row): vscode.TreeItem {
    return row;
  }

  /** VS Code asks this when the mouse rests on a row. */
  resolveTreeItem(item: vscode.TreeItem, row: Row): vscode.TreeItem {
    if (row instanceof SnapshotRow || row instanceof FileRow) {
      item.tooltip ??= row.describe();
    }
    return item;
  }

  getParent(row: Row): Row | undefined {
    if (row instanceof FileRow) {
      return this.rowOf(row.snapshot);
    }
    // The id is what VS Code goes by, so the rest of the group can be missing.
    return row instanceof SnapshotRow
      ? new GroupRow(dayGroup(row.snapshot.timestamp), [], false)
      : undefined;
  }

  rowOf(snapshot: Snapshot): SnapshotRow {
    return new SnapshotRow(snapshot, this.manager);
  }

  /** While this waits, VS Code shows that the view is loading. */
  async getChildren(row?: Row): Promise<Row[]> {
    if (row instanceof GroupRow) {
      return row.snapshots.map((snapshot) => this.rowOf(snapshot));
    }
    if (row instanceof SnapshotRow) {
      return await this.filesOf(row.snapshot);
    }
    if (row) {
      return [];
    }
    await this.manager.loaded;
    let snapshots: Snapshot[];
    try {
      snapshots = await this.getVisibleSnapshots();
    } catch (error) {
      return [couldNotRead(error)];
    }
    const groups = new Map<string, Snapshot[]>();
    for (const snapshot of snapshots) {
      const name = dayGroup(snapshot.timestamp);
      const group = groups.get(name);
      if (group) {
        group.push(snapshot);
      } else {
        groups.set(name, [snapshot]);
      }
    }
    return [...groups].map(
      ([name, members], index) => new GroupRow(name, members, index === 0),
    );
  }

  private async filesOf(snapshot: Snapshot): Promise<Row[]> {
    let files: Awaited<ReturnType<SnapshotManager['getSnapshotFiles']>>;
    try {
      files = await this.manager.getSnapshotFiles(snapshot.id);
    } catch (error) {
      return [couldNotRead(error)];
    }
    const onlyChanged = getShowOnlyChangedFiles();
    const shown = Object.entries(files)
      .filter(([, { status }]) => !onlyChanged || status !== 'unchanged')
      .sort(
        ([pathA, a], [pathB, b]) =>
          STATUS_ORDER.indexOf(a.status) - STATUS_ORDER.indexOf(b.status) ||
          pathA.localeCompare(pathB),
      );
    return shown.length > 0
      ? shown.map(([file, data]) => new FileRow(snapshot, file, data))
      : [new MessageRow('No files changed')];
  }
}

function couldNotRead(error: unknown): MessageRow {
  const message = error instanceof Error ? error.message : String(error);
  log(`Could not read the files: ${message}`);
  return new MessageRow('Could not read the files', message);
}
