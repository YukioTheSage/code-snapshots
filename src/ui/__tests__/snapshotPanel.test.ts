import * as vscode from 'vscode';
import type { FromPage, ToPage } from '../../panel/messages';
import { SnapshotManager, type Snapshot } from '../../snapshotManager';
import { Copies } from '../copies';
import { SnapshotList } from '../snapshotList';
import { SnapshotPanel } from '../snapshotPanel';

const pause = (ms = 5) => new Promise((resolve) => setTimeout(resolve, ms));

function harness(snapshots: Partial<Snapshot>[], more: object = {}) {
  const context: Record<string, unknown> = {};
  const commands: unknown[][] = [];
  (vscode.commands.executeCommand as jest.Mock).mockImplementation(
    async (id: string, ...args: unknown[]) => {
      if (id === 'setContext') {
        context[String(args[0]).replace('vscode-snapshots.', '')] = args[1];
        return undefined;
      }
      commands.push([id, ...args]);
      return id.endsWith('takeSnapshot') ? { created: true } : undefined;
    },
  );
  const manager = new SnapshotManager(null);
  Object.assign(manager, { snapshots, workspaceRoot: '/ws', ...more });
  const list = new SnapshotList(manager);
  const copies = new Copies(manager);
  const panel = new SnapshotPanel(
    vscode.Uri.file('/ext'),
    list,
    manager,
    copies,
  );

  const told: ToPage[] = [];
  let receive: (message: FromPage) => void = () => undefined;
  let visibilityChanged = () => undefined as void;
  const view = {
    visible: true,
    webview: {
      html: '',
      options: {},
      cspSource: 'https://page',
      asWebviewUri: (uri: vscode.Uri) => uri.path,
      postMessage: jest.fn(async (message: ToPage) => told.push(message)),
      onDidReceiveMessage: (listener: typeof receive) => {
        receive = listener;
        return { dispose: jest.fn() };
      },
    },
    onDidChangeVisibility: (listener: typeof visibilityChanged) => {
      visibilityChanged = listener;
      return { dispose: jest.fn() };
    },
    onDidDispose: jest.fn(),
  };
  const open = () => panel.resolveWebviewView(view as never);
  const say = async (message: FromPage) => {
    receive(message);
    await pause();
  };
  const setVisible = async (visible: boolean) => {
    view.visible = visible;
    visibilityChanged();
    await pause();
  };
  const last = <T extends ToPage['type']>(type: T) =>
    told.filter((message) => message.type === type).pop() as
      | Extract<ToPage, { type: T }>
      | undefined;
  return {
    ...{ context, commands, manager, list, panel, view, told },
    ...{ open, say, setVisible, last },
  };
}

describe('the panel in the sidebar', () => {
  it.each([
    ['noFolder', [], { workspaceRoot: null }],
    ['empty', [], {}],
    ['ready', [{ id: 'a', timestamp: 1 }], {}],
    ['failed', [], { loadError: 'damaged' }],
  ])('tells the page and the menus: %s', async (status, snapshots, more) => {
    const { context, open, say, last } = harness(snapshots, more);
    await pause();
    expect(context).toEqual({ state: status, filtered: false });
    open();
    await say({ type: 'ready' });
    expect(last('list')?.list.status).toBe(status);
  });

  it('says nothing before the page listens, or while it is hidden', async () => {
    const { list, told, open, say, setVisible, last } = harness([
      { id: 'a', timestamp: 1, isFavorite: true },
      { id: 'b', timestamp: 2 },
    ]);
    open();
    await pause();
    expect(told).toEqual([]);
    await say({ type: 'ready' });
    await setVisible(false);
    const before = told.length;
    list.setFilter({ favorites: true });
    await pause();
    expect(told).toHaveLength(before);
    await setVisible(true);
    const { groups, total, filter } = last('list')?.list ?? {};
    expect(groups?.[0].snapshots.map(({ id }) => id)).toEqual(['a']);
    expect(total).toBe(2);
    expect(filter?.favorites).toBe(true);
  });

  it('runs the commands of its buttons, and no others', async () => {
    const { commands, open, say } = harness([]);
    open();
    await say({ type: 'run', command: 'compareWithCurrent', snapshotId: 'a' });
    await say({ type: 'run', command: 'filterSnapshots' });
    await say({ type: 'run', command: 'getApi' as never });
    expect(commands).toEqual([
      ['vscode-snapshots.compareWithCurrent', { snapshotId: 'a' }],
      ['vscode-snapshots.filterSnapshots'],
    ]);
  });

  it('takes a snapshot of what was typed, and says that it is done', async () => {
    const { commands, open, say, last } = harness([]);
    open();
    await say({ type: 'ready' });
    await say({ type: 'take', text: 'Fix total #cart', isFavorite: true });
    expect(commands).toEqual([
      [
        'vscode-snapshots.takeSnapshot',
        { description: 'Fix total', tags: ['cart'], isFavorite: true },
      ],
    ]);
    expect(last('taken')?.saved).toBe(true);
  });

  it('says that a snapshot is done also when it was hidden meanwhile', async () => {
    const { told, open, say, setVisible } = harness([]);
    open();
    await say({ type: 'ready' });
    await setVisible(false);
    await say({ type: 'take', text: '', isFavorite: false });
    const taken = () => told.filter(({ type }) => type === 'taken');
    expect(taken()).toEqual([]);
    await setVisible(true);
    expect(taken()).toEqual([{ type: 'taken', saved: true }]);
    await setVisible(false);
    await setVisible(true);
    expect(taken()).toHaveLength(1);
  });

  it('opens a copy also when the page was not there yet', async () => {
    const { panel, open, say, last } = harness([]);
    open();
    await panel.revealCopy('agent-1');
    expect(last('revealCopy')).toBeUndefined();
    await say({ type: 'ready' });
    expect(last('revealCopy')?.name).toBe('agent-1');
  });

  it('shows the parts of the filter that have no button of their own', async () => {
    const { list, open, say, last } = harness([{ id: 'a', timestamp: 1 }]);
    open();
    await say({ type: 'ready' });
    await say({
      type: 'filter',
      change: { text: 'fix', hideAutomatic: true },
    });
    list.setFilter({ tags: ['wip'], days: 7 });
    await pause();
    expect(list.getFilter()).toMatchObject({ text: 'fix', madeBy: 'me' });
    expect(last('list')?.list.filter).toEqual({
      text: 'fix',
      favorites: false,
      hideAutomatic: true,
      more: ['last 7 days', '#wip'],
    });
  });

  it('shows why a filter failed', async () => {
    const { list, open, say, last } = harness([{ id: 'a', timestamp: 1 }], {
      findSnapshotsChanging: jest.fn().mockRejectedValue(new Error('damaged')),
    });
    open();
    await say({ type: 'ready' });
    list.setFilter({ file: 'x' });
    await pause();
    expect(last('list')?.list).toMatchObject({ groups: [], reason: 'damaged' });
  });

  it('knows the selected snapshots, also after one is gone', async () => {
    const { panel, open, say } = harness([{ id: 'a', timestamp: 1 }]);
    open();
    await say({ type: 'select', ids: ['a', 'gone'] });
    expect(panel.selected.map(({ id }) => id)).toEqual(['a']);
  });

  it('tells what changed since the snapshot the files are at', async () => {
    const { open, say, last } = harness(
      [
        { id: 'a', timestamp: 1, description: 'Full' },
        { id: 'b', timestamp: 2, isSelective: true },
      ],
      {
        activeSnapshotId: 'b',
        ask: jest.fn(async () => ({
          changes: {
            added: ['gone.ts'],
            modified: ['b.ts'],
            deleted: ['a.ts'],
          },
        })),
      },
    );
    open();
    await say({ type: 'ready' });
    await pause(20);
    // One with some files says nothing about the others, so not that one.
    expect(last('pending')?.pending).toEqual({
      since: { id: 'a', name: 'Full' },
      files: [
        { path: 'a.ts', status: 'added' },
        { path: 'b.ts', status: 'modified' },
        { path: 'gone.ts', status: 'deleted' },
      ],
      total: 3,
      unsaved: 0,
    });
  });

  it('tells what was done in the copies, and what several changed', async () => {
    const copy = { path: '/ws-copies/a', name: 'a', current: false };
    const ask = jest.fn(async (method: string) =>
      method === 'listProjectCopies'
        ? {
            project: '/ws',
            copies: [
              {
                ...copy,
                changedCount: 1,
                newInProject: 2,
                underWay: ['Codex: Edit x.ts'],
                agents: ['Codex'],
                conflicts: [{ path: 'y.ts', deletedIn: 'copy' }],
              },
              { ...copy, name: 'b', problem: 'gone' },
            ],
            changedInSeveral: [{ path: 'x.ts', copies: ['a', 'b'] }],
          }
        : method === 'compareProjectCopy'
        ? {
            path: copy.path,
            total: 1,
            files: [{ path: 'x.ts', status: 'modified', before: 'old' }],
          }
        : { changes: { added: [], modified: [], deleted: [] } },
    );
    const { commands, open, say, last } = harness([{ id: 'a', timestamp: 1 }], {
      ask,
    });
    open();
    await say({ type: 'ready' });
    await pause(20);
    expect(last('copies')?.copies.copies).toMatchObject([
      {
        name: 'a',
        changed: 1,
        newInProject: 2,
        doing: 'Codex: Edit x.ts',
        conflicts: [{ path: 'y.ts', deletedIn: 'copy' }],
      },
      { name: 'b', problem: 'gone' },
    ]);
    await say({ type: 'copyDetails', name: 'a' });
    expect(last('copyDetails')?.details?.files).toEqual([
      expect.objectContaining({ path: 'x.ts', alsoIn: ['b'] }),
    ]);
    await say({ type: 'run', command: 'mergeCopy', copyName: 'a' });
    expect(commands).toContainEqual([
      'vscode-snapshots.mergeCopy',
      { copyName: 'a', relativePath: undefined },
    ]);
  });

  it('only lets the page load its own files', () => {
    const { view, open } = harness([]);
    open();
    const { html } = view.webview;
    expect(html).toContain("default-src 'none'");
    expect(html).not.toContain('unsafe-inline');
    expect(html).toMatch(/<script nonce="[^"]{20,}" src="\/ext\/dist\/panel/);
  });
});
