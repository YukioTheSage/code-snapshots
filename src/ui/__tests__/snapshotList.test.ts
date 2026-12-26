import { Snapshot, SnapshotManager } from '../../snapshotManager';
import type { SnapshotFilter } from '../snapshotFilter';
import { FILES_SHOWN, SnapshotList } from '../snapshotList';

const DAY = 24 * 60 * 60 * 1000;

function listOf(snapshots: Partial<Snapshot>[], more: object = {}) {
  const manager = new SnapshotManager(null);
  Object.assign(manager, { snapshots, ...more });
  return { list: new SnapshotList(manager), manager };
}

/** The ids that are shown, in the order of the list. */
async function shown(list: SnapshotList): Promise<string[]> {
  const groups = await list.getGroups();
  return groups.flatMap(({ snapshots }) => snapshots.map(({ id }) => id));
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
    const { list } = listOf(
      times.map((timestamp, index) => ({ id: `s${index}`, timestamp })),
    );
    expect((await list.getGroups()).map(({ name }) => name)).toEqual([
      'Today',
      ...new Set([month(times[2]), month(times[1]), month(times[0])]),
    ]);
    expect(await shown(list)).toEqual(['s3', 's2', 's1', 's0']);
  });

  it('shows the day where the group does not', async () => {
    const { list } = listOf([
      { id: 'old', timestamp: new Date(2020, 2, 17, 9, 30).getTime() },
      { id: 'new', timestamp: Date.now() },
    ]);
    const [today, march] = await list.getGroups();
    expect(march.snapshots[0].time).toContain('17');
    expect(march.snapshots[0].time).not.toContain(':');
    expect(today.snapshots[0].time).toMatch(/^\d+:\d+\D*$/);
  });

  it('calls a snapshot by its description, or else by its time', async () => {
    const timestamp = Date.now();
    const { list } = listOf([
      { id: 'a', timestamp, description: 'Fix login\nmore' },
      { id: 'b', timestamp, description: ' ' },
    ]);
    const [{ snapshots }] = await list.getGroups();
    expect(snapshots[0].name).toBe('Fix login');
    expect(snapshots[1].name).toMatch(/^Snapshot of .*\d/);
  });

  it('leaves out the tags that only say how a snapshot was made', async () => {
    const timestamp = Date.now();
    const { list } = listOf([
      { id: 'a', timestamp, tags: ['auto', 'rule-based'] },
      { id: 'b', timestamp, tags: ['wip'] },
    ]);
    const [{ snapshots }] = await list.getGroups();
    expect(snapshots).toMatchObject([
      { isAutomatic: true, tags: [] },
      { isAutomatic: false, tags: ['wip'] },
    ]);
  });

  it('stops listening when it is disposed, also twice', () => {
    const { list, manager } = listOf([]);
    const listener = jest.fn();
    list.onDidChange(listener);
    const fire = () =>
      (
        manager as unknown as { _onDidChangeSnapshots: { fire(): void } }
      )._onDidChangeSnapshots.fire();
    fire();
    expect(listener).toHaveBeenCalledTimes(1);
    list.dispose();
    fire();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(() => list.dispose()).not.toThrow();
  });
});

describe('an opened snapshot', () => {
  const detailsOf = async (snapshot: Partial<Snapshot>, files: object) =>
    await listOf([{ id: 'a', timestamp: 1, ...snapshot }], {
      getSnapshotFiles: async () => files,
      getUnrecoverableFilesFor: () => ['lost.ts'],
    }).list.getDetails('a');

  it('has the changed files, by kind and then by path', async () => {
    const { files, total } = await detailsOf(
      {},
      {
        'old.ts': { status: 'deleted' },
        'same.ts': { status: 'unchanged' },
        'b.ts': { status: 'modified', linesAdded: 3, linesRemoved: 1 },
        'a.ts': { status: 'modified' },
        'src/new.ts': { status: 'added' },
      },
    );
    expect(files.map(({ path }) => path)).toEqual([
      'src/new.ts',
      'a.ts',
      'b.ts',
      'old.ts',
    ]);
    expect(files[2]).toMatchObject({ linesAdded: 3, linesRemoved: 1 });
    expect(total).toBe(4);
  });

  it('cuts a very long list, and says how long it is', async () => {
    const files = Object.fromEntries(
      Array.from({ length: FILES_SHOWN + 5 }, (_, index) => [
        `f${index}`,
        { status: 'added' },
      ]),
    );
    const details = await detailsOf({}, files);
    expect(details.files).toHaveLength(FILES_SHOWN);
    expect(details.total).toBe(FILES_SHOWN + 5);
  });

  it('says what is known about it', async () => {
    const { facts } = await detailsOf(
      {
        description: 'Fix\nthe rest',
        notes: 'one\ntwo',
        taskReference: '#42',
        gitBranch: 'main',
        gitCommitHash: '1234567890',
        isSelective: true,
        selectedFiles: ['a.ts'],
      },
      {},
    );
    expect(facts.map(({ text }) => text)).toEqual([
      'Damaged, cannot be restored: lost.ts',
      'the rest',
      'one\ntwo',
      '#42',
      'main 1234567',
      'Only has 1 file you chose',
    ]);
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
    [{ text: 'FIX rule' }, ['mine']],
    [{ text: '#wip' }, ['star', 'old']],
    [{ text: '#wip #ui' }, ['star']],
    [{ text: 'wip rule' }, []],
  ])('%j', async (filter, ids) => {
    const { list } = listOf(snapshots);
    list.setFilter(filter);
    expect(await shown(list)).toEqual(ids);
  });

  it('tells the panel only when it changed', () => {
    const { list } = listOf(snapshots);
    const listener = jest.fn();
    list.onDidChange(listener);
    list.setFilter({ favorites: true });
    list.setFilter({ favorites: true });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it('asks once for all snapshots which ones changed a file', async () => {
    const find = jest.fn(async (matches: (file: string) => boolean) =>
      matches('src/app.ts') && !matches('README.md') ? new Set(['a']) : null,
    );
    const timestamp = Date.now();
    const selective = { timestamp, isSelective: true };
    const { list } = listOf(
      [
        { id: 'a', timestamp },
        { id: 'b', timestamp },
        { ...selective, id: 'c', selectedFiles: ['lib/x.ts'] },
        { ...selective, id: 'd', selectedFiles: ['x.md'] },
      ],
      { findSnapshotsChanging: find },
    );
    list.setFilter({ file: '**/*.ts' });
    expect(await shown(list)).toEqual(['a', 'c']);
    expect(find).toHaveBeenCalledTimes(1);
  });

  it('fails when the program does, instead of showing the wrong ones', async () => {
    const { list } = listOf([{ id: 'a', timestamp: Date.now() }], {
      findSnapshotsChanging: jest.fn().mockRejectedValue(new Error('damaged')),
    });
    list.setFilter({ file: 'x' });
    await expect(list.getGroups()).rejects.toThrow('damaged');
  });
});
