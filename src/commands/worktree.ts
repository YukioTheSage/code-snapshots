import * as path from 'path';
import * as vscode from 'vscode';
import { count, sizeInWords } from '../ui/describeSnapshot';
import { showDone } from '../ui/messages';
import {
  offerUndo,
  openInNewWindow,
  pickRemoved,
  restoreAndTell,
  type Kept,
  type Removal,
  type Restored,
} from '../ui/removed';
import { register, type CommandDependencies } from './context';

interface Worktree {
  path: string;
  branch: string | null;
  commit: string;
  main: boolean;
  current: boolean;
  locked?: string;
  unfinished?: boolean;
  missing?: boolean;
  // Only when asked for the details.
  /** Null if there is no main branch to look in. */
  merged?: boolean | null;
  uncommitted?: number;
  size?: number;
  ignored?: { onlyHereCount?: number };
}

interface RemovedWorktree extends Kept {
  branch: string | null;
  commit: string;
}

interface Worktrees {
  worktrees: Worktree[];
  removed: RemovedWorktree[];
  spares: {
    ready: number;
    wanted: number;
    included: string[];
    problem?: string;
  };
}

type Deps = Pick<CommandDependencies, 'snapshotManager'>;

export function registerWorktreeCommands(deps: CommandDependencies): void {
  register(deps, {
    newWorktree: ['Could not make the worktree', () => newWorktree(deps)],
    openWorktree: ['Could not open the worktree', () => openWorktree(deps)],
    removeWorktree: [
      'Could not remove the worktree',
      () => removeWorktree(deps),
    ],
    restoreWorktree: [
      'Could not restore the worktree',
      () => restoreWorktree(deps),
    ],
    prepareWorktrees: [
      'Could not prepare worktrees',
      () => prepareWorktrees(deps),
    ],
  });
}

/**
 * Next to the main worktree, so that no search or snapshot of it is in the way.
 * The branches a/b and a-b would have the same folder, so one gets a number.
 */
export function worktreePath(
  main: string,
  branch: string,
  taken: string[] = [],
): string {
  const wanted = path.join(`${main}.worktrees`, branch.replace(/\//g, '-'));
  // Many drives take A and a for the same name.
  const used = new Set(taken.map((folder) => folder.toLowerCase()));
  let free = wanted;
  for (let i = 2; used.has(free.toLowerCase()); i++) {
    free = `${wanted}-${i}`;
  }
  return free;
}

async function newWorktree({ snapshotManager }: Deps): Promise<void> {
  const { worktrees } = await snapshotManager.ask<Worktrees>('listWorktrees');
  const branch = (
    await vscode.window.showInputBox({
      title: 'New Worktree',
      prompt:
        'Branch for a second folder of this project. A new one starts at your last commit.',
      placeHolder: 'feature/login',
      validateInput: (text) =>
        /^$|^[\w./][\w./-]*$/.test(text.trim())
          ? undefined
          : 'Use letters, digits, dots, slashes, dashes and underscores.',
    })
  )?.trim();
  if (!branch) {
    return;
  }
  // The setup command of the project runs in it, and can take minutes.
  const made = await vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Window,
      title: `Making the worktree for ${branch}`,
    },
    () =>
      snapshotManager.askAside<{ path: string; warnings?: string[] }>(
        'createWorktree',
        {
          path: worktreePath(
            worktrees[0].path,
            branch,
            worktrees.map((worktree) => worktree.path),
          ),
          branch,
        },
      ),
  );
  const choice = await (made.warnings
    ? vscode.window.showWarningMessage(
        `The worktree for ${branch} is ready. ${made.warnings.join(' ')}`,
        'Open',
      )
    : vscode.window.showInformationMessage(
        `The worktree for ${branch} is ready.`,
        'Open',
      ));
  if (choice) {
    await openInNewWindow(made.path);
  }
}

/** Branches and commits are the names that people know. */
const labelOf = ({
  branch,
  commit,
}: {
  branch: string | null;
  commit: string;
}) => branch ?? commit.slice(0, 8);

/** "merged · 2 uncommitted files · 120 MB", with what is known. */
function describe(worktree: Worktree): string {
  const { missing, unfinished, locked, merged, uncommitted, size } = worktree;
  const onlyHere = worktree.ignored?.onlyHereCount;
  return [
    missing && 'the folder is gone',
    unfinished && 'not finished',
    locked !== undefined && !unfinished && !missing && 'locked',
    merged === true && 'merged',
    merged === false && 'not merged',
    uncommitted && count(uncommitted, 'uncommitted file'),
    onlyHere && `${count(onlyHere, 'ignored file')} only there`,
    size !== undefined && sizeInWords(size),
  ]
    .filter(Boolean)
    .join(' · ');
}

const itemOf = (worktree: Worktree) => ({
  label: labelOf(worktree),
  description: describe(worktree),
  detail: worktree.path,
  worktree,
});

async function pickWorktree(
  { snapshotManager }: Deps,
  title: string,
  fits: (worktree: Worktree) => boolean,
  details = false,
): Promise<Worktree | undefined> {
  const { worktrees } = await snapshotManager.ask<Worktrees>('listWorktrees');
  const found = worktrees.filter(fits);
  if (found.length === 0) {
    void vscode.window.showInformationMessage(
      'This project has no other worktree.',
    );
    return undefined;
  }
  // The picker opens at once, and shows that it is still looking.
  const closer = async () => {
    try {
      const answer = await snapshotManager.askAside<Worktrees>(
        'listWorktrees',
        { details: true },
      );
      return answer.worktrees.filter(fits).map(itemOf);
    } catch {
      return found.map(itemOf);
    }
  };
  const picked = await vscode.window.showQuickPick(
    details ? closer() : found.map(itemOf),
    { title, matchOnDetail: true, matchOnDescription: true },
  );
  return picked?.worktree;
}

async function openWorktree(deps: Deps): Promise<void> {
  const worktree = await pickWorktree(
    deps,
    'Open Worktree',
    ({ current, missing }) => !current && !missing,
  );
  if (worktree) {
    await openInNewWindow(worktree.path);
  }
}

async function removeWorktree(deps: Deps): Promise<void> {
  const worktree = await pickWorktree(
    deps,
    'Remove Worktree',
    ({ main, current }) => !main && !current,
    true,
  );
  if (!worktree) {
    return;
  }
  const { snapshotManager } = deps;
  const remove = (force: boolean) =>
    snapshotManager.askAside<Removal>('removeWorktree', {
      path: worktree.path,
      force,
    });
  let removal: Removal;
  try {
    removal = await remove(false);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    if (!reason.includes('--force')) {
      throw error;
    }
    // The last sentence is about the command line.
    const choice = await vscode.window.showWarningMessage(
      'Remove this worktree anyway? You can undo that for 30 days.',
      { modal: true, detail: reason.replace(/\. [^.]*--force[^.]*$/, '.') },
      'Remove',
    );
    if (!choice) {
      return;
    }
    removal = await remove(true);
  }
  const { kept } = removal;
  offerUndo(
    worktree.branch
      ? `Worktree removed, and its branch ${worktree.branch} is still there`
      : 'Worktree removed',
    kept,
    () => bringBack(deps, kept?.id),
  );
}

const bringBack = ({ snapshotManager }: Deps, id?: string) =>
  snapshotManager.askAside<Restored>('restoreWorktree', { id });

async function restoreWorktree(deps: Deps): Promise<void> {
  const { removed } = await deps.snapshotManager.ask<Worktrees>(
    'listWorktrees',
  );
  const picked = await pickRemoved(
    removed,
    'Restore Removed Worktree',
    labelOf,
    'No removed worktree of this project is kept.',
  );
  if (picked) {
    await restoreAndTell(() => bringBack(deps, picked.id));
  }
}

async function prepareWorktrees({ snapshotManager }: Deps): Promise<void> {
  const { spares } = await snapshotManager.ask<Worktrees>('listWorktrees');
  const picked = await vscode.window.showQuickPick(
    [0, 1, 2, 3, 5].map((count) => ({
      label: count === 0 ? 'None' : String(count),
      description: count === spares.wanted ? 'now' : '',
      count,
    })),
    {
      title: 'Keep Worktrees Ready',
      placeHolder:
        'New worktrees then take no time. Each needs as much room as your files.',
    },
  );
  if (!picked) {
    return;
  }
  const { count } = picked;
  await vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Window,
      title: 'Preparing worktrees',
    },
    () =>
      snapshotManager.ask('prepareWorktrees', {
        count,
        include: spares.included,
      }),
  );
  showDone(
    count === 0
      ? 'No worktrees are kept ready'
      : `Worktrees kept ready: ${count}`,
  );
}
