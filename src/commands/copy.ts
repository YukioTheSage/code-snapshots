import * as path from 'path';
import * as vscode from 'vscode';
import { getCopyInclude } from '../config';
import type { ConflictState } from '../panel/messages';
import {
  isInside,
  uriBefore,
  type ComparedCopy,
  type Copy,
} from '../ui/copies';
import { count } from '../ui/describeSnapshot';
import { showDone } from '../ui/messages';
import {
  offerUndo,
  openInNewWindow,
  pickRemoved,
  restoreAndTell,
  type Removal,
  type Restored,
} from '../ui/removed';
import { showChanges, showDiff, type Change } from './compare';
import { register, type CommandDependencies } from './context';
import { saveUnsaved } from './restore';

/** A row of the panel. Without one, the copy is picked. */
interface CopyArgument {
  copyName?: string;
  relativePath?: string;
}

interface Changes {
  added: string[];
  modified: string[];
  deleted: string[];
}

/** Windows takes A and a for the same, and VS Code writes drives its own way. */
const sameOnDrive = (file: string) =>
  process.platform === 'win32' ? file.toLowerCase() : file;

/** The answer to a merge or an update. */
interface Brought {
  success?: boolean;
  error?: string;
  changes: Changes;
  mergedByLine?: string[];
  conflicts?: (ConflictState & { leftOutOfSnapshots?: boolean })[];
  skipped?: { path: string; reason: string }[];
  snapshot?: { id: string };
}

interface Settled {
  conflictsLeft: number;
}

type Deps = Pick<CommandDependencies, 'snapshotManager' | 'copies' | 'panel'>;

export function registerCopyCommands(deps: CommandDependencies): void {
  /** Runs for the copy of the row, or for one that is picked. */
  const forCopy =
    (
      title: string,
      run: (copy: Copy, argument: CopyArgument) => Promise<void>,
      fits: (copy: Copy) => boolean = ({ problem }) => !problem,
    ) =>
    async (argument: CopyArgument = {}) => {
      const copy = await copyFor(deps, argument, title, fits);
      if (copy) {
        await run(copy, argument);
        deps.copies.update();
      }
    };
  register(deps, {
    newCopy: ['Could not make the copy', () => newCopy(deps)],
    openCopy: [
      'Could not open the copy',
      forCopy(
        'Open Copy',
        openWindow,
        (copy) => !copy.problem && !copy.current,
      ),
    ],
    openCopyTerminal: [
      'Could not open a terminal',
      forCopy('Open Terminal In', async (copy) => openTerminal(copy)),
    ],
    compareCopy: [
      'Could not compare the copy',
      forCopy('Show Changes In', (copy) => compareCopy(deps, copy)),
    ],
    showCopyFileChange: [
      'Could not show the change',
      forCopy('Show Changes In', (copy, { relativePath }) =>
        showFileChange(deps, copy, relativePath),
      ),
    ],
    mergeCopy: [
      'Could not merge the copy',
      forCopy('Merge Copy', (copy) => mergeCopy(deps, copy)),
    ],
    updateCopy: [
      'Could not update the copy',
      forCopy('Update Copy', (copy) => updateCopy(deps, copy)),
    ],
    openCopyConflict: [
      'Could not open the conflict',
      forCopy('Solve Conflicts In', (copy, { relativePath }) =>
        openConflict(copy, relativePath),
      ),
    ],
    keepCopyVersion: [
      'Could not solve the conflict',
      forCopy('Solve Conflicts In', (copy, { relativePath }) =>
        settle(deps, copy, relativePath, 'copy'),
      ),
    ],
    keepProjectVersion: [
      'Could not solve the conflict',
      forCopy('Solve Conflicts In', (copy, { relativePath }) =>
        settle(deps, copy, relativePath, 'project'),
      ),
    ],
    removeCopy: [
      'Could not remove the copy',
      forCopy(
        'Remove Copy',
        (copy) => removeCopy(deps, copy),
        ({ current }) => !current,
      ),
    ],
    restoreCopy: [
      'Could not restore the copy',
      async () => {
        await restoreCopy(deps);
        deps.copies.update();
      },
    ],
    prepareCopies: ['Could not prepare copies', () => prepareCopies(deps)],
  });
}

async function copyFor(
  { copies }: Deps,
  { copyName }: CopyArgument,
  title: string,
  fits: (copy: Copy) => boolean,
): Promise<Copy | undefined> {
  const list = await copies.list();
  if (copyName !== undefined) {
    const found = list.copies.find(({ name }) => name === copyName);
    if (!found) {
      throw new Error(`there is no copy ${copyName} anymore`);
    }
    if (found.problem && !fits(found)) {
      throw new Error(found.problem);
    }
    return found;
  }
  const items = list.copies.filter(fits).map((copy) => ({
    label: copy.name,
    description: [
      copy.problem ?? count(copy.changedCount ?? 0, 'changed file'),
      copy.conflicts && count(copy.conflicts.length, 'conflict'),
      ...(copy.agents ?? []),
    ]
      .filter(Boolean)
      .join(' · '),
    detail: copy.path,
    copy,
  }));
  if (items.length === 0) {
    const choice = await vscode.window.showInformationMessage(
      'This project has no copy for that.',
      'New Copy',
    );
    if (choice) {
      await vscode.commands.executeCommand('vscode-snapshots.newCopy');
    }
    return undefined;
  }
  const picked = await vscode.window.showQuickPick(items, {
    title,
    matchOnDetail: true,
  });
  return picked?.copy;
}

// ---- Making and opening one ----

/** The same rules as in the program, so that a wrong name is seen while typing. */
function problemWith(name: string, taken: Set<string>): string | undefined {
  if (name === '') {
    return undefined;
  }
  if (!/^[a-z0-9][\w.-]{0,59}$/i.test(name) || name.endsWith('.')) {
    return 'Use letters, digits, dashes, dots and underscores, and begin with a letter or digit.';
  }
  return taken.has(name.toLowerCase())
    ? `There is a copy ${name} already.`
    : undefined;
}

async function newCopy({ snapshotManager, copies }: Deps): Promise<void> {
  const list = await copies.list();
  if (list.copies.some(({ current }) => current)) {
    throw new Error(
      `this folder is a copy itself. Open the project to make another one: ${list.project}`,
    );
  }
  const taken = new Set(list.copies.map(({ name }) => name.toLowerCase()));
  let number = 1;
  while (taken.has(`agent-${number}`)) {
    number += 1;
  }
  const name = (
    await vscode.window.showInputBox({
      title: 'New Copy for an Agent',
      prompt:
        'Name the task. The copy is a folder next to your project, with your files as they are now.',
      value: `agent-${number}`,
      validateInput: (text) => problemWith(text.trim(), taken),
    })
  )?.trim();
  if (!name) {
    return;
  }
  // Edits that are only in the editor would not be in the copy.
  if (
    !(await saveUnsaved(
      (file) => isInside(list.project, file),
      'Make a copy',
      'The edits are saved first, so the copy has them too.',
    ))
  ) {
    return;
  }
  const made = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: `Making copy ${name}` },
    () => addCopy(snapshotManager, name, list.project),
  );
  copies.update();
  const copy = { name, path: made.path };
  const text = `Copy "${name}" is ready. Start an agent in it.`;
  const choices = ['Open Terminal', 'Open in New Window'];
  const choice = await (made.warnings
    ? vscode.window.showWarningMessage(
        `${text} ${made.warnings.join(' ')}`,
        ...choices,
      )
    : vscode.window.showInformationMessage(text, ...choices));
  if (choice === 'Open Terminal') {
    openTerminal(copy);
  } else if (choice) {
    await openWindow(copy);
  }
}

async function addCopy(
  snapshotManager: Deps['snapshotManager'],
  name: string,
  project: string,
): Promise<{ path: string; warnings?: string[] }> {
  const wanted = getCopyInclude();
  const include = await existing(project, wanted);
  const add = (more: object) =>
    snapshotManager.askAside<{ path: string; warnings?: string[] }>(
      'addProjectCopy',
      { name, ...withoutPackages(wanted), ...more },
    );
  if (include.length === 0) {
    return await add({});
  }
  try {
    return await add({ include });
  } catch (error) {
    if (!String(error).includes('the copy gets it anyway')) {
      throw error;
    }
    // Git has them in this project, so there is nothing to bring along.
    return await add({});
  }
}

/**
 * Installed packages come along by themselves. Whoever took them out of the
 * setting does not want that.
 */
const withoutPackages = (wanted: string[]) =>
  wanted.includes('node_modules') ? {} : { noPackages: true };

/** What there is in the project of the files and folders that are to come along. */
async function existing(project: string, names: string[]): Promise<string[]> {
  const found = await Promise.all(
    names.map((name) =>
      Promise.resolve(
        vscode.workspace.fs.stat(
          vscode.Uri.joinPath(vscode.Uri.file(project), name),
        ),
      ).then(
        () => true,
        () => false,
      ),
    ),
  );
  return names.filter((_, index) => found[index]);
}

function openTerminal({ name, path: cwd }: Pick<Copy, 'name' | 'path'>): void {
  vscode.window.createTerminal({ name: `Copy: ${name}`, cwd }).show();
}

const openWindow = ({ path: folder }: Pick<Copy, 'path'>): Promise<void> =>
  openInNewWindow(folder);

// ---- Comparing ----

function changeOf(
  { name }: Copy,
  folder: string,
  { path: file, status, before }: ComparedCopy['files'][number],
): Change {
  const now = vscode.Uri.joinPath(vscode.Uri.file(folder), file);
  // There is nothing to show of a file that is not text.
  const hasBefore = status !== 'added' && before !== null;
  return [
    now,
    hasBefore ? uriBefore(name, folder, file) : undefined,
    status === 'deleted' ? undefined : now,
  ];
}

async function compareCopy({ copies }: Deps, copy: Copy): Promise<void> {
  const { files, path: folder } = await copies.compare(copy.name);
  await showChanges(
    `Changes in copy ${copy.name}`,
    files.map((file) => changeOf(copy, folder, file)),
    `Nothing was changed in copy "${copy.name}"`,
  );
}

async function showFileChange(
  { copies }: Deps,
  copy: Copy,
  relativePath: string | undefined,
): Promise<void> {
  const { files, path: folder } = await copies.compare(copy.name);
  const file = files.find((one) => one.path === relativePath);
  if (!file) {
    showDone(`${relativePath} is as in the project now`);
    return;
  }
  const [now, before, after] = changeOf(copy, folder, file);
  if (before && after) {
    await showDiff(
      before,
      after,
      `${path.posix.basename(file.path)} (copy ${copy.name})`,
    );
  } else {
    await vscode.commands.executeCommand(
      'vscode.open',
      before ?? after ?? now,
      { preview: true },
    );
  }
}

// ---- Merging ----

const changedFiles = ({ added, modified, deleted }: Changes) => [
  ...added,
  ...modified,
  ...deleted,
];

/** Half of what an agent does is better not merged. It can still be right to. */
async function mayDisturb(
  { copies }: Deps,
  copy: Copy,
  verb: 'Merge' | 'Update',
): Promise<boolean> {
  const why = copies.whyBusy(copy);
  if (!why) {
    return true;
  }
  const consequence =
    verb === 'Merge'
      ? 'What it has not finished yet would be merged as it is. You can merge the rest later.'
      : 'Files would change while it works on them.';
  const choice = await vscode.window.showWarningMessage(
    `An agent may still be working in copy "${copy.name}". ${verb} now?`,
    { modal: true, detail: `${why} ${consequence}` },
    `${verb} Now`,
  );
  return choice !== undefined;
}

async function mergeCopy(deps: Deps, copy: Copy): Promise<void> {
  const { snapshotManager, copies } = deps;
  const { name } = copy;
  if (copy.conflicts) {
    await showConflicts(deps, copy, copy.conflicts);
    return;
  }
  if (!(await mayDisturb(deps, copy, 'Merge'))) {
    return;
  }
  const { project } = await copies.list();
  const planned = await snapshotManager.ask<Brought>('mergeProjectCopy', {
    name,
    dryRun: true,
  });
  const affected = new Set(
    [
      ...changedFiles(planned.changes),
      ...(planned.conflicts ?? []).map(({ path: file }) => file),
    ].map((file) => sameOnDrive(path.join(project, file))),
  );
  const isSaved = await saveUnsaved(
    (file) => affected.has(sameOnDrive(file)) || isInside(copy.path, file),
    `Merge copy "${name}"`,
    'The edits are saved first, so the merge can keep them.',
  );
  if (!isSaved) {
    return;
  }
  const merged = await snapshotManager.ask<Brought>('mergeProjectCopy', {
    name,
  });
  if (merged.success === false) {
    await explainRefusal(deps, copy, merged);
    return;
  }
  tellSkipped(merged);
  const total = changedFiles(merged.changes).length;
  if (total === 0) {
    showDone(`The project already has all the work of copy "${name}"`);
    return;
  }
  const both = merged.mergedByLine?.length ?? 0;
  const text = `Merged copy "${name}": ${count(total, 'file')} changed.${
    both > 0
      ? ` ${count(
          both,
          'file',
        )} had changes on both sides, so check that they work together.`
      : ''
  }`;
  // The snapshot is in the project, and this window may be at the copy.
  const id = copy.current ? undefined : merged.snapshot?.id;
  if (!id) {
    showDone(text);
    return;
  }
  void offerAfterMerge(deps, text, id, [...affected]);
}

async function offerAfterMerge(
  deps: Deps,
  text: string,
  id: string,
  files: string[],
): Promise<void> {
  const choice = await vscode.window.showInformationMessage(
    text,
    'Undo',
    'Run Tests',
  );
  if (choice === 'Run Tests') {
    await vscode.commands.executeCommand('workbench.action.tasks.test');
  } else if (choice === 'Undo') {
    await undoMerge(deps, id, files);
  }
}

async function undoMerge(
  { snapshotManager, copies }: Deps,
  id: string,
  files: string[],
): Promise<void> {
  try {
    const affected = new Set(files);
    const isSaved = await saveUnsaved(
      (file) => affected.has(sameOnDrive(file)),
      'Undo the merge',
      'The edits are saved first, so they stay.',
    );
    if (!isSaved) {
      return;
    }
    const undone = await snapshotManager.ask<Brought>('undoAgentStep', { id });
    if (undone.success === false) {
      const names = undone.conflicts?.map(({ path: file }) => file).join(', ');
      throw new Error(
        `these files were changed in the same places since then: ${names}. Nothing was changed`,
      );
    }
    showDone('Merge undone. The work is still in the copy');
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    void vscode.window.showErrorMessage(`Could not undo the merge: ${reason}`);
  }
  copies.update();
}

/** Large files, for example, are in no snapshot and so in no merge. */
function tellSkipped({ skipped = [] }: Brought): void {
  if (skipped.length > 0) {
    const [{ path: file, reason }] = skipped;
    void vscode.window.showWarningMessage(
      `Not merged: ${file} (${reason})${
        skipped.length > 1 ? `, and ${skipped.length - 1} more` : ''
      }.`,
    );
  }
}

async function explainRefusal(
  deps: Deps,
  copy: Copy,
  { error, conflicts = [] }: Brought,
): Promise<void> {
  if (
    conflicts.length === 0 ||
    conflicts.some(({ leftOutOfSnapshots }) => leftOutOfSnapshots)
  ) {
    throw new Error(error ?? 'the program gave no reason');
  }
  const names = conflicts.map(({ path: file }) => file);
  const choice = await vscode.window.showWarningMessage(
    `Copy "${copy.name}" and your project both changed ${
      names.length === 1 ? names[0] : `${names.length} files`
    } in the same places. Nothing was changed yet.`,
    {
      modal: true,
      detail: `${
        names.length > 1 ? `${names.join('\n')}\n\n` : ''
      }Solve this in the copy. It gets both versions, and your project stays as it is until you merge.`,
    },
    'Solve Conflicts',
  );
  if (choice) {
    await bringIntoCopy(deps, copy);
  }
}

async function updateCopy(deps: Deps, copy: Copy): Promise<void> {
  if (copy.conflicts) {
    await showConflicts(deps, copy, copy.conflicts);
  } else if (await mayDisturb(deps, copy, 'Update')) {
    await bringIntoCopy(deps, copy);
  }
}

async function bringIntoCopy(deps: Deps, copy: Copy): Promise<void> {
  const { snapshotManager, copies } = deps;
  const { name } = copy;
  const { project } = await copies.list();
  const isSaved = await saveUnsaved(
    (file) => isInside(project, file) || isInside(copy.path, file),
    `Update copy "${name}"`,
    'The edits are saved first, so they are part of it.',
  );
  if (!isSaved) {
    return;
  }
  const updated = await snapshotManager.ask<Brought>('updateProjectCopy', {
    name,
  });
  copies.noteOwnWrite(path.join(copy.path, 'any'));
  if (updated.success === false) {
    throw new Error(
      [
        updated.error ?? 'the program gave no reason',
        ...(updated.conflicts ?? []).map(({ path: file }) => file),
      ].join(' '),
    );
  }
  tellSkipped(updated);
  if (updated.conflicts) {
    await showConflicts(deps, copy, updated.conflicts);
    return;
  }
  const total = changedFiles(updated.changes).length;
  showDone(
    total === 0
      ? `Copy "${name}" already has everything from the project`
      : `Updated copy "${name}": ${count(total, 'file')} changed`,
  );
}

// ---- Conflicts ----

async function showConflicts(
  { panel, copies }: Deps,
  copy: Copy,
  conflicts: ConflictState[],
): Promise<void> {
  copies.update();
  await panel.revealCopy(copy.name);
  await openConflict({ ...copy, conflicts }, conflicts[0]?.path);
  showDone(
    `${count(conflicts.length, 'conflict')} to solve in copy "${copy.name}"`,
  );
}

async function openConflict(
  { path: folder, name, conflicts }: Copy,
  relativePath: string | undefined,
): Promise<void> {
  const conflict = conflicts?.find(({ path: file }) => file === relativePath);
  if (!conflict) {
    showDone('This conflict is solved already');
    return;
  }
  const uri = (file: string) =>
    vscode.Uri.joinPath(vscode.Uri.file(folder), file);
  const file = uri(conflict.path);
  if (conflict.projectVersion) {
    const other = conflict.from ? `copy ${conflict.from}` : 'project';
    await showDiff(
      uri(conflict.projectVersion),
      file,
      `${path.posix.basename(conflict.path)} (${other} ↔ copy ${name})`,
    );
    return;
  }
  if (conflict.deletedIn) {
    await vscode.commands.executeCommand('vscode.open', file);
    return;
  }
  const editor = await vscode.window.showTextDocument(file);
  const lines = editor.document.getText().split('\n');
  const line = lines.findIndex((text) => text.startsWith('<<<<<<< this copy'));
  if (line >= 0) {
    const place = new vscode.Position(line, 0);
    editor.selection = new vscode.Selection(place, place);
    editor.revealRange(
      new vscode.Range(place, place),
      vscode.TextEditorRevealType.InCenter,
    );
  }
}

async function settle(
  { snapshotManager, copies }: Deps,
  copy: Copy,
  relativePath: string | undefined,
  keep: 'copy' | 'project',
): Promise<void> {
  if (!relativePath) {
    return;
  }
  const file = path.join(copy.path, relativePath);
  const isSaved = await saveUnsaved(
    (other) => sameOnDrive(other) === sameOnDrive(file),
    `Solve the conflict in ${relativePath}`,
    'The edits are saved first. What you solved by hand stays.',
  );
  if (!isSaved) {
    return;
  }
  const { conflictsLeft } = await snapshotManager.ask<Settled>(
    'settleProjectCopy',
    { name: copy.name, filePath: relativePath, keep },
  );
  copies.noteOwnWrite(file);
  copies.update();
  if (conflictsLeft > 0) {
    showDone(`Solved. ${count(conflictsLeft, 'conflict')} left`);
    return;
  }
  void vscode.window
    .showInformationMessage(
      `All conflicts in copy "${copy.name}" are solved.`,
      'Merge',
    )
    ?.then((choice) => {
      if (choice) {
        void vscode.commands.executeCommand('vscode-snapshots.mergeCopy', {
          copyName: copy.name,
        });
      }
    });
}

// ---- Removing, and keeping some ready ----

async function removeCopy(
  deps: Deps,
  { name, path: folder }: Copy,
): Promise<void> {
  const remove = (force: boolean) =>
    deps.snapshotManager.askAside<Removal>('removeProjectCopy', {
      name,
      force,
    });
  const isSaved = await saveUnsaved(
    (file) => isInside(folder, file),
    `Remove copy "${name}"`,
    'The edits are saved first, so it is seen that they are not in your project.',
  );
  if (!isSaved) {
    return;
  }
  let removal: Removal;
  try {
    removal = await remove(false);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    if (!reason.includes('--force')) {
      throw error;
    }
    const choice = await vscode.window.showWarningMessage(
      `Remove copy "${name}" anyway? You can undo that for 30 days.`,
      // The rest is about the command line.
      {
        modal: true,
        detail: reason.replace(/\. (Merge it first|Use --force)[^]*$/, '.'),
      },
      'Remove',
    );
    if (!choice) {
      return;
    }
    removal = await remove(true);
  }
  const { kept } = removal;
  offerUndo(`Copy "${name}" removed`, kept, async () => {
    const restored = await bringBack(deps, kept?.id);
    deps.copies.update();
    return restored;
  });
}

const bringBack = ({ snapshotManager }: Deps, id?: string) =>
  snapshotManager.askAside<Restored>('restoreProjectCopy', { name: id });

async function restoreCopy(deps: Deps): Promise<void> {
  const { removed } = await deps.copies.list();
  const picked = await pickRemoved(
    removed,
    'Restore Removed Copy',
    ({ name }) => name,
    'No removed copy of this project is kept.',
  );
  if (picked) {
    await restoreAndTell(() => bringBack(deps, picked.id));
  }
}

async function prepareCopies({ snapshotManager, copies }: Deps): Promise<void> {
  const { spares, project } = await copies.list();
  const picked = await vscode.window.showQuickPick(
    [0, 1, 2, 3, 5].map((amount) => ({
      label: amount === 0 ? 'None' : String(amount),
      description: amount === spares.wanted ? 'now' : '',
      amount,
    })),
    {
      title: 'Keep Copies Ready',
      placeHolder:
        'New copies then take almost no time. Each needs as much room as your files.',
    },
  );
  if (!picked) {
    return;
  }
  const { amount } = picked;
  const include = spares.included.length
    ? spares.included
    : await existing(project, getCopyInclude());
  await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: 'Preparing copies' },
    () =>
      snapshotManager.askAside('prepareProjectCopies', {
        count: amount,
        include,
        ...withoutPackages(getCopyInclude()),
      }),
  );
  showDone(
    amount === 0 ? 'No copies are kept ready' : `Copies kept ready: ${amount}`,
  );
}
