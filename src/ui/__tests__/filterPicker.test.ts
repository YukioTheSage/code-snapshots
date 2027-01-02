import * as vscode from 'vscode';
import type { Snapshot } from '../../snapshotManager';
import { askForFilter } from '../filterPicker';
import { NO_FILTER, type SnapshotFilter } from '../snapshotFilter';

type Item = vscode.QuickPickItem;

const snapshots = [
  { id: 'a', timestamp: 1, tags: ['ui', 'wip'] },
  { id: 'b', timestamp: 2, tags: ['ui'] },
  { id: 'c', timestamp: 3, tags: ['auto', 'rule-based'] },
] as Snapshot[];

function open(current: Partial<SnapshotFilter> = {}, openFile?: string) {
  const accept = new vscode.EventEmitter<void>();
  const hide = new vscode.EventEmitter<void>();
  const value = new vscode.EventEmitter<string>();
  const selection = new vscode.EventEmitter<readonly Item[]>();
  let selected: readonly Item[] = [];
  const picker = {
    items: [] as readonly Item[],
    get selectedItems() {
      return selected;
    },
    set selectedItems(items: readonly Item[]) {
      selected = items;
      selection.fire(items);
    },
    onDidAccept: accept.event,
    onDidHide: hide.event,
    onDidChangeValue: value.event,
    onDidChangeSelection: selection.event,
    show: jest.fn(),
    hide: () => hide.fire(),
    dispose: jest.fn(),
  };
  (vscode.window.createQuickPick as jest.Mock).mockReturnValueOnce(picker);
  const answer = askForFilter(
    { ...NO_FILTER, ...current },
    snapshots,
    openFile,
  );
  const find = (label: string) =>
    picker.items.find((item) => item.label.endsWith(label)) as Item;
  return {
    answer,
    labels: () => picker.items.map(({ label }) => label),
    selected: () => picker.selectedItems.map(({ label }) => label),
    tick: (label: string) =>
      (picker.selectedItems = [...picker.selectedItems, find(label)]),
    type: (text: string) => value.fire(text),
    accept: () => accept.fire(),
    close: () => hide.fire(),
  };
}

describe('the filter picker', () => {
  it('offers the tags that people gave, not those of automatic snapshots', () => {
    const { labels } = open();
    expect(labels()).toEqual(
      expect.arrayContaining(['$(tag) ui', '$(tag) wip']),
    );
    expect(labels()).not.toContain('$(tag) auto');
  });

  it('has the filter of now ticked, and gives it back', async () => {
    const now = { days: 7, tags: ['ui'], favorites: true, file: 'src' };
    const picker = open(now, 'src/app.ts');
    expect(picker.selected()).toEqual([
      '$(star-full) Favorites',
      '$(calendar) Last 7 days',
      '$(tag) ui',
      '$(file) src',
    ]);
    picker.accept();
    expect(await picker.answer).toEqual({ ...NO_FILTER, ...now });
  });

  it('lets a choice take the place of another of its kind', async () => {
    const picker = open({ days: 7 });
    picker.tick('Last 30 days');
    picker.tick('Made by me');
    picker.tick('Automatic');
    picker.accept();
    expect(await picker.answer).toMatchObject({
      days: 30,
      madeBy: 'codelapse',
    });
  });

  it('takes a typed name with only Enter', async () => {
    const picker = open();
    picker.type('cart');
    picker.accept();
    expect(await picker.answer).toEqual({ ...NO_FILTER, file: 'cart' });
  });

  it('changes nothing when it is closed', async () => {
    const picker = open({ favorites: true });
    picker.tick('wip');
    picker.close();
    expect(await picker.answer).toBeUndefined();
  });
});
