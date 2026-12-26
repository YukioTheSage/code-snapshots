/**
 * What the extension and the page in the sidebar tell each other. Both sides
 * use these types, so this file must not import anything of VS Code.
 */

export type ChangeKind = 'added' | 'modified' | 'deleted';

export interface SnapshotState {
  id: string;
  name: string;
  /** Short, for the row. */
  time: string;
  /** With the day and the seconds, for the hover text and screen readers. */
  fullTime: string;
  /** Files. All zero as long as they are not counted. */
  changes: Record<ChangeKind, number>;
  tags: string[];
  isCurrent: boolean;
  isFavorite: boolean;
  isAutomatic: boolean;
  isSelective: boolean;
  damaged: number;
}

export interface GroupState {
  name: string;
  snapshots: SnapshotState[];
}

export interface FilterState {
  text: string;
  favorites: boolean;
  hideAutomatic: boolean;
  /** The other parts of the filter, in words. */
  more: string[];
}

export interface ListState {
  status: 'noFolder' | 'loading' | 'empty' | 'failed' | 'ready';
  /** Why it failed. */
  reason?: string;
  total: number;
  filter: FilterState;
  groups: GroupState[];
}

export interface FileState {
  path: string;
  status: ChangeKind | 'unchanged';
  linesAdded?: number;
  linesRemoved?: number;
}

export interface DetailsState {
  files: FileState[];
  /** How many there are, because very long lists are cut. */
  total: number;
  facts: { icon: string; text: string }[];
}

/** What is in no snapshot yet. */
export interface PendingState {
  /** The snapshot the files are compared with. */
  since?: { id: string; name: string };
  files: FileState[];
  total: number;
  /** Open files with edits that are not saved. */
  unsaved: number;
}

export type ToPage =
  | { type: 'list'; list: ListState }
  | { type: 'details'; id: string; details?: DetailsState; error?: string }
  | { type: 'pending'; pending: PendingState }
  | { type: 'reveal'; id: string }
  | { type: 'taken'; saved: boolean };

/** Commands that the page may start, without "vscode-snapshots.". */
export const PAGE_COMMANDS = [
  'compareWithCurrent',
  'showSnapshotChanges',
  'jumpToSnapshot',
  'renameSnapshot',
  'deleteSnapshot',
  'addFavorite',
  'removeFavorite',
  'showFileChange',
  'compareFileWithWorkspace',
  'restoreFileFromSnapshot',
  'filterSnapshots',
  'clearAllFilters',
  'manageAutoSnapshotRules',
  'gettingStarted',
  'showLogs',
] as const;

export type PageCommand = (typeof PAGE_COMMANDS)[number];

export type FromPage =
  | { type: 'ready' }
  | {
      type: 'run';
      command: PageCommand;
      snapshotId?: string;
      relativePath?: string;
    }
  | { type: 'details'; id: string }
  | { type: 'select'; ids: string[] }
  | {
      type: 'filter';
      change: Partial<
        Pick<FilterState, 'text' | 'favorites' | 'hideAutomatic'>
      >;
    }
  | { type: 'take'; text: string; isFavorite: boolean }
  | { type: 'saveOpenFiles' }
  | { type: 'openFolder' };
