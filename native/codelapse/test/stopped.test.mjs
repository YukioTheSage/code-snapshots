// A removal, or bringing something back, that is stopped at any moment loses nothing.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, test } from 'node:test';
import { windows } from './engine.mjs';
import { looks, put, repository } from './repository.mjs';

const testBin = process.env.CODELAPSE_TEST_BIN;
const options = { skip: !testBin && 'needs a build with crash-test' };

/**
 * Packages come back with a tool. So after a stop they are all there, or the answer
 * names them. Half of them without a word would be the worst.
 */
const packages = Array.from({ length: 8 }, (_, i) => `node_modules/p${i % 3}/${i}.js`);
const install = (w, at) => {
  for (const file of packages) put(w, at, file);
  put(w, at, 'node_modules/.yarn-integrity', '{}');
};
const checkPackages = (w, at, back, moment) => {
  const gone = packages.filter((file) => !fs.existsSync(w.at(at, file)));
  if (gone.length > 0) {
    assert.deepEqual(back?.missing, ['node_modules'], `${moment}: ${gone}`);
  }
  fs.rmSync(w.at(at, 'node_modules'), { recursive: true, force: true });
  install(w, at);
};

/**
 * Stops a step at its first and last moments, and at some in between, which are mostly in
 * the middle of a file. attempt says whether the step came to its end before the nth.
 */
function stopAtMoments(attempt) {
  let [last, end] = [0, 1];
  while (!attempt(end)) [last, end] = [end, end * 2];
  while (end - last > 1) {
    const middle = (last + end) >> 1;
    if (attempt(middle)) end = middle;
    else last = middle;
  }
  assert.ok(last > 5, `${last}`);
  const every = Math.ceil(last / 15);
  for (let at = 1; at <= last; at++) {
    if (at <= 12 || at > last - 12 || at % every === 0) attempt(at);
    // Once more, with somebody who does not look at the list first.
    if (at > last - 12) attempt(at, true);
  }
}

describe('stopped anywhere', { concurrency: true }, () => {
const memory = '/dev/shm';
const hasOther =
  fs.existsSync(memory) && fs.statSync(memory).dev !== fs.statSync(os.tmpdir()).dev;
const places = { 'a worktree': false, 'a worktree on another drive': true };

for (const [name, isOther] of Object.entries(places)) {
  const skip = options.skip || (isOther && !hasOther && 'needs a second drive');
  test(name, { skip }, (t) => stopWorktree(t, isOther));
}

function stopWorktree(t, isOther) {
  const w = repository(t, { command: [path.resolve(testBin)] });
  let folder = '../new';
  if (isOther) {
    const other = fs.mkdtempSync(path.join(memory, 'codelapse-'));
    t.after(() => fs.rmSync(other, { recursive: true, force: true }));
    folder = path.join(other, 'new');
    const at = w.at;
    w.at = (first, ...rest) =>
      first === 'new' ? path.join(folder, ...rest) : at(first, ...rest);
  }
  // Fewer files, so that there are fewer moments.
  w.git('rm', '-rq', 'many', 'src', 'big.bin');
  w.git('commit', '-qm', 'small');
  w.wt('add', folder, 'new');
  install(w, 'new');
  put(w, 'new', '.env', 'mine');
  put(w, 'new', 'x.log', 'x'.repeat(2000));
  put(w, 'new', 'a.txt', 'changed');
  fs.rmSync(w.at('new', 'empty'));
  // The packages are looked at on their own.
  const before = () => {
    const all = looks(w, 'new');
    const files = all.files.filter((line) => !line.startsWith('node_modules'));
    const status = all.status.replace('! node_modules/\n', '');
    return { ...all, files, status };
  };
  const wanted = before();
  const steps = { remove: [folder, '--force'], tidy: [], restore: [] };
  let unanswered = 0;
  for (const [step, args] of Object.entries(steps)) {
    stopAtMoments((at, isBlind = false) => {
      // The state before the step.
      if (step !== 'remove') w.wt('remove', folder, '--force');
      if (step === 'restore') w.wt('tidy');
      const env = { CODELAPSE_CRASH_AT: String(at) };
      const { code, out } = w.run(['worktree', step, ...args], env);
      let back = step === 'restore' && code === 0 ? out : undefined;
      if (step === 'restore' && isBlind) {
        // Whoever asks again at once gets the answer, unless not even a note is left.
        const again = w.run(['worktree', 'restore']);
        if (again.code === 0) back = again.out;
        else unanswered += 1;
      }
      // Either the worktree is there, or it is in the list of removed ones.
      const { worktrees, removed } = w.wt('list');
      const isBack = worktrees.length === 2 && !worktrees[1].unfinished;
      assert.notEqual(removed.length > 0, isBack, `${step} ${at}`);
      if (removed.length > 0) back = w.wt('restore');
      assert.deepEqual(before(), wanted, `${step} ${at}`);
      // The list has said that it is all back, so there is no answer to compare.
      if (back || step !== 'restore') checkPackages(w, 'new', back, `${step} ${at}`);
      else install(w, 'new');
      assert.deepEqual(w.wt('list').removed, []);
      return code === 0;
    });
  }
  assert.ok(unanswered <= 1, `${unanswered}`);
  w.wt('tidy');
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/kept')), []);
}

test('a copy', options, (t) => {
  const w = repository(t, { command: [path.resolve(testBin)] });
  w.git('rm', '-rq', 'many', 'src', 'big.bin');
  // Windows does not make that link: a link to a file needs a right the runner lacks.
  if (!windows) w.git('rm', '-q', 'link');
  const at = 'main-copies/one';
  w.ok('copy', 'add', 'one');
  install(w, at);
  put(w, at, '.env', 'mine');
  put(w, at, 'x.log', 'x'.repeat(2000));
  put(w, at, 'a.txt', 'changed');
  put(w, at, 'new.txt', 'new');
  const files = () =>
    fs
      .readdirSync(w.at(at))
      .filter((name) => !['.snapshots', 'node_modules'].includes(name))
      .map((name) => {
        const full = w.at(at, name);
        return [name, fs.statSync(full).mode, fs.readFileSync(full, 'utf8')];
      });
  const before = files();
  const work = w.ok('copy', 'list').copies[0].changed;
  const steps = { remove: ['one', '--force'], restore: [] };
  for (const [step, args] of Object.entries(steps)) {
    stopAtMoments((moment) => {
      if (step === 'restore') w.ok('copy', 'remove', 'one', '--force');
      const env = { CODELAPSE_CRASH_AT: String(moment) };
      const { code, out } = w.run(['copy', step, ...args], env);
      let back = step === 'restore' && code === 0 ? out : undefined;
      const { copies, removed } = w.ok('copy', 'list');
      assert.equal(copies.length + removed.length, 1, `${step} ${moment}`);
      if (removed.length > 0) back = w.ok('copy', 'restore', 'one');
      assert.deepEqual(files(), before, `${step} ${moment}`);
      if (back || step !== 'restore') checkPackages(w, at, back, `${step} ${moment}`);
      else install(w, at);
      const list = w.ok('copy', 'list');
      assert.deepEqual(list.copies[0].changed, work);
      assert.deepEqual(list.removed, []);
      return code === 0;
    });
  }
  assert.deepEqual(fs.readdirSync(w.at('main-copies')), ['one']);
});
});
