import { Snapshot, SnapshotManager } from '../../snapshotManager';
import type { SnapshotFilter } from '../snapshotFilter';
import type { Row } from '../snapshotRows';
import { SnapshotTree } from '../snapshotTree';

const DAY = 24 * 60 * 60 * 1000;

function treeOf(snapshots: Partial<Snapshot>[], more: object = {}) {
  const manager = new SnapshotManager(null);
  Object.assign(manager, { snapshots, ...more });
  return { tree: new SnapshotTree(manager), manager };
}

const labels = (rows: Row[]) => rows.map(({ label }) => String(label));

/** The ids that are shown, in the order of the list. */
async function shown(tree: SnapshotTree): Promise<string[]> {
  const groups = await tree.getChildren();
  const rows = await Promise.all(
    groups.map((group) => tree.getChildren(group)),
  );
  return rows.flat().map(({ id }) => String(id));
}

describe('the list of snapshots', () => {
  it('groups what is older than last week by month, newest first', async () => {
    const month = (timestamp: number) =>
      new Date(timestamp).toLocaleDateString([], {
        month: 'long',
        year: 'numeric',
      });
    const now = Date.now();
    const times = [now - 400 * DAY, now - 100 * DAY, now - 99 * DAY, now];
    const { tree } = treeOf(
      times.map((timestamp, index) => ({ id: `s${index}`, timestamp })),
    );
    expect(labels(await tree.getChildren())).toEqual([
      'Today',
      ...new Set([month(times[2]), month(times[1]), month(times[0])]),
    ]);
    expect(await shown(tree)).toEqual(['s3', 's2', 's1', 's0']);
  });

  it('shows the day where the group does not', async () => {
    const old = new Date(2020, 2, 17, 9, 30).getTime();
    const { tree } = treeOf([
      { id: 'old', timestamp: old },
      { id: 'new', timestamp: Date.now() },
    ]);
    const [today, march] = await tree.getChildren();
    const [oldRow] = await tree.getChildren(march);
    const [newRow] = await tree.getChildren(today);
    expect(oldRow.description).toContain('17');
    expect(newRow.description).toMatch(/^\d+:\d+\D*$/);
  });

  it('calls a snapshot by its description, or else by its time', () => {
    const { tree } = treeOf([]);
    const row = (description: string) =>
      tree.rowOf({ id: 'a', timestamp: Date.now(), description } as Snapshot);
    expect(row('Fix login\nmore').label).toBe('Fix login');
    expect(row(' ').label).toMatch(/^Snapshot of .*\d/);
  });

  it('says in words what icons and letters say', async () => {
    const timestamp = Date.now();
    const snapshot = { id: 'a', timestamp, description: 'login' };
    const { tree, manager } = treeOf(
      [{ ...snapshot, isFavorite: true, tags: ['wip'] }],
      {
        getSnapshotFiles: async () => ({
          'src/deep/new.ts': { status: 'added' },
          'app.ts': { status: 'modified', linesAdded: 3, linesRemoved: 1 },
          'old.ts': { status: 'deleted' },
          'same.ts': { status: 'unchanged' },
        }),
        getUnrecoverableFilesFor: () => ['app.ts'],
      },
    );
    Object.assign(manager, { activeSnapshotId: 'a' });
    const [group] = await tree.getChildren();
    const [row] = await tree.getChildren(group);
    expect(group.accessibilityInformation?.label).toBe('Today, 1 snapshot');
    expect(row.accessibilityInformation?.label).toMatch(
      /^login, .*, current snapshot, favorite, 1 damaged file$/,
    );
    expect(row.description).toMatch(/^★ current · 1 damaged file · .*#wip$/);
    const files = await tree.getChildren(row);
    expect(
      files.map(({ accessibilityInformation }) => accessibilityInformation),
    ).toEqual([
      { label: 'new.ts, added, in src/deep' },
      { label: 'app.ts, modified' },
      { label: 'old.ts, deleted' },
    ]);
    const { tooltip } = tree.resolveTreeItem({}, files[1]);
    expect(String((tooltip as { value: string }).value)).toContain('+3 -1');
  });

  it('gives VS Code the parents it needs to show a row', async () => {
    const { tree } = treeOf([{ id: 'a', timestamp: Date.now() }], {
      getSnapshotFiles: async () => ({ 'a.ts': { status: 'added' } }),
    });
    const [group] = await tree.getChildren();
    const [row] = await tree.getChildren(group);
    const [file] = await tree.getChildren(row);
    expect(tree.getParent(file)?.id).toBe(row.id);
    expect(tree.getParent(row)?.id).toBe(group.id);
    expect(tree.getParent(group)).toBeUndefined();
  });

  it('is empty without snapshots, so that VS Code shows the welcome text', async () => {
    expect(await treeOf([]).tree.getChildren()).toEqual([]);
  });

  it('says so when a snapshot changed nothing', async () => {
    const { tree } = treeOf([{ id: 'a', timestamp: Date.now() }], {
      getSnapshotFiles: async () => ({ 'a.ts': { status: 'unchanged' } }),
    });
    const [group] = await tree.getChildren();
    const [row] = await tree.getChildren(group);
    const [message] = await tree.getChildren(row);
    expect(message).toMatchObject({
      label: 'No files changed',
      contextValue: 'message',
    });
    expect(message.command).toBeUndefined();
  });

  it('stops listening when it is disposed, also twice', () => {
    const { tree, manager } = treeOf([]);
    const listener = jest.fn();
    tree.onDidChangeTreeData(listener);
    const fire = () =>
      (
        manager as unknown as { _onDidChangeSnapshots: { fire(): void } }
      )._onDidChangeSnapshots.fire();
    fire();
    expect(listener).toHaveBeenCalledTimes(1);
    tree.dispose();
    fire();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(() => tree.dispose()).not.toThrow();
  });
});

describe('the hover text', () => {
  it('shows what people typed, not as icons, links or formatting', () => {
    const { tree } = treeOf([]);
    const row = tree.rowOf({
      id: 'a',
      timestamp: 1,
      description: 'Fix *all* $(bug) [x](y)',
      notes: 'one\ntwo',
    } as Snapshot);
    const { value } = row.describe();
    expect(value).toContain('Fix \\*all\\* \\\\$\\(bug\\) \\[x\\]\\(y\\)');
    expect(value).toContain('$(note) one\n\ntwo');
  });
});

describe('the filter of the list', () => {
  const now = Date.now();
  const snapshots = [
    { id: 'old', timestamp: now - 40 * DAY, tags: ['wip'] },
    { id: 'auto', timestamp: now - 2, tags: ['auto', 'rule-based'] },
    { id: 'star', timestamp: now - 1, tags: ['wip', 'ui'], isFavorite: true },
    // What it is about does not make it automatic.
    { id: 'mine', timestamp: now, description: 'Fix auto-snapshot rule' },
  ];

  it.each<[Partial<SnapshotFilter>, string[]]>([
    [{}, ['mine', 'star', 'auto', 'old']],
    [{ days: 30 }, ['mine', 'star', 'auto']],
    [{ tags: ['wip'] }, ['star', 'old']],
    [{ tags: ['wip', 'ui'] }, ['star']],
    [{ favorites: true }, ['star']],
    [{ madeBy: 'codelapse' }, ['auto']],
    [{ madeBy: 'me' }, ['mine', 'star', 'old']],
    [{ madeBy: 'me', tags: ['wip'], days: 1 }, ['star']],
    [{ tags: ['none'] }, []],
  ])('%j', async (filter, ids) => {
    const { tree } = treeOf(snapshots);
    tree.setFilter(filter);
    expect(await shown(tree)).toEqual(ids);
  });

  it('tells VS Code only when it changed', () => {
    const { tree } = treeOf(snapshots);
    const listener = jest.fn();
    tree.onDidChangeTreeData(listener);
    tree.setFilter({ favorites: true });
    tree.setFilter({ favorites: true });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('asks once for all snapshots which ones changed a file', async () => {
    const find = jest.fn(async (matches: (file: string) => boolean) =>
      matches('src/app.ts') && !matches('README.md') ? new Set(['a']) : null,
    );
    const timestamp = Date.now();
    const selective = { timestamp, isSelective: true };
    const { tree } = treeOf(
      [
        { id: 'a', timestamp },
        { id: 'b', timestamp },
        { ...selective, id: 'c', selectedFiles: ['lib/x.ts'] },
        { ...selective, id: 'd', selectedFiles: ['x.md'] },
      ],
      { findSnapshotsChanging: find },
    );
    tree.setFilter({ file: '**/*.ts' });
    expect(await shown(tree)).toEqual(['a', 'c']);
    expect(find).toHaveBeenCalledTimes(1);
  });

  it('says so when the files cannot be read', async () => {
    const { tree } = treeOf([{ id: 'a', timestamp: Date.now() }], {
      findSnapshotsChanging: jest.fn().mockRejectedValue(new Error('damaged')),
    });
    tree.setFilter({ file: 'x' });
    const [row] = await tree.getChildren();
    expect(row).toMatchObject({
      label: 'Could not read the files',
      tooltip: 'damaged',
    });
  });
});
