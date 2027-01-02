import * as vscode from 'vscode';
import { isInteractiveUiDisabled } from '../headless';
import type { Snapshot } from '../snapshotManager';
import { count, isAutomatic } from './describeSnapshot';
import { daysInWords, NO_FILTER, type SnapshotFilter } from './snapshotFilter';

interface FilterItem extends vscode.QuickPickItem {
  /** Changes the filter to one that has this. */
  apply?(filter: SnapshotFilter): void;
  /** Only one item of a set can be chosen. */
  set?: 'days' | 'madeBy' | 'file';
}

/**
 * All filters in one list to tick. Undefined means it was closed, and nothing
 * should change.
 */
export function askForFilter(
  current: SnapshotFilter,
  snapshots: Snapshot[],
  openFile?: string,
): Promise<SnapshotFilter | undefined> {
  if (isInteractiveUiDisabled()) {
    return Promise.resolve(undefined);
  }
  const { fixed, isChosen } = filterItems(current, snapshots);
  const fileItem = (file: string, description: string): FilterItem => ({
    label: `$(file) ${file}`,
    description,
    alwaysShow: true,
    set: 'file',
    apply: (filter) => (filter.file = file),
  });
  const files = [
    ...new Set([current.file, openFile].filter((f): f is string => !!f)),
  ].map((file) =>
    fileItem(file, file === openFile ? 'the open file' : 'file or folder'),
  );

  const picker = vscode.window.createQuickPick<FilterItem>();
  picker.title = 'Filter Snapshots';
  picker.placeholder = 'Tick what to show, or type a file name';
  picker.canSelectMany = true;
  let typed: FilterItem | undefined;
  const show = (selected: readonly FilterItem[]) => {
    const all = [typed, ...files].filter((item): item is FilterItem => !!item);
    picker.items = [
      ...(all.length > 0 ? [separator('Changed the file'), ...all] : []),
      ...fixed,
    ];
    picker.selectedItems = selected.filter((item) =>
      picker.items.includes(item),
    );
  };
  show([
    ...fixed.filter(isChosen),
    ...files.filter(() => current.file !== null).slice(0, 1),
  ]);

  let before: readonly FilterItem[] = picker.selectedItems;
  picker.onDidChangeSelection((selected) => {
    // A new choice takes the place of the other one of its set.
    const added = selected.find((item) => !before.includes(item));
    const kept = selected.filter(
      (item) => item === added || !item.set || item.set !== added?.set,
    );
    before = kept;
    if (kept.length !== selected.length) {
      picker.selectedItems = kept;
    }
  });
  picker.onDidChangeValue((value) => {
    const text = value.trim();
    const wasChosen = !!typed && before.includes(typed);
    if (wasChosen && !text) {
      return;
    }
    typed = text ? fileItem(text, 'files with this in their path') : undefined;
    show(before);
  });

  return new Promise((resolve) => {
    picker.onDidAccept(() => {
      const next: SnapshotFilter = { ...NO_FILTER, tags: [] };
      // Typing a name and pressing Enter is enough.
      const chosen =
        typed && picker.selectedItems.length === 0
          ? [typed]
          : picker.selectedItems;
      chosen.forEach((item) => item.apply?.(next));
      resolve(next);
      picker.hide();
    });
    picker.onDidHide(() => {
      resolve(undefined);
      picker.dispose();
    });
    picker.show();
  });
}

function filterItems(current: SnapshotFilter, snapshots: Snapshot[]) {
  const chosen = new Set<FilterItem>();
  const item = (
    isChosen: boolean,
    label: string,
    apply: FilterItem['apply'],
    more: Partial<FilterItem> = {},
  ): FilterItem => {
    const made = { label, apply, ...more };
    if (isChosen) {
      chosen.add(made);
    }
    return made;
  };

  const tags = new Map<string, number>();
  // Those of automatic snapshots say how they were made. "Automatic" does too.
  const mine = snapshots.filter((snapshot) => !isAutomatic(snapshot));
  for (const tag of mine.flatMap((snapshot) => snapshot.tags ?? [])) {
    tags.set(tag, (tags.get(tag) ?? 0) + 1);
  }
  const fixed = [
    separator('Kind'),
    item(
      current.favorites,
      '$(star-full) Favorites',
      (filter) => (filter.favorites = true),
    ),
    item(
      current.madeBy === 'me',
      '$(person) Made by me',
      (filter) => (filter.madeBy = 'me'),
      { set: 'madeBy' },
    ),
    item(
      current.madeBy === 'codelapse',
      '$(clock) Automatic',
      (filter) => (filter.madeBy = 'codelapse'),
      { set: 'madeBy' },
    ),
    separator('Taken in the'),
    ...[1, 7, 30].map((days) =>
      item(
        current.days === days,
        `$(calendar) ${daysInWords(days).replace(/^l/, 'L')}`,
        (filter) => (filter.days = days),
        { set: 'days' },
      ),
    ),
    ...(tags.size > 0 ? [separator('Tags')] : []),
    ...[...tags]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([tag, uses]) =>
        item(
          current.tags.includes(tag),
          `$(tag) ${tag}`,
          (filter) => filter.tags.push(tag),
          { description: count(uses, 'snapshot') },
        ),
      ),
  ];
  return { fixed, isChosen: (candidate: FilterItem) => chosen.has(candidate) };
}

function separator(label: string): FilterItem {
  return { label, kind: vscode.QuickPickItemKind.Separator };
}
