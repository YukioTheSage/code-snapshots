import '@vscode/codicons/dist/codicon.css';
import './main.css';
import { copiesSection, type CopyDetails } from './copies';
import { count, icon, iconButton, make } from './dom';
import type {
  CopiesState,
  DetailsState,
  FromPage,
  ListState,
  PageCommand,
  PendingState,
  ToPage,
} from './messages';
import { detailsRow, fileRow, groupRow, snapshotRow } from './rows';

interface Kept {
  draft: string;
  isFavorite: boolean;
  showsPending: boolean;
  /** Groups that were opened or closed by hand. */
  groups: Record<string, boolean>;
  open: string[];
  hidesCopies: boolean;
  openCopies: string[];
  scroll: number;
}

declare function acquireVsCodeApi(): {
  postMessage(message: FromPage): void;
  getState(): Kept | undefined;
  setState(state: Kept): void;
};

/** The first groups are open, up to about this many snapshots. */
const OPEN_AT_FIRST = 40;
const FILTER_DELAY_MS = 120;
const SAVED_SHOWN_MS = 1600;

const vscode = acquireVsCodeApi();
const kept: Kept = {
  draft: '',
  isFavorite: false,
  showsPending: false,
  groups: {},
  open: [],
  hidesCopies: false,
  openCopies: [],
  scroll: 0,
  ...vscode.getState(),
};
const keep = () => vscode.setState(kept);

let list: ListState | undefined;
let pending: PendingState | undefined;
let copies: CopiesState | undefined;
let isSaving = false;
/** The row the keyboard is at. */
let activeKey: string | undefined;
/** Where a selection with Shift starts. */
let anchorId: string | undefined;
let selected = new Set<string>();
const open = new Set(kept.open);
const details = new Map<string, DetailsState | { error: string }>();
const openCopies = new Set(kept.openCopies);
const copyFiles = new Map<string, CopyDetails>();
/** Rows are made again only when what they show changed. */
let rows = new Map<string, { looks: string; element: HTMLElement }>();

const run = (
  command: PageCommand,
  snapshotId?: string,
  relativePath?: string,
) => vscode.postMessage({ type: 'run', command, snapshotId, relativePath });

const runForCopy = (
  command: PageCommand,
  target: HTMLElement,
  relativePath?: string,
) =>
  vscode.postMessage({
    type: 'run',
    command,
    copyName: target.closest<HTMLElement>('[data-copy]')?.dataset.copy,
    relativePath,
  });

// ---- The parts of the page ----

const draft = make('input', {
  id: 'draft',
  type: 'text',
  placeholder: 'What changed? #tag',
  'aria-label': 'What changed? Words with # become tags.',
  spellcheck: 'true',
});
draft.value = kept.draft;
const favorite = iconButton('star-empty', 'Mark as Favorite', 'draftFavorite');
const save = make('button', { type: 'submit', class: 'primary' });
const pendingBox = make('div', { class: 'pending' });
const composer = make(
  'form',
  { class: 'composer' },
  make('div', { class: 'field' }, draft, favorite),
  save,
  pendingBox,
);

const copiesBox = make('section', {
  class: 'copies',
  'aria-label': 'Copies for agents',
});

const filterText = make('input', {
  id: 'filter',
  type: 'text',
  placeholder: 'Filter by name or #tag',
  'aria-label': 'Filter snapshots by name, tag or note',
  spellcheck: 'false',
});
const onlyFavorites = iconButton(
  'star-empty',
  'Only Favorites',
  'onlyFavorites',
);
const hideAutomatic = iconButton(
  'clock',
  'Hide Automatic Snapshots',
  'hideAutomatic',
);
const filterMore = make('div', { class: 'filter-more' });
const filterBar = make(
  'div',
  { class: 'filter' },
  make(
    'div',
    { class: 'field' },
    icon('filter'),
    filterText,
    onlyFavorites,
    hideAutomatic,
    iconButton('settings', 'Filter by File, Day or Tag...', 'filterMore'),
  ),
  filterMore,
);

const tree = make('div', {
  class: 'tree',
  role: 'tree',
  'aria-label': 'Snapshots',
  'aria-multiselectable': 'true',
});
const welcome = make('div', { class: 'welcome' });
const scroller = make('main', { class: 'scroller' }, tree, welcome);
/** Read aloud by screen readers. */
const spoken = make('div', { class: 'spoken', role: 'status' });

document.body.append(composer, copiesBox, filterBar, scroller, spoken);
// ---- Showing the state ----

function showComposer(): void {
  const { status } = list ?? { status: 'loading' };
  composer.hidden = status !== 'ready' && status !== 'empty';
  favorite.setAttribute('aria-pressed', String(kept.isFavorite));
  favorite.title = kept.isFavorite ? 'Not a Favorite' : 'Mark as Favorite';
  favorite.replaceChildren(icon(kept.isFavorite ? 'star-full' : 'star-empty'));
  const nothing = !!pending?.since && pending.total === 0;
  save.classList.toggle('secondary', nothing && !isSaving);
  if (!save.classList.contains('saved')) {
    save.disabled = isSaving;
    save.replaceChildren(
      icon(isSaving ? 'loading' : 'save', isSaving ? 'spin' : ''),
      isSaving ? 'Saving...' : 'Save Snapshot',
    );
  }
  showPending();
}

function showPending(): void {
  if (!pending) {
    pendingBox.replaceChildren();
    return;
  }
  const { since, files, total, unsaved } = pending;
  const isOpen = kept.showsPending && total > 0;
  const parts: HTMLElement[] = [];
  if (since && total > 0) {
    parts.push(
      make(
        'div',
        { class: 'pending-head' },
        make(
          'button',
          {
            type: 'button',
            class: 'pending-toggle',
            'data-action': 'togglePending',
            'aria-expanded': String(isOpen),
            title: `Changed since "${since.name}"`,
          },
          icon(isOpen ? 'chevron-down' : 'chevron-right'),
          make('b', {}, count(total, 'file')),
          make('span', {}, ` changed since ${since.name}`),
        ),
        iconButton('diff-multiple', 'Open All Changes', 'comparePending'),
      ),
    );
    if (isOpen) {
      parts.push(
        make(
          'div',
          { class: 'pending-files' },
          ...files.map((file) => fileRow(file)),
          total > files.length &&
            make(
              'div',
              { class: 'message' },
              `And ${(total - files.length).toLocaleString()} more files`,
            ),
        ),
      );
    }
  } else if (since) {
    parts.push(
      make(
        'div',
        { class: 'quiet pending-none', title: `Same as "${since.name}"` },
        icon('check'),
        'Everything is in a snapshot',
      ),
    );
  }
  if (unsaved > 0) {
    parts.push(
      make(
        'div',
        { class: 'quiet unsaved' },
        icon('circle-filled'),
        make('span', {}, `${count(unsaved, 'open file')} not saved`),
        make(
          'button',
          {
            type: 'button',
            class: 'link',
            'data-action': 'saveOpenFiles',
          },
          'Save',
        ),
      ),
    );
  }
  const scroll = pendingBox.querySelector('.pending-files')?.scrollTop ?? 0;
  pendingBox.replaceChildren(...parts);
  const fileList = pendingBox.querySelector('.pending-files');
  if (fileList) {
    fileList.scrollTop = scroll;
  }
}

function showCopies(): void {
  const { status } = list ?? { status: 'loading' };
  copiesBox.hidden = !copies || (status !== 'ready' && status !== 'empty');
  if (!copies) {
    return;
  }
  // The rows are made again, but the one that is in use stays so.
  const focused = copiesBox.contains(document.activeElement)
    ? placeOf(document.activeElement as HTMLElement)
    : undefined;
  const scroll = copiesBox.scrollTop;
  copiesBox.replaceChildren(
    ...copiesSection(copies, !kept.hidesCopies, openCopies, copyFiles),
  );
  copiesBox.scrollTop = scroll;
  if (focused) {
    [...copiesBox.querySelectorAll<HTMLElement>('[tabindex], button')]
      .find((element) => placeOf(element) === focused)
      ?.focus({ preventScroll: true });
  }
}

/** What tells an element from the others, also after it was made again. */
function placeOf(element: HTMLElement): string {
  const of = (name: string) =>
    element.closest<HTMLElement>(`[data-${name}]`)?.dataset[name];
  return JSON.stringify([of('copy'), of('path'), element.dataset.action]);
}

function setCopyOpen(name: string, isOpen: boolean): void {
  if (isOpen) {
    openCopies.add(name);
    vscode.postMessage({ type: 'copyDetails', name });
  } else {
    openCopies.delete(name);
    copyFiles.delete(name);
  }
  kept.openCopies = [...openCopies];
  keep();
  showCopies();
}

function showFilter({ status, filter }: ListState): void {
  filterBar.hidden = status !== 'ready';
  if (document.activeElement !== filterText) {
    filterText.value = filter.text;
  }
  onlyFavorites.setAttribute('aria-pressed', String(filter.favorites));
  hideAutomatic.setAttribute('aria-pressed', String(filter.hideAutomatic));
  const isFiltered = isFilterSet(filter);
  const shown = list?.groups.reduce(
    (n, { snapshots }) => n + snapshots.length,
    0,
  );
  filterMore.replaceChildren(
    ...(isFiltered
      ? [
          make(
            'span',
            { class: 'quiet' },
            `${(
              shown ?? 0
            ).toLocaleString()} of ${list?.total.toLocaleString()}`,
          ),
          ...filter.more.map((text) => make('span', { class: 'pill' }, text)),
          make(
            'button',
            { type: 'button', class: 'link', 'data-action': 'clearFilter' },
            'Clear',
          ),
        ]
      : []),
  );
}

function isFilterSet(filter: ListState['filter']): boolean {
  return (
    filter.text.trim() !== '' ||
    filter.favorites ||
    filter.hideAutomatic ||
    filter.more.length > 0
  );
}

function showWelcome({ status, reason, groups }: ListState): void {
  const button = (label: string, action: string) =>
    make(
      'button',
      { type: 'button', class: 'primary', 'data-action': action },
      label,
    );
  const link = (label: string, action: string) =>
    make(
      'button',
      { type: 'button', class: 'link', 'data-action': action },
      label,
    );
  const text = (words: string) => make('p', {}, words);
  const parts: Record<string, HTMLElement[]> = {
    noFolder: [
      text('Open a folder to take snapshots of it.'),
      button('Open Folder', 'openFolder'),
    ],
    empty: [
      icon('history', 'big'),
      make('h2', {}, 'Your first snapshot'),
      text(
        'A snapshot saves all files of your project as they are now. Compare with them or go back at any time.',
      ),
      link('Take them automatically', 'automatic'),
      link('See how it works', 'gettingStarted'),
    ],
    failed: [
      icon('warning', 'big'),
      text(`The snapshots could not be read: ${reason}`),
      button('Show Logs', 'showLogs'),
    ],
    ready:
      groups.length === 0
        ? [
            text(
              reason
                ? `The filter did not work: ${reason}`
                : 'No snapshots match the filter.',
            ),
            button('Clear Filter', 'clearFilter'),
          ]
        : [],
    loading: [],
  };
  welcome.replaceChildren(...parts[status]);
  welcome.hidden = parts[status].length === 0;
}

function isGroupOpen(name: string, startsAt: number): boolean {
  return kept.groups[name] ?? startsAt < OPEN_AT_FIRST;
}

function showTree(): void {
  const next: typeof rows = new Map();
  const add = (key: string, looks: unknown[], build: () => HTMLElement) => {
    const text = JSON.stringify(looks);
    const before = rows.get(key);
    next.set(
      key,
      before?.looks === text ? before : { looks: text, element: build() },
    );
  };
  let startsAt = 0;
  for (const group of list?.groups ?? []) {
    const { name, snapshots } = group;
    const isOpen = isGroupOpen(name, startsAt);
    startsAt += snapshots.length;
    add(`group:${name}`, [snapshots.length, isOpen], () =>
      groupRow(group, isOpen),
    );
    for (const snapshot of isOpen ? snapshots : []) {
      const { id } = snapshot;
      const isShown = open.has(id);
      add(id, [snapshot, isShown], () => snapshotRow(snapshot, isShown));
      if (isShown) {
        const known = details.get(id);
        add(`details:${id}`, [known], () => detailsRow(id, known));
      }
    }
  }
  const hadFocus = tree.contains(document.activeElement);
  rows = next;
  tree.replaceChildren(...[...rows.values()].map(({ element }) => element));
  showSelection();
  const active =
    rowOf(activeKey) ?? tree.querySelector<HTMLElement>('[data-key]');
  if (active) {
    active.tabIndex = 0;
    activeKey = active.dataset.key;
    if (hadFocus) {
      active.focus({ preventScroll: true });
    }
  }
}

/** Leaves the rows in place, because a menu can be opening on one. */
function showSelection(): void {
  tree
    .querySelectorAll<HTMLElement>('.snapshot')
    .forEach((row) =>
      row.setAttribute(
        'aria-selected',
        String(selected.has(row.dataset.id as string)),
      ),
    );
  tree.dataset.vscodeContext = JSON.stringify({
    severalSelected: selected.size > 1,
    // Cut, copy and paste are for the fields above.
    preventDefaultContextMenuItems: true,
  });
}

function rowOf(key: string | undefined): HTMLElement | undefined {
  return key === undefined
    ? undefined
    : allRows().find(({ dataset }) => dataset.key === key);
}

/** Everything the arrow keys go through, from top to bottom. */
function allRows(): HTMLElement[] {
  return [...tree.querySelectorAll<HTMLElement>('[role="treeitem"]')];
}

// ---- What people do ----

function goTo(row: HTMLElement | undefined): void {
  if (row) {
    const before = rowOf(activeKey);
    if (before) {
      before.tabIndex = -1;
    }
    row.tabIndex = 0;
    activeKey = row.dataset.key;
    row.focus({ preventScroll: true });
    if (row.classList.contains('group')) {
      // It sticks to the top, so it is always in view, but its rows are not.
      const next = row.nextElementSibling as HTMLElement | null;
      if (next && next.offsetTop - row.offsetHeight < scroller.scrollTop) {
        scroller.scrollTop = next.offsetTop - row.offsetHeight;
      }
    } else {
      row.scrollIntoView({ block: 'nearest' });
    }
  }
}

function select(ids: string[]): void {
  selected = new Set(ids);
  vscode.postMessage({ type: 'select', ids });
  showSelection();
}

/** The rows from the one that was clicked first to this one. */
function selectTo(id: string): void {
  const ids = allRows().flatMap((row) =>
    row.classList.contains('snapshot') ? [row.dataset.id as string] : [],
  );
  const ends = [ids.indexOf(anchorId ?? id), ids.indexOf(id)].sort(
    (a, b) => a - b,
  );
  select(ids.slice(Math.max(ends[0], 0), ends[1] + 1));
}

function setOpen(id: string, isOpen: boolean): void {
  if (isOpen) {
    open.add(id);
    vscode.postMessage({ type: 'details', id });
  } else {
    open.delete(id);
    details.delete(id);
  }
  kept.open = [...open];
  keep();
  showTree();
}

function setGroup(row: HTMLElement, isOpen: boolean): void {
  kept.groups[(row.dataset.key as string).slice('group:'.length)] = isOpen;
  keep();
  showTree();
}

function takeSnapshot(): void {
  if (isSaving || list?.status === 'loading') {
    return;
  }
  isSaving = true;
  showComposer();
  vscode.postMessage({
    type: 'take',
    text: draft.value,
    isFavorite: kept.isFavorite,
  });
}

function taken(saved: boolean): void {
  isSaving = false;
  if (saved) {
    draft.value = '';
    Object.assign(kept, { draft: '', isFavorite: false });
    keep();
  }
  const words = saved ? 'Saved' : 'Nothing changed';
  spoken.textContent = words;
  save.classList.add('saved');
  save.disabled = false;
  save.replaceChildren(icon(saved ? 'check' : 'info'), words);
  setTimeout(() => {
    save.classList.remove('saved');
    spoken.textContent = '';
    showComposer();
  }, SAVED_SHOWN_MS);
  showComposer();
}

/** Opens the menu of the row, below the button. */
function openMenu(target: HTMLElement): void {
  const { left, bottom } = target.getBoundingClientRect();
  target.dispatchEvent(
    new MouseEvent('contextmenu', {
      bubbles: true,
      clientX: left,
      clientY: bottom,
    }),
  );
}

type Action = (target: HTMLElement, id?: string, path?: string) => void;

const ACTIONS: Record<string, Action> = {
  draftFavorite: () => {
    kept.isFavorite = !kept.isFavorite;
    keep();
    showComposer();
  },
  togglePending: () => {
    kept.showsPending = !kept.showsPending;
    keep();
    showPending();
    pendingBox.querySelector<HTMLElement>('.pending-toggle')?.focus();
  },
  comparePending: () => run('compareWithCurrent', pending?.since?.id),
  openPending: (_, __, path) =>
    run('compareFileWithWorkspace', pending?.since?.id, path),
  saveOpenFiles: () => vscode.postMessage({ type: 'saveOpenFiles' }),
  onlyFavorites: () =>
    vscode.postMessage({
      type: 'filter',
      change: { favorites: !list?.filter.favorites },
    }),
  hideAutomatic: () =>
    vscode.postMessage({
      type: 'filter',
      change: { hideAutomatic: !list?.filter.hideAutomatic },
    }),
  filterMore: () => run('filterSnapshots'),
  clearFilter: () => {
    filterText.value = '';
    run('clearAllFilters');
  },
  compare: (_, id) => run('compareWithCurrent', id),
  restore: (_, id) => run('jumpToSnapshot', id),
  more: openMenu,
  showChanges: (_, id) => run('showSnapshotChanges', id),
  openFile: (target, id, path) => {
    goTo(target);
    run('showFileChange', id, path);
  },
  compareFile: (_, id, path) => run('compareFileWithWorkspace', id, path),
  restoreFile: (_, id, path) => run('restoreFileFromSnapshot', id, path),
  toggleCopies: () => {
    kept.hidesCopies = !kept.hidesCopies;
    keep();
    showCopies();
  },
  newCopy: () => run('newCopy'),
  compareCopy: (target) => runForCopy('compareCopy', target),
  mergeCopy: (target) => runForCopy('mergeCopy', target),
  openCopyFile: (target, _, path) =>
    runForCopy('showCopyFileChange', target, path),
  openConflict: (target, _, path) =>
    runForCopy('openCopyConflict', target, path),
  keepCopyVersion: (target, _, path) =>
    runForCopy('keepCopyVersion', target, path),
  keepProjectVersion: (target, _, path) =>
    runForCopy('keepProjectVersion', target, path),
  openFolder: () => vscode.postMessage({ type: 'openFolder' }),
  automatic: () => run('manageAutoSnapshotRules'),
  gettingStarted: () => run('gettingStarted'),
  showLogs: () => run('showLogs'),
};

document.addEventListener('click', (event) => {
  const target = event.target as HTMLElement;
  const action = target.closest<HTMLElement>('[data-action]');
  const id = target.closest<HTMLElement>('[data-id]')?.dataset.id;
  if (action) {
    const path = target.closest<HTMLElement>('[data-path]')?.dataset.path;
    ACTIONS[action.dataset.action as string]?.(action, id, path);
    return;
  }
  const copy = target.closest<HTMLElement>('.copy[aria-expanded]')?.dataset
    .copy;
  if (copy !== undefined) {
    setCopyOpen(copy, !openCopies.has(copy));
    return;
  }
  const row = target.closest<HTMLElement>('[role="treeitem"]');
  if (row?.classList.contains('group')) {
    activeKey = row.dataset.key;
    setGroup(row, row.getAttribute('aria-expanded') !== 'true');
    goTo(rowOf(activeKey));
  } else if (row && id) {
    clickSnapshot(id, event);
  }
});

function clickSnapshot(id: string, event: MouseEvent): void {
  if (event.shiftKey) {
    selectTo(id);
  } else if (event.ctrlKey || event.metaKey) {
    anchorId = id;
    const isSelected = selected.has(id);
    select(
      isSelected
        ? [...selected].filter((other) => other !== id)
        : [...selected, id],
    );
  } else {
    anchorId = id;
    select([id]);
    setOpen(id, !open.has(id));
  }
  goTo(rowOf(id));
}

/** The menu is about the row it is on, unless that is one of several. */
document.addEventListener(
  'contextmenu',
  ({ target }) => {
    const row = (target as HTMLElement).closest<HTMLElement>('.snapshot');
    const id = row?.dataset.id;
    if (id && !selected.has(id)) {
      anchorId = id;
      select([id]);
      goTo(rowOf(id));
    }
  },
  true,
);

composer.addEventListener('submit', (event) => {
  event.preventDefault();
  takeSnapshot();
});
draft.addEventListener('input', () => {
  kept.draft = draft.value;
  keep();
});

let filterTimer: ReturnType<typeof setTimeout> | undefined;
filterText.addEventListener('input', () => {
  clearTimeout(filterTimer);
  filterTimer = setTimeout(
    () =>
      vscode.postMessage({
        type: 'filter',
        change: { text: filterText.value },
      }),
    FILTER_DELAY_MS,
  );
});
filterText.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && filterText.value) {
    filterText.value = '';
    vscode.postMessage({ type: 'filter', change: { text: '' } });
  } else if (event.key === 'ArrowDown') {
    event.preventDefault();
    goTo(allRows()[0]);
  }
});

scroller.addEventListener('scrollend', () => {
  kept.scroll = scroller.scrollTop;
  keep();
});

/** Rows outside the tree are buttons, and work like those. */
for (const box of [pendingBox, copiesBox]) {
  box.addEventListener('keydown', (event) => {
    const target = event.target as HTMLElement;
    if (
      target.matches('[role="button"]') &&
      (event.key === 'Enter' || event.key === ' ')
    ) {
      event.preventDefault();
      target.click();
    }
  });
}

/** The keys of the lists of VS Code. */
tree.addEventListener('keydown', (event) => {
  const row = (event.target as HTMLElement).closest<HTMLElement>(
    '[role="treeitem"]',
  );
  if (!row || (event.target as HTMLElement).closest('button')) {
    return;
  }
  const all = allRows();
  const index = all.indexOf(row);
  const { id } = row.dataset;
  const isSnapshot = row.classList.contains('snapshot');
  const expanded = row.getAttribute('aria-expanded');
  const level = Number(row.getAttribute('aria-level'));
  const parent = all
    .slice(0, index)
    .reverse()
    .find((other) => Number(other.getAttribute('aria-level')) < level);
  const setExpanded = (isOpen: boolean) =>
    isSnapshot && id ? setOpen(id, isOpen) : setGroup(row, isOpen);
  const move = (to: HTMLElement | undefined) => {
    goTo(to);
    if (event.shiftKey && to?.classList.contains('snapshot')) {
      anchorId ??= id;
      selectTo(to.dataset.id as string);
    }
  };
  const keys: Record<string, () => void> = {
    ArrowDown: () => move(all[index + 1]),
    ArrowUp: () => move(all[index - 1]),
    Home: () => goTo(all[0]),
    End: () => goTo(all[all.length - 1]),
    ArrowRight: () =>
      expanded === 'false'
        ? setExpanded(true)
        : level < 3 && goTo(all[index + 1]),
    ArrowLeft: () => (expanded === 'true' ? setExpanded(false) : goTo(parent)),
    Enter: () => row.click(),
    ' ': () => {
      if (isSnapshot && id) {
        anchorId = id;
        select([id]);
      }
    },
    F2: () => isSnapshot && run('renameSnapshot', id),
    Delete: () => isSnapshot && deleteAt(id as string),
    Backspace: () => isSnapshot && event.metaKey && deleteAt(id as string),
  };
  if (event.key in keys) {
    event.preventDefault();
    keys[event.key]();
  }
});

/** The extension knows which others are selected. */
function deleteAt(id: string): void {
  if (!selected.has(id)) {
    select([id]);
  }
  run('deleteSnapshot', id);
}

// ---- What the extension says ----

function showList(next: ListState): void {
  const isFirst = !list;
  list = next;
  const present = new Set(
    next.groups.flatMap(({ snapshots }) => snapshots.map(({ id }) => id)),
  );
  if (next.status === 'ready' && !isFilterSet(next.filter)) {
    for (const id of open) {
      if (!present.has(id)) {
        open.delete(id);
      }
    }
  }
  if ([...selected].some((id) => !present.has(id))) {
    selected = new Set([...selected].filter((id) => present.has(id)));
    vscode.postMessage({ type: 'select', ids: [...selected] });
  }
  // What they show can be different now. Until it comes, the old stays.
  for (const id of open) {
    if (present.has(id)) {
      vscode.postMessage({ type: 'details', id });
    }
  }
  showComposer();
  showCopies();
  showFilter(next);
  showWelcome(next);
  showTree();
  if (isFirst) {
    scroller.scrollTop = kept.scroll;
  }
}

function takeCopies(next: CopiesState): void {
  copies = next;
  const present = new Set(next.copies.map(({ name }) => name));
  for (const name of openCopies) {
    if (present.has(name)) {
      // Until the files of now come, the old ones stay.
      vscode.postMessage({ type: 'copyDetails', name });
    } else {
      openCopies.delete(name);
      copyFiles.delete(name);
    }
  }
  kept.openCopies = [...openCopies];
  keep();
  showCopies();
}

function revealCopy(name: string): void {
  kept.hidesCopies = false;
  setCopyOpen(name, true);
  [...copiesBox.querySelectorAll<HTMLElement>('.copy')]
    .find(({ dataset }) => dataset.copy === name)
    ?.scrollIntoView({ block: 'start' });
}

function reveal(id: string): void {
  const group = list?.groups.find(({ snapshots }) =>
    snapshots.some((snapshot) => snapshot.id === id),
  );
  if (!group) {
    return;
  }
  kept.groups[group.name] = true;
  keep();
  anchorId = id;
  activeKey = id;
  showTree();
  select([id]);
  const row = rowOf(id);
  row?.scrollIntoView({ block: 'nearest' });
  row?.classList.add('revealed');
}

window.addEventListener('message', ({ data }: MessageEvent<ToPage>) => {
  switch (data.type) {
    case 'list':
      showList(data.list);
      break;
    case 'pending':
      pending = data.pending;
      showComposer();
      break;
    case 'details':
      if (open.has(data.id)) {
        details.set(data.id, data.details ?? { error: data.error ?? '' });
        showTree();
      }
      break;
    case 'copies':
      takeCopies(data.copies);
      break;
    case 'copyDetails':
      if (openCopies.has(data.name)) {
        copyFiles.set(data.name, data.details ?? { error: data.error ?? '' });
        showCopies();
      }
      break;
    case 'revealCopy':
      revealCopy(data.name);
      break;
    case 'reveal':
      reveal(data.id);
      break;
    case 'taken':
      taken(data.saved);
      break;
  }
});

showComposer();
vscode.postMessage({ type: 'ready' });
