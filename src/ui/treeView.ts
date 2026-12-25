import * as vscode from 'vscode';
import * as path from 'path';

import {
  SnapshotManager,
  Snapshot,
  type SnapshotFile,
  type SnapshotFiles,
} from '../snapshotManager';
import { getShowOnlyChangedFiles } from '../config';
import { log, logVerbose } from '../logger';
import { pathMatchesPattern } from '../utils';

// --- Helper Functions for Grouping ---

/**
 * Builds a tree item label.
 *
 * `TreeItemLabel` carries no `supportThemeIcons` flag, so `$(name)` sequences
 * are rendered as literal text in labels and descriptions -- the user saw
 * "$(star-full) 16:04:22". Icons belong in `TreeItem.iconPath`, which is
 * already set for every item here (star-full for favorites, filter for
 * selective), so `favorite` is accepted but deliberately not rendered.
 */
export function formatTreeLabel(parts: {
  favorite?: boolean;
  selective?: boolean;
  time: string;
}): string {
  let label = parts.time;
  if (parts.selective) {
    label += ' (Selective)';
  }
  return label;
}

const CHANGE_TYPE_SUFFIX: Record<string, string> = {
  added: 'A',
  modified: 'M',
  deleted: 'D',
};

/**
 * Builds a tree item description.
 *
 * Same constraint as `formatTreeLabel`: no codicon rendering here either. The
 * change type is spelled with a letter rather than `$(diff-modified)`, and the
 * matching ThemeIcon is still set on the item.
 */
export function formatTreeDescription(parts: {
  directory: string;
  changeType?: string;
}): string {
  const suffix = parts.changeType
    ? CHANGE_TYPE_SUFFIX[parts.changeType]
    : undefined;
  const directory = parts.directory === '.' ? '' : parts.directory;
  if (!suffix) {
    return directory;
  }
  return directory ? `${directory}  ${suffix}` : suffix;
}

let formats: Record<'month' | 'time' | 'dayAndTime', Intl.DateTimeFormat>;

/** Kept, because making one takes far longer than using it. */
function dateFormats(): typeof formats {
  const time = {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  } as const;
  return (formats ??= {
    month: new Intl.DateTimeFormat([], { month: 'long', year: 'numeric' }),
    time: new Intl.DateTimeFormat([], time),
    dayAndTime: new Intl.DateTimeFormat([], {
      month: 'short',
      day: 'numeric',
      ...time,
    }),
  });
}

/**
 * Determines the date group for a timestamp: Today, Yesterday, This Week, Last
 * Week, or the month.
 * @param timestamp The timestamp to group.
 * @returns The name of the date group.
 */
function getRelativeDateGroup(timestamp: number): string {
  const now = new Date();
  const snapshotDate = new Date(timestamp);
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const yesterdayStart = new Date(todayStart);
  yesterdayStart.setDate(todayStart.getDate() - 1);
  const thisWeekStart = new Date(todayStart);
  thisWeekStart.setDate(todayStart.getDate() - now.getDay()); // Assuming Sunday is the start of the week (0)
  const lastWeekStart = new Date(thisWeekStart);
  lastWeekStart.setDate(thisWeekStart.getDate() - 7);

  if (snapshotDate >= todayStart) {
    return 'Today';
  } else if (snapshotDate >= yesterdayStart) {
    return 'Yesterday';
  } else if (snapshotDate >= thisWeekStart) {
    return 'This Week';
  } else if (snapshotDate >= lastWeekStart) {
    return 'Last Week';
  } else {
    return dateFormats().month.format(snapshotDate);
  }
}

/** Whether the name of a snapshot's group already says which day it is from. */
function isGroupedByDay(timestamp: number): boolean {
  return ['Today', 'Yesterday'].includes(getRelativeDateGroup(timestamp));
}

/**
 * A non-interactive row explaining an empty view.
 *
 * `getChildren` previously returned an empty array whenever the filters
 * excluded everything, so both views rendered blank with no indication of
 * whether the store was empty, the filters were too narrow, or the extension
 * was broken. `contextValue` is 'emptyState', which matches no menu entry, and
 * no command is attached, so clicking the row does nothing.
 */
function createEmptyStateItem(label: string, detail: string): SnapshotTreeItem {
  const item = new SnapshotTreeItem(
    undefined,
    false,
    undefined as unknown as SnapshotManager,
    undefined,
    label,
    [],
    detail,
  );
  item.contextValue = 'emptyState';
  item.command = undefined;
  item.iconPath = new vscode.ThemeIcon('info');
  item.collapsibleState = vscode.TreeItemCollapsibleState.None;
  // The group branch is skipped for an empty group list, so the label and
  // tooltip are set here rather than through the constructor's group path.
  item.label = label;
  item.tooltip = detail;
  item.description = undefined;
  item.accessibilityInformation = {
    label: `${label}. ${detail}`,
    role: 'treeitem',
  };
  return item;
}

/**
 * Enum defining the types of snapshots a view can display.
 */
export enum SnapshotType {
  MANUAL = 'manual',
  AUTO = 'auto',
  ALL = 'all', // Should not typically be used for a specific view instance
}

// --- TreeDataProvider Implementation ---

/**
 * Provides data for the Snapshot Tree Views (Manual and Auto).
 * Manages filtering and grouping of snapshots.
 */
export class SnapshotTreeDataProvider
  implements vscode.TreeDataProvider<SnapshotTreeItem>, vscode.Disposable
{
  private _onDidChangeTreeData: vscode.EventEmitter<
    SnapshotTreeItem | undefined | null | void
  > = new vscode.EventEmitter<SnapshotTreeItem | undefined | null | void>();
  readonly onDidChangeTreeData: vscode.Event<
    SnapshotTreeItem | undefined | null | void
  > = this._onDidChangeTreeData.event;

  // --- Filter State (Specific to this instance) ---
  private filterStartDate: number | null = null;
  private filterEndDate: number | null = null;
  private filterTags: string[] = [];
  private filterFavoritesOnly = false;
  private filterFilePattern: string | null = null;
  private showOnlyChangedFiles = true; // Config setting

  private snapshotTypeFilter: SnapshotType; // Type of snapshots this provider shows (MANUAL or AUTO)
  private viewName: string; // For logging ("Manual" or "Auto")

  /**
   * Every subscription this provider registers. Both listeners below were
   * previously registered and dropped on the floor: the configuration listener's
   * return value was discarded, and the class had no `dispose()` at all, so the
   * listeners outlived the provider and kept firing into a dead tree.
   */
  private disposables: vscode.Disposable[] = [];

  /**
   * Creates an instance of SnapshotTreeDataProvider.
   * @param snapshotManager The central manager for snapshot data.
   * @param snapshotType The type of snapshots this provider instance should display (MANUAL or AUTO).
   */
  constructor(
    private snapshotManager: SnapshotManager,
    snapshotType: SnapshotType, // Must be MANUAL or AUTO for view instances
  ) {
    if (snapshotType === SnapshotType.ALL) {
      // This provider instance should represent either Manual or Auto view, not All.
      // Defaulting to MANUAL, but this indicates a potential setup issue.
      log(
        'Warning: SnapshotTreeDataProvider initialized with SnapshotType.ALL. Defaulting to MANUAL.',
      );
      this.snapshotTypeFilter = SnapshotType.MANUAL;
    } else {
      this.snapshotTypeFilter = snapshotType;
    }

    // Assign view name based on type for logging
    this.viewName =
      this.snapshotTypeFilter === SnapshotType.MANUAL ? 'Manual' : 'Auto';
    log(`Initializing TreeDataProvider for ${this.viewName} view.`);

    // Listen for changes in the snapshot manager to refresh the tree
    this.disposables.push(
      snapshotManager.onDidChangeSnapshots(() => {
        logVerbose(
          `(${this.viewName} View) Snapshots changed event received, refreshing tree.`,
        );
        this.refresh();
      }),
    );

    // Listen for configuration changes relevant to this view
    this.disposables.push(
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration('vscode-snapshots.showOnlyChangedFiles')) {
          this.showOnlyChangedFiles = getShowOnlyChangedFiles();
          logVerbose(
            `(${this.viewName} View) showOnlyChangedFiles config changed to ${this.showOnlyChangedFiles}, refreshing tree.`,
          );
          this.refresh();
        }
        // Add listener for other config changes if needed in the future
      }),
    );

    // Initialize with current configuration value
    this.showOnlyChangedFiles = getShowOnlyChangedFiles();
  }

  /**
   * Releases every subscription this provider holds, including the tree-data
   * event emitter. Without this the provider stays referenced by the workspace
   * and the snapshot manager after its view is gone.
   */
  dispose(): void {
    for (const d of this.disposables) {
      d.dispose();
    }
    this.disposables = [];
    this._onDidChangeTreeData.dispose();
  }

  /**
   * Triggers a refresh of the tree view.
   */
  refresh(): void {
    logVerbose(`(${this.viewName} View) Refresh triggered.`);
    this._onDidChangeTreeData.fire();
  }

  /**
   * Checks if a snapshot is considered an "auto" snapshot based on tags/description.
   * @param snapshot The snapshot to check.
   * @returns True if it's an auto snapshot, false otherwise.
   */
  /**
   * Whether a snapshot was made by the extension rather than by hand.
   *
   * Tags only. A description substring used to decide this as well, which meant
   * `"Fix auto-snapshot rule bug"` moved a hand-made snapshot out of the Manual
   * view. Every machine-made snapshot already carries a tag naming its trigger,
   * so the fallback only ever misfiled.
   */
  private isAutoSnapshot(snapshot: Snapshot): boolean {
    const autoTags = [
      'auto',
      'timed',
      'scheduled',
      'rule-based',
      'time-triggered',
      'save-triggered',
    ];
    return snapshot.tags?.some((tag) => autoTags.includes(tag)) ?? false;
  }

  /**
   * Updates the filter state for this specific tree view instance.
   * @param options An object containing filter properties to update.
   */
  setFilter(options: {
    startDate?: number | null;
    endDate?: number | null;
    tags?: string[];
    favoritesOnly?: boolean;
    filePattern?: string | null;
  }): void {
    let changed = false;
    // Check each filter property for actual changes before updating and setting flag
    if (
      options.startDate !== undefined &&
      this.filterStartDate !== options.startDate
    ) {
      this.filterStartDate = options.startDate;
      changed = true;
    }
    if (
      options.endDate !== undefined &&
      this.filterEndDate !== options.endDate
    ) {
      this.filterEndDate = options.endDate;
      changed = true;
    }
    // Compare arrays properly for tags (simple stringify is sufficient here)
    if (
      options.tags !== undefined &&
      JSON.stringify(this.filterTags) !== JSON.stringify(options.tags)
    ) {
      this.filterTags = [...options.tags]; // Store a copy
      changed = true;
    }
    if (
      options.favoritesOnly !== undefined &&
      this.filterFavoritesOnly !== options.favoritesOnly
    ) {
      this.filterFavoritesOnly = options.favoritesOnly;
      changed = true;
    }
    if (
      options.filePattern !== undefined &&
      this.filterFilePattern !== options.filePattern
    ) {
      this.filterFilePattern = options.filePattern;
      changed = true;
    }

    if (changed) {
      log(
        `(${
          this.viewName
        } View) Filter state updated: ${this.getActiveFiltersDescription()}`,
      );
      this.refresh(); // Refresh the view only if filter actually changed
    } else {
      logVerbose(
        `(${this.viewName} View) setFilter called but no changes detected.`,
      );
    }
  }

  // --- Filter Getter Methods ---
  public getFilterStartDate(): number | null {
    return this.filterStartDate;
  }
  public getFilterEndDate(): number | null {
    return this.filterEndDate;
  }
  public getFilterTags(): string[] {
    return [...this.filterTags];
  } // Return copy
  public getFilterFavoritesOnly(): boolean {
    return this.filterFavoritesOnly;
  }
  public getFilterFilePattern(): string | null {
    return this.filterFilePattern;
  }
  public isTagSelected(tag: string): boolean {
    return this.filterTags.includes(tag);
  }

  /**
   * Calculates the number of active filters applied to this view.
   * @returns The count of active filters.
   */
  public getActiveFilterCount(): number {
    let count = 0;
    if (this.filterStartDate !== null || this.filterEndDate !== null) count++; // Count date range as one filter
    if (this.filterTags.length > 0) count++;
    if (this.filterFavoritesOnly) count++;
    if (this.filterFilePattern !== null && this.filterFilePattern !== '')
      count++;
    return count;
  }

  /**
   * Generates a human-readable description of the active filters for this view instance.
   * @returns A string describing the active filters, or an empty string if none are active.
   */
  public getActiveFiltersDescription(): string {
    const activeFilters = [];
    if (this.filterStartDate !== null || this.filterEndDate !== null) {
      // More descriptive date filter text could be added here
      activeFilters.push('Date');
    }
    if (this.filterTags.length > 0) {
      // Named, not counted: "Tags (1)" does not tell the user which tag is
      // hiding their snapshots, which is the only thing they need to know.
      activeFilters.push(`Tags: ${this.filterTags.join(', ')}`);
    }
    if (this.filterFavoritesOnly) {
      activeFilters.push('Favorites');
    }
    if (this.filterFilePattern !== null && this.filterFilePattern !== '') {
      activeFilters.push(`File ('${this.filterFilePattern}')`);
    }
    // Return empty string if no filters, otherwise format the string
    return activeFilters.length > 0
      ? `Filtered by: ${activeFilters.join(', ')}`
      : '';
  }

  /** The snapshots with a file that matches the file pattern of this view. */
  private async withMatchingFile(
    snapshots: Snapshot[],
    pattern: string,
  ): Promise<Snapshot[]> {
    const matches = (file: string) => this.pathMatchesPattern(file, pattern);
    const selected = (snapshot: Snapshot) =>
      snapshot.isSelective ? snapshot.selectedFiles : undefined;
    const found = snapshots.every(selected)
      ? new Set<string>()
      : await this.snapshotManager.findSnapshotsWithFile(matches);
    return snapshots.filter(
      (snapshot) => selected(snapshot)?.some(matches) ?? found.has(snapshot.id),
    );
  }

  /**
   * Helper to match file paths against patterns using the utility function.
   * @param filePath The file path to check.
   * @param pattern The pattern (glob or simple string).
   * @returns True if the path matches the pattern.
   */
  private pathMatchesPattern(filePath: string, pattern: string): boolean {
    // Use substring matching for file filters for broader results
    return pathMatchesPattern(filePath, pattern, { allowSubstring: true });
  }

  /**
   * Returns the tree item representation for the given element.
   * @param element The snapshot tree item.
   * @returns The VS Code TreeItem.
   */
  getTreeItem(element: SnapshotTreeItem): vscode.TreeItem {
    return element;
  }

  /** VS Code asks this when the mouse rests on an item. */
  resolveTreeItem(
    item: vscode.TreeItem,
    element: SnapshotTreeItem,
  ): vscode.TreeItem {
    item.tooltip ??= element.describe?.();
    return item;
  }

  /**
   * Returns the children for the given element or root elements if no element is provided.
   * @param element The parent element or undefined for the root.
   * @returns A promise resolving to an array of child SnapshotTreeItems.
   */
  async getChildren(element?: SnapshotTreeItem): Promise<SnapshotTreeItem[]> {
    const currentLogPrefix = `(${this.viewName} View)`;
    logVerbose(
      `${currentLogPrefix} getChildren called for element: ${
        element?.label ?? 'root'
      }`,
    );

    if (element) {
      // --- Get Children of a Snapshot Item (Files) ---
      if (element.contextValue === 'snapshotItem' && element.snapshot) {
        const snapshot = element.snapshot;
        let files: SnapshotFiles;
        try {
          files = await this.snapshotManager.getSnapshotFiles(snapshot.id);
        } catch (error) {
          const message =
            error instanceof Error ? error.message : String(error);
          log(`Could not read the files of ${snapshot.id}: ${message}`);
          return [createEmptyStateItem('Could not read the files', message)];
        }

        const fileItems: SnapshotTreeItem[] = [];
        for (const [relativePath, file] of Object.entries(files)) {
          const changeType =
            file.status === 'unchanged' ? undefined : file.status;
          if (changeType || !this.showOnlyChangedFiles) {
            fileItems.push(
              new SnapshotTreeItem(
                snapshot,
                element.isCurrent,
                this.snapshotManager,
                relativePath,
                undefined, // groupName
                undefined, // groupSnapshots
                undefined, // filterInfo
                changeType,
                file,
              ),
            );
          }
        }

        logVerbose(
          `${currentLogPrefix} Showing ${fileItems.length} files of snapshot ${snapshot.id}`,
        );

        // Sort files: added, modified, deleted, then alphabetically
        fileItems.sort((a, b) => {
          const typeOrder = { added: 0, modified: 1, deleted: 2, undefined: 3 };
          const aType = a.changeType;
          const bType = b.changeType;
          const aOrder = typeOrder[aType ?? 'undefined'];
          const bOrder = typeOrder[bType ?? 'undefined'];

          if (aOrder !== bOrder) {
            return aOrder - bOrder;
          }
          // Compare labels robustly, handling both string and TreeItemLabel
          return (
            typeof a.label === 'string' ? a.label : a.label?.label ?? ''
          ).localeCompare(
            typeof b.label === 'string' ? b.label : b.label?.label ?? '',
          );
        });

        return fileItems;
      }

      // --- Get Children of a Group Item (Snapshots) ---
      if (element.contextValue === 'snapshotGroup' && element.groupSnapshots) {
        // Snapshots within the group are already filtered, just need to sort and map
        const sortedSnapshots = [...element.groupSnapshots].sort(
          (a, b) => b.timestamp - a.timestamp, // Newest first within group
        );

        const snapshotItems = sortedSnapshots.map((snapshot) => {
          return new SnapshotTreeItem(
            snapshot,
            // Identity, not position: the list is pruned and re-sorted, so an
            // index captured earlier can name a different snapshot later.
            this.snapshotManager.isSnapshotActive(snapshot.id),
            this.snapshotManager,
          );
        });
        logVerbose(
          `${currentLogPrefix} Returning ${snapshotItems.length} snapshot children for group ${element.groupName}`,
        );
        return snapshotItems;
      }

      // --- No Children for File Items or Unknown ---
      logVerbose(
        `${currentLogPrefix} Element is a file or unknown type, returning no children.`,
      );
      return [];
    } else {
      // --- Get Root Elements (Groups) ---
      let snapshots = this.snapshotManager.getSnapshots();
      logVerbose(
        `${currentLogPrefix} Getting root children. Total snapshots from manager: ${snapshots.length}`,
      );

      // 1. Filter by Snapshot Type (Manual/Auto) for this specific view instance
      const initialCount = snapshots.length;
      if (this.snapshotTypeFilter === SnapshotType.MANUAL) {
        snapshots = snapshots.filter(
          (snapshot) => !this.isAutoSnapshot(snapshot),
        );
        logVerbose(
          `${currentLogPrefix} Filtered to ${snapshots.length} manual snapshots (from ${initialCount}).`,
        );
      } else if (this.snapshotTypeFilter === SnapshotType.AUTO) {
        snapshots = snapshots.filter((snapshot) =>
          this.isAutoSnapshot(snapshot),
        );
        logVerbose(
          `${currentLogPrefix} Filtered to ${snapshots.length} auto snapshots (from ${initialCount}).`,
        );
      } else {
        logVerbose(
          `${currentLogPrefix} No type filter applied (should not happen for view instances).`,
        );
      }

      // 2. Apply user-defined filters (Date, Tags, Favorites, File Pattern) stored in this instance
      const countBeforeUserFilters = snapshots.length;
      snapshots = snapshots.filter((snapshot) => {
        // Date filtering
        const timestamp = snapshot.timestamp;
        const afterStart =
          this.filterStartDate === null || timestamp >= this.filterStartDate;
        const beforeEnd =
          this.filterEndDate === null || timestamp <= this.filterEndDate;
        if (!afterStart || !beforeEnd) return false;

        // Tag filtering - Use 'every' for AND logic if multiple tags selected
        const matchesTags =
          this.filterTags.length === 0 ||
          (snapshot.tags &&
            this.filterTags.every((tag) => snapshot.tags?.includes(tag)));
        if (!matchesTags) return false;

        // Favorite filtering
        const matchesFavorite =
          !this.filterFavoritesOnly || snapshot.isFavorite === true;
        if (!matchesFavorite) return false;

        return true;
      });
      // Last, and only for what is left: this one asks the program
      if (this.filterFilePattern) {
        try {
          snapshots = await this.withMatchingFile(
            snapshots,
            this.filterFilePattern,
          );
        } catch (error) {
          const message =
            error instanceof Error ? error.message : String(error);
          log(`Could not read the files of the snapshots: ${message}`);
          return [createEmptyStateItem('Could not read the files', message)];
        }
      }
      logVerbose(
        `${currentLogPrefix} Filtered to ${snapshots.length} snapshots after user filters (from ${countBeforeUserFilters}).`,
      );

      // 3. Group the final filtered list of snapshots
      // Newest first, so the groups come in that order too
      const groupedSnapshots = new Map<string, Snapshot[]>();
      const newestFirst = [...snapshots].sort(
        (a, b) => b.timestamp - a.timestamp,
      );
      for (const snapshot of newestFirst) {
        const groupName = getRelativeDateGroup(snapshot.timestamp);
        const group = groupedSnapshots.get(groupName);
        if (group) {
          group.push(snapshot);
        } else {
          groupedSnapshots.set(groupName, [snapshot]);
        }
      }

      // 4. Create group tree items
      const filterDesc = this.getActiveFiltersDescription(); // Get description once for all groups in this view
      const groupItems = [...groupedSnapshots].map(
        ([groupName, snapshotsInGroup]) =>
          new SnapshotTreeItem(
            undefined, // No snapshot for group item
            false, // Group is never 'current'
            this.snapshotManager,
            undefined, // No relativePath
            groupName, // Set groupName
            snapshotsInGroup, // Pass the snapshots belonging to this group
            filterDesc, // Pass the filter description
          ),
      );

      logVerbose(
        `${currentLogPrefix} Returning ${groupItems.length} top-level group items.`,
      );

      if (groupItems.length === 0) {
        // `countBeforeUserFilters` is the count after the manual/auto split, so
        // a non-zero value here means the user's filters are what emptied the
        // view -- not that the view has nothing of its own kind to show.
        if (countBeforeUserFilters > 0) {
          return [
            createEmptyStateItem(
              'No snapshots match the active filters',
              `${this.getActiveFiltersDescription()}. Use "Snapshots: Clear All Filters" to reset.`,
            ),
          ];
        }

        const isAutoView = this.snapshotTypeFilter === SnapshotType.AUTO;
        return [
          createEmptyStateItem(
            isAutoView ? 'No auto snapshots yet' : 'No snapshots yet',
            isAutoView
              ? 'Auto snapshots come from the autoSnapshotInterval setting and from auto-snapshot rules.'
              : 'Take a snapshot with Ctrl+Alt+S.',
          ),
        ];
      }

      return groupItems;
    }
  }
}

// --- TreeItem Implementation ---

/**
 * Represents an item in the Snapshot Tree View (can be a Group, a Snapshot, or a File within a snapshot).
 */
export class SnapshotTreeItem extends vscode.TreeItem {
  // Declare properties explicitly for clarity
  public readonly snapshot?: Snapshot; // Undefined for group items
  public readonly isCurrent: boolean; // True if this snapshot is the currently restored one
  private snapshotManager: SnapshotManager; // Reference to the manager for context actions
  public readonly relativePath?: string; // Undefined for group/snapshot items
  public readonly groupName?: string; // Undefined for snapshot/file items
  public readonly groupSnapshots?: Snapshot[]; // Undefined for snapshot/file items
  public snapshotId?: string; // Undefined for group items
  public snapshotTimestamp?: number; // Undefined for group items
  public readonly changeType?: 'added' | 'modified' | 'deleted'; // Undefined for group/snapshot items
  /** Writes the hover text. Only done when it is shown: there can be thousands. */
  public readonly describe?: () => vscode.MarkdownString;

  /**
   * Creates an instance of SnapshotTreeItem.
   * The constructor determines the type of item (Group, Snapshot, File) based on the arguments provided.
   */
  constructor(
    snapshot: Snapshot | undefined,
    isCurrent: boolean,
    snapshotManager: SnapshotManager,
    relativePath?: string,
    groupName?: string,
    groupSnapshots?: Snapshot[],
    filterInfo?: string, // Passed for group items to display filter status
    changeType?: 'added' | 'modified' | 'deleted',
    file?: SnapshotFile,
  ) {
    // --- Variable Declaration ---
    let label: string;
    let collapsibleState: vscode.TreeItemCollapsibleState;
    let contextValue: string;
    let description: string | undefined;
    let describe: (() => vscode.MarkdownString) | undefined;
    let command: vscode.Command | undefined;
    let resourceUri: vscode.Uri | undefined;
    let iconPath:
      | string
      | vscode.Uri
      | { light: vscode.Uri; dark: vscode.Uri }
      | vscode.ThemeIcon
      | undefined;
    let id: string;

    // --- Determine properties based on type ---

    // GROUP ITEM
    if (groupName && groupSnapshots) {
      label = groupName;
      description = `(${groupSnapshots.length} snapshot${
        groupSnapshots.length !== 1 ? 's' : ''
      })${filterInfo ? ` ${filterInfo}` : ''}`; // Append filter info to description
      collapsibleState = vscode.TreeItemCollapsibleState.Collapsed;
      contextValue = 'snapshotGroup';
      iconPath = new vscode.ThemeIcon('calendar');
      id = `group_${groupName.replace(/\s+/g, '_')}`; // Create a unique ID for the group

      describe = () => {
        const groupTooltip = new vscode.MarkdownString('', true);
        groupTooltip.supportThemeIcons = true;
        groupTooltip.appendMarkdown(`### $(calendar) ${groupName}\n\n`);
        groupTooltip.appendMarkdown(
          `Contains **${groupSnapshots.length}** snapshots.\n`,
        );
        if (filterInfo) {
          groupTooltip.appendMarkdown(`\n**Filters Active:** ${filterInfo}\n`);
        }
        // Summarize total changes across all snapshots in this group
        const totalSummary = groupSnapshots.reduce(
          (acc, snap) => {
            const s = snapshotManager.getSnapshotChangeSummary(snap.id);
            acc.added += s.added;
            acc.modified += s.modified;
            acc.deleted += s.deleted;
            return acc;
          },
          {
            added: 0,
            modified: 0,
            deleted: 0,
          },
        );
        groupTooltip.appendMarkdown(
          `\n**Total Changes:** $(diff-added) ${totalSummary.added} $(diff-modified) ${totalSummary.modified} $(diff-removed) ${totalSummary.deleted}\n\n`,
        );
        return groupTooltip;
      };
      command = undefined;
      resourceUri = undefined;

      // FILE ITEM
    } else if (snapshot && relativePath) {
      label = path.basename(relativePath);
      collapsibleState = vscode.TreeItemCollapsibleState.None;
      contextValue = 'snapshotFile';
      id = `${snapshot.id}_${relativePath}`; // Unique ID for file within snapshot

      const dir = path.dirname(relativePath);
      // Display directory path in description, handle root case (".")
      const dirDisplay = dir === '.' ? '' : dir;

      // Set icon and description based on the calculated changeType
      switch (changeType) {
        case 'added':
          description = formatTreeDescription({
            directory: dirDisplay,
            changeType,
          });
          iconPath = new vscode.ThemeIcon('diff-added');
          break;
        case 'modified':
          description = formatTreeDescription({
            directory: dirDisplay,
            changeType,
          });
          iconPath = new vscode.ThemeIcon('diff-modified');
          break;
        case 'deleted':
          description = formatTreeDescription({
            directory: dirDisplay,
            changeType,
          });
          iconPath = new vscode.ThemeIcon('diff-removed');
          break;
        default: // Undefined changeType means unchanged relative to previous
          description = formatTreeDescription({ directory: dirDisplay });
          iconPath = vscode.ThemeIcon.File;
      }

      // Set resourceUri for file-specific actions (like revealing in explorer)
      const workspaceRoot = snapshotManager.getWorkspaceRoot();
      if (workspaceRoot) {
        resourceUri = vscode.Uri.joinPath(
          vscode.Uri.file(workspaceRoot),
          relativePath,
        );
      } else {
        // Fallback if workspace root isn't available (less likely for file items)
        resourceUri = vscode.Uri.file(relativePath);
      }

      describe = () => {
        const fileTooltip = new vscode.MarkdownString('', true);
        fileTooltip.supportThemeIcons = true;
        fileTooltip.appendMarkdown(`**File:** \`${relativePath}\`\n\n`);
        fileTooltip.appendMarkdown(
          `**Snapshot:** ${
            snapshot.description || snapshot.id.substring(0, 8)
          }\n`,
        );
        fileTooltip.appendMarkdown(
          `*(Taken: ${new Date(snapshot.timestamp).toLocaleString()})*\n\n`,
        );
        if (file?.linesAdded !== undefined && changeType === 'modified') {
          fileTooltip.appendMarkdown(
            `**Diff:** +${file.linesAdded}/-${
              file.linesRemoved ?? 0
            } lines\n\n`,
          );
        }
        // Display change status clearly
        if (changeType === 'added')
          fileTooltip.appendMarkdown(
            `$(diff-added) **Added** in this snapshot\n\n`,
          );
        else if (changeType === 'modified')
          fileTooltip.appendMarkdown(
            `$(diff-modified) **Modified** in this snapshot\n\n`,
          );
        else if (changeType === 'deleted')
          fileTooltip.appendMarkdown(
            `$(diff-removed) **Deleted** in this snapshot\n\n`,
          );
        else
          fileTooltip.appendMarkdown(
            `$(circle-outline) Unchanged from previous\n\n`,
          ); // Clarify unchanged status
        fileTooltip.appendMarkdown(
          `**Actions:** Click to compare, Right-click for more.`,
        );
        return fileTooltip;
      };

      // Set command to trigger comparison when the file item is clicked
      command = {
        command: 'vscode-snapshots.compareFileWithWorkspace',
        title: 'Compare File with Workspace Version',
        arguments: [
          // Pass necessary arguments for the command handler
          {
            snapshotId: snapshot.id,
            relativePath: relativePath,
            snapshotTimestamp: snapshot.timestamp, // For potential use in diff title
            label: label, // Pass label if needed by command
            contextValue: 'snapshotFile', // Identify item type
          },
        ],
      };

      // SNAPSHOT ITEM
    } else if (snapshot) {
      const date = new Date(snapshot.timestamp);
      const { time, dayAndTime } = dateFormats();
      const formattedTime = (
        isGroupedByDay(snapshot.timestamp) ? time : dayAndTime
      ).format(date);
      collapsibleState = vscode.TreeItemCollapsibleState.Collapsed; // Snapshots can be expanded to show files
      contextValue = 'snapshotItem';
      id = snapshot.id; // Use snapshot ID as the tree item ID

      // Build label with the selective indicator as text; the favorite and
      // current markers are icons (see the icon logic below), so repeating
      // them as $(name) here would only render as literal text.
      label = formatTreeLabel({
        favorite: snapshot.isFavorite,
        selective: snapshot.isSelective,
        time: formattedTime,
      });

      // Build description string with various context pieces
      const descParts: string[] = [];
      let baseDescription =
        snapshot.description || `ID: ${snapshot.id.substring(0, 8)}`;
      if (snapshot.taskReference)
        baseDescription = `[${snapshot.taskReference}] ${baseDescription}`;
      descParts.push(baseDescription);
      if (snapshot.tags && snapshot.tags.length > 0) {
        descParts.push(
          `${snapshot.tags.length} tag${snapshot.tags.length === 1 ? '' : 's'}`,
        );
      }
      if (snapshot.gitBranch) {
        descParts.push(`on ${snapshot.gitBranch}`);
      }
      // Detection is worthless if it stays in the log: mark snapshots whose
      // history is incomplete so the state is visible before a restore is
      // attempted, not discovered afterwards. Plain text, because a description
      // renders $(warning) literally.
      const unrecoverable = snapshotManager.getUnrecoverableFilesFor(
        snapshot.id,
      );
      if (unrecoverable.length > 0) {
        descParts.push(`${unrecoverable.length} unreadable`);
      }
      // Join parts with a separator for readability
      description = descParts.join('  |  ');

      const summary = snapshotManager.getSnapshotChangeSummary(snapshot.id);
      describe = () => {
        const snapshotTooltip = new vscode.MarkdownString('', true);
        snapshotTooltip.supportThemeIcons = true;
        let title = snapshot.description
          ? `"${snapshot.description}"`
          : `Snapshot ${snapshot.id.substring(0, 8)}`;
        if (snapshot.isFavorite) title = `$(star-full) ${title}`;
        if (isCurrent) title = `$(debug-step-back) ${title} (Current)`; // Use step-back icon for current
        snapshotTooltip.appendMarkdown(`### ${title}\n\n`);
        snapshotTooltip.appendMarkdown(
          `**Taken:** ${date.toLocaleString()}\n\n`,
        );
        if (snapshot.taskReference)
          snapshotTooltip.appendMarkdown(
            `**Task:** \`${snapshot.taskReference}\`\n\n`,
          );
        // Combine Git info onto one line if both exist
        let fullGitInfo = '';
        if (snapshot.gitBranch)
          fullGitInfo += `$(git-branch) ${snapshot.gitBranch}`;
        if (snapshot.gitCommitHash)
          fullGitInfo += `${
            fullGitInfo ? ' ' : '' // Add space if branch was already added
          }$(git-commit) \`${snapshot.gitCommitHash.substring(0, 7)}\``;
        if (fullGitInfo)
          snapshotTooltip.appendMarkdown(`**Git:** ${fullGitInfo}\n\n`);
        // Display tags
        if (snapshot.tags && snapshot.tags.length > 0) {
          snapshotTooltip.appendMarkdown(
            `**Tags:** ${snapshot.tags.map((t) => `\`#${t}\``).join(' ')}\n\n`,
          );
        }
        // Display notes
        if (snapshot.notes) {
          // Truncate notes preview to first two lines
          const lines = snapshot.notes.split('\n');
          const preview =
            lines.slice(0, 2).join('\n') + (lines.length > 2 ? '\n...' : '');
          snapshotTooltip.appendMarkdown(`**Notes:**\n\n${preview}\n\n`);
        }
        // Show change summary
        if (summary.added > 0 || summary.modified > 0 || summary.deleted > 0) {
          snapshotTooltip.appendMarkdown(
            `**Changes:** $(diff-added) ${summary.added} $(diff-modified) ${summary.modified} $(diff-removed) ${summary.deleted}\n\n`,
          );
        } else {
          snapshotTooltip.appendMarkdown(
            `**Changes:** None detected relative to previous snapshot.\n\n`,
          );
        }
        if (unrecoverable.length > 0) {
          snapshotTooltip.appendMarkdown(
            `\n$(warning) **${unrecoverable.length} file(s) in this snapshot cannot be restored** — their content is damaged, as the last diagnostics found.\n\n`,
          );
        }
        snapshotTooltip.appendMarkdown(
          `---\n**Actions:** Click to view changed files, Right-click for more options.`,
        );
        return snapshotTooltip;
      };

      // Set command to show changed files when snapshot item is clicked
      command = {
        command: 'vscode-snapshots.showChangedFilesInSnapshot',
        title: 'Show Changed Files in this Snapshot',
        arguments: [{ snapshot, contextValue: 'snapshotItem' }], // Pass necessary context
      };

      // --- Icon Logic with Colorization (Using Standard Theme Colors) ---
      if (isCurrent) {
        iconPath = new vscode.ThemeIcon(
          'debug-step-back', // Icon indicating this is the restored state
          new vscode.ThemeColor('debugIcon.stepBackForeground'), // Use a distinct color
        );
      } else if (snapshot.isSelective) {
        iconPath = new vscode.ThemeIcon(
          'filter',
          new vscode.ThemeColor('list.filterMatchBackground'), // Use a color associated with filtering
        );
      } else if (snapshot.isFavorite) {
        iconPath = new vscode.ThemeIcon(
          'star-full',
          new vscode.ThemeColor('list.warningForeground'), // Use warning color (often yellow/orange)
        );
      } else {
        // Default: History icon, colorized based on change count
        const totalChanges = summary.added + summary.modified + summary.deleted;
        let iconColorId = 'foreground'; // Default subtle color (editor foreground)
        const highThreshold = 20; // Define thresholds for color changes
        const mediumThreshold = 5;

        if (totalChanges > highThreshold) {
          iconColorId = 'list.errorForeground'; // Standard Red for many changes
        } else if (totalChanges > mediumThreshold) {
          iconColorId = 'list.warningForeground'; // Standard Yellow/Orange for moderate changes
        } else if (totalChanges > 0) {
          iconColorId = 'list.highlightForeground'; // Standard Blueish highlight for few changes
        } else if (totalChanges === 0) {
          iconColorId = 'list.inactiveSelectionBackground'; // Standard Grayish for no changes
        }
        // else: keep default 'foreground' color for no changes

        logVerbose(
          `Snapshot ${id}: Changes=${totalChanges}, Assigning color ID '${iconColorId}' for history icon.`,
        );
        iconPath = new vscode.ThemeIcon(
          'history',
          new vscode.ThemeColor(iconColorId),
        );
      }
      resourceUri = undefined; // Snapshots don't directly map to a single file URI

      // UNKNOWN ITEM (Fallback)
    } else {
      label = 'Unknown Item';
      collapsibleState = vscode.TreeItemCollapsibleState.None;
      contextValue = 'unknown';
      iconPath = new vscode.ThemeIcon('error');
      id = 'unknown_' + Date.now();
      command = undefined;
      resourceUri = undefined;
    }

    // --- Call super() constructor ---
    super(label, collapsibleState);

    // --- Assign properties to 'this' AFTER super() ---
    this.snapshot = snapshot;
    this.isCurrent = isCurrent;
    this.snapshotManager = snapshotManager;
    this.relativePath = relativePath;
    this.groupName = groupName;
    this.groupSnapshots = groupSnapshots;
    this.changeType = changeType; // Store the change type

    this.id = id; // Assign the unique ID
    this.snapshotId = snapshot?.id; // Store snapshot ID if applicable
    this.snapshotTimestamp = snapshot?.timestamp; // Store timestamp if applicable
    this.contextValue = contextValue; // Used for context menu 'when' clauses
    this.description = description; // Text displayed next to the label
    this.describe = describe;
    this.resourceUri = resourceUri; // URI for file items
    this.iconPath = iconPath; // Icon for the item
    this.command = command; // Command executed on click

    // Accessibility Information
    if (snapshot && !relativePath) {
      // Snapshot item
      this.accessibilityInformation = {
        label: `Snapshot ${
          snapshot.description
            ? snapshot.description
            : `ID ${snapshot.id.substring(0, 8)}`
        } from ${new Date(snapshot.timestamp).toLocaleString()}${
          isCurrent ? ', current snapshot' : ''
        }${snapshot.isFavorite ? ', favorite' : ''}${
          snapshot.isSelective ? ', selective' : ''
        }`,
        role: 'treeitem',
      };
    } else if (snapshot && relativePath) {
      // File item. The change type was carried only by a theme icon and a
      // hover-only tooltip, so a screen-reader user could not tell an added
      // file from a deleted one.
      const changeWord =
        changeType === 'added'
          ? 'added'
          : changeType === 'modified'
          ? 'modified'
          : changeType === 'deleted'
          ? 'deleted'
          : 'unchanged';
      const dir = path.dirname(relativePath);
      this.accessibilityInformation = {
        label: `${changeWord} file ${path.basename(relativePath)}${
          dir === '.' ? '' : ` in directory ${dir}`
        }, from snapshot ${
          snapshot.description || snapshot.id.substring(0, 8)
        }`,
        role: 'treeitem',
      };
    } else if (groupName) {
      // Group item
      this.accessibilityInformation = {
        label: `${groupName} snapshot group containing ${
          groupSnapshots?.length || 0
        } snapshots`,
        role: 'treeitem',
      };
    }
  }
}
