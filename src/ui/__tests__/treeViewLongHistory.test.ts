import { SnapshotTreeDataProvider, SnapshotType } from '../treeView';
import { Snapshot, SnapshotManager } from '../../snapshotManager';

const DAY = 24 * 60 * 60 * 1000;

function provider(
  snapshots: Partial<Snapshot>[],
  findSnapshotsWithFile = jest.fn(),
) {
  const manager = new SnapshotManager(null);
  Object.assign(manager, { snapshots, findSnapshotsWithFile });
  return new SnapshotTreeDataProvider(manager, SnapshotType.MANUAL);
}

const labels = (items: { label?: unknown }[]) =>
  items.map(({ label }) => String(label));

describe('the tree view with a long history', () => {
  it('groups what is older than last week by month, newest first', async () => {
    const month = (timestamp: number) =>
      new Date(timestamp).toLocaleDateString([], {
        month: 'long',
        year: 'numeric',
      });
    const now = Date.now();
    const times = [now - 400 * DAY, now - 100 * DAY, now - 99 * DAY, now];
    const groups = await provider(
      times.map((timestamp, index) => ({ id: `s${index}`, timestamp })),
    ).getChildren();
    expect(labels(groups)).toEqual([
      'Today',
      ...new Set([month(times[2]), month(times[1]), month(times[0])]),
    ]);
  });

  it('shows the day where the group does not', async () => {
    const old = new Date(2020, 2, 17, 9, 30).getTime();
    const tree = provider([
      { id: 'old', timestamp: old },
      { id: 'new', timestamp: Date.now() },
    ]);
    const [today, march] = await tree.getChildren();
    expect(labels(await tree.getChildren(march))[0]).toContain('17');
    expect(labels(await tree.getChildren(today))[0]).toMatch(/^\D*\d+:\d+:/);
  });

  it('filters by file with one question for all snapshots', async () => {
    const find = jest.fn(async (matches: (file: string) => boolean) =>
      matches('src/app.ts') && !matches('README.md') ? new Set(['a']) : null,
    );
    const timestamp = Date.now();
    const selective = { timestamp, isSelective: true };
    const tree = provider(
      [
        { id: 'a', timestamp },
        { id: 'b', timestamp },
        { ...selective, id: 'c', selectedFiles: ['lib/x.ts'] },
        { ...selective, id: 'd', selectedFiles: ['x.md'] },
      ],
      find,
    );
    tree.setFilter({ filePattern: '**/*.ts' });
    const [group] = await tree.getChildren();
    const found = await tree.getChildren(group);
    expect(found.map(({ snapshotId }) => snapshotId)).toEqual(['a', 'c']);
    expect(find).toHaveBeenCalledTimes(1);
  });

  it('says so when the files cannot be read', async () => {
    const find = jest.fn().mockRejectedValue(new Error('damaged'));
    const tree = provider([{ id: 'a', timestamp: Date.now() }], find);
    tree.setFilter({ filePattern: 'x' });
    expect(labels(await tree.getChildren())).toEqual([
      'Could not read the files',
    ]);
  });
});
