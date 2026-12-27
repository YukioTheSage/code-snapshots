// Work that goes from one copy right into another, and then into the project from both.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const TWENTY = Array.from({ length: 20 }, (_, i) => `line ${i}\n`).join('');
const lines = (changes, text = TWENTY) =>
  text
    .split('\n')
    .map((line, i) => changes[i] ?? line)
    .join('\n');

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

/** A project in a folder of its own, so that its copies are cleaned up with it. */
function project(t) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path('app'));
  w.write('package.json', '{}\n');
  w.write('a.txt', TWENTY);
  w.write('b.txt', TWENTY);
  return w;
}

const check = (name, body) => test(name, (t) => body(project(t), t));
const copy = (w, name, ...more) => at(w, w.ok('copy', 'add', name, ...more).path);
const take = (side, ...more) => side.ok('copy', 'take', ...more);

function fails(w, pattern, ...args) {
  const { code, out } = w.run(args);
  assert.equal(code, 1, JSON.stringify(out));
  assert.match(out.error, pattern);
  return out;
}

check('what its writer took back goes from the project too, whoever brought it', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two', 12: 'also by two' }));
  two.write('new.txt', 'by two\n');
  two.remove('b.txt');
  take(one, 'two');
  two.write('a.txt', lines({ 12: 'also by two' }));
  two.remove('new.txt');
  two.write('b.txt', TWENTY);

  w.ok('copy', 'merge', 'one');
  assert.deepEqual([w.exists('new.txt'), w.exists('b.txt')], [true, false]);
  w.write('own.txt', 'by the project\n');
  w.ok('copy', 'merge', 'two');
  assert.equal(w.read('a.txt'), lines({ 12: 'also by two' }));
  assert.deepEqual([w.exists('new.txt'), w.exists('b.txt')], [false, true]);
  assert.equal(w.read('own.txt'), 'by the project\n');
});

const undo = (side, { snapshot }) => side.ok('agent', 'undo', snapshot.id);

check('a deleted file stays deleted after an undone take of something else', (w) => {
  const [one, two, three] = [copy(w, 'one'), copy(w, 'two'), copy(w, 'three')];
  two.write('a.txt', lines({ 2: 'by two' }));
  one.write('old.txt', 'by one\n');
  const taken = take(one, 'two');
  take(three, 'one');
  one.remove('old.txt');
  undo(one, taken);
  for (const name of ['one', 'two', 'three']) {
    w.ok('copy', 'merge', name);
  }
  assert.equal(w.exists('old.txt'), false);
  assert.equal(w.read('a.txt'), lines({ 2: 'by two' }));
});

check('what one copy took and undid can go on elsewhere without a conflict', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'first' }));
  const taken = take(one, 'two');
  w.ok('copy', 'merge', 'one');
  one.write('a.txt', lines({ 2: 'first', 12: 'by one' }));
  undo(one, taken);
  two.write('a.txt', lines({ 2: 'second' }));
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'first', 12: 'by one' }));
  w.ok('copy', 'merge', 'two');
  assert.equal(w.read('a.txt'), lines({ 2: 'second', 12: 'by one' }));
});

check('a line stays with its writer after others undid the merge that brought it', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  one.write('a.txt', lines({ 2: 'by one' }));
  two.write('b.txt', lines({ 2: 'by two' }));
  take(two, 'one');
  const merge = w.ok('copy', 'merge', 'two');
  w.ok('copy', 'merge', 'one');
  undo(w, merge);
  w.write('a.txt', lines({ 2: 'by the project' }));
  const { conflicts } = w.ok('copy', 'update', 'one');
  assert.deepEqual(conflicts?.map(({ path }) => path), ['a.txt']);
  assert.match(one.read('a.txt'), /by one/);
  assert.match(one.read('a.txt'), /by the project/);
});

check('a copy gets all that another one did so far', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  two.write('new/file.txt', 'by two\n');
  two.remove('b.txt');
  one.write('a.txt', lines({ 12: 'by one' }));
  one.write('own.txt', 'by one\n');
  const before = one.files();
  const project = w.files();

  const planned = take(one, '--dry-run');
  assert.deepEqual(one.files(), before);
  const done = take(one);
  assert.deepEqual(done.changes, planned.changes);
  assert.deepEqual(done.changes, {
    added: ['new/file.txt'],
    modified: ['a.txt'],
    deleted: ['b.txt'],
  });
  assert.deepEqual([done.copy, done.from], ['one', 'two']);
  assert.match(done.message, /Took 3 files from copy two/);
  assert.equal(one.read('a.txt'), lines({ 2: 'by two', 12: 'by one' }));
  assert.equal(one.read('own.txt'), 'by one\n');
  assert.deepEqual(w.files(), project);
  assert.ok(!two.exists('own.txt'));
  assert.match(take(one, 'two').message, /already has everything/);

  // It is a step like any other.
  one.ok('agent', 'undo', done.snapshot.id);
  assert.deepEqual(one.files(), before);
  assert.equal(take(one).changes.added.length, 1);
});

check('what was built on the work of another copy is no conflict', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  take(one, 'two');
  one.write('a.txt', lines({ 2: 'by two, and by one on top' }));
  for (const name of ['one', 'two']) w.ok('copy', 'merge', name);
  assert.equal(w.read('a.txt'), lines({ 2: 'by two, and by one on top' }));
  const { conflicts } = w.ok('copy', 'update', 'two');
  assert.equal(conflicts, undefined);
  assert.equal(two.read('a.txt'), w.read('a.txt'));
});

check('it does not matter which of the two is merged first', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  take(one);
  one.write('a.txt', lines({ 2: 'by one on top' }));
  two.write('a.txt', lines({ 2: 'by two', 15: 'later' }));
  for (const name of ['two', 'one']) w.ok('copy', 'merge', name);
  assert.equal(w.read('a.txt'), lines({ 2: 'by one on top', 15: 'later' }));
});

check('a file renamed or deleted after it was taken stays so', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  two.write('b.txt', lines({ 2: 'by two' }));
  take(one);
  one.remove('a.txt');
  one.write('renamed.txt', lines({ 2: 'by two', 9: 'by one' }));
  one.remove('b.txt');
  w.ok('copy', 'merge', 'one');
  w.ok('copy', 'merge', 'two');
  assert.deepEqual(Object.keys(w.files()).sort(), ['package.json', 'renamed.txt']);
  w.ok('copy', 'update', 'two');
  assert.deepEqual(two.files(), w.files());
});

check('what was taken back counts as that, and not as old', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  take(one);
  w.ok('copy', 'merge', 'two');
  // The project goes back by hand to what both copies began with.
  w.write('a.txt', TWENTY);
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('a.txt'), TWENTY);

  // And the same lines as long ago are new again.
  w.write('a.txt', lines({ 2: 'by two' }));
  const three = copy(w, 'three');
  w.write('a.txt', TWENTY);
  w.ok('copy', 'update', 'three');
  three.write('a.txt', lines({ 2: 'by three' }));
  w.write('a.txt', lines({ 2: 'by two' }));
  assert.equal(w.ok('copy', 'update', 'three').conflicts.length, 1);
});

check('both versions are kept where two copies changed the same lines', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  one.write('a.txt', lines({ 2: 'by one' }));
  two.write('a.txt', lines({ 2: 'by two' }));
  one.write('b.bin', 'one\0');
  two.write('b.bin', 'two\0');
  one.write('b.txt', lines({ 2: 'by one' }));
  two.remove('b.txt');
  const { conflicts } = take(one);
  assert.deepEqual(
    conflicts.map(({ path, projectVersion, deletedIn }) => [path, projectVersion ?? deletedIn]),
    [['a.txt', undefined], ['b.bin', 'b.from-two.bin'], ['b.txt', 'other']],
  );
  assert.match(one.read('a.txt'), /<<<<<<< this copy\nby one\n=======\nby two\n>>>>>>> copy two\n/);
  const listed = w.ok('copy', 'list').copies[0].conflicts;
  assert.deepEqual(listed.map(({ from }) => from), ['two', 'two', 'two']);
  fails(one, /still has two versions/, 'copy', 'merge');
  fails(one, /still has two versions/, 'copy', 'take');
  fails(two, /still has two versions/, 'copy', 'take');

  const settle = (file, keep) => one.ok('copy', 'settle', file, '--keep', keep).conflictsLeft;
  assert.equal(settle('a.txt', 'project'), 2);
  assert.equal(settle('b.bin', 'copy'), 1);
  assert.equal(settle('b.txt', 'project'), 0);
  assert.equal(one.read('a.txt'), lines({ 2: 'by two' }));
  assert.equal(one.read('b.bin'), 'one\0');
  assert.ok(!one.exists('b.txt') && !one.exists('b.from-two.bin'));
  // What was settled counts.
  w.ok('copy', 'merge', 'two');
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('b.bin'), 'one\0');
  assert.deepEqual(w.files(), one.files());
});

// ---- After an older snapshot is restored ----

const back = (side, { id }, ...files) =>
  side.ok('snapshot', 'restore', id, ...files.flatMap((file) => ['--files', file]));
const newest = (side) => side.ok('snapshot', 'list').snapshots.at(-1);

for (const files of [['a.txt'], []]) {
  const what = files.length ? 'a file' : 'a folder';

  check(`${what} that went back to where it began can be merged`, (w) => {
    const [one, two] = [copy(w, 'one'), copy(w, 'two')];
    const began = newest(one);
    one.write('a.txt', lines({ 2: 'by one' }));
    back(one, began, ...files);
    two.write('a.txt', lines({ 2: 'by two' }));
    assert.equal(take(one, 'two').conflicts, undefined);
    assert.equal(one.read('a.txt'), lines({ 2: 'by two' }));
  });

  check(`${what} that went back after its work was taken can be merged`, (w) => {
    const [one, two] = [copy(w, 'one'), copy(w, 'two')];
    const began = newest(one);
    one.write('a.txt', lines({ 2: 'by one' }));
    take(two, 'one');
    back(one, began, ...files);
    one.write('a.txt', lines({ 12: 'also by one' }));
    two.write('a.txt', lines({ 2: 'by two over it' }));
    // The other one builds on what is gone here.
    assert.equal(take(one, 'two').conflicts, undefined);
    assert.equal(one.read('a.txt'), lines({ 2: 'by two over it', 12: 'also by one' }));
  });

  check(`${what} that went back part of the way can be merged`, (w) => {
    const one = copy(w, 'one');
    one.write('a.txt', lines({ 2: 'good' }));
    one.create();
    const good = newest(one);
    one.write('a.txt', lines({ 2: 'good', 12: 'bad' }));
    w.ok('copy', 'merge', 'one');
    back(one, good, ...files);
    one.write('a.txt', lines({ 2: 'better' }));
    // Both had the good line, although only the state after it was ever merged.
    const done = w.ok('copy', 'merge', 'one');
    assert.equal(done.conflicts, undefined);
    assert.match(w.read('a.txt'), /^better$/m);
  });
}

check('what both changed after one went back is still a conflict', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  const began = newest(one);
  one.write('a.txt', lines({ 2: 'gone again' }));
  back(one, began, 'a.txt');
  one.write('a.txt', lines({ 2: 'by one' }));
  two.write('a.txt', lines({ 2: 'by two' }));
  assert.deepEqual(take(one, 'two').conflicts?.map(({ path }) => path), ['a.txt']);
});

check('undoing it after a merge takes nothing from the project', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  const { snapshot } = take(one);
  one.write('b.txt', lines({ 2: 'by one' }));
  w.ok('copy', 'merge', 'one');
  const merged = w.files();
  one.ok('agent', 'undo', snapshot.id);
  assert.equal(one.read('a.txt'), TWENTY);
  w.ok('copy', 'merge', 'one');
  assert.deepEqual(w.files(), merged);
  w.ok('copy', 'update', 'two');
  assert.equal(two.read('a.txt'), lines({ 2: 'by two' }));

  // Undone before a merge, it is only the work of the other copy.
  two.write('a.txt', lines({ 2: 'by two', 8: 'more' }));
  const again = take(one, 'two').snapshot.id;
  one.ok('agent', 'undo', again);
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by two' }));
  const listed = w.ok('copy', 'list').copies.find(({ name }) => name === 'two');
  assert.deepEqual(listed.changed, ['a.txt']);
});

check('work that was taken counts as work until the project has it', (w) => {
  const [one, two] = [copy(w, 'one'), copy(w, 'two')];
  two.write('a.txt', lines({ 2: 'by two' }));
  take(one);
  w.ok('copy', 'remove', 'two', '--force');
  fails(w, /not in the project: a\.txt/, 'copy', 'remove', 'one');
  one.write('a.txt', lines({ 2: 'by one on top' }));
  w.ok('copy', 'merge', 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one on top' }));
  w.ok('copy', 'remove', 'one');
  fails(copy(w, 'three'), /no other copy/, 'copy', 'take');
});

check('it says which copies there are', (w) => {
  copy(w, 'one');
  copy(w, 'two');
  const three = copy(w, 'three');
  fails(three, /There are: one, two/, 'copy', 'take');
  fails(three, /for itself|Name another/, 'copy', 'take', 'three');
  fails(three, /There is no copy four/, 'copy', 'take', 'four');
  fails(w, /in the copy that is to get it/, 'copy', 'take', 'one');
  assert.equal(w.ok('copy', 'take', 'one', '--copy', 'two').copy, 'two');
});

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}

// Every line that is written knows which ones it was written over. So it is known what
// must come out when two folders come together, and when both really changed the same.
const seeds = Number(process.env.HISTORIES ?? 6);
for (const mode of ['', 'undo', 'restore']) {
  check(`nobody's work is lost between three copies${mode && `, with ${mode}`}`, (w) => {
    const SLOTS = 5;
    const FILES = ['a.txt', 'b.txt'];
    /** @type {Map<string, Set<string>>} the lines that a line was written over */
    const over = new Map();
    /** Who wrote a line. */
    const by = new Map();
    const stats = { conflicts: 0, needless: 0, clean: 0 };
    for (let seed = 1; seed <= seeds; seed++) {
      const pick = randomizer(Number(process.env.SEED ?? 1) * 1000 + seed);
      const isNewer = (a, b) => a !== b && over.get(a).has(b);
      const render = (slots) => slots.map((slot) => `${slot}\n-\n-\n-\n`).join('');
      const parse = (text) => text.split('\n').filter((line) => /^(\d|start)/.test(line));
      let count = 0;
      const make = (...old) => {
        const token = `${seed}-${++count}`;
        over.set(token, new Set(old.flatMap((one) => [one, ...over.get(one)])));
        return token;
      };
      for (const file of FILES) {
        w.write(file, render(Array.from({ length: SLOTS }, () => make())));
      }
      const names = ['x', 'y', 'z'].map((name) => `${name}${seed}`);
      const folders = [w];
      const read = (side) => FILES.map((file) => parse(side.read(file)));
      const had = new Map([[w, new Set()]]);
      const see = (side) => read(side).flat().forEach((one) => had.get(side).add(one));
      const steps = [];
      const done = [];
      const join = (to, from, old, theirs, out) => {
        done.push(JSON.stringify([out.message ?? out.error, out.conflicts?.map((c) => c.path)]));
        const clashes = new Set(out.conflicts?.map((clash) => clash.path));
        const isDone = out.success;
        FILES.forEach((file, f) => {
          const now = to.read(file);
          const mine = old[f];
          const real = mine.some((one, i) => {
            const other = theirs[f][i];
            return one !== other && !isNewer(one, other) && !isNewer(other, one);
          });
          if (clashes.has(file)) {
            stats.conflicts++;
            if (!real) {
              stats.needless++;
              done.push(`needless in ${file}: ${mine} and ${theirs[f]}`);
            }
            if (isDone) {
              const slots = mine.map((one, i) => {
                const other = theirs[f][i];
                if (one === other || isNewer(one, other)) return one;
                return isNewer(other, one) ? other : make(one, other);
              });
              to.write(file, render(slots));
            }
            return;
          }
          if (!isDone) return;
          stats.clean++;
          parse(now).forEach((one, i) => {
            const [own, other] = [mine[i], theirs[f][i]];
            const story = () => `${file} ${i}: ${own} and ${other} became ${one}\n${done.join('\n')}`;
            assert.ok(one === own || one === other, story());
            if (mode === '') {
              const newest = own === other || isNewer(own, other) ? own : other;
              assert.equal(one, newest, story());
              assert.ok(own === other || isNewer(own, other) || isNewer(other, own), story());
            } else if (one !== own && !isNewer(one, own)) {
              // It went back, or something else took its place. Only somebody who had
              // it can decide that, and an undo never takes it from who wrote it.
              // A restore can go back to the history before this one, which is not followed.
              const isOld = mode === 'restore' && !own.startsWith(`${seed}-`);
              assert.ok(isOld || had.get(from).has(own), story());
              assert.ok(mode === 'restore' || by.get(own) !== to, story());
            }
          });
        });
      };
      for (let i = 0; i < 40; i++) {
        const what = pick(20);
        const side = folders[pick(folders.length)];
        const place = folders.indexOf(side);
        const label = place ? names[place - 1] : 'project';
        if (folders.length < 4 && (what < 2 || i === 0)) {
          folders.push(copy(w, names[folders.length - 1]));
          had.set(folders.at(-1), new Set(had.get(w)));
          done.push(`copy ${names[folders.length - 2]}`);
        } else if (what < 8) {
          const f = pick(FILES.length);
          const slots = read(side)[f];
          const at = pick(SLOTS);
          const old = slots[at];
          slots[at] = make(old);
          by.set(slots[at], side);
          side.write(FILES[f], render(slots));
          done.push(`${label} writes ${slots[at]} over ${old} in ${FILES[f]}`);
        } else if (what < 15 && place) {
          const others = folders.slice(1).filter((one) => one !== side);
          const kind = pick(others.length ? 4 : 2);
          const [command, to, from] =
            kind === 0 ? ['merge', w, side]
            : kind === 1 ? ['update', side, w]
            : ['take', side, others[pick(others.length)]];
          const args = command === 'take'
            ? ['copy', 'take', names[folders.indexOf(from) - 1], '--copy', label]
            : ['copy', command, label];
          const [old, theirs] = [read(to), read(from)];
          const { out } = w.run(args);
          done.push(args.join(' '));
          if (out.snapshot) steps.push([to, out.snapshot.id]);
          join(to, from, old, theirs, out);
          if (mode === 'restore' && out.success) {
            // What somebody took back before is passed on like any other change.
            had.get(from).forEach((one) => had.get(to).add(one));
          }
        } else if (what < 17 && mode && steps.length) {
          const [where, id] = steps[pick(steps.length)];
          const { out } = where.run(['agent', 'undo', id]);
          if (out.snapshot) steps.push([where, out.snapshot.id]);
          done.push(`undo ${id} ${out.error ?? ''}`);
        } else if (what === 17 && mode === 'restore') {
          const all = side.ok('snapshot', 'list').snapshots.filter((one) => one.id);
          const one = all[pick(Math.min(all.length, 8))];
          const files = pick(2) ? ['--files', 'a.txt'] : [];
          const { out } = side.run(['snapshot', 'restore', one.id, ...files]);
          done.push(`${label} restores ${one.id} ${files} ${out.error ?? ''}`);
          for (const file of FILES) {
            // It may hold two versions, which is not what this is about.
            const slots = parse(side.read(file));
            if (slots.length !== SLOTS) {
              side.write(file, render(Array.from({ length: SLOTS }, () => make(...slots))));
            }
          }
        }
        folders.forEach(see);
      }
      for (const name of names.slice(0, folders.length - 1)) {
        w.ok('copy', 'remove', name, '--force');
      }
      w.ok('store', 'verify');
    }
    if (process.env.STATS) console.log(mode, stats);
    if (mode === '') assert.equal(stats.needless, 0);
  });
}
