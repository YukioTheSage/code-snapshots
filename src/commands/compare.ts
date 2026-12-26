import * as path from 'path';
import * as vscode from 'vscode';
import { log } from '../logger';
import { SnapshotContentProvider } from '../snapshotContentProvider';
import type { Snapshot } from '../snapshotManager';
import { nameOf } from '../ui/describeSnapshot';
import { showDone } from '../ui/messages';
import {
  register,
  snapshotFileFor,
  snapshotFor,
  type CommandDependencies,
  type SnapshotArgument,
  type SnapshotFileArgument,
} from './context';

/** More files than this make the editor with all changes slow. */
const FILES_SHOWN = 200;

type Side = vscode.Uri | undefined;
/** A file with both of its sides. One that is missing was added or deleted. */
export type Change = [file: vscode.Uri, before: Side, after: Side];

export function registerCompareCommands(deps: CommandDependencies): void {
  register(deps, {
    compareWithCurrent: [
      'Could not compare the snapshot',
      async (argument?: SnapshotArgument) => {
        const snapshot = await snapshotFor(
          deps,
          argument,
          'Compare Current Files With',
        );
        if (snapshot) {
          await compareWithCurrent(deps, snapshot);
        }
      },
    ],
    showSnapshotChanges: [
      'Could not show the changes',
      async (argument?: SnapshotArgument) => {
        const snapshot = await snapshotFor(deps, argument, 'Show Changes In');
        if (snapshot) {
          await showSnapshotChanges(deps, snapshot);
        }
      },
    ],
    showFileChange: [
      'Could not show the change',
      (argument: SnapshotFileArgument) => showFileChange(deps, argument),
    ],
    compareFileWithWorkspace: [
      'Could not compare the file',
      (argument?: SnapshotFileArgument | vscode.Uri) =>
        compareFileWithCurrent(deps, argument),
    ],
    compareFileWithSnapshot: [
      'Could not compare the file',
      (argument?: SnapshotFileArgument | vscode.Uri) =>
        compareFileWithCurrent(deps, argument),
    ],
  });
}

function currentFile(
  { snapshotManager }: CommandDependencies,
  file: string,
): vscode.Uri {
  const root = snapshotManager.getWorkspaceRoot();
  if (!root) {
    throw new Error('no folder is open');
  }
  return vscode.Uri.joinPath(vscode.Uri.file(root), file);
}

/** What the files of today have that the snapshot does not. */
export async function compareWithCurrent(
  deps: CommandDependencies,
  snapshot: Snapshot,
): Promise<void> {
  const { snapshotManager } = deps;
  const changes = await snapshotManager.calculateRestoreChanges(
    snapshot,
    snapshotManager.getWorkspaceRoot() ?? '',
  );
  // A restore would add what is gone today, and delete what is new.
  await showChanges(
    `${nameOf(snapshot)} ↔ Current Files`,
    changes.map(({ relativePath, status }) => {
      const now = currentFile(deps, relativePath);
      return [
        now,
        status === 'D'
          ? undefined
          : SnapshotContentProvider.getUri(snapshot.id, relativePath),
        status === 'A' ? undefined : now,
      ];
    }),
    `Your files are as in "${nameOf(snapshot)}"`,
  );
}

async function showSnapshotChanges(
  deps: CommandDependencies,
  snapshot: Snapshot,
): Promise<void> {
  const { snapshotManager } = deps;
  const before = snapshotManager.getSnapshotBefore(snapshot.id);
  const files = await snapshotManager.getSnapshotFiles(snapshot.id);
  await showChanges(
    `Changes in ${nameOf(snapshot)}`,
    Object.entries(files)
      .filter(([, { status }]) => status !== 'unchanged')
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([file, { status }]) => [
        currentFile(deps, file),
        status === 'added' || !before
          ? undefined
          : SnapshotContentProvider.getUri(before.id, file),
        status === 'deleted'
          ? undefined
          : SnapshotContentProvider.getUri(snapshot.id, file),
      ]),
    'No files changed in this snapshot',
  );
}

export async function showChanges(
  title: string,
  changes: Change[],
  none: string,
): Promise<void> {
  if (changes.length === 0) {
    showDone(none);
    return;
  }
  const shown = changes.slice(0, FILES_SHOWN);
  try {
    await vscode.commands.executeCommand(
      'vscode.changes',
      shown.length < changes.length
        ? `${title} (${shown.length} of ${changes.length} files)`
        : title,
      shown,
    );
  } catch (error) {
    // Older versions of VS Code can only show one file at a time.
    log(`Could not show all changes at once: ${error}`);
    const chosen = await vscode.window.showQuickPick(
      changes.map((change) => ({
        label: vscode.workspace.asRelativePath(change[0]),
        change,
      })),
      { title, placeHolder: 'Choose a file' },
    );
    if (chosen) {
      const [, before, after] = chosen.change;
      if (before && after) {
        await showDiff(before, after, title);
      } else {
        await vscode.window.showTextDocument((before ?? after) as vscode.Uri);
      }
    }
  }
}

export async function showDiff(
  before: vscode.Uri,
  after: vscode.Uri,
  title: string,
): Promise<void> {
  await vscode.commands.executeCommand('vscode.diff', before, after, title, {
    preview: true,
  });
}

/** What a snapshot did to a file. */
async function showFileChange(
  deps: CommandDependencies,
  argument: SnapshotFileArgument,
): Promise<void> {
  const chosen = await snapshotFileFor(deps, argument, 'Show Change In');
  if (!chosen) {
    return;
  }
  const { snapshot, file } = chosen;
  const { snapshotManager } = deps;
  const { status } =
    (await snapshotManager.getSnapshotFiles(snapshot.id))[file] ?? {};
  const uri = SnapshotContentProvider.getUri(snapshot.id, file);
  const before = snapshotManager.getSnapshotBefore(snapshot.id);
  if (status === 'unchanged' || (!before && status !== 'deleted')) {
    await vscode.window.showTextDocument(uri, { preview: true });
    return;
  }
  // A side that the snapshot does not have is empty.
  await showDiff(
    SnapshotContentProvider.getUri(before?.id ?? snapshot.id, file),
    uri,
    `${path.posix.basename(file)} (${nameOf(snapshot)})`,
  );
}

async function compareFileWithCurrent(
  deps: CommandDependencies,
  argument?: SnapshotFileArgument | vscode.Uri,
): Promise<void> {
  const chosen = await snapshotFileFor(deps, argument, 'Compare File With');
  if (!chosen) {
    return;
  }
  const { snapshot, file } = chosen;
  const saved = SnapshotContentProvider.getUri(snapshot.id, file);
  const now = currentFile(deps, file);
  const name = path.posix.basename(file);
  const exists = await vscode.workspace.fs.stat(now).then(
    () => true,
    () => false,
  );
  if (exists) {
    await showDiff(saved, now, `${name} (${nameOf(snapshot)} ↔ Current)`);
  } else {
    await vscode.window.showTextDocument(saved, { preview: true });
    showDone(`${name} is not in the project anymore. This is the saved one.`);
  }
}
