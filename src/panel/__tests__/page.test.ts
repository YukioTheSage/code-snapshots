/** @jest-environment jsdom */
import type {
  CopyState,
  FromPage,
  ListState,
  SnapshotState,
  ToPage,
} from '../messages';
import { changeBlocks } from '../rows';

const said: FromPage[] = [];
let state: unknown;

jest.mock('@vscode/codicons/dist/codicon.css', () => ({}), { virtual: true });
jest.mock('../main.css', () => ({}), { virtual: true });

const find = (selector: string) =>
  document.querySelector<HTMLElement>(selector) as HTMLElement;
const all = (selector: string) => [
  ...document.querySelectorAll<HTMLElement>(selector),
];
const names = () => all('.first-line .name').map((name) => name.textContent);
const press = (key: string, more: KeyboardEventInit = {}) =>
  document.activeElement?.dispatchEvent(
    new KeyboardEvent('keydown', { key, bubbles: true, ...more }),
  );
const click = (selector: string, more: MouseEventInit = {}) =>
  find(selector).dispatchEvent(
    new MouseEvent('click', { bubbles: true, ...more }),
  );

function snapshot(id: string, more: Partial<SnapshotState> = {}) {
  return {
    id,
    name: `Name of ${id}`,
    time: '9:00',
    fullTime: 'Friday at 9:00',
    changes: { added: 0, modified: 0, deleted: 0 },
    tags: [],
    isCurrent: false,
    isFavorite: false,
    isAutomatic: false,
    isSelective: false,
    damaged: 0,
    ...more,
  };
}

function tell(data: ToPage): void {
  window.dispatchEvent(new MessageEvent('message', { data }));
}

function show(groups: [string, SnapshotState[]][], more = {}): void {
  const filter = {
    text: '',
    favorites: false,
    hideAutomatic: false,
    more: [],
  };
  const list: ListState = {
    status: 'ready',
    total: groups.flatMap(([, snapshots]) => snapshots).length,
    filter,
    groups: groups.map(([name, snapshots]) => ({ name, snapshots })),
    ...more,
  };
  tell({ type: 'list', list });
}

beforeAll(async () => {
  Object.assign(globalThis, {
    acquireVsCodeApi: () => ({
      postMessage: (message: FromPage) => said.push(message),
      getState: () => state,
      setState: (next: unknown) => (state = next),
    }),
  });
  Element.prototype.scrollIntoView = jest.fn();
  await import('../main');
});

beforeEach(() => {
  said.length = 0;
});

describe('the page in the sidebar', () => {
  it('says when it is ready, and shows names as text only', () => {
    show([['Today', [snapshot('a', { name: '<img src=x>' })]]]);
    expect(names()).toEqual(['<img src=x>']);
    expect(document.querySelector('img')).toBeNull();
  });

  it('says in words what colors and icons say', () => {
    show([
      [
        'Today',
        [
          snapshot('a', {
            isCurrent: true,
            isFavorite: true,
            changes: { added: 0, modified: 2, deleted: 1 },
            tags: ['wip'],
            damaged: 1,
          }),
        ],
      ],
    ]);
    expect(find('.group').getAttribute('aria-label')).toBe('Today, 1 snapshot');
    expect(find('.snapshot').getAttribute('aria-label')).toBe(
      'Name of a, Friday at 9:00, your files are here, favorite, 1 damaged file, 2 modified, 1 deleted, tags wip',
    );
    expect(find('.size').textContent).toBe('3 files');
  });

  it('opens only the first groups of a long history', () => {
    const many = Array.from({ length: 50 }, (_, i) => snapshot(`n${i}`));
    show([
      ['Today', many],
      ['May', [snapshot('old')]],
    ]);
    expect(names()).toHaveLength(50);
    all('.group')[1].click();
    expect(names()).toHaveLength(51);
    all('.group')[1].click();
    expect(names()).toHaveLength(50);
  });

  it('opens a snapshot with a click, and its files run commands', () => {
    show([['Today', [snapshot('a'), snapshot('b')]]]);
    click('[data-key="a"]');
    expect(said).toContainEqual({ type: 'details', id: 'a' });
    expect(said).toContainEqual({ type: 'select', ids: ['a'] });
    tell({
      type: 'details',
      id: 'a',
      details: {
        files: [
          { path: 'src/x.ts', status: 'modified', linesAdded: 3 },
          { path: 'y.ts', status: 'deleted' },
        ],
        total: 2,
        facts: [{ icon: 'note', text: 'a note' }],
      },
    });
    expect(find('.fact').textContent).toBe('a note');
    const [changed, deleted] = all('.details .file');
    expect(changed.getAttribute('aria-label')).toBe(
      'x.ts, modified, in src, 3 lines added',
    );
    // There is nothing to restore in a deleted one.
    expect(deleted.querySelector('[data-action="restoreFile"]')).toBeNull();
    changed.click();
    expect(said.pop()).toEqual({
      type: 'run',
      command: 'showFileChange',
      snapshotId: 'a',
      relativePath: 'src/x.ts',
    });
    click('[data-key="a"]');
    expect(all('.details')).toHaveLength(0);
  });

  it('can be used with the keyboard like the lists of VS Code', () => {
    show([['Today', [snapshot('a'), snapshot('b'), snapshot('c')]]]);
    find('.group').focus();
    const at = () => (document.activeElement as HTMLElement).dataset.key;
    press('ArrowDown');
    expect(at()).toBe('a');
    press('ArrowRight');
    expect(find('[data-key="a"]').getAttribute('aria-expanded')).toBe('true');
    expect(at()).toBe('a');
    press('ArrowLeft');
    press('ArrowLeft');
    expect(at()).toBe('group:Today');
    press('End');
    expect(at()).toBe('c');
    press('F2');
    expect(said.pop()).toMatchObject({
      command: 'renameSnapshot',
      snapshotId: 'c',
    });
    press('Delete');
    expect(said.slice(-2)).toEqual([
      { type: 'select', ids: ['c'] },
      { type: 'run', command: 'deleteSnapshot', snapshotId: 'c' },
    ]);
    // Only one row is reached with Tab.
    expect(all('.tree [tabindex="0"]')).toHaveLength(1);
  });

  it('selects several, and keeps them for the menu on one of them', () => {
    show([['Today', [snapshot('a'), snapshot('b'), snapshot('c')]]]);
    click('[data-key="a"]');
    click('[data-key="c"]', { shiftKey: true });
    expect(said.pop()).toEqual({ type: 'select', ids: ['a', 'b', 'c'] });
    const row = find('[data-key="b"]');
    row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
    expect(said).not.toContainEqual({ type: 'select', ids: ['b'] });
    expect(JSON.parse(find('.tree').dataset.vscodeContext ?? '')).toMatchObject(
      { severalSelected: true },
    );
    // The menu needs the row it was opened on to stay in the page.
    expect(row.isConnected).toBe(true);
    click('[data-key="a"]');
  });

  it('forgets selected snapshots that are gone', () => {
    show([['Today', [snapshot('a')]]]);
    click('[data-key="a"]');
    show([['Today', [snapshot('z')]]]);
    expect(said).toContainEqual({ type: 'select', ids: [] });
  });

  it('empties the field only when the snapshot was saved', () => {
    const draft = find('#draft') as HTMLInputElement;
    draft.value = 'Fix #cart';
    draft.dispatchEvent(new Event('input'));
    const save = () =>
      find('.composer').dispatchEvent(
        new Event('submit', { cancelable: true, bubbles: true }),
      );
    save();
    save();
    expect(said).toEqual([
      { type: 'take', text: 'Fix #cart', isFavorite: false },
    ]);
    tell({ type: 'taken', saved: false });
    expect(draft.value).toBe('Fix #cart');
    expect(find('.spoken').textContent).toBe('Nothing changed');
    tell({ type: 'taken', saved: true });
    expect(draft.value).toBe('');
    expect(state).toMatchObject({ draft: '' });
  });

  it('shows what is in no snapshot yet', () => {
    const since = { id: 'a', name: 'Full' };
    const file = { path: 'src/x.ts', status: 'added' as const };
    tell({
      type: 'pending',
      pending: { since, files: [file], total: 1, unsaved: 2 },
    });
    expect(find('.pending-toggle').textContent).toBe(
      '1 file changed since Full',
    );
    expect(find('.unsaved').textContent).toContain('2 open files not saved');
    click('.pending-toggle');
    click('.pending .file');
    expect(said.pop()).toEqual({
      type: 'run',
      command: 'compareFileWithWorkspace',
      snapshotId: 'a',
      relativePath: 'src/x.ts',
    });
    tell({
      type: 'pending',
      pending: { since, files: [], total: 0, unsaved: 0 },
    });
    expect(find('.pending').textContent).toBe('Everything is in a snapshot');
  });

  it('offers a way out when nothing matches the filter', () => {
    show([], {
      total: 3,
      filter: { text: 'x', favorites: false, hideAutomatic: false, more: [] },
    });
    expect(find('.filter-more').textContent).toContain('0 of 3');
    click('.welcome .primary');
    expect(said.pop()).toMatchObject({ command: 'clearAllFilters' });
  });
});

describe('the copies for agents', () => {
  const copy = (name: string, more: Partial<CopyState> = {}): CopyState => ({
    name,
    path: `/copies/${name}`,
    changed: 0,
    newInProject: 0,
    agents: [],
    conflicts: [],
    ...more,
  });
  const showCopies = (...copies: CopyState[]) =>
    tell({ type: 'copies', copies: { copies } });

  it('always has the button to make one', () => {
    show([['Today', [snapshot('a')]]]);
    showCopies();
    expect(find('.copies').textContent).toBe('Copies for Agents');
    click('.copies [data-action="newCopy"]');
    expect(said.pop()).toMatchObject({ command: 'newCopy' });
  });

  it('says what was done, by whom, and what is wrong', () => {
    showCopies(
      copy('login', { changed: 2, newInProject: 1, agents: ['Codex'] }),
      copy('cart', { doing: 'Claude Code: npm test', changed: 1 }),
      copy('old', { problem: 'The folder is gone' }),
    );
    expect(all('.copy').map((row) => row.getAttribute('aria-label'))).toEqual([
      'Copy login, Codex, 2 files, 1 new in project',
      'Copy cart, an agent is at work, Claude Code: npm test, 1 file',
      'Copy old, The folder is gone',
    ]);
    // Nothing but removing works on a broken one.
    const last = all('.copy')[2];
    expect(last.querySelector('[data-action="mergeCopy"]')).toBeNull();
    expect(JSON.parse(last.dataset.vscodeContext ?? '')).toMatchObject({
      webviewSection: 'brokenCopy',
      copyName: 'old',
    });
    click('[data-copy="login"] [data-action="mergeCopy"]');
    expect(said.pop()).toEqual({
      type: 'run',
      command: 'mergeCopy',
      copyName: 'login',
    });
  });

  it('shows the files of one, and which others changed them', () => {
    showCopies(copy('login', { changed: 2 }));
    const row = find('.copy');
    row.focus();
    press('Enter');
    expect(said.pop()).toEqual({ type: 'copyDetails', name: 'login' });
    // It was made again, and is still the one in use.
    expect(document.activeElement).toBe(find('.copy'));
    const file = { status: 'modified' as const, alsoIn: [] };
    tell({
      type: 'copyDetails',
      name: 'login',
      details: {
        total: 2,
        files: [
          { ...file, path: 'src/a.ts', agents: ['Codex'], alsoIn: ['cart'] },
          { ...file, path: 'b.ts', agents: ['Claude Code'] },
        ],
      },
    });
    expect(
      all('.copy-details .file').map((one) => one.getAttribute('aria-label')),
    ).toEqual([
      'a.ts, modified, in src, by Codex, also in cart',
      'b.ts, modified, by Claude Code',
    ]);
    click('.copy-details .file');
    expect(said.pop()).toEqual({
      type: 'run',
      command: 'showCopyFileChange',
      copyName: 'login',
      relativePath: 'src/a.ts',
    });
    showCopies();
    expect(all('.copy-details')).toHaveLength(0);
    expect(state).toMatchObject({ openCopies: [] });
  });

  it('offers what can be chosen in each kind of conflict', () => {
    showCopies(
      copy('login', {
        conflicts: [
          { path: 'a.ts' },
          { path: 'gone.ts', deletedIn: 'copy' },
          { path: 'kept.ts', deletedIn: 'project' },
        ],
      }),
    );
    tell({ type: 'revealCopy', name: 'login' });
    const choices = all('.conflict').map((row) =>
      [...row.querySelectorAll<HTMLElement>('.link')].map((button) => [
        button.textContent,
        button.dataset.action,
      ]),
    );
    expect(choices).toEqual([
      [
        ["Keep copy's", 'keepCopyVersion'],
        ["Keep project's", 'keepProjectVersion'],
      ],
      [
        ['Keep file', 'keepProjectVersion'],
        ['Delete file', 'keepCopyVersion'],
      ],
      [
        ['Keep file', 'keepCopyVersion'],
        ['Delete file', 'keepProjectVersion'],
      ],
    ]);
    all('.conflict .link')[3].click();
    expect(said.pop()).toEqual({
      type: 'run',
      command: 'keepCopyVersion',
      copyName: 'login',
      relativePath: 'gone.ts',
    });
  });

  it('says which copy the other version is from', () => {
    showCopies(
      copy('login', {
        conflicts: [
          { path: 'a.ts', from: 'search' },
          { path: 'gone.ts', from: 'search', deletedIn: 'other' },
        ],
      }),
    );
    tell({ type: 'revealCopy', name: 'login' });
    expect(all('.conflict-reason')[1].textContent).toBe(
      'Deleted in copy search, changed in this copy',
    );
    expect(all('.conflict .link').map((link) => link.textContent)).toEqual([
      "Keep copy's",
      "Take search's",
      'Keep file',
      'Delete file',
    ]);
    all('.conflict .link')[3].click();
    expect(said.pop()).toMatchObject({ command: 'keepProjectVersion' });
  });

  it('shows only itself in a window with a copy', () => {
    tell({
      type: 'copies',
      copies: { copyOf: '/code/shop', copies: [copy('login')] },
    });
    expect(find('.copies-head').textContent).toBe('This folder is a copy');
    expect(all('.copies [data-action="newCopy"]')).toHaveLength(0);
    expect(all('.copy')).toHaveLength(1);
  });
});

describe('the size of a snapshot', () => {
  it.each([
    [{ added: 0, modified: 0, deleted: 0 }, ''],
    [{ added: 1, modified: 0, deleted: 0 }, 'a'],
    [{ added: 0, modified: 3, deleted: 0 }, 'mm'],
    [{ added: 1, modified: 1, deleted: 1 }, 'amd'],
    [{ added: 1, modified: 60, deleted: 0 }, 'ammmm'],
    [{ added: 30, modified: 30, deleted: 0 }, 'aaamm'],
  ])('%j is %s', (changes, letters) => {
    expect(changeBlocks(changes).map((kind) => kind[0])).toEqual([...letters]);
  });
});
