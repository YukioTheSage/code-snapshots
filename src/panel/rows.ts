import { count, icon, iconButton, make } from './dom';
import type {
  ChangeKind,
  DetailsState,
  FileState,
  GroupState,
  SnapshotState,
} from './messages';

const KINDS: ChangeKind[] = ['added', 'modified', 'deleted'];
const LETTERS = { added: 'A', modified: 'M', deleted: 'D', unchanged: '' };

/** How many files each of the blocks of a change bar stands for, at least. */
const BLOCK_STEPS = [1, 2, 5, 15, 50];

/**
 * The kind of each block that is filled in, at most five. More files fill more
 * blocks, and every kind that is there gets at least one.
 */
export function changeBlocks(changes: Record<ChangeKind, number>) {
  const total = KINDS.reduce((sum, kind) => sum + changes[kind], 0);
  const present = KINDS.filter((kind) => changes[kind] > 0);
  const filled = Math.max(
    BLOCK_STEPS.filter((step) => total >= step).length,
    present.length,
  );
  const blocks = present.map((kind) => ({ kind, amount: 1 }));
  for (let left = filled - present.length; left > 0; left -= 1) {
    // The next one goes to the kind with the most files for each of its blocks.
    blocks.reduce((best, block) =>
      changes[block.kind] / block.amount > changes[best.kind] / best.amount
        ? block
        : best,
    ).amount += 1;
  }
  return blocks.flatMap(({ kind, amount }) =>
    Array<ChangeKind>(amount).fill(kind),
  );
}

export function changesInWords(changes: Record<ChangeKind, number>): string {
  return KINDS.filter((kind) => changes[kind] > 0)
    .map((kind) => `${changes[kind].toLocaleString()} ${kind}`)
    .join(', ');
}

function changeBar(changes: Record<ChangeKind, number>): HTMLElement {
  const blocks = changeBlocks(changes);
  return make(
    'span',
    { class: 'bar', 'aria-hidden': 'true' },
    ...BLOCK_STEPS.map((_, index) =>
      make('i', { class: blocks[index] ?? 'none' }),
    ),
  );
}

export function groupRow(
  { name, snapshots }: GroupState,
  isOpen: boolean,
): HTMLElement {
  return make(
    'div',
    {
      class: 'group',
      role: 'treeitem',
      'aria-level': 1,
      'aria-expanded': String(isOpen),
      'aria-label': `${name}, ${count(snapshots.length, 'snapshot')}`,
      tabindex: -1,
      'data-key': `group:${name}`,
    },
    icon(isOpen ? 'chevron-down' : 'chevron-right'),
    make('span', { class: 'group-name' }, name),
    make('span', { class: 'group-count' }, snapshots.length.toLocaleString()),
  );
}

export function snapshotRow(
  snapshot: SnapshotState,
  isOpen: boolean,
): HTMLElement {
  const { id, name, changes, tags } = snapshot;
  const { isCurrent, isFavorite, isAutomatic, isSelective, damaged } = snapshot;
  const files = KINDS.reduce((sum, kind) => sum + changes[kind], 0);
  const label = [
    name,
    snapshot.fullTime,
    isCurrent && 'your files are here',
    isFavorite && 'favorite',
    isAutomatic && 'automatic',
    isSelective && 'some files only',
    damaged > 0 && count(damaged, 'damaged file'),
    changesInWords(changes),
    tags.length > 0 && `tags ${tags.join(', ')}`,
  ]
    .filter(Boolean)
    .join(', ');
  const facts = [
    isCurrent && make('span', { class: 'pill current-pill' }, 'Current'),
    damaged > 0 &&
      make(
        'span',
        { class: 'pill damaged-pill' },
        icon('warning'),
        `${damaged} damaged`,
      ),
    files > 0 &&
      make(
        'span',
        { class: 'size', title: changesInWords(changes) },
        count(files, 'file'),
        changeBar(changes),
      ),
    isSelective && make('span', { class: 'quiet' }, 'some files'),
    ...tags.map((tag) => make('span', { class: 'pill tag' }, tag)),
  ];
  return make(
    'div',
    {
      class: [
        'snapshot',
        isCurrent && 'current',
        isAutomatic && 'automatic',
        // Automatic ones are many, so each takes one line.
        (isAutomatic && !isCurrent && damaged === 0) || !facts.some(Boolean)
          ? 'short'
          : '',
        isOpen && 'open',
      ]
        .filter(Boolean)
        .join(' '),
      role: 'treeitem',
      'aria-level': 2,
      'aria-expanded': String(isOpen),
      'aria-selected': 'false',
      'aria-label': label,
      tabindex: -1,
      'data-key': id,
      'data-id': id,
      'data-vscode-context': JSON.stringify({
        webviewSection: 'snapshot',
        snapshotId: id,
        isFavorite,
      }),
    },
    make(
      'span',
      { class: 'rail' },
      isFavorite
        ? icon('star-full', 'node favorite')
        : isAutomatic
        ? icon('clock', 'node')
        : make('span', { class: 'node dot' }),
    ),
    make(
      'span',
      { class: 'text' },
      make(
        'span',
        { class: 'first-line' },
        make('span', { class: 'name', title: name }, name),
        make(
          'span',
          { class: 'time', title: snapshot.fullTime },
          snapshot.time,
        ),
      ),
      facts.some(Boolean) && make('span', { class: 'second-line' }, ...facts),
    ),
    make(
      'span',
      { class: 'actions' },
      iconButton('git-compare', 'Compare with Current Files', 'compare', {
        tabindex: '-1',
      }),
      iconButton('discard', 'Restore...', 'restore', { tabindex: '-1' }),
      iconButton('ellipsis', 'More Actions...', 'more', { tabindex: '-1' }),
    ),
  );
}

export function detailsRow(
  snapshotId: string,
  details: DetailsState | { error: string } | undefined,
): HTMLElement {
  const box = make('div', {
    class: 'details',
    role: 'group',
    'data-key': `details:${snapshotId}`,
    'data-id': snapshotId,
  });
  if (!details) {
    box.append(make('div', { class: 'message' }, 'Reading the files...'));
    return box;
  }
  if ('error' in details) {
    box.append(
      make(
        'div',
        { class: 'message' },
        icon('warning'),
        `Could not read the files: ${details.error}`,
      ),
    );
    return box;
  }
  const { files, total, facts } = details;
  const changed = files.filter(({ status }) => status !== 'unchanged').length;
  box.append(
    ...facts.map(({ icon: name, text }) =>
      make('div', { class: 'fact' }, icon(name), make('span', {}, text)),
    ),
    ...files.map((file) => fileRow(file, snapshotId)),
  );
  if (files.length === 0) {
    box.append(make('div', { class: 'message' }, 'No files changed'));
  }
  if (total > files.length) {
    box.append(
      make(
        'div',
        { class: 'message' },
        `And ${(total - files.length).toLocaleString()} more files`,
      ),
    );
  }
  if (changed > 1) {
    box.append(
      make(
        'button',
        {
          type: 'button',
          class: 'link',
          'data-action': 'showChanges',
          tabindex: '-1',
        },
        icon('diff-multiple'),
        'Open all changes',
      ),
    );
  }
  return box;
}

/**
 * A file of a snapshot, or without `snapshotId` one that is in none yet: that
 * one has no menu, because there is nothing to restore.
 */
export function fileRow(file: FileState, snapshotId?: string): HTMLElement {
  const { path, status, linesAdded = 0, linesRemoved = 0 } = file;
  const slash = path.lastIndexOf('/');
  const name = path.slice(slash + 1);
  const folder = path.slice(0, Math.max(slash, 0));
  const lines = [
    linesAdded > 0 && `+${linesAdded}`,
    linesRemoved > 0 && `-${linesRemoved}`,
  ];
  const hasMenu = snapshotId !== undefined;
  return make(
    'div',
    {
      class: `file ${status}`,
      role: hasMenu ? 'treeitem' : 'button',
      'aria-level': hasMenu ? 3 : undefined,
      'aria-label': [
        name,
        status,
        folder && `in ${folder}`,
        linesAdded > 0 && `${count(linesAdded, 'line')} added`,
        linesRemoved > 0 && `${count(linesRemoved, 'line')} removed`,
      ]
        .filter(Boolean)
        .join(', '),
      title: path,
      tabindex: hasMenu ? -1 : 0,
      'data-key': hasMenu ? `${snapshotId}:${path}` : undefined,
      'data-path': path,
      'data-action': hasMenu ? 'openFile' : 'openPending',
      'data-vscode-context': hasMenu
        ? JSON.stringify({
            webviewSection: status === 'deleted' ? 'deletedFile' : 'file',
            snapshotId,
            relativePath: path,
          })
        : undefined,
    },
    make('span', { class: 'letter' }, LETTERS[status]),
    make('span', { class: 'name' }, name),
    make('span', { class: 'folder' }, folder),
    make(
      'span',
      { class: 'lines' },
      lines[0] && make('span', { class: 'plus' }, lines[0]),
      lines[1] && make('span', { class: 'minus' }, lines[1]),
    ),
    hasMenu &&
      status !== 'deleted' &&
      make(
        'span',
        { class: 'actions' },
        iconButton('git-compare', 'Compare with Current File', 'compareFile', {
          tabindex: '-1',
        }),
        iconButton('discard', 'Restore File...', 'restoreFile', {
          tabindex: '-1',
        }),
      ),
  );
}
