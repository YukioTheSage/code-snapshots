// Moving snapshots made by older versions into the store.
//
//   CODELAPSE_CLI            today's Node CLI, for the random histories
//   CODELAPSE_TEST_BIN       a build that can be stopped, for the crash test
//   CODELAPSE_LEGACY_ROUNDS  random histories (default 2)

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { program, root, today, whileBlocked, workspace } from './engine.mjs';

const check = (name, body) => test(name, (t) => body(workspace(t), t));
const testBin = process.env.CODELAPSE_TEST_BIN;
const rounds = Number(process.env.CODELAPSE_LEGACY_ROUNDS || 2);

/** Writes a snapshot the way older versions did. */
function old(w, id, timestamp, files, more = {}) {
  w.write(
    `.snapshots/${id}/snapshot.json`,
    JSON.stringify(
      {
        id,
        timestamp,
        description: `made at ${timestamp}`,
        tags: [],
        notes: '',
        taskReference: '',
        isFavorite: false,
        isSelective: false,
        files,
        ...more,
      },
      null,
      2,
    ),
  );
}

function oldIndex(w, ids, more = {}) {
  w.write(
    '.snapshots/index.json',
    JSON.stringify({
      snapshots: ids.map((id, i) => ({ id, timestamp: i, description: '' })),
      currentIndex: ids.length - 1,
      ...more,
    }),
  );
}

const show = (w, id) => w.ok('snapshot', 'show', id).snapshot;
const contents = (w, id) =>
  Object.fromEntries(
    Object.entries(show(w, id).files).map(([name, f]) => [name, f.content]),
  );
const patch = (from, to, ...lines) =>
  [
    'Index: f',
    '='.repeat(67),
    '--- f\t',
    '+++ f\t',
    `@@ -1,${from} +1,${to} @@`,
    ...lines,
    '',
  ].join('\n');

function threeOld(w) {
  old(w, 'snapshot-1-aaa', 1, {
    'a.txt': { content: 'one\ntwo\n' },
    'src\\b.txt': { content: 'b' },
    'photo.png': { content: null, isBinary: true },
  });
  old(
    w,
    'snapshot-2-bbb',
    2,
    {
      'a.txt': {
        diff: patch(2, 2, ' one', '-two', '+2'),
        baseSnapshotId: 'snapshot-1-aaa',
      },
      'src\\b.txt': { baseSnapshotId: 'snapshot-1-aaa' },
      'c.txt': { content: 'c "\\ \ud83d\ude00\n' },
    },
    { tags: ['x', 'y'], notes: 'n', taskReference: 'T-1', isFavorite: true },
  );
  old(w, 'snapshot-3-ccc', 3, {
    'a.txt': { baseSnapshotId: 'snapshot-2-bbb' },
    'src\\b.txt': { baseSnapshotId: 'snapshot-2-bbb' },
    'c.txt': { deleted: true, baseSnapshotId: 'snapshot-2-bbb' },
  });
  oldIndex(w, ['snapshot-1-aaa', 'snapshot-2-bbb', 'snapshot-3-ccc']);
}

const threeContents = {
  'snapshot-1-aaa': { 'a.txt': 'one\ntwo\n', 'src/b.txt': 'b' },
  'snapshot-2-bbb': {
    'a.txt': 'one\n2\n',
    'src/b.txt': 'b',
    'c.txt': 'c "\\ \ud83d\ude00\n',
  },
  'snapshot-3-ccc': { 'a.txt': 'one\n2\n', 'src/b.txt': 'b' },
};

function checkThree(w) {
  assert.deepEqual(w.list(), Object.keys(threeContents));
  for (const [id, files] of Object.entries(threeContents)) {
    assert.deepEqual(contents(w, id), files);
  }
  w.ok('store', 'verify');
}

const oldFiles = (w) =>
  Object.fromEntries(
    fs
      .readdirSync(w.path('.snapshots'), { recursive: true })
      .map((name) => String(name))
      .filter(
        (name) =>
          !name.startsWith('store') &&
          fs.statSync(w.path(`.snapshots/${name}`)).isFile(),
      )
      .map((name) => [name, w.read(`.snapshots/${name}`)]),
  );

check('old snapshots are there with everything they had', (w) => {
  threeOld(w);
  const before = oldFiles(w);
  checkThree(w);
  assert.deepEqual(oldFiles(w), before, 'the old files are not changed');
  assert.equal(w.ok('status').currentSnapshot, 'snapshot-3-ccc');
  const second = show(w, 'snapshot-2-bbb');
  assert.equal(second.description, 'made at 2');
  assert.equal(second.timestamp, 2);
  assert.deepEqual(second.tags, ['x', 'y']);
  assert.equal(second.notes, 'n');
  assert.equal(second.taskReference, 'T-1');
  assert.equal(second.isFavorite, true);
  assert.deepEqual(
    show(w, 'snapshot-1-aaa').skipped.map((s) => s.path),
    ['photo.png'],
  );
  const next = w.create('next');
  assert.equal(w.list().at(-1), next);
});

check('a deleted old snapshot does not come back', (w) => {
  threeOld(w);
  w.ok('snapshot', 'delete', 'snapshot-1-aaa');
  assert.deepEqual(w.list(), ['snapshot-2-bbb', 'snapshot-3-ccc']);
  assert.deepEqual(
    contents(w, 'snapshot-3-ccc'),
    threeContents['snapshot-3-ccc'],
  );
});

check('snapshots an older version makes later are added', (w) => {
  threeOld(w);
  const own = w.create('own');
  old(w, 'snapshot-9-ddd', 9, {
    'a.txt': { baseSnapshotId: 'snapshot-3-ccc' },
    'src\\b.txt': {
      diff: patch(
        1,
        1,
        '-b',
        '\\ No newline at end of file',
        '+B',
        '\\ No newline at end of file',
      ),
      baseSnapshotId: 'snapshot-3-ccc',
    },
  });
  assert.deepEqual(w.list(), [
    ...Object.keys(threeContents),
    own,
    'snapshot-9-ddd',
  ]);
  assert.deepEqual(contents(w, 'snapshot-9-ddd'), {
    'a.txt': 'one\n2\n',
    'src/b.txt': 'B',
  });
  // Also when the one it builds on was deleted here.
  w.ok('snapshot', 'delete', 'snapshot-9-ddd');
  old(w, 'snapshot-10-eee', 10, {
    'src\\b.txt': { baseSnapshotId: 'snapshot-9-ddd' },
  });
  assert.deepEqual(contents(w, 'snapshot-10-eee'), { 'src/b.txt': 'B' });
  // A file that came back is stored as a change of what was deleted.
  old(w, 'snapshot-11-fff', 11, {
    'c.txt': {
      diff: patch(1, 2, ' c "\\ \ud83d\ude00', '+d'),
      baseSnapshotId: 'snapshot-3-ccc',
    },
  });
  assert.deepEqual(contents(w, 'snapshot-11-fff'), {
    'c.txt': 'c "\\ \ud83d\ude00\nd\n',
  });
});

check('restoring an old snapshot removes only what it can know', (w) => {
  threeOld(w);
  w.write('a.txt', 'one\n2\n');
  w.write('c.txt', 'c "\\ \ud83d\ude00\n');
  w.write('photo.png', Buffer.from([0, 1, 2]));
  w.write('new.bin', Buffer.from([0, 255]));
  fs.chmodSync(w.path('a.txt'), 0o755);
  const { mode } = fs.statSync(w.path('a.txt'));
  const result = w.restore('snapshot-3-ccc');
  assert.equal(w.exists('c.txt'), false, 'another old snapshot has this file');
  assert.equal(w.exists('photo.png'), true);
  assert.equal(w.exists('new.bin'), true);
  assert.equal(w.read('src/b.txt'), 'b');
  assert.equal(fs.statSync(w.path('a.txt')).mode, mode);
  const left = result.skipped.map((s) => s.path);
  assert.ok(left.includes('new.bin') && left.includes('photo.png'));

  w.restore('snapshot-1-aaa');
  assert.equal(w.read('a.txt'), 'one\ntwo\n');
  assert.equal(fs.statSync(w.path('a.txt')).mode, mode, 'stays a program');
  assert.equal(w.exists('photo.png'), true);
});

check('files that cannot be read back are named, not lost silently', (w) => {
  old(w, 'snapshot-1-a', 1, {
    'gone.txt': { baseSnapshotId: 'snapshot-0-x' },
    'loop.txt': { baseSnapshotId: 'snapshot-2-b' },
    'misfit.txt': { content: 'x\n' },
    '../out.txt': { content: 'x' },
    '.git/config': { content: 'x' },
    'ok.txt': { content: 'ok' },
  });
  old(w, 'snapshot-2-b', 2, {
    'loop.txt': { baseSnapshotId: 'snapshot-1-a' },
    'misfit.txt': {
      diff: patch(1, 1, '-y', '+z'),
      baseSnapshotId: 'snapshot-1-a',
    },
  });
  assert.deepEqual(contents(w, 'snapshot-1-a'), {
    'misfit.txt': 'x\n',
    'ok.txt': 'ok',
  });
  assert.deepEqual(
    show(w, 'snapshot-1-a')
      .skipped.map((s) => s.path)
      .sort(),
    ['../out.txt', '.git/config', 'gone.txt', 'loop.txt'],
  );
  assert.deepEqual(
    show(w, 'snapshot-2-b')
      .skipped.map((s) => s.path)
      .sort(),
    ['loop.txt', 'misfit.txt'],
  );
  w.write('misfit.txt', 'mine');
  w.restore('snapshot-2-b');
  assert.equal(w.read('misfit.txt'), 'mine');
});

check('a damaged old snapshot is left out until it is repaired', (w) => {
  threeOld(w);
  w.write('.snapshots/snapshot-2-bbb/snapshot.json', '{"id": "snapshot-2');
  const first = w.run(['snapshot', 'list']);
  assert.match(first.err, /snapshot-2-bbb is damaged/);
  assert.equal(w.run(['snapshot', 'list']).err, '', 'said once');
  assert.deepEqual(w.list(), ['snapshot-1-aaa', 'snapshot-3-ccc']);
  assert.equal(show(w, 'snapshot-3-ccc').skipped.length, 2);
  old(w, 'snapshot-2-bbb', 2, { 'a.txt': { content: 'back' } });
  assert.deepEqual(contents(w, 'snapshot-2-bbb'), { 'a.txt': 'back' });
});

check('records that were put in quarantine are found', (w) => {
  threeOld(w);
  const quarantine = w.path('.snapshots/quarantine');
  fs.mkdirSync(quarantine);
  fs.renameSync(
    w.path('.snapshots/snapshot-1-aaa/snapshot.json'),
    path.join(quarantine, 'snapshot.json.quarantine-2026-01-01T00-00-00-000Z'),
  );
  fs.renameSync(
    w.path('.snapshots/snapshot-2-bbb'),
    path.join(quarantine, 'snapshot-2-bbb.quarantine-2026-01-01T00-00-00-000Z'),
  );
  fs.rmdirSync(w.path('.snapshots/snapshot-1-aaa'));
  checkThree(w);
});

check('order and position come from the old index', (w) => {
  for (const [id, time] of [
    ['snapshot-5-a', 5],
    ['snapshot-3-b', 3],
    ['snapshot-4-c', 4],
  ]) {
    old(w, id, time, { 'a.txt': { content: id } });
  }
  oldIndex(w, ['snapshot-5-a', 'snapshot-3-b'], {
    activeSnapshotId: 'snapshot-5-a',
  });
  const order = w.list();
  assert.ok(order.indexOf('snapshot-5-a') < order.indexOf('snapshot-3-b'));
  assert.equal(order.length, 3);
  assert.equal(w.ok('status').currentSnapshot, 'snapshot-5-a');
});

test(
  'an old snapshot that cannot be opened now is tried again',
  { skip: root && 'root can read everything' },
  (t) => {
    const w = workspace(t);
    threeOld(w);
    const file = w.path('.snapshots/snapshot-1-aaa/snapshot.json');
    whileBlocked(file, 'read', () => assert.equal(w.list().length, 2));
    assert.equal(w.list().length, 3);
  },
);

check('the list can be narrowed down, and stats add it up', (w) => {
  const day = (text) => Date.parse(`${text}T12:00:00Z`);
  old(w, 'snapshot-1-a', day('2024-01-01'), { 'a.txt': { content: 'a' } });
  old(
    w,
    'snapshot-2-b',
    day('2024-01-02'),
    { 'src/B.txt': { content: 'bb' } },
    { notes: 'Before the MOVE', tags: ['Big'] },
  );
  const [a, b] = w.list();
  assert.deepEqual(w.list('--until', '2024-01-01'), [a]);
  assert.deepEqual(w.list('--since', '2024-01-02'), [b]);
  assert.deepEqual(w.list('--search', 'move'), [b]);
  assert.deepEqual(w.list('--search', 'big'), [b]);
  assert.deepEqual(w.list('--search', 'nowhere'), []);
  assert.deepEqual(w.list('--file', 'a.txt'), [a]);
  assert.deepEqual(w.list('--file', './src'), [b]);
  assert.equal(w.run(['snapshot', 'list', '--until', 'soon']).code, 1);
  const { storeBytes, ...stats } = w.ok('store', 'stats');
  assert.ok(storeBytes > 0);
  assert.deepEqual(stats, {
    success: true,
    totalSnapshots: 2,
    fileBytes: 3,
    oldestSnapshot: day('2024-01-01'),
    newestSnapshot: day('2024-01-02'),
  });
});

check('commands at the same time move everything once', async (w) => {
  threeOld(w);
  await Promise.all(
    Array.from({ length: 6 }, () => w.start(['snapshot', 'list'])),
  );
  checkThree(w);
});

check('a store that is only half made does not stop the move', (w) => {
  threeOld(w);
  fs.mkdirSync(path.join(w.dir, '.snapshots/store'));
  checkThree(w);
});

test(
  'a move that is stopped at any point is finished by the next command',
  { skip: !testBin && 'CODELAPSE_TEST_BIN is not set' },
  (t) => {
    const command = [path.resolve(testBin)];
    let stopped = 0;
    for (let n = 1; n < 100; n++) {
      const w = workspace(t, { name: 'new', command });
      threeOld(w);
      const { code } = w.run(['snapshot', 'list'], {
        CODELAPSE_CRASH_AT: String(n),
      });
      checkThree(w);
      assert.equal(w.ok('status').currentSnapshot, 'snapshot-3-ccc');
      if (code === 0) {
        break;
      }
      stopped++;
    }
    assert.ok(stopped > 10 && stopped < 99, `stopped ${stopped} times`);
  },
);

function random(seed) {
  let state = seed;
  return (n) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return (state >> 8) % n;
  };
}

/** Changes some lines and, with endings, now and then the line endings. */
function edit(text, next, endings) {
  const lines = text.split('\n');
  for (let i = next(4); i >= 0; i--) {
    const at = next(lines.length + 1);
    const line = ['', 'same', '-- x', '++ y', '\\ z', '@@ -1 +1 @@', '\u00e9'][
      next(7)
    ];
    lines.splice(at, next(3), ...Array(next(3)).fill(line));
  }
  const result = lines.join('\n');
  if (!endings) {
    return `${result.replace(/\n*$/, '')}\n`;
  }
  switch (next(8)) {
    case 0:
      return result.replace(/\n$/, '');
    case 1:
      return `${result}\n`;
    case 2:
      return result.replace(/\r?\n/g, '\r\n');
    default:
      return result;
  }
}

for (let round = 1; round <= rounds; round++) {
  test(
    `history ${round} made by today's core reads back exactly`,
    { skip: !today && 'CODELAPSE_CLI is not set' },
    (t) => {
      // When a snapshot is deleted, today's core writes what it reads from it
      // into the next one, mistakes at the end of a file included.
      const deletes = round % 2 === 0;
      const next = random(round * 7919);
      const w = workspace(t, today);
      const texts = new Map();
      const saved = new Map();
      for (let step = 0; step < 10; step++) {
        for (let i = 0; i < 6; i++) {
          const name = `${['', 'a/', 'a/b/'][next(3)]}f${next(6)}.txt`;
          if (texts.has(name) && next(6) === 0) {
            texts.delete(name);
            w.remove(name);
            continue;
          }
          const start = texts.get(name) ?? 'line\n'.repeat(next(30));
          texts.set(name, edit(start, next, !deletes));
          w.write(name, texts.get(name));
        }
        if (step === 5) {
          w.write('data.png', Buffer.from([0, 1, 255]));
        }
        const id = w.create(`step ${step}`);
        saved.set(id, { ...Object.fromEntries(texts), 'package.json': '{}\n' });
        if (deletes && step === 6) {
          const first = [...saved.keys()][next(4)];
          w.ok('snapshot', 'delete', first, '--yes');
          saved.delete(first);
        }
      }
      w.engine = program;
      assert.deepEqual(w.list(), [...saved.keys()]);
      for (const [id, files] of saved) {
        const { files: found, skipped = [] } = show(w, id);
        // Deleting a snapshot in today's core can cut off a file that was
        // deleted and came back. Then today's core cannot read it either, and shows it as empty.
        for (const { path: name } of skipped) {
          if (name !== 'data.png') {
            assert.ok(deletes, name);
            w.engine = today;
            const shown = w.ok('files', 'show', id, name, '--json');
            assert.equal(shown.content, '', name);
            w.engine = program;
            delete files[name];
          }
        }
        assert.deepEqual(
          Object.fromEntries(
            Object.entries(found).map(([name, f]) => [name, f.content]),
          ),
          Object.fromEntries(Object.entries(files).sort()),
        );
      }
      w.ok('store', 'verify');
    },
  );
}
