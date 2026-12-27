// Copies that write, take, update, merge, undo, are removed and come back, in any order.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 6);
const FIRST = Number(process.env.CODELAPSE_FIRST ?? 0);
const NAMES = ['one', 'two', 'three'];
const STEPS = 30;

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

function random(seed) {
  let state = seed + 1;
  const next = () => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return state >> 8;
  };
  return (count) => next() % count;
}

/** The lines and files that belong to one of the copies, wherever they are now. */
function own(w, name) {
  const lines = w.read('a.txt').split('\n');
  const files = fs
    .readdirSync(w.dir)
    .filter((file) => file.startsWith(`${name}-`));
  return [
    ...lines.filter((line) => line.startsWith(`${name} `)),
    ...files.sort().map((file) => `${file} ${w.read(file)}`),
  ];
}

function start(t) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const project = at(outer, outer.path('app'));
  project.write('package.json', '{}\n');
  // Enough stays the same between the lines that each can be merged by itself.
  const lines = NAMES.flatMap((name) =>
    [0, 1].map((slot) => `${name} ${slot}: 0\n--- ${name}${slot}\n===\n`),
  );
  project.write('a.txt', lines.join(''));
  const add = (name) => at(project, project.ok('copy', 'add', name).path);
  return { project, copies: NAMES.map(add) };
}

/**
 * Each copy changes only what is its own, and undoes only what it got from others. So there is never a conflict, nothing that is
 * brought to it changes that, and the project ends with each as its owner left it.
 */
function history(t, seed) {
  const pick = random(seed);
  const { project, copies } = start(t);
  // The takes, updates and undos in each copy.
  const steps = NAMES.map(() => []);
  const note = (i, { snapshot }) => snapshot && steps[i].push(snapshot.id);
  for (let n = 1; n <= STEPS; n += 1) {
    const i = pick(NAMES.length);
    const [w, name] = [copies[i], NAMES[i]];
    const what = pick(13);
    if (what < 4) {
      const line = new RegExp(`^${name} ${pick(2)}: `, 'm').exec(
        w.read('a.txt'),
      )[0];
      const text = w
        .read('a.txt')
        .replace(new RegExp(`^${line}.*`, 'm'), line + n);
      w.write('a.txt', text);
      const file = `${name}-${pick(2)}.txt`;
      if (pick(3) === 0) {
        if (w.exists(file)) w.remove(file);
        else w.write(file, `${n}\n`);
      }
      if (pick(2)) w.create();
      continue;
    }
    const before = own(w, name);
    if (what < 6) {
      const other = NAMES[(i + 1 + pick(2)) % NAMES.length];
      const out = w.ok('copy', 'take', other);
      assert.equal(out.conflicts, undefined);
      note(i, out);
    } else if (what < 7) {
      const out = project.ok('copy', 'update', name);
      assert.equal(out.conflicts, undefined);
      note(i, out);
    } else if (what < 9) {
      project.ok('copy', 'merge', name);
      assert.deepEqual(own(project, name), before);
    } else if (what < 11) {
      // Any of them, also one that others were built on or that is undone already.
      if (steps[i].length) {
        note(i, w.run(['agent', 'undo', steps[i][pick(steps[i].length)]]).out);
      }
    } else {
      project.ok('copy', 'remove', name, '--force');
      // One that has nothing of its own is not kept.
      const isBack = project.run(['copy', 'restore', name]).code === 0;
      if (!isBack) {
        project.ok('copy', 'add', name);
        steps[i] = [];
      }
    }
    assert.deepEqual(own(w, name), before);
  }
  const last = NAMES.map((name, i) => own(copies[i], name));
  for (const name of NAMES) {
    project.ok('copy', 'merge', name);
  }
  assert.deepEqual(
    NAMES.map((name) => own(project, name)),
    last,
  );
}

for (let seed = FIRST; seed < FIRST + HISTORIES; seed += 1) {
  test(`copies that work in any order, history ${seed}`, (t) =>
    history(t, seed));
}
