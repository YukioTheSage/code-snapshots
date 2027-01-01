// What the lists of worktrees and copies tell with --details.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { windows } from './engine.mjs';
import { put, repository } from './repository.mjs';

const check = (name, body, options = {}) =>
  test(name, options, (t) => body(repository(t), t));

const detailed = (w) => w.wt('list', '--details');
const closer = (w, name) =>
  detailed(w).worktrees.find((one) => one.path === w.at(name));

/** A worktree with commits that change these files, each with one line per step. */
function branch(w, name, ...files) {
  w.wt('add', `../${name}`);
  for (const file of files) commitIn(w, name, file);
}

function commitIn(w, name, file, text = `${file} of ${name}\n`) {
  put(w, name, file, text);
  w.gitIn(w.at(name), 'add', '-A');
  w.gitIn(w.at(name), 'commit', '-qm', `${file} in ${name}`);
}

function inMain(w, file, text = 'main\n') {
  w.write(file, text);
  w.git('add', '-A');
  w.git('commit', '-qm', file);
}

check('how work got into the main branch', (w) => {
  const is = (name, merged, how) => {
    const { merged: found, mergedBy } = closer(w, name);
    assert.deepEqual([found, mergedBy], [merged, how], name);
  };
  branch(w, 'none');
  branch(w, 'open', 'o1', 'o2');
  branch(w, 'merged', 'm1', 'm2');
  branch(w, 'rebased', 'r1', 'r2');
  branch(w, 'squashed', 's1', 's2');
  branch(w, 'later', 'l1', 'l2');
  branch(w, 'reverted', 'v1');
  branch(w, 'more', 'x1');
  branch(w, 'half', 'h1', 'h2');
  inMain(w, 'first');
  w.git('merge', '-q', '--no-edit', 'merged');
  w.git('cherry-pick', 'rebased~1', 'rebased');
  for (const name of ['squashed', 'later', 'reverted', 'more']) {
    w.git('merge', '-q', '--squash', name);
    w.git('commit', '-qm', name);
  }
  w.git('cherry-pick', 'half~1');
  // The squashed work has changed since.
  inMain(w, 'l1', 'other\n');
  w.git('revert', '--no-edit', ':/reverted');
  commitIn(w, 'more', 'x2');

  assert.equal(detailed(w).mainBranch, 'main');
  is('none', true, 'merge');
  is('open', false, undefined);
  is('merged', true, 'merge');
  is('rebased', true, 'rebase');
  is('squashed', true, 'squash');
  is('reverted', false, undefined);
  is('more', false, undefined);
  is('half', false, undefined);
  is('later', true, 'squash');
  // The main branch itself has no such answer, and nothing is asked without --details.
  assert.equal('merged' in closer(w, 'main'), false);
  assert.equal('merged' in w.wt('list').worktrees[1], false);
  // Asking leaves nothing behind that git shows.
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
  assert.equal(w.git('status', '--porcelain'), '');
});

check('which branch is the main one', (w) => {
  branch(w, 'new', 'n1');
  w.git('checkout', '-qb', 'work');
  assert.equal(detailed(w).mainBranch, 'main');
  w.git('update-ref', 'refs/remotes/origin/trunk', 'new');
  w.git('symbolic-ref', 'refs/remotes/origin/HEAD', 'refs/remotes/origin/trunk');
  assert.equal(detailed(w).mainBranch, 'trunk');
  assert.equal(closer(w, 'new').merged, true);
  w.git('symbolic-ref', '-d', 'refs/remotes/origin/HEAD');
  w.git('update-ref', '-d', 'refs/remotes/origin/trunk');
  // Only the server has it.
  w.git('update-ref', 'refs/remotes/origin/main', 'new');
  assert.equal(closer(w, 'new').merged, true);
  w.git('update-ref', '-d', 'refs/remotes/origin/main');
  w.git('branch', '-qD', 'main');
  assert.equal(detailed(w).mainBranch, 'work');
  // A name that looks like an option.
  w.git('update-ref', 'refs/heads/--all', 'HEAD');
  w.git('symbolic-ref', 'HEAD', 'refs/heads/--all');
  assert.equal(detailed(w).mainBranch, '--all');
  assert.equal(closer(w, 'new').merged, false);
});

check('worktrees that are odd still have a line', (w) => {
  w.git('worktree', 'add', '-q', '--detach', w.at('detached'));
  commitIn(w, 'detached', 'd');
  w.git('checkout', '-q', '--orphan', 'alone');
  w.git('commit', '-qm', 'no parent');
  w.git('checkout', '-q', 'main');
  w.git('worktree', 'add', '-q', w.at('alone'), 'alone');
  w.git('worktree', 'add', '-q', w.at('gone'));
  fs.renameSync(w.at('gone'), w.at('moved'));
  w.git('worktree', 'add', '-q', w.at('broken'));
  const broken = w.at('broken', '.git');
  fs.rmSync(broken, { force: true });
  fs.writeFileSync(broken, 'gitdir: /nowhere\n');
  assert.equal(closer(w, 'detached').merged, false);
  // The same files, but no commit in common.
  assert.equal(typeof closer(w, 'alone').merged, 'boolean');
  assert.equal(closer(w, 'gone').missing, true);
  assert.equal('size' in closer(w, 'gone'), false);
  assert.ok(closer(w, 'broken'));
  assert.equal(detailed(w).worktrees.length, 5);
});

check('a branch with no common commit and other files is not merged', (w) => {
  w.git('checkout', '-q', '--orphan', 'alone');
  w.git('rm', '-rqf', '.');
  inMain(w, 'other');
  w.git('checkout', '-q', 'main');
  w.git('worktree', 'add', '-q', w.at('alone'), 'alone');
  const alone = detailed(w).worktrees.find(
    (one) => path.basename(one.path) === 'alone',
  );
  assert.equal(alone.merged, false);
});

check('size, and which ignored files are only there', (w) => {
  w.write('.env', 'a=1\n');
  w.write('.worktreeinclude', '.env\n');
  w.wt('add', '../new');
  const { size, ignored, uncommitted } = closer(w, 'new');
  assert.equal(uncommitted, 0);
  assert.ok(size > 3 * 1024 * 1024 && size < 4 * 1024 * 1024, `${size}`);
  // The same as in the main folder.
  assert.deepEqual([ignored.files, ignored.onlyHereCount], [1, 0]);

  put(w, 'new', '.env', 'a=2\n');
  // npm writes its mark after the files of the packages.
  put(w, 'new', 'node_modules/a/index.js', 'x'.repeat(1000));
  put(w, 'new', 'node_modules/.package-lock.json', '{}');
  put(w, 'new', 'a.log', 'log\n');
  put(w, 'new', 'untracked');
  put(w, 'new', 'a.txt', 'changed\n');
  const after = closer(w, 'new');
  assert.equal(after.uncommitted, 2);
  assert.deepEqual(after.ignored.onlyHere, ['.env', 'a.log']);
  assert.equal(after.ignored.onlyHereCount, 2);
  assert.equal(after.ignored.onlyHereBytes, 8);
  assert.equal(after.ignored.files, 4);
  assert.equal(after.ignored.bytes, 1010);
  assert.deepEqual(after.ignored.canBeMadeAgain, ['node_modules']);
  assert.equal(after.size, size + 1006 + 'untracked\n'.length + 'changed\n'.length - 'a\n'.length);
  // The list changes nothing.
  assert.equal(fs.readFileSync(w.at('new', '.env'), 'utf8'), 'a=2\n');
});

check('a file with two names counts once', (w) => {
  w.wt('add', '../new');
  const before = closer(w, 'new').size;
  put(w, 'new', 'big.log', 'x'.repeat(100_000));
  fs.linkSync(w.at('new', 'big.log'), w.at('new', 'same.log'));
  assert.equal(closer(w, 'new').size, before + 100_000);
}, { skip: windows });

check('many ignored files are counted, and only some named', (w) => {
  w.wt('add', '../new');
  for (let i = 0; i < 300; i++) put(w, 'new', `out${i}.log`, 'x');
  const { ignored } = closer(w, 'new');
  assert.equal(ignored.onlyHereCount, 300);
  assert.ok(ignored.onlyHere.length <= 20, `${ignored.onlyHere.length}`);
});

check('copies', (w) => {
  w.write('.env', 'a=1\n');
  w.copy = (...args) => w.ok('copy', ...args);
  const { path } = w.copy('add', 'one', '--include', '.env');
  const one = () =>
    w.copy('list', '--details').copies.find((copy) => copy.name === 'one');
  assert.ok(one().size > 3 * 1024 * 1024 && one().size < 4 * 1024 * 1024);
  assert.equal(one().ignored.onlyHereCount, 0);
  fs.writeFileSync(`${path}/.env`, 'a=2\n');
  fs.writeFileSync(`${path}/b.log`, 'b\n');
  assert.deepEqual(one().ignored.onlyHere, ['.env', 'b.log']);
  assert.equal('size' in w.copy('list').copies[0], false);
  // One without its folder.
  fs.renameSync(path, `${path}-moved`);
  assert.ok(one());
});

check('ten at once', (w) => {
  for (let i = 0; i < 10; i++) branch(w, `w${i}`, `f${i}`);
  const { worktrees } = detailed(w);
  assert.deepEqual(
    worktrees.map((one) => one.branch),
    ['main', ...Array.from({ length: 10 }, (_, i) => `w${i}`)],
  );
  assert.ok(worktrees.slice(1).every((one) => one.merged === false));
});
