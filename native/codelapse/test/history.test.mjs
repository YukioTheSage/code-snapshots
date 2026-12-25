// Stores with many snapshots.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { program, windows, workspace } from './engine.mjs';

const packs = (w) =>
  fs
    .readdirSync(w.path('.snapshots/store/packs'))
    .filter((name) => name.endsWith('.pack'));

function fill(w, count) {
  w.config({ maxSnapshots: 1000 });
  const states = [];
  for (let i = 0; i < count; i++) {
    w.write('a.txt', `version ${i}`);
    w.write(`d/${i}.txt`, `file ${i}`);
    states.push([w.create(`${i}`), w.files(), packs(w).length]);
  }
  return states;
}

test('small packs are put together', (t) => {
  const w = workspace(t);
  const states = fill(w, 120);
  const most = Math.max(...states.map(([, , count]) => count));
  assert.ok(most > 40 && most <= 51, `${most} packs`);
  assert.equal(w.list().length, 120);
  w.ok('store', 'verify');
  for (const [id, files] of [states[0], states[49], states[51], states[119]]) {
    w.restore(id);
    assert.deepEqual(w.files(), files);
  }
});

const noLimit = { skip: windows && 'Windows has no such limit' };

test('a store with more packs than files may be open', noLimit, (t) => {
  const w = workspace(t);
  const [[id, files]] = fill(w, 45);
  // Only the soft limit, as on macOS, which the program may raise.
  const { stdout } = spawnSync(
    'sh',
    ['-c', 'ulimit -Sn 32; "$@"', 'sh', ...program.command, 'store', 'verify'],
    { cwd: w.dir, encoding: 'utf8' },
  );
  assert.equal(JSON.parse(stdout).success, true, stdout);
  w.restore(id);
  assert.deepEqual(w.files(), files);
});

test('damage in a shared file is told for every snapshot', (t) => {
  const w = workspace(t);
  w.write('d/shared.txt', 'the same in all of them, long enough to find');
  const ids = [];
  for (let i = 0; i < 3; i++) {
    w.write('a.txt', `version ${i}`);
    ids.push(w.create(`${i}`));
  }
  const full = w.path(`.snapshots/store/packs/${packs(w)[0]}`);
  const data = fs.readFileSync(full);
  const at = data.indexOf('the same in all');
  assert.ok(at > 0);
  data[at] ^= 1;
  fs.chmodSync(full, 0o600);
  fs.writeFileSync(full, data);
  const { code, out } = w.run(['store', 'verify']);
  assert.equal(code, 1);
  const text = JSON.stringify(out);
  for (const id of ids) {
    assert.ok(text.includes(`${id}: d/shared.txt`), text);
  }
});

test('the copy of all records never says something old', async (t) => {
  const w = workspace(t);
  w.write('a.txt', '0');
  const ids = Array.from({ length: 18 }, (_, i) => {
    w.write('a.txt', `${i}`);
    return w.create(`number ${i}`);
  });
  const store = '.snapshots/store';
  const copy = `${store}/records`;
  const record = (id) => `${store}/snapshots/${id}.json`;
  assert.equal(w.exists(copy), false);
  // Files that are just written are not trusted yet.
  await new Promise((resolve) => setTimeout(resolve, 2100));
  ids.push(w.create('one more'));
  assert.equal(w.exists(copy), true);

  const list = () => w.ok('snapshot', 'list').snapshots;
  const check = () => {
    const seen = list();
    const kept = w.read(copy);
    w.remove(copy);
    assert.deepEqual(seen, list());
    w.write(copy, kept);
    return seen;
  };
  assert.deepEqual(
    check().map(({ id }) => id),
    ids,
  );
  w.ok('filter', 'edit-notes', ids[3], 'changed');
  assert.equal(check()[3].notes, 'changed');
  // The same size, by another program.
  const text = w.read(record(ids[4])).replace('number 4', 'NUMBER 4');
  w.write(record(ids[4]), text);
  assert.equal(check()[4].description, 'NUMBER 4');
  w.ok('snapshot', 'delete', ids[0]);
  assert.equal(check().length, 18);
  w.write(record(ids[5]), '{');
  assert.equal(check().length, 17);
  w.write(copy, 'not a copy');
  assert.equal(list().length, 17);
});

test('a snapshot with missing content does not hide the others', (t) => {
  const w = workspace(t);
  const ids = [];
  const made = [];
  for (const name of ['a', 'b', 'c']) {
    if (name === 'c') {
      w.remove('b');
    }
    w.write(`${name}/${name}.txt`, name);
    ids.push(w.create(name));
    made.push(packs(w).find((pack) => !made.includes(pack)));
  }
  w.remove(`.snapshots/store/packs/${made[1]}`);
  const api = (method) => w.ok('api', method).result;
  const { counts } = api('getChangeCounts');
  assert.equal(counts[ids[0]].modified, 0);
  assert.match(counts[ids[1]].error, /missing|not/i);
  const { files } = api('getFileSpans');
  assert.deepEqual(files['a/a.txt'], [[0, 2]]);
  // Only in the one that cannot be read.
  assert.equal(files['b/b.txt'], undefined);
  assert.deepEqual(files['c/c.txt'], [[2, 2]]);
});
