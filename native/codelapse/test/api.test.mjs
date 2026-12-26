// The same work through JSON: api, batch, serve and watch.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const call = (w, method, data) =>
  w.run(['api', method, ...(data ? ['--data', JSON.stringify(data)] : [])]);
const api = (w, method, data) => {
  const { code, out } = call(w, method, data);
  assert.equal(code, 0, JSON.stringify(out));
  return out.result;
};

/** A running command: lines in, parsed lines out. */
function running(t, w, ...args) {
  const [file, ...first] = w.engine.command;
  const options = { ...w.options({}), timeout: undefined };
  const child = spawn(file, [...first, ...args], options);
  w.children.push(child);
  const lines = createInterface({ input: child.stdout })[
    Symbol.asyncIterator
  ]();
  return {
    child,
    closed: new Promise((resolve) => child.on('close', resolve)),
    next: async () => JSON.parse((await lines.next()).value),
  };
}

test('api: a snapshot from start to end', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'one\n');
  const { snapshot } = api(w, 'takeSnapshot', {
    description: 'first',
    // A command line could not say this.
    tags: ['with, comma', 'b'],
    isFavorite: true,
    selectedFiles: [],
  });
  assert.deepEqual(snapshot.tags, ['with, comma', 'b']);
  assert.equal(snapshot.isSelective, false);
  const { id } = snapshot;
  const listed = api(w, 'getSnapshots', { filter: { tag: 'b' } });
  assert.deepEqual(
    listed.map((s) => s.id),
    [id],
  );
  const range = (from) =>
    api(w, 'filterSnapshots', { dateRange: { from } }).filteredCount;
  assert.equal(range(snapshot.timestamp), 1);
  assert.equal(range(snapshot.timestamp + 1), 0);
  assert.equal(api(w, 'getSnapshot', id).id, id);
  const history = api(w, 'getHistory');
  assert.deepEqual(history.snapshots, api(w, 'getSnapshots'));
  const { currentSnapshot } = api(w, 'getStatus');
  assert.equal(history.currentSnapshot, currentSnapshot);
  const file = { snapshotId: id, filePath: 'a.txt' };
  assert.equal(api(w, 'getSnapshotFileContent', file), 'one\n');
  assert.deepEqual(api(w, 'getSnapshotChanges', { id }).modified, []);
  w.write('a.txt', 'two\n');
  api(w, 'updateSnapshotMetadata', {
    id,
    updates: { isFavorite: false, notes: 'n' },
  });
  assert.equal(api(w, 'getSnapshot', { id }).isFavorite, false);
  api(w, 'restoreSnapshot', { id, options: { createBackupSnapshot: true } });
  assert.equal(w.read('a.txt'), 'one\n');
  api(w, 'deleteSnapshot', { id });
  assert.equal(api(w, 'getStatus').totalSnapshots, 1);
});

test('api: the lines of a text that changed since a snapshot', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'one\ntwo\nthree\nfour\nfive\n');
  w.write('b.bin', Buffer.from([0, 1, 2]));
  const snapshotId = w.create();
  const lines = (text, filePath = 'a.txt') =>
    api(w, 'getChangedLines', { snapshotId, filePath, text });
  assert.deepEqual(lines('one\ntwo\nthree\nfour\nfive\n'), {
    added: [],
    goneAfter: [],
  });
  // One line replaced, one gone, two new.
  assert.deepEqual(lines('one\n2\nthree\nfive\nsix\nseven'), {
    added: [
      [1, 2],
      [4, 6],
    ],
    goneAfter: [0, 2],
  });
  assert.deepEqual(lines('two\nthree\nfour\nfive\n').goneAfter, [-1]);
  assert.deepEqual(lines(''), { added: [], goneAfter: [-1] });
  assert.equal(lines('x', 'none.txt'), null);
  assert.equal(lines('x', 'b.bin'), null);
});

test('api: change counts and changed files agree with the lists', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'a');
  w.write('dir/b.txt', 'b');
  w.write('dir/deep/c.txt', 'c');
  const ids = [w.create()];
  w.write('a.txt', 'a2');
  w.remove('dir/deep');
  w.write('dir/deep', 'a file now');
  ids.push(w.create());
  const part = w.create('part', '--files', 'a.txt');
  w.remove('dir');
  w.write('dir/deep/c.txt', 'c');
  ids.push(w.create());
  const all = [...ids, part];

  const { counts } = api(w, 'getChangeCounts');
  assert.equal(Object.keys(counts).length, 4);
  for (const id of all) {
    const { added, modified, deleted } = api(w, 'getSnapshotChanges', { id });
    assert.deepEqual(counts[id], {
      added: added.length,
      modified: modified.length,
      deleted: deleted.length,
    });
  }
  const some = api(w, 'getChangeCounts', { ids: [part, 'unknown'] }).counts;
  assert.deepEqual(some, { [part]: counts[part] });
  assert.deepEqual(api(w, 'getChangeCounts', { ids: [] }).counts, {});

  const changes = api(w, 'getFileChanges');
  assert.deepEqual(changes.ids, ids);
  ids.forEach((id, i) => {
    const { added, modified, deleted } = api(w, 'getSnapshotChanges', { id });
    const found = Object.keys(changes.files).filter((path) =>
      changes.files[path].includes(i),
    );
    assert.deepEqual(found.sort(), [...added, ...modified, ...deleted].sort());
  });
});

test('api: an empty choice of files restores nothing', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'one\n');
  const id = w.create();
  w.write('a.txt', 'two\n');
  call(w, 'restoreSnapshot', { id, selectedFiles: [] });
  assert.equal(w.read('a.txt'), 'two\n');
});

test('api: a file that is not there, or not text, has no text', (t) => {
  const w = workspace(t);
  w.write('b.bin', Buffer.from([0, 255]));
  const snapshotId = w.create();
  const text = (filePath) =>
    api(w, 'getSnapshotFileContent', { snapshotId, filePath });
  assert.equal(text('b.bin'), null);
  assert.equal(text('no.txt'), null);
  assert.equal(text('package.json'), '{}\n');
});

test('api: a preview shows what a restore then does', (t) => {
  const w = workspace(t);
  w.write('same.txt', 's');
  w.write('changed.txt', 'old');
  w.write('gone/a.txt', 'a');
  w.write('gone/b.txt', 'b');
  const id = w.create();
  w.write('changed.txt', 'new');
  w.write('extra.txt', 'x');
  w.remove('gone');
  const before = w.files();
  const preview = () => api(w, 'previewRestore', { id }).changes;
  assert.deepEqual(preview(), {
    added: ['gone/a.txt', 'gone/b.txt'],
    modified: ['changed.txt'],
    deleted: ['extra.txt'],
  });
  assert.deepEqual(w.files(), before);
  assert.equal(w.list().length, 1);
  assert.deepEqual(
    api(w, 'previewRestore', { id, selectedFiles: ['changed.txt'] }).changes,
    { added: [], modified: ['changed.txt'], deleted: [] },
  );
  w.restore(id);
  assert.deepEqual(preview(), { added: [], modified: [], deleted: [] });
});

test('api: which snapshot the workspace is at', (t) => {
  const w = workspace(t);
  const current = () => api(w, 'getStatus').currentSnapshot;
  w.write('a.txt', '1');
  const all = w.create('all');
  const some = w.create('some', '--files', 'a.txt');
  w.write('a.txt', '2');
  const last = w.create('last');
  w.restore(all, '--files', 'a.txt');
  assert.equal(current(), last);
  w.restore(some);
  assert.equal(current(), null);
  w.restore(all);
  assert.equal(current(), all);
});

test('api: nothing new makes no snapshot when asked', (t) => {
  const w = workspace(t);
  const take = (more) =>
    api(w, 'takeSnapshot', { skipUnchanged: true, ...more }).snapshot;
  w.write('a.txt', '1');
  w.write('b.txt', '1');
  const first = take();
  assert.ok(first);
  assert.equal(take(), null);
  const only = { isSelective: true, selectedFiles: ['a.txt'] };
  assert.equal(take(only), null);
  w.write('b.txt', '2');
  assert.equal(take(only), null);
  w.write('a.txt', '2');
  assert.ok(take(only));
  assert.equal(take(only), null);
  assert.ok(take());
  assert.equal(take(), null);
  // Back at an older one, which is not the newest.
  w.restore(first.id);
  const count = w.list().length;
  assert.equal(take(), null);
  assert.equal(w.list().length, count);
});

test('api: values of every kind reach the settings', (t) => {
  const w = workspace(t);
  const set = (key, value) => api(w, 'setConfig', { key, value });
  set('maxSnapshots', 7);
  set('git.addCommitInfo', false);
  set('semanticSearch.provider', 'x');
  set('autoSnapshot.rules', [
    { pattern: 'a', intervalMinutes: 1, enabled: true },
  ]);
  const saved = JSON.parse(w.read('.vscode/codelapse.json'));
  assert.equal(saved.maxSnapshots, 7);
  assert.equal(saved.git.addCommitInfo, false);
  assert.equal(saved.autoSnapshot.rules[0].pattern, 'a');
  assert.equal(api(w, 'getConfig', { key: 'maxSnapshots' }).config, 7);
  const { rule } = api(w, 'updateAutoSnapshotRule', {
    ruleId: 'a',
    updates: { enabled: false },
  });
  assert.equal(rule.enabled, false);
});

test('api: what cannot be done says why', (t) => {
  const w = workspace(t);
  const error = (method, data) => {
    const { code, out } = call(w, method, data);
    assert.equal(code, 1);
    assert.equal(out.success, false);
    return out.error;
  };
  assert.match(error('noSuchMethod'), /not allowed/);
  assert.match(error('getSnapshot', {}), /"id"/);
  assert.match(error('getSnapshot', { id: 'nope' }), /nope/);
  assert.match(error('enhancedSearch', { query: 'x' }), /VS Code/);
  assert.match(w.run(['api', 'getStatus', '-d', '{']).out.error, /JSON/);
});

test('api: lists its methods', (t) => {
  const w = workspace(t);
  const { methods } = w.ok('api', '--list');
  const find = (name) => methods.find((method) => method.name === name);
  assert.deepEqual(find('compareSnapshots'), {
    name: 'compareSnapshots',
    command: 'snapshot compare',
    data: [
      { name: 'snapshotId1', required: true },
      { name: 'snapshotId2', required: true },
    ],
  });
  assert.deepEqual(find('searchSnapshots'), {
    name: 'searchSnapshots',
    needsExtension: true,
  });
  assert.equal(w.run(['api']).code, 1);
});

test('batch: runs all, reports each, and checks before it starts', (t) => {
  const w = workspace(t);
  const batch = (value) => {
    w.write('b.json', JSON.stringify(value));
    return w.run(['batch', 'b.json']);
  };
  const good = { method: 'takeSnapshot', data: { description: 'x' } };
  const { code, out } = batch({
    commands: [good, { method: 'getSnapshot', data: { id: 'no' } }, good],
  });
  assert.equal(code, 1);
  assert.deepEqual([out.success, out.total, out.failed], [false, 3, 1]);
  assert.deepEqual(
    out.results.map((r) => r.success),
    [true, false, true],
  );
  assert.deepEqual(out.results[0].command, good);
  assert.equal(batch([good]).code, 0);
  assert.equal(w.list().length, 3);
  assert.match(batch([good, { method: 'nope' }]).out.error, /nope/);
  assert.match(batch([good, 5]).out.error, /index 1/);
  assert.match(batch({}).out.error, /array/);
  assert.equal(w.list().length, 3);
});

test('serve: answers in order and ends with its input', async (t) => {
  const w = workspace(t);
  w.write('ü.txt', 'ü\n');
  const s = running(t, w, 'serve');
  const ask = (id, method, data) => {
    s.child.stdin.write(`${JSON.stringify({ id, method, data })}\n`);
    return s.next();
  };
  const first = await ask(1, 'takeSnapshot', { description: 'é "q" \n' });
  assert.equal(first.id, 1);
  assert.equal(first.result.snapshot.description, 'é "q" \n');
  // Another process works on the same store in between.
  w.create('from outside');
  assert.equal((await ask('b', 'getSnapshots')).result.length, 2);
  assert.equal((await ask(3, 'nope')).success, false);
  s.child.stdin.write('rubbish\n');
  assert.deepEqual((await s.next()).id, null);
  const big = await ask(5, 'getSnapshot', { id: 'x'.repeat(300_000) });
  assert.equal(big.success, false);
  for (let i = 0; i < 300; i++) {
    const { result } = await ask(i, 'getSnapshotFileContent', {
      snapshotId: first.result.snapshot.id,
      filePath: 'ü.txt',
    });
    assert.equal(result, 'ü\n');
  }
  s.child.stdin.end('{"id":9,"method":"getStatus"}');
  assert.equal((await s.next()).id, 9);
  assert.equal(await s.closed, 0);
});

test('serve: a fixed folder and settings of its own', async (t) => {
  const w = workspace(t);
  w.config({ maxSnapshots: 5 });
  // Without a sign of a project, a command would use the folder above.
  w.write('sub/a.txt', 'a');
  const s = running(
    t,
    w,
    'serve',
    ...['--workspace', w.path('sub')],
    ...['--settings', '{"maxSnapshots":2,"snapshotLocation":".snaps"}'],
  );
  for (let i = 0; i < 4; i++) {
    s.child.stdin.write('{"id":1,"method":"takeSnapshot"}\n');
    assert.equal((await s.next()).success, true);
  }
  s.child.stdin.end('{"id":2,"method":"getSnapshots"}\n');
  assert.equal((await s.next()).result.length, 2);
  assert.equal(w.exists('sub/.snaps/store'), true);
  assert.equal(w.run(['serve', '--settings', '[]']).code, 1);
  assert.equal(w.run(['serve', '--workspace', 'sub']).code, 1);
});

test('restore: the backup is an earlier snapshot if nothing changed since', (t) => {
  const w = workspace(t);
  w.write('a.txt', '1');
  const first = w.create();
  w.write('a.txt', '2');
  const second = w.create();
  const restore = () => w.ok('snapshot', 'restore', first, '--backup');
  assert.equal(restore().backupSnapshot, second);
  assert.deepEqual(w.list(), [first, second]);
  w.write('a.txt', '3');
  const { backupSnapshot } = restore();
  assert.deepEqual(w.list(), [first, second, backupSnapshot]);
});

test('watch: tells what came, changed and went', async (t) => {
  const w = workspace(t);
  const old = w.create('old');
  const s = running(t, w, 'watch');
  await new Promise((resolve) => setTimeout(resolve, 600));
  w.write('a.txt', 'a');
  const id = w.create('new');
  const data = async () => {
    const line = await s.next();
    assert.equal(line.type, 'event');
    assert.equal(line.event.type, 'snapshots');
    return line.event.data;
  };
  const came = await data();
  assert.deepEqual([came.created, came.current], [[id], id]);
  w.ok('snapshot', 'edit', id, '--notes', 'n');
  assert.deepEqual((await data()).edited, [id]);
  w.ok('snapshot', 'delete', old);
  assert.deepEqual((await data()).deleted, [old]);
  assert.equal(w.run(['watch', '--events', 'x']).code, 1);
});
