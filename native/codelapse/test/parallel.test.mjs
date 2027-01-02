// Several commands on one workspace at the same time.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

test('saving, reading, deleting and cleaning up at once', async (t) => {
  const w = workspace(t);
  w.config({ maxSnapshots: 8 });
  for (let i = 0; i < 200; i++) {
    w.write(`src/${i % 9}/f${i}.txt`, `${i}\n`.repeat(i));
  }
  const keep = w.create('keep', '--favorite');
  const answers = [];
  for (let round = 0; round < 6; round++) {
    const extra = w.create(`extra ${round}`);
    w.write(`src/0/new${round}.txt`, `${round}`.repeat(20_000));
    answers.push(
      ...(await Promise.all([
        w.start(['snapshot', 'create', `a${round}`]),
        w.start(['snapshot', 'create', `b${round}`]),
        w.start(['snapshot', 'delete', extra]),
        w.start(['store', 'cleanup']),
        w.start(['snapshot', 'show', keep]),
        w.start(['snapshot', 'list']),
        w.start(['store', 'verify']),
        w.start(['status']),
      ])),
    );
  }
  for (const { code, out } of answers) {
    // Another save can have pruned the snapshot that was to be deleted.
    if (code !== 0) {
      assert.match(out.error, /^Snapshot \S+ not found$/);
    }
  }
  w.ok('store', 'verify');
  const list = w.list();
  assert.ok(list.includes(keep));
  assert.ok(list.length <= 8);
});

test('restores at once end in one of the two states', async (t) => {
  const w = workspace(t);
  // With 300, the last of four restores took up to 16 s on the drive of Windows at GitHub, and
  // once one took more than the 60 s it may take, probably because of that drive. One that
  // hangs still fails.
  const count = windows ? 100 : 300;
  const fill = (text) => {
    for (let i = 0; i < count; i++) {
      w.write(`d${i % 7}/f${i}.txt`, `${text} ${i}\n`.repeat(20));
    }
  };
  fill('one');
  const one = w.create();
  const first = w.files();
  fill('two');
  const two = w.create();
  const second = w.files();
  for (let round = 0; round < 8; round++) {
    const results = await Promise.all(
      // Each waits for the ones before it. On a slow drive, such as the one of Windows at
      // GitHub, that comes close to the 10 seconds after which a command gives up.
      [one, two, one, two].map((id) =>
        w.start(['snapshot', 'restore', id, '--timeout', '50000']),
      ),
    );
    for (const { code, out } of results) {
      assert.equal(code, 0, JSON.stringify(out));
    }
    const now = w.files();
    const is = now['d0/f0.txt'] === first['d0/f0.txt'] ? first : second;
    assert.deepEqual(now, is);
    const current = w.ok('status').currentSnapshot;
    assert.equal(current, is === first ? one : two);
  }
});

test('an edit made during a restore is never lost', async (t) => {
  const w = workspace(t);
  for (let i = 0; i < 100; i++) {
    w.write(`f${i}.txt`, `good ${i}`);
  }
  w.write('a.txt', '000000');
  const good = w.create();
  let edited = 100000;
  for (let round = 0; round < 25; round++) {
    for (let i = 0; i < 100; i++) {
      w.write(`f${i}.txt`, `edit ${round} ${i}`);
    }
    const running = w.start(['snapshot', 'restore', good, '--json']);
    // Always the same size, so only the time of the file shows the edits.
    const file = fs.openSync(w.path('a.txt'), 'r+');
    const stop = performance.now() + ((round * 7) % 15);
    do {
      edited += 1;
      fs.writeSync(file, String(edited), 0);
    } while (performance.now() < stop);
    fs.closeSync(file);
    const { code, out } = await running;
    if (w.read('a.txt') !== String(edited)) {
      assert.equal(code, 0);
      const { content } = w.ok('files', 'show', out.backupSnapshot, 'a.txt');
      assert.equal(content, String(edited), `round ${round}`);
    }
  }
});
