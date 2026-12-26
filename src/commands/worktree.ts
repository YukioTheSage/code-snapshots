import * as path from 'path';
import * as vscode from 'vscode';
import { showDone } from '../ui/messages';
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
}

interface Worktrees {
  worktrees: Worktree[];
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
  const made = await snapshotManager.ask<{
    path: string;
    warnings?: string[];
  }>('createWorktree', {
    path: worktreePath(
      worktrees[0].path,
      branch,
      worktrees.map((worktree) => worktree.path),
    ),
    branch,
  });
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
    await open(made.path);
  }
}

async function open(folder: string): Promise<void> {
  await vscode.commands.executeCommand(
    'vscode.openFolder',
    vscode.Uri.file(folder),
    { forceNewWindow: true },
  );
}

async function pickWorktree(
  { snapshotManager }: Deps,
  title: string,
  fits: (worktree: Worktree) => boolean,
): Promise<Worktree | undefined> {
  const { worktrees } = await snapshotManager.ask<Worktrees>('listWorktrees');
  const items = worktrees.filter(fits).map((worktree) => ({
    label: worktree.branch ?? worktree.commit.slice(0, 8),
    description: worktree.missing
      ? 'the folder is gone'
      : worktree.unfinished
      ? 'not finished'
      : worktree.locked !== undefined
      ? 'locked'
      : '',
    detail: worktree.path,
    worktree,
  }));
  if (items.length === 0) {
    void vscode.window.showInformationMessage(
      'This project has no other worktree.',
    );
    return undefined;
  }
  const picked = await vscode.window.showQuickPick(items, {
    title,
    matchOnDetail: true,
  });
  return picked?.worktree;
}

async function openWorktree(deps: Deps): Promise<void> {
  const worktree = await pickWorktree(
    deps,
    'Open Worktree',
    ({ current, missing }) => !current && !missing,
  );
  if (worktree) {
    await open(worktree.path);
  }
}

async function removeWorktree(deps: Deps): Promise<void> {
  const worktree = await pickWorktree(
    deps,
    'Remove Worktree',
    ({ main, current }) => !main && !current,
  );
  if (!worktree) {
    return;
  }
  const remove = (force: boolean) =>
    deps.snapshotManager.ask('removeWorktree', { path: worktree.path, force });
  try {
    await remove(false);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    if (!reason.includes('--force')) {
      throw error;
    }
    // The last sentence is about the command line.
    const choice = await vscode.window.showWarningMessage(
      'Remove this worktree and lose what is only there?',
      { modal: true, detail: reason.replace(/\. [^.]*--force[^.]*$/, '.') },
      'Remove',
    );
    if (!choice) {
      return;
    }
    await remove(true);
  }
  showDone(
    worktree.branch
      ? `Worktree removed. The branch ${worktree.branch} is still there`
      : 'Worktree removed',
  );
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
