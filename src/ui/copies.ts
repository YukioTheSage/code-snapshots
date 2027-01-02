import * as path from 'path';
import * as vscode from 'vscode';
import { getSnapshotLocation } from '../config';
import { log } from '../logger';
import type {
  ConflictState,
  CopiesState,
  CopyDetailsState,
  CopyFileState,
  CopyState,
} from '../panel/messages';
import type { SnapshotManager } from '../snapshotManager';
import { rowTime } from './describeSnapshot';
import type { Kept } from './removed';

/** Texts that a copy began with. The ones it has now are files. */
export const COPY_SCHEME = 'codelapse-copy';

/** An agent writes many files in a row. */
const FILE_EVENT_DELAY_MS = 600;
/** After a change by nobody we know of, an agent can still be at work. */
const BUSY_MS = 20_000;
const FILES_LISTED = 200;

/** Never part of a merge, apart from what tells that an agent began or ended. */
const IGNORED = /[\\/](\.git|\.snapshots|node_modules)([\\/]|$)/;
const TELLING = /[\\/]store[\\/](agents|current)$/;

/** As the program describes a copy. */
export interface Copy {
  name: string;
  path: string;
  /** It is the open folder. */
  current: boolean;
  problem?: string;
  changedCount?: number;
  newInProject?: number;
  changedAt?: number;
  agents?: string[];
  underWay?: string[];
  conflicts?: ConflictState[];
}

export interface CopyList {
  project: string;
  copies: Copy[];
  changedInSeveral: { path: string; copies: string[] }[];
  spares: { ready: number; wanted: number; included: string[] };
  removed: (Kept & { name: string })[];
}

interface ComparedFile extends Omit<CopyFileState, 'agents' | 'alsoIn'> {
  agents?: string[];
  /** Null if it is not text. */
  before?: string | null;
}

export interface ComparedCopy {
  path: string;
  files: ComparedFile[];
  total: number;
}

/**
 * The copies of the project in which agents work: what was done in each, kept up
 * to date while somebody looks. The program does the work; see
 * `engine/copies.rs`.
 */
export class Copies implements vscode.Disposable {
  private readonly changed = new vscode.EventEmitter<CopiesState>();
  readonly onDidChange = this.changed.event;
  readonly textsBefore = new TextsBefore();
  /** Undefined until it was looked at. */
  state?: CopiesState;
  private overlaps: CopyList['changedInSeveral'] = [];
  private readonly watchers = new Map<string, vscode.Disposable>();
  private readonly subscriptions: vscode.Disposable[];
  /** When this window last wrote in a copy, by the folder of the copy. */
  private readonly ownWrites = new Map<string, number>();
  private timer?: NodeJS.Timeout;
  private isWatched = false;
  private isRunning = false;
  private isOutdated = true;

  constructor(private readonly manager: SnapshotManager) {
    this.subscriptions = [
      this.changed,
      this.textsBefore,
      vscode.workspace.onDidSaveTextDocument(({ uri }) =>
        this.noteOwnWrite(uri.fsPath),
      ),
    ];
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.subscriptions.forEach((subscription) => subscription.dispose());
    this.stopWatching();
  }

  async list(): Promise<CopyList> {
    return await this.manager.ask<CopyList>('listProjectCopies');
  }

  /** What was changed in a copy, with the texts from before for the editor. */
  async compare(name: string): Promise<ComparedCopy> {
    const compared = await this.manager.ask<ComparedCopy>(
      'compareProjectCopy',
      { name, includeContent: true },
    );
    this.textsBefore.keep(name, compared);
    return compared;
  }

  async getDetails(name: string): Promise<CopyDetailsState> {
    const { files, total } = await this.compare(name);
    return {
      total,
      files: files
        .slice(0, FILES_LISTED)
        .map(({ path: file, status, linesAdded, linesRemoved, agents }) => ({
          path: file,
          status,
          linesAdded,
          linesRemoved,
          agents: agents ?? [],
          alsoIn: this.othersWith(name, file),
        })),
    };
  }

  private othersWith(name: string, file: string): string[] {
    const found = this.overlaps.find((one) => one.path === file);
    return found?.copies.filter((other) => other !== name) ?? [];
  }

  /** Call this for files in copies that somebody changed with this window. */
  noteOwnWrite(file: string): void {
    for (const { path: folder } of this.state?.copies ?? []) {
      if (isInside(folder, file)) {
        this.ownWrites.set(folder, Date.now());
      }
    }
  }

  /** Why an agent may still be at work in a copy, or undefined. */
  whyBusy({ path: folder, underWay, changedAt = 0 }: Copy): string | undefined {
    if (underWay?.length) {
      return `At this moment: ${underWay[0]}.`;
    }
    const isOwn = changedAt <= (this.ownWrites.get(folder) ?? 0) + 1000;
    const seconds = Math.max(Math.round((Date.now() - changedAt) / 1000), 1);
    return !isOwn && seconds * 1000 <= BUSY_MS
      ? `A file in it was changed ${seconds} second${
          seconds === 1 ? '' : 's'
        } ago.`
      : undefined;
  }

  // ---- Looking again ----

  /** Whether the sidebar is open. */
  watch(isWatched: boolean): void {
    this.isWatched = isWatched;
    if (!isWatched) {
      // What happens until it is open again is not known.
      this.stopWatching();
      this.isOutdated = true;
      clearTimeout(this.timer);
    } else if (this.isOutdated) {
      this.update();
    }
  }

  /** Looks again, after `delay` ms without another change. */
  update(delay = 0): void {
    this.isOutdated = true;
    clearTimeout(this.timer);
    if (this.isWatched && this.manager.getWorkspaceRoot()) {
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
      this.show(await this.list());
    } catch (error) {
      log(`Could not look at the copies: ${error}`);
    } finally {
      this.isRunning = false;
    }
    if (this.isOutdated) {
      this.update(FILE_EVENT_DELAY_MS);
    }
  }

  private show(list: CopyList): void {
    const here = list.copies.find(({ current }) => current);
    const copies = here ? [here] : list.copies;
    this.overlaps = list.changedInSeveral;
    this.state = {
      copyOf: here && list.project,
      copies: copies.map(describe),
    };
    if (this.isWatched) {
      this.watchFolders(copies);
    }
    this.changed.fire(this.state);
  }

  private watchFolders(copies: Copy[]): void {
    const wanted = new Map(
      copies
        .filter(({ problem }) => !problem)
        .map(({ path: folder }) => [folder, '**']),
    );
    // Copies that the command line makes or removes.
    const root = this.manager.getWorkspaceRoot() ?? '';
    wanted.set(path.resolve(root, getSnapshotLocation(), 'store'), 'copies');
    for (const [folder, watcher] of this.watchers) {
      if (!wanted.has(folder)) {
        watcher.dispose();
        this.watchers.delete(folder);
      }
    }
    for (const [folder, pattern] of wanted) {
      if (!this.watchers.has(folder)) {
        this.watchers.set(folder, this.watchFolder(folder, pattern));
      }
    }
  }

  private watchFolder(folder: string, pattern: string): vscode.Disposable {
    const watcher = vscode.workspace.createFileSystemWatcher(
      new vscode.RelativePattern(vscode.Uri.file(folder), pattern),
    );
    const changed = ({ fsPath }: vscode.Uri) => {
      if (pattern !== '**' || !IGNORED.test(fsPath) || TELLING.test(fsPath)) {
        this.update(FILE_EVENT_DELAY_MS);
      }
    };
    watcher.onDidCreate(changed);
    watcher.onDidChange(changed);
    watcher.onDidDelete(changed);
    return watcher;
  }

  private stopWatching(): void {
    this.watchers.forEach((watcher) => watcher.dispose());
    this.watchers.clear();
  }
}

function describe(copy: Copy): CopyState {
  return {
    name: copy.name,
    path: copy.path,
    problem: copy.problem,
    changed: copy.changedCount ?? 0,
    newInProject: copy.newInProject ?? 0,
    time: copy.changedAt ? rowTime(copy.changedAt) : undefined,
    agents: copy.agents ?? [],
    doing: copy.underWay?.[0],
    conflicts: copy.conflicts ?? [],
  };
}

export function isInside(folder: string, file: string): boolean {
  const relative = path.relative(folder, file);
  return (
    relative !== '' &&
    relative.split(path.sep)[0] !== '..' &&
    !path.isAbsolute(relative)
  );
}

/** Keeps the texts of the last comparison of each copy. */
class TextsBefore
  implements vscode.TextDocumentContentProvider, vscode.Disposable
{
  private readonly changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changed.event;
  private readonly texts = new Map<string, Map<string, string>>();

  dispose(): void {
    this.changed.dispose();
  }

  keep(name: string, { path: folder, files }: ComparedCopy): void {
    const old = this.texts.get(name);
    const texts = new Map(
      files.flatMap(({ path: file, before }) =>
        typeof before === 'string' ? [[file, before]] : [],
      ),
    );
    this.texts.set(name, texts);
    for (const [file, text] of texts) {
      if (old?.has(file) && old.get(file) !== text) {
        // It can be open.
        this.changed.fire(uriBefore(name, folder, file));
      }
    }
  }

  provideTextDocumentContent(uri: vscode.Uri): string {
    const query = new URLSearchParams(uri.query);
    const texts = this.texts.get(query.get('copy') ?? '');
    return texts?.get(query.get('file') ?? '') ?? '';
  }
}

export function uriBefore(
  name: string,
  folder: string,
  file: string,
): vscode.Uri {
  return vscode.Uri.joinPath(vscode.Uri.file(folder), file).with({
    scheme: COPY_SCHEME,
    query: new URLSearchParams({ copy: name, file }).toString(),
  });
}
