// A removal, or bringing something back, that is stopped at any moment loses nothing.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { looks, put, repository } from './repository.mjs';

const testBin = process.env.CODELAPSE_TEST_BIN;
const options = { skip: !testBin && 'needs a build with crash-test' };

/** Every one of the first moments. Later ones are mostly in the middle of a file. */
function* moments() {
  for (let at = 1; at < 5000; at = at < 40 ? at + 1 : Math.ceil(at * 1.25)) {
    yield at;
  }
}

test('a worktree', options, (t) => {
  const w = repository(t, { command: [path.resolve(testBin)] });
  // Fewer files, so that there are fewer moments.
  w.git('rm', '-rq', 'many', 'src', 'big.bin');
  w.git('commit', '-qm', 'small');
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  put(w, 'new', 'x.log', 'x'.repeat(2000));
  put(w, 'new', 'a.txt', 'changed');
  fs.rmSync(w.at('new', 'empty'));
  const before = looks(w, 'new');
  const steps = { remove: ['../new', '--force'], tidy: [], restore: [] };
  const stops = {};
  for (const [step, args] of Object.entries(steps)) {
    stops[step] = 0;
    for (const at of moments()) {
      // The state before the step.
      if (step !== 'remove') w.wt('remove', '../new', '--force');
      if (step === 'restore') w.wt('tidy');
      const env = { CODELAPSE_CRASH_AT: String(at) };
      const { code } = w.run(['worktree', step, ...args], env);
      stops[step] += code === 0 ? 0 : 1;
      // Either the worktree is there, or it is in the list of removed ones.
      const { worktrees, removed } = w.wt('list');
      if (removed.length === 0) {
        assert.equal(worktrees.length, 2, `${step} ${at}`);
      } else {
        w.wt('restore');
      }
      assert.deepEqual(looks(w, 'new'), before, `${step} ${at}`);
      assert.deepEqual(w.wt('list').removed, []);
      if (code === 0) break;
    }
  }
  w.wt('tidy');
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/kept')), []);
  assert.ok(Object.values(stops).every((count) => count > 5), `${JSON.stringify(stops)}`);
});

test('a copy', options, (t) => {
  const w = repository(t, { command: [path.resolve(testBin)] });
  w.git('rm', '-rq', 'many', 'src', 'big.bin', 'link');
  const at = 'main-copies/one';
  w.ok('copy', 'add', 'one');
  put(w, at, '.env', 'mine');
  put(w, at, 'x.log', 'x'.repeat(2000));
  put(w, at, 'a.txt', 'changed');
  put(w, at, 'new.txt', 'new');
  const files = () =>
    fs
      .readdirSync(w.at(at))
      .filter((name) => name !== '.snapshots')
      .map((name) => {
        const full = w.at(at, name);
        return [name, fs.statSync(full).mode, fs.readFileSync(full, 'utf8')];
      });
  const before = files();
  const work = w.ok('copy', 'list').copies[0].changed;
  const steps = { remove: ['one', '--force'], restore: [] };
  const stops = {};
  for (const [step, args] of Object.entries(steps)) {
    stops[step] = 0;
    for (const moment of moments()) {
      if (step === 'restore') w.ok('copy', 'remove', 'one', '--force');
      const env = { CODELAPSE_CRASH_AT: String(moment) };
      const { code } = w.run(['copy', step, ...args], env);
      stops[step] += code === 0 ? 0 : 1;
      const { copies, removed } = w.ok('copy', 'list');
      assert.equal(copies.length + removed.length, 1, `${step} ${moment}`);
      if (removed.length > 0) w.ok('copy', 'restore', 'one');
      assert.deepEqual(files(), before, `${step} ${moment}`);
      const list = w.ok('copy', 'list');
      assert.deepEqual(list.copies[0].changed, work);
      assert.deepEqual(list.removed, []);
      if (code === 0) break;
    }
  }
  assert.deepEqual(fs.readdirSync(w.at('main-copies')), ['one']);
  assert.ok(Object.values(stops).every((count) => count > 5), `${JSON.stringify(stops)}`);
});
