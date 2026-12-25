import * as vscode from 'vscode';
import { getShowOnlyChangedFiles } from '../config';
import type {
  DetailsState,
  FileState,
  GroupState,
  SnapshotState,
} from '../panel/messages';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import { pathMatchesPattern } from '../utils';
import {
  count,
  dayGroup,
  fullTime,
  isAutomatic,
  nameOf,
  rowTime,
} from './describeSnapshot';
import {
  matchesFilter,
  NO_FILTER,
  type SnapshotFilter,
} from './snapshotFilter';

/** Nobody reads more in the sidebar, and a page with more gets slow. */
export const FILES_SHOWN = 500;

const STATUS_ORDER = ['added', 'modified', 'deleted', 'unchanged'];

/** What the sidebar shows: the snapshots by day, newest first, and the filter. */
export class SnapshotList implements vscode.Disposable {
  private readonly changed = new vscode.EventEmitter<void>();
  readonly onDidChange = this.changed.event;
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

  async getGroups(): Promise<GroupState[]> {
    const groups = new Map<string, SnapshotState[]>();
    for (const snapshot of await this.getVisibleSnapshots()) {
      const name = dayGroup(snapshot.timestamp);
      const group = groups.get(name);
      if (group) {
        group.push(this.describe(snapshot));
      } else {
        groups.set(name, [this.describe(snapshot)]);
      }
    }
    return [...groups].map(([name, snapshots]) => ({ name, snapshots }));
  }

  private describe(snapshot: Snapshot): SnapshotState {
    const { manager } = this;
    const { id, tags = [], timestamp } = snapshot;
    const isMadeByCodeLapse = isAutomatic(snapshot);
    return {
      id,
      name: nameOf(snapshot),
      time: rowTime(timestamp),
      fullTime: fullTime(timestamp),
      changes: manager.getSnapshotChangeSummary(id),
      // Those of an automatic one only say how it was made.
      tags: isMadeByCodeLapse ? [] : tags,
      isCurrent: manager.isSnapshotActive(id),
      isFavorite: !!snapshot.isFavorite,
      isAutomatic: isMadeByCodeLapse,
      isSelective: !!snapshot.isSelective,
      damaged: manager.getUnrecoverableFilesFor(id).length,
    };
  }

  /** What a snapshot shows when it is opened. */
  async getDetails(id: string): Promise<DetailsState> {
    const snapshot = this.manager.getSnapshotById(id);
    if (!snapshot) {
      throw new Error('this snapshot does not exist anymore');
    }
    const files = await this.manager.getSnapshotFiles(id);
    const onlyChanged = getShowOnlyChangedFiles();
    const shown = Object.entries(files)
      .filter(([, { status }]) => !onlyChanged || status !== 'unchanged')
      .sort(
        ([pathA, a], [pathB, b]) =>
          STATUS_ORDER.indexOf(a.status) - STATUS_ORDER.indexOf(b.status) ||
          pathA.localeCompare(pathB),
      );
    return {
      files: shown.slice(0, FILES_SHOWN).map(
        ([path, { status, linesAdded, linesRemoved }]): FileState => ({
          path,
          status,
          linesAdded,
          linesRemoved,
        }),
      ),
      total: shown.length,
      facts: this.factsOf(snapshot),
    };
  }

  private factsOf(snapshot: Snapshot): DetailsState['facts'] {
    const { gitBranch, gitCommitHash = '', notes, taskReference } = snapshot;
    const damaged = this.manager.getUnrecoverableFilesFor(snapshot.id);
    const rest = snapshot.description?.trim().split('\n').slice(1).join('\n');
    const facts: [icon: string, text: string | false | undefined][] = [
      [
        'warning',
        damaged.length > 0 &&
          `Damaged, cannot be restored: ${damaged.join(', ')}`,
      ],
      ['note', rest?.trim()],
      ['note', notes],
      ['issues', taskReference],
      [
        'git-branch',
        gitBranch && `${gitBranch} ${gitCommitHash.slice(0, 7)}`.trim(),
      ],
      [
        'list-selection',
        snapshot.isSelective &&
          `Only has ${count(
            snapshot.selectedFiles?.length ?? 0,
            'file',
          )} you chose`,
      ],
    ];
    return facts.flatMap(([icon, text]) => (text ? [{ icon, text }] : []));
  }
}
