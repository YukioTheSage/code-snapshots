// What a cloned repository, another branch or a folder above the project must
// not be able to do.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

const STORE = '.snapshots/store';
const noLinks = { skip: windows && 'links need special rights on Windows' };

function git(w, ...args) {
  const { status, stderr } = spawnSync('git', args, {
    cwd: w.dir,
    encoding: 'utf8',
  });
  assert.equal(status, 0, stderr);
}

/** The paths in a new snapshot. */
function saved(w) {
  const { files } = w.ok('files', 'list', w.create());
  const there = files.filter(({ status }) => status !== 'deleted');
  return there.map((file) => file.path).sort();
}

// ---- A journal from somebody else ----

const hash = (text) => createHash('sha256').update(text).digest('hex');
const file = (text) => ({ kind: 1, hash: hash(text) });
const nothing = { kind: 0 };

function journal(w, changes) {
  w.write(
    `${STORE}/restore.journal`,
    JSON.stringify({
      target: 'made up',
      previous: { id: '', sequence: 0 },
      deletes: [],
      writes: [],
      created: [],
      folders: [],
      ...changes,
    }),
  );
}

test('undoing a restore does not go through links', noLinks, (t) => {
  const w = workspace(t);
  const outside = workspace(t);
  w.write('evil', 'evil');
  w.write('other', 'other');
  w.write('dir/evil', 'evil');
  w.create();
  const { root } = JSON.parse(
    w.read(
      `${STORE}/snapshots/${fs.readdirSync(w.path(`${STORE}/snapshots`))[0]}`,
    ),
  );
  outside.write('mine/evil', 'evil');
  outside.write('mine/other', 'other');
  outside.write('mine/x.codelapse-tmp', 'x');
  fs.mkdirSync(outside.path('mine/empty'));
  const before = outside.files();
  fs.symlinkSync(outside.path('mine'), w.path('link'));

  const attacks = [
    { writes: [{ path: 'link/new', before: file('evil'), after: file('x') }] },
    { deletes: [{ path: 'link/new', before: file('evil'), after: nothing }] },
    {
      writes: [
        { path: 'link/other', before: file('evil'), after: file('other') },
      ],
    },
    { writes: [{ path: 'link/other', before: nothing, after: file('other') }] },
    { writes: [{ path: 'link/x', before: file('evil'), after: file('x') }] },
    { writes: [{ path: 'link/a/b', before: file('evil'), after: file('x') }] },
    { folders: ['link/empty'] },
    { created: [{ path: 'link', hash: root }] },
    { created: [{ path: 'link/.', hash: root }] },
  ];
  for (const attack of attacks) {
    journal(w, attack);
    w.run(['status']);
    assert.deepEqual(outside.files(), before, JSON.stringify(attack));
    assert.ok(outside.exists('mine/empty'));
    fs.rmSync(w.path(`${STORE}/restore.journal`), { force: true });
  }
  // The same without a link is undone, so these journals do say something.
  journal(w, attacks[0]);
  fs.rmSync(w.path('link'));
  w.ok('status');
  assert.equal(w.read('link/new'), 'evil');
});

test('a folder comes back where a link to the same files is', noLinks, (t) => {
  const w = workspace(t);
  w.write('a/b/c.txt', 'c');
  w.write('a/d.txt', 'd');
  const id = w.create();
  const before = w.files();
  fs.renameSync(w.path('a'), w.path('other'));
  fs.symlinkSync('other', w.path('a'));
  w.restore(id);
  assert.deepEqual(w.files(), before);
});

test('a store with links in it is refused', noLinks, (t) => {
  const w = workspace(t);
  const outside = workspace(t);
  outside.write('mine/a.txt', 'a');
  w.create();
  for (const name of ['tmp', 'packs', 'snapshots', 'search']) {
    const folder = w.path(`${STORE}/${name}`);
    fs.rmSync(folder, { recursive: true, force: true });
    fs.symlinkSync(outside.path('mine'), folder);
    const { code, out } = w.run(['snapshot', 'create', 'x']);
    assert.equal(code, 1);
    assert.match(out.error, /not a normal folder/);
    fs.rmSync(folder);
    fs.mkdirSync(folder);
  }
  assert.deepEqual(fs.readdirSync(outside.path('mine')), ['a.txt']);
});

// ---- Which folder is the project ----

test('the home folder is not taken for the project', (t) => {
  const w = workspace(t);
  // As it is on most computers, with .vscode for extensions.
  w.write('.vscode/extensions/x.json', '{}');
  w.write('work/notes/a.txt', 'a');
  w.write('work/app/.vscode/codelapse.json', '{}');
  w.write('work/app/src/b.txt', 'b');
  w.env = { HOME: w.dir, USERPROFILE: w.dir };
  const at = (folder) => {
    const there = Object.create(w, { dir: { value: w.path(folder) } });
    return there.ok('workspace', 'info').workspace;
  };
  const names = (info) => JSON.stringify(info).replaceAll('\\\\', '/');
  const home = w.dir.replaceAll('\\', '/');
  assert.ok(names(at('work/notes')).includes(`${home}/work/notes"`));
  assert.ok(names(at('work/app/src')).includes(`${home}/work/app"`));
  fs.mkdirSync(w.path('.git'));
  assert.ok(names(at('work/notes')).includes(`${home}/work/notes"`));

  // VS Code makes this folder for its own settings too.
  w.env = {};
  w.remove('.git');
  w.write('work/.vscode/settings.json', '{}');
  assert.ok(names(at('work/notes')).includes(`${home}"`));
});

// ---- What git ignores outside of the project folder ----

test('all ignore files of git count', (t) => {
  const top = workspace(t);
  const home = workspace(t);
  for (const name of ['HOME', 'USERPROFILE']) {
    top.env[name] = home.dir;
  }
  top.env.XDG_CONFIG_HOME = home.path('.config');
  git(top, 'init', '-q');
  for (const name of [
    'package.json',
    'keep.txt',
    'excluded',
    'global',
    'above',
    'only-here',
    'sub/anchored',
    'anchored',
  ]) {
    top.write(`apps/one/${name}`, name);
  }
  const w = Object.create(top, { dir: { value: top.path('apps/one') } });
  const all = saved(w);
  assert.equal(all.length, 8);
  const without = (...names) => all.filter((name) => !names.includes(name));

  top.write('.git/info/exclude', '# a comment\nexcluded\n');
  assert.deepEqual(saved(w), without('excluded'));
  home.write('.config/git/ignore', 'global\n');
  assert.deepEqual(saved(w), without('excluded', 'global'));
  top.write('.gitignore', 'above\n/apps/one/anchored\n/only-here\n');
  top.write('apps/.gitignore', '/one/only-here\n!excluded\n');
  assert.deepEqual(
    saved(w),
    without('global', 'above', 'anchored', 'only-here'),
  );

  // Another file is named in the settings, here through a second one.
  home.write('.gitconfig', '[user]\n\tname = x\n[include]\n\tpath = more\n');
  home.write('more', '[Core]\n\texcludesFile = "~/mine" ; for all\n');
  home.write('mine', 'keep.txt\n');
  assert.deepEqual(
    saved(w),
    without('keep.txt', 'above', 'anchored', 'only-here'),
  );

  // It still takes the place of all of these.
  w.write('.snapshotignore', 'global\n');
  assert.deepEqual(saved(w), without('global'));
});

test('a project that git ignores as a whole can be saved', (t) => {
  const top = workspace(t);
  git(top, 'init', '-q');
  top.write('.gitignore', '*\n!*.md\n.env\n/examples/\n');
  top.write('examples/one/package.json', '{}');
  top.write('examples/one/a.txt', 'a');
  top.write('examples/one/.env', 'secret');
  const w = Object.create(top, {
    dir: { value: top.path('examples/one') },
  });
  assert.deepEqual(saved(w), ['a.txt', 'package.json']);
});

test('the store stays out of git, also one from before', (t) => {
  const w = workspace(t);
  git(w, 'init', '-q');
  w.create();
  const untracked = () =>
    spawnSync('git', ['status', '--porcelain', '-uall'], {
      cwd: w.dir,
      encoding: 'utf8',
    }).stdout;
  assert.equal(untracked(), '?? package.json\n');
  w.remove(`${STORE}/.gitignore`);
  assert.match(untracked(), /\.snapshots/);
  w.create();
  assert.equal(untracked(), '?? package.json\n');
  // Somebody wants it in git.
  w.write(`${STORE}/.gitignore`, '');
  w.create();
  assert.equal(w.read(`${STORE}/.gitignore`), '');
});

// ---- Files that a snapshot left out ----

test('a restore keeps what a .snapshotignore of that time left out', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'one');
  w.write('private/key', 'only copy');
  w.write('.gitignore', 'b.txt\n');
  w.write('.snapshotignore', 'private/\n');
  const id = w.create();
  w.remove('.snapshotignore');
  w.write('.gitignore', '');
  w.write('a.txt', 'two');
  // The rules in .gitignore did not hold for that snapshot.
  w.write('b.txt', 'new');
  const out = w.restore(id);
  assert.equal(w.read('a.txt'), 'one');
  assert.equal(w.read('private/key'), 'only copy');
  assert.equal(w.exists('b.txt'), false);
  assert.deepEqual(out.skipped, [
    { path: 'private/key', reason: 'the snapshot ignored this file' },
  ]);
});

test('a restore keeps what git ignored at that time', (t) => {
  const w = workspace(t);
  git(w, 'init', '-q');
  w.write('.git/info/exclude', 'local.db\n');
  w.write('local.db', 'only copy');
  const id = w.create();
  w.write('.git/info/exclude', '');
  w.write('later.txt', 'x');
  // The rules survive a cleanup, which removes what nothing needs.
  w.ok('snapshot', 'delete', w.create());
  w.ok('store', 'cleanup');
  w.ok('store', 'verify');
  w.restore(id);
  assert.equal(w.read('local.db'), 'only copy');
  assert.equal(w.exists('later.txt'), false);
});

// ---- Limits ----

test('a lower limit does not delete the history by itself', (t) => {
  const w = workspace(t);
  const ids = [];
  const save = (...more) => {
    w.write('a.txt', `${ids.length}`);
    const out = w.ok('snapshot', 'create', `${ids.length}`, ...more);
    ids.push(out.snapshot.id);
    return out;
  };
  const favorite = save('--favorite').snapshot.id;
  for (let i = 0; i < 19; i++) {
    assert.equal(save().warning, undefined);
  }
  w.config({ maxSnapshots: 3 });
  for (const above of [18, 19]) {
    const out = save();
    assert.equal(out.keptAboveLimit, above);
    assert.match(out.warning, /limit of 3 .*store cleanup --to-limit/);
    assert.equal(out.deletedByLimit, undefined);
  }
  assert.deepEqual(w.list(), ids);

  // Back on the branch with the other limit.
  w.config({ maxSnapshots: 22 });
  assert.equal(save().deletedByLimit, 1);
  ids.splice(1, 1);
  assert.deepEqual(w.list(), ids);

  // A cleanup that is not asked to does not delete any either.
  w.config({ maxSnapshots: 3 });
  w.ok('store', 'cleanup');
  assert.deepEqual(w.list(), ids);
  assert.equal(w.ok('store', 'cleanup', '--to-limit').deletedByLimit, 19);
  assert.deepEqual(w.list(), [favorite, ...ids.slice(-2)]);
  w.ok('store', 'verify');
  assert.equal(save().deletedByLimit, 1);
});

test('nor does a lower limit of bytes', (t) => {
  const w = workspace(t);
  const save = () => {
    // It cannot be packed any smaller.
    const text = Array.from({ length: 2000 }, () => Math.random()).join();
    w.write('a.txt', text);
    return w.ok('snapshot', 'create', 'x');
  };
  for (let i = 0; i < 8; i++) {
    save();
  }
  w.config({ maxSnapshotStoreBytes: 1000 });
  assert.match(save().warning, /maxSnapshotStoreBytes/);
  assert.equal(w.list().length, 9);
  assert.equal(w.ok('store', 'cleanup', '--to-limit').deletedByLimit, 8);
  assert.equal(w.list().length, 1);
  assert.equal(save().deletedByLimit, 1);
});

// ---- What an AI model gets to read ----

test('files with secrets are not offered to an AI model', (t) => {
  const w = workspace(t);
  const secrets = ['.env', 'conf/.env.local', 'id_rsa', 'tls/server.key'];
  for (const name of secrets) {
    w.write(name, `SECRET of ${path.basename(name)}\n`.repeat(5));
  }
  w.write('a.ts', 'export function total() {\n  return 1;\n}\n');
  w.create();
  const data = JSON.stringify({ model: 'some-model', limit: 100 });
  const { result } = w.ok('api', 'getPiecesWithoutVector', '--data', data);
  const paths = result.pieces.map((piece) => piece.path);
  assert.ok(paths.includes('a.ts'));
  assert.equal(result.total, paths.length);
  assert.ok(!JSON.stringify(result).includes('SECRET'));
});

test('automatic snapshots go before those made by hand', (t) => {
  const w = workspace(t);
  w.config({ maxSnapshots: 4 });
  const save = (name, ...more) => {
    w.write('a.txt', name);
    return w.create(name, ...more);
  };
  const names = () =>
    w.ok('snapshot', 'list').snapshots.map((s) => s.description);
  save('hand 1');
  save('auto 1', '--tags', 'auto,timed');
  save('hand 2');
  save('auto 2', '--tags', 'auto');
  save('auto 3', '--tags', 'auto');
  assert.deepEqual(names().sort(), ['auto 2', 'auto 3', 'hand 1', 'hand 2']);
  save('hand 3');
  save('hand 4');
  assert.deepEqual(names().sort(), ['hand 1', 'hand 2', 'hand 3', 'hand 4']);
  save('auto 4', '--tags', 'auto');
  assert.deepEqual(names().sort(), ['auto 4', 'hand 2', 'hand 3', 'hand 4']);
});

test('a folder with other files is not taken for snapshots', (t) => {
  const w = workspace(t);
  w.write('src/a.ts', 'a');
  w.write('src/store/index.ts', 'a');
  const refusal = /src \(snapshotLocation\): it holds other files/;
  const refused = (...args) => {
    const { code, out } = w.run([...args, '--json']);
    assert.equal(code, 1);
    assert.match(out.error, refusal);
  };
  refused('config', 'set', 'snapshotLocation', 'src');
  w.config({ snapshotLocation: 'src' });
  for (const args of [['create', 'x'], ['list']]) {
    refused('snapshot', ...args);
  }
  assert.deepEqual(fs.readdirSync(w.path('src/store')), ['index.ts']);

  // Empty, with leftovers, and with a store in it that is in use.
  fs.mkdirSync(w.path('saved/exports'), { recursive: true });
  w.write('saved/.gitignore', '*');
  w.config({ snapshotLocation: 'saved' });
  w.create();
  w.write('saved/notes.txt', 'mine');
  w.create();
  assert.equal(w.list().length, 2);
});

test('files with backup in their name are saved', (t) => {
  const w = workspace(t);
  const mine = ['app.backup-plan.md', 'db.backup-2024.sql', 'x.backup-notes/a'];
  mine.forEach((name) => w.write(name, 'mine'));
  w.write('a.txt', 'one');
  const id = w.create();
  w.write('a.txt', 'two');
  w.ok('files', 'restore', id, 'a.txt');
  const copy = fs.readdirSync(w.dir).find((name) => name.startsWith('a.txt.'));
  assert.match(copy, /^a\.txt\.backup-\d{4}-\d\d-\d\dT/);
  const next = w.create();
  const files = Object.keys(w.ok('snapshot', 'show', next).snapshot.files);
  assert.deepEqual(files.sort(), ['a.txt', ...mine, 'package.json'].sort());

  // A snapshot of an earlier version did not have them, and did not say so.
  w.write('late.backup-plan.md', 'mine');
  w.ok('snapshot', 'restore', id);
  assert.equal(w.read('late.backup-plan.md'), 'mine');
});
