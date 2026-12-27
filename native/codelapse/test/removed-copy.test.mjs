// The same for copies as for worktrees, which also work without git.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { root, windows } from './engine.mjs';
import { put, repository, tree } from './repository.mjs';

const DAY = 24 * 60 * 60 * 1000;
const check = (name, body, options = {}) =>
  test(name, options, (t) => {
    const w = repository(t);
    w.copy = (...args) => w.ok('copy', ...args);
    body(w, t);
  });
const fails = (w, ...args) => {
  const { code, out } = w.run(['copy', ...args]);
  assert.equal(code, 1, JSON.stringify(out));
  return out.error;
};
const at = (name) => `main-copies/${name}`;
/** All files but those of the store. */
const files = (w, name) =>
  tree(w.at(at(name))).filter((line) => !line.startsWith('.snapshots'));
const removed = (w) => w.copy('list').removed;

for (const git of [true, false]) {
  check(`ignored files come back, ${git ? 'with' : 'without'} git`, (w) => {
    if (!git) {
      w.remove('.git');
      w.write('package.json', '{}');
    }
    w.copy('add', 'one');
    put(w, at('one'), '.env', 'mine\n');
    put(w, at('one'), 'node_modules/out/ai.json', '{}');
    fs.mkdirSync(w.at(at('one'), 'node_modules/empty'));
    if (!windows) fs.chmodSync(w.at(at('one'), '.env'), 0o600);
    const before = files(w, 'one');
    const gone = w.copy('remove', 'one');
    const only = ['.env', 'node_modules/out/ai.json'];
    assert.deepEqual(gone.kept.onlyHere, only);
    assert.match(gone.message, /Undo with: codelapse copy restore one/);
    assert.deepEqual(w.copy('list').copies, []);
    assert.ok(!fs.existsSync(w.at(at('one'))));

    // Only what is nowhere else takes up room.
    const place = w.at('main-copies/.codelapse-removed');
    const [id] = fs.readdirSync(place).filter((name) => name !== '.gitignore');
    const left = tree(path.join(place, id, 'files'));
    const mine = left.filter(
      (line) => !line.startsWith('.snapshots') && !line.endsWith('/'),
    );
    assert.deepEqual(mine.map((line) => line.split(' ')[0]), only);
    if (!windows) {
      assert.equal(fs.statSync(path.join(place, id)).mode & 0o777, 0o700);
    }

    const back = w.copy('restore');
    assert.deepEqual([back.name, back.path], ['one', w.at(at('one'))]);
    assert.deepEqual(files(w, 'one'), before);
    assert.deepEqual(fs.readdirSync(w.at('main-copies')), ['one']);
    assert.deepEqual(removed(w), []);
  });
}

check('nothing is kept if nothing is only there', (w) => {
  w.write('.env', 'main\n');
  w.write('.worktreeinclude', '.env\n');
  w.copy('add', 'one');
  assert.equal(w.copy('remove', 'one').kept, undefined);
  assert.ok(!fs.existsSync(w.at('main-copies')));
  assert.match(fails(w, 'restore'), /No removed copy is kept/);
});

check('work can still be merged after a copy came back', (w) => {
  w.copy('add', 'one');
  put(w, at('one'), 'a.txt', 'first\n');
  w.copy('merge', 'one');
  put(w, at('one'), 'a.txt', 'second\n');
  put(w, at('one'), 'new.txt', 'new\n');
  fs.rmSync(w.at(at('one'), 'empty'));
  assert.match(fails(w, 'remove', 'one'), /which you can undo for 30 days/);
  const before = files(w, 'one');
  const gone = w.copy('remove', 'one', '--force');
  assert.deepEqual(gone.kept.onlyHere, ['a.txt', 'empty', 'new.txt']);

  // Nothing in the project can take away what is kept.
  w.write('a.txt', 'first\nand more in the project\n');
  w.create('later');
  for (const id of w.list()) w.ok('snapshot', 'delete', id);
  w.ok('store', 'cleanup');

  w.copy('restore', 'one');
  assert.deepEqual(files(w, 'one'), before);
  const { copies } = w.copy('list');
  assert.deepEqual(copies[0].changed, ['a.txt', 'empty', 'new.txt']);
  w.write('a.txt', 'first\n');
  const { changes } = w.copy('merge', 'one');
  assert.deepEqual(changes, {
    added: ['new.txt'],
    modified: ['a.txt'],
    deleted: ['empty'],
  });
  assert.equal(w.read('a.txt'), 'second\n');
});

check('files that no snapshot can hold are kept too', (w) => {
  w.config({ maxFileBytes: 1000 });
  w.copy('add', 'one');
  put(w, at('one'), 'large.bin', 'x'.repeat(5000));
  if (!root && !windows) {
    fs.chmodSync(put(w, at('one'), 'closed.txt', 'x'), 0);
  }
  w.copy('remove', 'one', '--force');
  w.copy('restore', 'one');
  assert.equal(fs.statSync(w.at(at('one'), 'large.bin')).size, 5000);
  if (!root && !windows) {
    assert.equal(fs.statSync(w.at(at('one'), 'closed.txt')).mode & 0o777, 0);
  }
});

check('the name or the place may be taken', (w) => {
  w.copy('add', 'one');
  put(w, at('one'), '.env', 'old\n');
  w.copy('remove', 'one');
  w.copy('add', 'one');
  assert.match(fails(w, 'restore', 'one'), /Give this one another name with --as/);
  assert.match(fails(w, 'restore', 'one', '--as', 'two'), /--path/);
  const back = w.copy('restore', 'one', '--as', 'two', '--path', '../main-copies/two');
  assert.equal(back.name, 'two');
  assert.equal(fs.readFileSync(w.at(at('two'), '.env'), 'utf8'), 'old\n');
  assert.deepEqual(w.copy('list').copies.map(({ name }) => name), ['one', 'two']);
  assert.notEqual(back.port, w.copy('list').copies[0].port);
  assert.match(fails(w, 'restore', 'one', '--path', 'inside'), /cannot be inside|No removed/);
});

check('they go after 30 days, at once with forget, or never come', (w) => {
  for (const name of ['old', 'new', 'one']) {
    w.copy('add', name);
    put(w, at(name), '.env', name);
  }
  w.copy('remove', 'old');
  const file = w.path('.snapshots/store/copies');
  const list = JSON.parse(fs.readFileSync(file, 'utf8'));
  list.removed[0].removedAt -= 30 * DAY + 1000;
  fs.writeFileSync(file, JSON.stringify(list));
  w.copy('remove', 'new');
  assert.deepEqual(removed(w).map(({ name }) => name), ['new']);
  assert.match(fails(w, 'forget', 'old'), /There are: new/);
  w.copy('forget', 'new');
  assert.equal(w.copy('remove', 'one', '--no-backup').kept, undefined);
  assert.ok(!fs.existsSync(w.at('main-copies')));
});

check('a list from a stranger names no other folder', (w) => {
  w.copy('add', 'one');
  put(w, at('one'), '.env', 'mine\n');
  w.copy('remove', 'one');
  fs.mkdirSync(w.at('precious'));
  fs.writeFileSync(w.at('precious', 'files'), 'keep');
  const file = w.path('.snapshots/store/copies');
  const list = JSON.parse(fs.readFileSync(file, 'utf8'));
  list.removed[0].place = w.at('precious');
  list.removed[0].removedAt = 0;
  fs.writeFileSync(file, JSON.stringify(list));
  assert.match(fails(w, 'list'), /damaged/);
  assert.ok(fs.existsSync(w.at('precious', 'files')));
});

// ---- .worktreeinclude ----

const included = (w, name) =>
  tree(w.at(at(name)))
    .filter((line) => !line.startsWith('.snapshots') && !line.endsWith('/'))
    .map((line) => line.split(' ')[0]);

check('patterns mean the same as for worktrees', (w) => {
  w.write('.gitignore', '*.log\n.env\nnode_modules\ndata/\ncfg/local*\n!keep.log\n');
  w.write('cfg/shared.json', '{}');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const ignored = [
    '.env',
    'sub/.env',
    'sub/a.log',
    'data/x.json',
    'data/deep/y.json',
    'data/deep/z.txt',
    'cfg/local.json',
    'cfg/local.d/one',
    'node_modules/a/.env',
    'node_modules/a/index.js',
    'packages/p/node_modules/b/.env',
  ];
  for (const file of ignored) w.write(file, `${file}\n`);
  const patterns = [
    '.env',
    '/.env',
    'data/',
    'data/deep/*.json',
    '**/*.json',
    '*.log\n!a.log',
    'node_modules',
    'node_modules/a',
    'data\n!data/deep',
    'cfg',
    'cfg/local.d',
    '# only a comment\n\n',
    'a.txt',
    '*',
  ];
  patterns.forEach((text, i) => {
    w.write('.worktreeinclude', `${text}\n`);
    w.wt('add', `../w${i}`);
    w.copy('add', `c${i}`);
    const wanted = tree(w.at(`w${i}`))
      .filter((line) => !line.endsWith('/'))
      .map((line) => line.split(' ')[0]);
    const found = included(w, `c${i}`);
    // It is new, so only the copy has it.
    assert.deepEqual(
      found.filter((file) => file !== '.worktreeinclude'),
      wanted,
      text,
    );
    assert.equal(
      found.includes('node_modules/a/.env'),
      found.includes('node_modules/a/index.js'),
    );
  });
});

check('without git, and together with --include', (w) => {
  w.remove('.git');
  w.write('package.json', '{}');
  w.write('.env', 'x');
  w.write('node_modules/a.js', 'x');
  w.write('.worktreeinclude', '.env\n');
  const added = w.copy('add', 'one', '--include', 'node_modules');
  assert.deepEqual(added.included.sort(), ['.env', 'node_modules']);
  assert.equal(added.warnings, undefined);
});

check('.snapshotignore decides what is left out, if there is one', (w) => {
  w.write('.snapshotignore', 'secret\n');
  w.write('secret', 'x');
  w.write('.env', 'x');
  w.write('.worktreeinclude', 'secret\n.env\n');
  // Snapshots have .env here, so the copy gets it anyway.
  assert.deepEqual(w.copy('add', 'one').included, ['secret']);
  assert.ok(fs.existsSync(w.at(at('one'), '.env')));
});

check('a copy made in advance gets what was named since', (w) => {
  w.write('.env', 'x');
  w.copy('prepare');
  w.write('.worktreeinclude', '.env\n*.log\n');
  w.write('a.log', 'one');
  let added = w.copy('add', 'one');
  assert.deepEqual([added.fromSpare, added.included], [true, ['.env', 'a.log']]);
  assert.ok(fs.existsSync(w.at(at('one'), 'a.log')));
  w.copy('tidy');
  w.write('a.log', 'two');
  added = w.copy('add', 'two');
  assert.equal(added.fromSpare, true);
  assert.equal(fs.readFileSync(w.at(at('two'), 'a.log'), 'utf8'), 'two');
});

check(
  'links are not followed out of the project',
  (w) => {
    fs.mkdirSync(w.at('outside'));
    fs.writeFileSync(w.at('outside', '.env'), 'theirs');
    fs.symlinkSync(w.at('outside'), w.path('data.log'));
    w.write('.worktreeinclude', '.env\n*.log\n');
    w.copy('add', 'one');
    assert.ok(fs.lstatSync(w.at(at('one'), 'data.log')).isSymbolicLink());
    assert.ok(!fs.existsSync(w.at(at('one'), '.env')));
    w.copy('remove', 'one', '--no-backup');
    assert.ok(fs.existsSync(w.at('outside', '.env')));
  },
  { skip: windows },
);

check('work that went from copy to copy is still known after both were removed', (w) => {
  const text = (line) => `1\n2\n${line}\n4\n5\n`;
  w.write('shared.txt', text('3'));
  w.copy('add', 'one');
  w.copy('add', 'two');
  put(w, at('one'), 'shared.txt', text('three'));
  w.copy('take', 'one', '--copy', 'two');
  put(w, at('two'), 'shared.txt', text('three and more'));
  for (const name of ['one', 'two']) w.copy('remove', name, '--force');
  assert.deepEqual(w.copy('list').copies, []);
  for (const name of ['one', 'two']) w.copy('restore', name);
  for (const name of ['one', 'two']) w.copy('merge', name);
  assert.equal(w.read('shared.txt'), text('three and more'));
});
