// What scripts rely on today. Both engines must pass every test here.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { program, today, workspace } from './engine.mjs';

for (const engine of [program, today].filter(Boolean)) {
  const check = (name, body) =>
    test(`${engine.name}: ${name}`, (t) => body(workspace(t, engine), t));

  check('create answers with the snapshot', (w) => {
    w.write('a.txt', 'a\n');
    const { code, out } = w.run([
      'snapshot',
      'create',
      'first one',
      '--tags',
      'x, y',
      '--notes',
      'n',
      '--task-ref',
      'T-1',
      '--favorite',
      '--json',
    ]);
    assert.equal(code, 0);
    assert.equal(out.message, 'Snapshot "first one" created successfully');
    assert.match(out.snapshot.id, /^snapshot-\d+-[0-9a-f]{8}$/);
    assert.equal(typeof out.snapshot.timestamp, 'number');
    const { id, timestamp, ...rest } = out.snapshot;
    assert.deepEqual(rest, {
      description: 'first one',
      tags: ['x', 'y'],
      notes: 'n',
      taskReference: 'T-1',
      isFavorite: true,
      isSelective: false,
      selectedFiles: [],
    });
  });

  check('--silent prints nothing and the exit code still tells', (w) => {
    w.write('a.txt', 'a\n');
    const good = w.run(['snapshot', 'create', 'x', '--silent']);
    assert.deepEqual([good.code, good.out], [0, '']);
    const bad = w.run(['snapshot', 'restore', 'nope', '--silent']);
    assert.deepEqual([bad.code, bad.out], [1, '']);
  });

  check('list keeps order and applies its filters', (w) => {
    w.write('a.txt', 'a\n');
    const a = w.create('a', '--tags', 'one');
    const b = w.create('b', '--tags', 'one,two', '--favorite');
    const c = w.create('c');
    assert.deepEqual(w.list(), [a, b, c]);
    assert.deepEqual(w.list('--tags', 'one'), [a, b]);
    assert.deepEqual(w.list('--tags', 'one,two'), [b]);
    assert.deepEqual(w.list('--favorites'), [b]);
    assert.deepEqual(w.list('--since', '1h'), [a, b, c]);
    assert.equal(w.run(['snapshot', 'list', '--since', 'soon']).code, 1);
    assert.equal(w.ok('snap', 'ls').total, 3);
  });

  check('show holds every file as text', (w) => {
    w.write('a.txt', 'a\n');
    w.write('src/b.txt', 'b\n');
    const id = w.create();
    const { files } = w.ok('snapshot', 'show', id).snapshot;
    assert.equal(files['a.txt'].content, 'a\n');
    assert.equal(files['src/b.txt'].content, 'b\n');
    const one = w.ok('snapshot', 'show', id, '--content', 'a.txt');
    assert.deepEqual(one.fileContent, { filePath: 'a.txt', content: 'a\n' });
  });

  check('restore brings back changed and deleted files', (w) => {
    w.write('a.txt', 'one\n');
    w.write('src/b.txt', 'b\n');
    const first = w.create();
    w.write('a.txt', 'two\n');
    w.remove('src');
    w.create();
    const out = w.restore(first);
    assert.equal(out.message, `Snapshot ${first} restored successfully`);
    assert.equal(w.read('a.txt'), 'one\n');
    assert.equal(w.read('src/b.txt'), 'b\n');
  });

  check('restore can be limited to some files', (w) => {
    w.write('a.txt', 'one\n');
    w.write('b.txt', 'one\n');
    const first = w.create();
    w.write('a.txt', 'two\n');
    w.write('b.txt', 'two\n');
    w.create();
    w.restore(first, '--files', 'a.txt');
    assert.equal(w.read('a.txt'), 'one\n');
    assert.equal(w.read('b.txt'), 'two\n');
  });

  check('restore --backup saves the present state first', (w) => {
    w.write('a.txt', 'one\n');
    const first = w.create();
    w.write('a.txt', 'two\n');
    w.restore(first, '--backup');
    const ids = w.list();
    assert.equal(ids.length, 2);
    w.restore(ids[1]);
    assert.equal(w.read('a.txt'), 'two\n');
  });

  check('a selective snapshot restores only its own files', (w) => {
    w.write('a.txt', 'one\n');
    w.write('b.txt', 'one\n');
    const id = w.create('part', '--selective', '--files', 'a.txt');
    w.write('a.txt', 'two\n');
    w.write('b.txt', 'two\n');
    w.create();
    w.restore(id);
    assert.equal(w.read('a.txt'), 'one\n');
    assert.equal(w.read('b.txt'), 'two\n');
  });

  check('compare lists added and modified files with a diff', (w) => {
    w.write('a.txt', 'a\n');
    const first = w.create();
    w.write('a.txt', 'a\nc\n');
    w.write('new.txt', 'n\n');
    const second = w.create();
    const out = w.ok('snapshot', 'compare', first, second);
    assert.deepEqual(out.comparison.addedFiles, ['new.txt']);
    assert.deepEqual(out.comparison.modifiedFiles, ['a.txt']);
    assert.equal(
      out.comparison.diffs['a.txt'],
      `Index: a.txt\n${'='.repeat(
        67,
      )}\n--- a.txt\n+++ a.txt\n@@ -1,1 +1,2 @@\n a\n+c\n`,
    );
    assert.equal(out.summary.modifiedFiles, 1);
  });

  check('unknown IDs fail with a message and exit code 1', (w) => {
    w.write('a.txt', 'a\n');
    w.create();
    for (const args of [
      ['restore', 'nope'],
      ['show', 'nope'],
      ['delete', 'nope', '--force'],
    ]) {
      const { code, out } = w.run(['snapshot', ...args]);
      assert.equal(code, 1);
      assert.deepEqual(out, {
        success: false,
        error: 'Snapshot nope not found',
      });
    }
    assert.equal(w.run(['snapshot', 'bogus']).code, 1);
  });

  check('delete, status and part of an ID work', (w) => {
    w.write('a.txt', 'a\n');
    const first = w.create();
    w.write('a.txt', 'b\n');
    const second = w.create();
    const status = w.ok('status', '--json');
    assert.equal(status.totalSnapshots, 2);
    assert.equal(status.mode, 'standalone');
    assert.equal(status.workspace, w.dir);
    w.ok('snapshot', 'delete', second.slice(-8), '--yes');
    assert.deepEqual(w.list(), [first]);
  });

  check('navigate moves the position without touching files', (w) => {
    w.write('a.txt', 'one\n');
    const first = w.create();
    w.write('a.txt', 'two\n');
    w.create();
    const out = w.ok('snapshot', 'navigate', 'previous');
    assert.equal(out.message, 'Navigated to previous snapshot');
    assert.equal(out.navigation.id, first);
    assert.equal(w.ok('status', '--json').currentSnapshot, first);
    assert.equal(w.read('a.txt'), 'two\n');
    assert.equal(w.run(['snapshot', 'navigate', 'sideways']).code, 1);
  });

  check('files list and files show', (w) => {
    w.write('a.txt', 'a\n');
    const id = w.create();
    const list = w.ok('files', 'list', id, '--json');
    const file = list.files.find((f) => f.path === 'a.txt');
    assert.equal(file.size, 2);
    assert.equal(list.totalFiles, list.files.length);
    const shown = w.ok('files', 'show', id, 'a.txt', '--json');
    assert.equal(shown.content, 'a\n');
    assert.equal(shown.file.path, 'a.txt');
  });

  check('ignored files are not saved', (w) => {
    w.write('.gitignore', '*.log\n/out/\n');
    w.write('x.log', 'x');
    w.write('out/a', 'x');
    w.write('node_modules/m/index.js', 'x');
    w.write('a.txt', 'a\n');
    const { files } = w.ok('snapshot', 'show', w.create()).snapshot;
    assert.deepEqual(Object.keys(files).sort(), [
      '.gitignore',
      'a.txt',
      'package.json',
    ]);
  });
}
