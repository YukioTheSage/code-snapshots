// Copies that are made in advance. A copy made of one must be the same as any other,
// whatever happened to the project or the spare in between.
//
// Two of these need a build made with --features crash-test, see crash.test.mjs.

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { windows, workspace } from './engine.mjs';

const bin =
  process.env.CODELAPSE_TEST_BIN &&
  path.resolve(process.env.CODELAPSE_TEST_BIN);
const STOP = { skip: !bin && 'CODELAPSE_TEST_BIN is not set' };

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

/** A project whose copies are next to it, in the same folder that is deleted later. */
function project(t) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path('app'));
  w.env = { CODELAPSE_NO_BACKGROUND: '1' };
  w.write('package.json', '{}\n');
  w.write('a.txt', 'a\n');
  w.write('src/deep/b.txt', 'b\n');
  w.write('src/deep/c.txt', 'c\n');
  return w;
}

const check = (name, body, options = {}) =>
  test(name, options, (t) => body(project(t), t));

const prepare = (w, ...more) => w.ok('copy', 'prepare', ...more).spares;
const around = (w) => path.join(w.dir, '../app-copies');
const beside = (w) => (fs.existsSync(around(w)) ? fs.readdirSync(around(w)) : []);
/** The spares, also unfinished ones. Copies that were removed are kept next to them. */
const hidden = (w) =>
  beside(w).filter(
    (name) => name.startsWith('.') && name !== '.codelapse-removed',
  );
const stores = (w) => path.join(w.dir, '.snapshots/store');

/** Makes a copy and tells if it came from a spare. */
function add(w, name, isFromSpare, ...more) {
  const made = w.ok('copy', 'add', name, ...more);
  assert.equal(made.fromSpare, isFromSpare, name);
  return at(w, made.path);
}

/** Nothing counts as changed in a new copy, and its work comes back as from any other. */
function works(w, copy, name) {
  const one = w.ok('copy', 'list').copies.find((one) => one.name === name);
  assert.deepEqual([one.changed, one.newInProject], [[], 0]);
  copy.write('made in the copy.txt', `${name}\n`);
  assert.deepEqual(w.ok('copy', 'merge', name).changes.added, [
    'made in the copy.txt',
  ]);
  w.remove('made in the copy.txt');
}

check('a spare is used, and the next one is made', (w) => {
  assert.deepEqual(prepare(w), { ready: 1, wanted: 1, included: [] });
  assert.equal(hidden(w).length, 1);
  const a = add(w, 'one', true);
  assert.deepEqual(a.files(), w.files());
  assert.deepEqual(beside(w), ['one']);
  const { snapshots } = a.ok('snapshot', 'list');
  assert.deepEqual(
    snapshots.map(({ description }) => description),
    ['Copy one began here'],
  );
  works(w, a, 'one');
  const b = add(w, 'two', false);
  assert.deepEqual(b.files(), w.files());
  assert.equal(w.ok('copy', 'tidy').spares.ready, 1);
  add(w, 'three', true);
  assert.equal(w.ok('copy', 'list').spares.ready, 0);
});

check('a spare that is behind gets what changed since', (w) => {
  w.write('.gitignore', 'later/\n');
  w.write('secret.txt', 'was saved once\n');
  w.write('swap/file.txt', 'x\n');
  w.write('other', 'x\n');
  if (!windows) fs.symlinkSync('a.txt', w.path('link'));
  const old = w.create('old');
  const before = w.files();
  prepare(w, '--count', '2');
  w.write('.gitignore', 'later/\nsecret.txt\n');
  w.write('a.txt', 'changed\n');
  w.remove('src');
  w.remove('swap');
  w.write('swap', 'a file now\n');
  w.remove('other');
  w.write('other/deep/file.txt', 'a folder now\n');
  if (!windows) {
    fs.rmSync(w.path('link'));
    fs.symlinkSync('swap', w.path('link'));
    fs.chmodSync(w.path('a.txt'), 0o755);
  }
  const a = add(w, 'one', true);
  const wanted = w.files();
  // Ignored by now, so a copy does not get it.
  delete wanted['secret.txt'];
  assert.deepEqual(a.files(), wanted);
  assert.ok(!a.exists('src'));
  works(w, a, 'one');
  const b = add(w, 'two', true, '--from', old);
  assert.deepEqual(b.files(), before);
});

check('a restore in a copy made of a spare does not undo work of others', (w) => {
  w.create('first');
  prepare(w);
  w.write('a.txt', 'second\n');
  w.create('second');
  const a = add(w, 'one', true);
  const began = a.ok('snapshot', 'list').snapshots[0].id;
  a.write('mine.txt', 'mine\n');
  w.write('theirs.txt', 'theirs\n');
  w.ok('copy', 'update', 'one');
  assert.ok(a.exists('theirs.txt'));
  a.ok('snapshot', 'restore', began);
  assert.ok(!a.exists('theirs.txt'));
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('theirs.txt'), 'theirs\n');
});

check('it is the same as a copy made without a spare', (w) => {
  const pick = randomizer(5);
  const names = ['a', 'b', 'd/a', 'd/b', 'd/e/f', 'd/e/g', 'e', 'x/y/z', 'x/w'];
  const edit = () => {
    const name = names[pick(names.length)];
    const what = pick(10);
    if (what === 0) {
      const ignored = names.filter(() => pick(5) === 0);
      w.write('.gitignore', ignored.map((name) => `/${name}\n`).join(''));
      return;
    }
    const parts = name.split('/');
    for (let i = 1; i < parts.length; i++) {
      const above = parts.slice(0, i).join('/');
      if (w.exists(above) && !fs.lstatSync(w.path(above)).isDirectory()) {
        w.remove(above);
      }
    }
    if (what < 3) {
      const gone = parts.slice(0, 1 + pick(parts.length)).join('/');
      if (w.exists(gone)) w.remove(gone);
      return;
    }
    if (w.exists(name)) w.remove(name);
    if (what === 3 && !windows) {
      fs.mkdirSync(path.dirname(w.path(name)), { recursive: true });
      fs.symlinkSync(names[pick(names.length)], w.path(name));
      return;
    }
    w.write(name, `${pick(3)}\n`);
    if (what === 4 && !windows) fs.chmodSync(w.path(name), 0o755);
  };
  const saved = [];
  for (let round = 0; round < 40; round++) {
    prepare(w);
    for (let i = pick(8); i >= 0; i--) edit();
    if (pick(3) === 0) saved.push(w.create(`${round}`));
    const from = pick(4) === 0 && saved.length ? [saved[pick(saved.length)]] : [];
    const more = from.flatMap((id) => ['--from', id]);
    const quick = add(w, 'quick', true, ...more);
    const slow = add(w, 'slow', false, ...more);
    assert.deepEqual(quick.files(), slow.files(), `round ${round}`);
    const seen = w.ok('copy', 'list').copies;
    assert.deepEqual(seen[0].changed, seen[1].changed, `round ${round}`);
    assert.equal(seen[0].newInProject, seen[1].newInProject);
    for (const name of ['quick', 'slow']) {
      w.ok('copy', 'remove', name, '--force');
    }
  }
});

// ---- What snapshots leave out ----

check('what is to be included is there in advance', (w) => {
  w.write('.gitignore', 'node_modules\n.env\n');
  w.write('node_modules/m/index.js', 'x\n');
  w.write('web/node_modules/n/index.js', 'n\n');
  w.write('.env', 'A=1\n');
  const include = 'node_modules,web/node_modules,.env';
  prepare(w, '--include', include, '--count', '3');
  assert.deepEqual(w.ok('copy', 'list').spares.included, include.split(','));
  const spare = path.join(around(w), hidden(w)[0]);
  assert.ok(fs.existsSync(path.join(spare, '.snapshots/included/.env')));

  // Nothing was named, so it gets what was prepared.
  const made = w.ok('copy', 'add', 'one');
  assert.deepEqual(made.included, include.split(','));
  assert.equal(made.warnings, undefined);
  const a = at(w, made.path);
  assert.deepEqual(a.files(), w.files());
  assert.ok(!a.exists('.snapshots/included'));
  works(w, a, 'one');

  // Something was installed since, and something else is not wanted.
  w.write('node_modules/m/index.js', 'newer\n');
  const b = add(w, 'two', true, '--include', 'node_modules');
  assert.equal(b.read('node_modules/m/index.js'), 'newer\n');
  assert.ok(!b.exists('.env') && !b.exists('.snapshots/included'));

  // The one that is left has the old one, so it is replaced.
  assert.equal(w.ok('copy', 'tidy').spares.ready, 3);
  assert.equal(hidden(w).length, 3);
  const print = (name) =>
    fs.readFileSync(
      path.join(around(w), name, '.snapshots/included/node_modules/m/index.js'),
      'utf8',
    );
  assert.deepEqual(hidden(w).map(print), ['newer\n', 'newer\n', 'newer\n']);
});

check('what was included and is saved by now comes from the snapshot', (w) => {
  w.write('.gitignore', 'dist\n');
  w.write('dist/out.js', 'old\n');
  prepare(w, '--include', 'dist');
  w.write('.gitignore', '');
  w.write('dist/out.js', 'new\n');
  const a = add(w, 'one', true);
  assert.deepEqual(a.files(), w.files());
  works(w, a, 'one');
});

check(
  'links into the project lead into the copy',
  (w) => {
    w.write('.gitignore', 'node_modules\n');
    w.write('node_modules/x', 'x\n');
    fs.symlinkSync(w.path('src'), w.path('node_modules/own'));
    prepare(w, '--include', 'node_modules');
    const a = add(w, 'one', true);
    assert.equal(fs.readlinkSync(a.path('node_modules/own')), a.path('src'));
  },
  { skip: windows },
);

// ---- Spares that something happened to ----

check('a spare that somebody changed is put right', (w) => {
  prepare(w);
  const spare = at(w, path.join(around(w), hidden(w)[0]));
  spare.write('a.txt', 'z\n');
  spare.write('new.txt', 'new\n');
  spare.remove('src');
  const a = add(w, 'one', true);
  assert.deepEqual(a.files(), w.files());
  works(w, a, 'one');
});

check('a spare that cannot be used is no reason to fail', (w) => {
  const files = w.files();
  const harm = [
    (spare) => fs.rmSync(spare, { recursive: true }),
    (spare) => fs.rmSync(path.join(spare, '.snapshots'), { recursive: true }),
    (spare) => fs.writeFileSync(path.join(spare, '.snapshots/store/format'), '9'),
    (spare) =>
      fs.writeFileSync(path.join(spare, '.snapshots/store/copy-of'), '{}'),
  ];
  for (const [i, harmed] of harm.entries()) {
    prepare(w);
    harmed(path.join(around(w), hidden(w)[0]));
    const a = add(w, `c${i}`, false);
    assert.deepEqual(a.files(), files);
    works(w, a, `c${i}`);
    assert.ok(hidden(w).length <= 1);
  }
});

check('a project that was moved keeps its spares, a duplicate has none', (w) => {
  prepare(w);
  const twin = at(w, path.join(w.dir, '../twin'));
  fs.cpSync(w.dir, twin.dir, { recursive: true });
  add(twin, 'one', false);
  assert.equal(hidden(w).length, 1, 'the duplicate leaves it alone');
  const moved = at(w, path.join(w.dir, '../moved'));
  fs.renameSync(w.dir, moved.dir);
  const a = add(moved, 'one', true);
  assert.deepEqual(a.files(), moved.files());
  works(moved, a, 'one');
});

check('the number can be changed, and 0 deletes them', (w) => {
  assert.equal(prepare(w, '--count', '3').ready, 3);
  assert.equal(prepare(w, '--count', '1').ready, 1);
  assert.equal(hidden(w).length, 1);
  assert.deepEqual(prepare(w, '--count', '0'), {
    ready: 0,
    wanted: 0,
    included: [],
  });
  assert.deepEqual(hidden(w), []);
  const { code, out } = w.run(['copy', 'prepare', '--count', '21']);
  assert.equal(code, 1);
  assert.match(out.error, /At most 20/);
  const a = add(w, 'one', false);
  assert.equal(a.run(['copy', 'prepare']).code, 1);
});

check('a made-up list does not lead anywhere else', (w) => {
  prepare(w);
  const file = path.join(stores(w), 'copies');
  const list = JSON.parse(fs.readFileSync(file, 'utf8'));
  for (const change of [
    (spare) => (spare.id = '../../x'),
    (spare) => (spare.folder = 'relative'),
    (spare) => (spare.included = [{ path: '../../x', print: '' }]),
  ]) {
    const made = structuredClone(list);
    change(made.spares[0]);
    fs.writeFileSync(file, JSON.stringify(made));
    const { code, out } = w.run(['copy', 'add', 'one']);
    assert.equal(code, 1);
    assert.match(out.error, /damaged/);
  }
  // Paths to include are looked at again each time.
  fs.writeFileSync(path.join(w.dir, '../outside'), 'secret\n');
  list.wanted.include = ['../outside', '.git/config', '.snapshots/store'];
  fs.writeFileSync(file, JSON.stringify(list));
  assert.deepEqual(w.ok('copy', 'add', 'one').included, []);
});

// ---- Several at once ----

check('the next one is made in the background', async (w) => {
  w.env = {};
  prepare(w);
  for (let i = 0; i < 3; i++) {
    const a = add(w, `c${i}`, true);
    assert.deepEqual(a.files(), w.files());
    for (let n = 0; w.ok('copy', 'list').spares.ready < 1; n++) {
      assert.ok(n < 200, 'no spare was made');
      await sleep(25);
    }
  }
  assert.equal(hidden(w).length, 1);
});

check('many copies at once get one each', async (w) => {
  w.env = {};
  for (let i = 0; i < 300; i++) w.write(`many/${i % 9}/${i}.txt`, `${i}\n`);
  prepare(w, '--count', '2');
  const names = Array.from({ length: 8 }, (_, i) => `c${i}`);
  const [file, ...first] = w.engine.command;
  const ends = names.map((name, i) => {
    const args = i === 4 ? ['copy', 'tidy'] : ['copy', 'add', name];
    const child = spawn(file, [...first, ...args], {
      ...w.options({}),
      timeout: 120_000,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let text = '';
    child.stdout.on('data', (data) => (text += data));
    child.stderr.on('data', (data) => (text += data));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        child.kill('SIGKILL');
        reject(new Error(`copy ${name} did not end`));
      }, 120_000);
      child.on('close', (code) => {
        clearTimeout(timer);
        resolve([code, text]);
      });
    });
  });
  for (const [code, text] of await Promise.all(ends)) {
    assert.equal(code, 0, text);
  }
  for (let n = 0; ; n++) {
    const { spares, copies } = w.ok('copy', 'list');
    assert.equal(copies.length, 7);
    if (spares.ready === 2 && hidden(w).length === 2) break;
    assert.ok(n < 200, JSON.stringify(spares));
    await sleep(25);
  }
  const wanted = w.files();
  for (const name of names.filter((name) => name !== 'c4')) {
    const copy = at(w, path.join(around(w), name));
    assert.deepEqual(copy.files(), wanted);
    works(w, copy, name);
  }
  prepare(w, '--count', '0');
  assert.deepEqual(hidden(w), []);
});

check('the API has the same', (w) => {
  const ask = (method, data) =>
    w.ok('api', method, '--data', JSON.stringify(data)).result;
  assert.equal(ask('prepareProjectCopies', { count: 2 }).spares.ready, 2);
  assert.equal(ask('addProjectCopy', { name: 'one' }).fromSpare, true);
});

// ---- Stopped in the middle ----

const crashAt = (w, n, ...args) =>
  spawnSync(bin, args, w.options({ CODELAPSE_CRASH_AT: String(n) })).status;

/** Moments to stop at: all of the first ones, and then a part of them. */
function* moments() {
  for (let n = 1; ; n += n < 60 ? 1 : 7) yield n;
}

check(
  'making a spare can be stopped at any moment',
  (w) => {
    for (const n of moments()) {
      assert.ok(n < 3000);
      const code = crashAt(w, n, 'copy', 'prepare');
      const { ready } = w.ok('copy', 'list').spares;
      assert.equal(hidden(w).length, ready, `stopped at ${n}`);
      const a = add(w, 'one', ready === 1);
      assert.deepEqual(a.files(), w.files());
      works(w, a, 'one');
      w.ok('copy', 'remove', 'one');
      if (code === 0) break;
      assert.equal(code, 99);
    }
  },
  STOP,
);

check(
  'using a spare can be stopped at any moment, and again',
  (w) => {
    const outside = path.join(w.dir, '../outside');
    fs.mkdirSync(outside);
    fs.writeFileSync(path.join(outside, 'x'), 'not ours\n');
    const pick = randomizer(9);
    const first = () => {
      if (w.exists('d')) w.remove('d');
      w.write('d/x', 'x\n');
      w.write('a.txt', 'first\n');
      w.write('.gitignore', '');
    };
    const second = () => {
      w.remove('d');
      if (windows) w.write('d', 'x\n');
      else fs.symlinkSync(outside, w.path('d'));
      w.write('a.txt', 'second\n');
      w.write('new/file.txt', 'second\n');
    };
    const third = () => {
      w.remove('d');
      w.remove('new');
      w.write('a.txt', 'third\n');
      w.write('.gitignore', 'new\n');
    };
    let last = 0;
    for (const n of moments()) {
      assert.ok(n < 3000);
      first();
      prepare(w);
      second();
      const code = crashAt(w, n, 'copy', 'add', 'one');
      if (code === 0) break;
      assert.equal(code, 99);
      last = n;
      third();
      crashAt(w, 1 + pick(n), 'copy', 'add', 'one');
      const { copies, spares } = w.ok('copy', 'list');
      assert.deepEqual(
        beside(w).filter((name) => !name.startsWith('.')),
        copies.map(({ name }) => name),
      );
      assert.equal(hidden(w).length, spares.ready, `stopped at ${n}`);
      if (copies.length === 0) {
        const a = add(w, 'one', spares.ready === 1);
        assert.deepEqual(a.files(), w.files(), `stopped at ${n}`);
        works(w, a, 'one');
      }
      w.ok('copy', 'remove', 'one', '--force');
      assert.equal(fs.readFileSync(path.join(outside, 'x'), 'utf8'), 'not ours\n');
    }
    assert.ok(last > 20);
  },
  STOP,
);

check(
  'a spare that was half brought up to date forgets that',
  (w) => {
    const first = w.create('first');
    for (const n of moments()) {
      prepare(w);
      w.write('a.txt', 'second\n');
      const code = crashAt(w, n, 'copy', 'add', 'one');
      if (code === 0) break;
      w.ok('snapshot', 'restore', first);
      if (w.ok('copy', 'list').copies.length === 0) {
        add(w, 'one', w.ok('copy', 'list').spares.ready === 1);
      }
      const a = at(w, path.join(around(w), 'one'));
      w.write('theirs.txt', 'theirs\n');
      w.ok('copy', 'update', 'one');
      a.remove('theirs.txt');
      const { deleted } = w.ok('copy', 'merge', 'one').changes;
      assert.deepEqual(deleted, ['theirs.txt'], `stopped at ${n}`);
      w.ok('copy', 'remove', 'one', '--force');
      w.ok('snapshot', 'restore', first);
    }
  },
  STOP,
);

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}
