import * as vscode from 'vscode';
import type { Snapshot } from '../snapshotManager';
import { count, nameOf } from '../ui/describeSnapshot';
import { showDone } from '../ui/messages';
import {
  register,
  snapshotFor,
  type CommandDependencies,
  type SnapshotArgument,
} from './context';

interface Edit {
  title: string;
  prompt: string;
  value(snapshot: Snapshot): string;
  update(text: string): Partial<Snapshot>;
}

const EDITS: Record<string, Edit> = {
  renameSnapshot: {
    title: 'Rename Snapshot',
    prompt: 'What changed in it?',
    value: ({ description }) => description ?? '',
    update: (description) => ({ description }),
  },
  editSnapshotTags: {
    title: 'Edit Tags',
    prompt: 'Tags, with commas between them',
    value: ({ tags }) => tags?.join(', ') ?? '',
    update: (text) => ({
      tags: text
        .split(',')
        .map((tag) => tag.trim().replace(/^#/, ''))
        .filter(Boolean),
    }),
  },
  editSnapshotNotes: {
    title: 'Edit Notes',
    prompt: 'Anything you want to remember about it',
    value: ({ notes }) => notes ?? '',
    update: (notes) => ({ notes }),
  },
  editTaskReference: {
    title: 'Edit Task',
    prompt: 'The issue or task it belongs to, such as #42 or SHOP-42',
    value: ({ taskReference }) => taskReference ?? '',
    update: (taskReference) => ({ taskReference }),
  },
};

export function registerEditCommands(deps: CommandDependencies): void {
  const { snapshotManager } = deps;

  for (const [name, { title, prompt, value, update }] of Object.entries(
    EDITS,
  )) {
    register(deps, {
      [name]: [
        'Could not change the snapshot',
        async (argument?: SnapshotArgument) => {
          const snapshot = await snapshotFor(deps, argument, title);
          const text =
            snapshot &&
            (await vscode.window.showInputBox({
              title: `${title}: ${nameOf(snapshot)}`,
              prompt,
              value: value(snapshot),
            }));
          if (snapshot && text !== undefined) {
            await snapshotManager.updateSnapshotContext(
              snapshot.id,
              update(text.trim()),
            );
          }
        },
      ],
    });
  }

  const setFavorite =
    (isFavorite: boolean) => async (argument?: SnapshotArgument) => {
      const snapshot = await snapshotFor(
        deps,
        argument,
        isFavorite ? 'Add to Favorites' : 'Remove from Favorites',
      );
      if (snapshot) {
        await snapshotManager.updateSnapshotContext(snapshot.id, {
          isFavorite,
        });
      }
    };
  register(deps, {
    addFavorite: ['Could not change the snapshot', setFavorite(true)],
    removeFavorite: ['Could not change the snapshot', setFavorite(false)],
    deleteSnapshot: [
      'Could not delete the snapshot',
      (argument?: SnapshotArgument, selected?: SnapshotArgument[]) =>
        deleteSnapshots(deps, argument, selected),
    ],
  });
}

/** The Delete key gives no row, so then it is about the selected ones. */
async function deleteSnapshots(
  deps: CommandDependencies,
  argument?: SnapshotArgument,
  selected?: SnapshotArgument[],
): Promise<void> {
  const { snapshotManager, view } = deps;
  const rows = selected?.length ? selected : argument ? [argument] : undefined;
  let snapshots = rows
    ? rows.flatMap(({ snapshot, ...row }) =>
        // The rows of files have a snapshot too, but were not meant.
        snapshot && !('relativePath' in row) ? [snapshot] : [],
      )
    : view.selected;
  if (snapshots.length === 0) {
    const picked = await snapshotFor(deps, undefined, 'Delete Snapshot');
    snapshots = picked ? [picked] : [];
  }
  if (snapshots.length === 0) {
    return;
  }
  const isOne = snapshots.length === 1;
  const favorites = snapshots.filter(({ isFavorite }) => isFavorite).length;
  const choice = await vscode.window.showWarningMessage(
    isOne
      ? `Delete "${nameOf(snapshots[0])}"?`
      : `Delete ${snapshots.length} snapshots?`,
    {
      modal: true,
      detail: `${
        favorites > 0
          ? `${
              isOne
                ? 'It is a favorite'
                : `${count(favorites, 'favorite')} among them`
            }. `
          : ''
      }Your files do not change. This cannot be undone.`,
    },
    'Delete',
  );
  if (choice !== 'Delete') {
    return;
  }
  for (const { id } of snapshots) {
    await snapshotManager.deleteSnapshot(id, { skipConfirm: true });
  }
  showDone(`Deleted ${count(snapshots.length, 'snapshot')}`);
}
