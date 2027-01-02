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

/** What somebody has to decide in a copy before its work can be merged. */
export interface ConflictState {
  path: string;
  /** The other copy that the second version is from, if it is not from the project. */
  from?: string;
  /** Which side deleted the file that the other one changed. */
  deletedIn?: 'copy' | 'project' | 'other';
  /** The file with the other version, if both cannot be in one file. */
  projectVersion?: string;
}

/** A copy of the project, in which an agent works. */
export interface CopyState {
  name: string;
  path: string;
  /** Why nothing is known about it, for example because its folder is gone. */
  problem?: string;
  /** How many files were changed in it, and are not in the project like this. */
  changed: number;
  newInProject: number;
  /** When a file in it was changed last. */
  time?: string;
  agents: string[];
  /** What an agent does in it at this moment. */
  doing?: string;
  conflicts: ConflictState[];
}

export interface CopiesState {
  /** The project, if the open folder is itself a copy. Then only that one is listed. */
  copyOf?: string;
  copies: CopyState[];
}

export interface CopyFileState extends FileState {
  agents: string[];
  /** Other copies that changed the same file. */
  alsoIn: string[];
}

export interface CopyDetailsState {
  files: CopyFileState[];
  total: number;
}

export type ToPage =
  | { type: 'list'; list: ListState }
  | { type: 'details'; id: string; details?: DetailsState; error?: string }
  | { type: 'pending'; pending: PendingState }
  | { type: 'reveal'; id: string }
  | { type: 'copies'; copies: CopiesState }
  | {
      type: 'copyDetails';
      name: string;
      details?: CopyDetailsState;
      error?: string;
    }
  | { type: 'revealCopy'; name: string }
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
  'newCopy',
  'openCopy',
  'compareCopy',
  'mergeCopy',
  'showCopyFileChange',
  'openCopyConflict',
  'keepCopyVersion',
  'keepProjectVersion',
] as const;

export type PageCommand = (typeof PAGE_COMMANDS)[number];

export type FromPage =
  | { type: 'ready' }
  | {
      type: 'run';
      command: PageCommand;
      snapshotId?: string;
      relativePath?: string;
      copyName?: string;
    }
  | { type: 'details'; id: string }
  | { type: 'copyDetails'; name: string }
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
