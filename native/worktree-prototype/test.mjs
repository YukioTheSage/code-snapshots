// Checks that the prototype's worktrees match the ones git makes.
//
// usage: node test.mjs <wt binary> [folder on the disk to test]
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import {
  chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, realpathSync,
  rmSync, statSync, symlinkSync, writeFileSync,
} from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, test } from 'node:test';

const wt = path.resolve(process.argv[2]);
const parent = process.argv[3] ?? os.tmpdir();
const windows = process.platform === 'win32';

let base;
let repo;
const at = (...parts) => path.join(base, ...parts);
const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8' });
const write = (name, body) => {
  mkdirSync(path.dirname(path.join(repo, name)), { recursive: true });
  writeFileSync(path.join(repo, name), body);
};
// Files written in the same instant as the index are re-read by git, which
// would send every file down the fallback path.
const settle = () => {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1100);
  rmSync(path.join(repo, '.git', 'index'));
  git(repo, 'reset', '--quiet');
};
const add = (dest, ...args) => {
  const r = spawnSync(wt, ['add', at(dest), ...args], { cwd: repo, encoding: 'utf8' });
  return { code: r.status, stderr: r.stderr, ...(r.status === 0 ? JSON.parse(r.stdout) : {}) };
};
const tree = (root, dir = '') =>
  readdirSync(path.join(root, dir), { withFileTypes: true })
    .filter((d) => d.name !== '.git')
    .flatMap((d) => {
      const rel = path.join(dir, d.name);
      const full = path.join(root, rel);
      if (d.isDirectory()) return [`${rel}/`, ...tree(root, rel)];
      if (d.isSymbolicLink()) return [`${rel} -> ${readlinkSync(full)}`];
      return [`${rel} ${windows ? '' : lstatSync(full).mode.toString(8)} ${readFileSync(full, 'base64')}`];
    })
    .sort();
// diff-files compares recorded stat data without refreshing it, so it also
// proves that the index we wrote describes the files on disk.
const assertSameAsGit = (dest) => {
  assert.equal(spawnSync('git', ['diff-files', '--quiet'], { cwd: at(dest) }).status, 0, 'index stat data');
  git(repo, 'worktree', 'add', '--quiet', '--detach', at('reference'));
  assert.equal(git(at(dest), 'status', '--porcelain'), '');
  assert.deepEqual(tree(at(dest)), tree(at('reference')));
  assert.equal(git(at(dest), 'ls-files', '-s'), git(at('reference'), 'ls-files', '-s'));
};

beforeEach(() => {
  base = realpathSync(mkdtempSync(path.join(parent, 'wt-test-')));
  repo = at('repo');
  mkdirSync(repo);
  git(repo, 'init', '--quiet');
  git(repo, 'config', 'user.name', 'test');
  git(repo, 'config', 'user.email', 'test@example.invalid');
  git(repo, 'config', 'core.autocrlf', 'false');
  write('.gitignore', 'node_modules\n');
  write('a.txt', 'a\n');
  write('empty', '');
  write('src/deep/er/b.ts', 'b\n'.repeat(5000));
  write('src/deep-sibling/c.ts', 'c');
  write('src/with space/naïve 文件.md', 'unicode\n');
  write('big.bin', Buffer.alloc(3 * 1024 * 1024 + 17, 'xyz'));
  if (!windows) {
    write('run.sh', '#!/bin/sh\n');
    chmodSync(path.join(repo, 'run.sh'), 0o755);
    symlinkSync('src/deep', path.join(repo, 'link'));
  }
  git(repo, 'add', '.');
  git(repo, 'commit', '--quiet', '-m', 'one');
  settle();
});
afterEach(() => rmSync(base, { recursive: true, force: true, maxRetries: 5 }));

for (const mode of ['auto', 'copy']) {
  test(`clean repository, ${mode}`, () => {
    const r = add('w', '--mode', mode);
    assert.equal(r.code, 0, r.stderr);
    assert.equal(r.git_fallback, false);
    assertSameAsGit('w');
  });
}

test('writing to the new worktree leaves the original alone', () => {
  add('w');
  writeFileSync(at('w', 'big.bin'), 'changed', { flag: 'r+' });
  assert.equal(readFileSync(path.join(repo, 'big.bin'), 'utf8').slice(0, 7), 'xyzxyzx');
  assert.equal(git(repo, 'status', '--porcelain'), '');
});

test('uncommitted edits, deletions and staged changes stay behind', () => {
  write('a.txt', 'A\n'); // same size as the committed file
  rmSync(path.join(repo, 'src/deep/er/b.ts'));
  write('staged.txt', 'staged\n');
  git(repo, 'add', 'staged.txt');
  const before = git(repo, 'status', '--porcelain');
  const r = add('w');
  assert.equal(r.code, 0, r.stderr);
  assert.equal(r.git_fallback, true);
  assertSameAsGit('w');
  assert.equal(git(repo, 'status', '--porcelain'), before);
});

test('an edit made in the same instant as the index is not trusted', () => {
  write('a.txt', '1\n');
  git(repo, 'commit', '--quiet', '-am', 'two');
  write('a.txt', '2\n');
  assert.equal(add('w').code, 0);
  assertSameAsGit('w');
});

for (const [name, change] of [
  ['index version 4', () => git(repo, 'update-index', '--index-version', '4')],
  ['skip-worktree', () => git(repo, 'update-index', '--skip-worktree', 'a.txt')],
  ['split index', () => git(repo, 'update-index', '--split-index')],
]) {
  test(`${name} is left to git`, () => {
    change();
    const r = add('w');
    assert.equal(r.code, 0, r.stderr);
    assert.equal(r.git_fallback, true);
    assertSameAsGit('w');
  });
}

test('works from a linked worktree and creates a branch', () => {
  assert.equal(add('w1').code, 0);
  const r = spawnSync(wt, ['add', at('w'), '-b', 'topic'], { cwd: at('w1'), encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(JSON.parse(r.stdout).git_fallback, false);
  assert.equal(git(at('w'), 'branch', '--show-current').trim(), 'topic');
  assertSameAsGit('w');
});

test('includes untracked folders with their modification times', () => {
  write('node_modules/pkg/index.js', 'module.exports = 1\n');
  if (!windows) {
    mkdirSync(path.join(repo, 'node_modules/.bin'));
    symlinkSync('../pkg/index.js', path.join(repo, 'node_modules/.bin/pkg'));
  }
  const r = add('w', '--include', 'node_modules');
  assert.equal(r.code, 0, r.stderr);
  assert.equal(git(at('w'), 'status', '--porcelain'), '');
  assert.deepEqual(tree(at('w', 'node_modules')), tree(path.join(repo, 'node_modules')));
  const mtime = (root) => Math.floor(statSync(path.join(root, 'node_modules/pkg/index.js')).mtimeMs);
  assert.equal(mtime(at('w')), mtime(repo));
});

test('refuses unsafe includes and an existing destination', () => {
  for (const bad of ['../x', '/etc', '.git', 'src/../..', 'missing', 'src']) {
    assert.notEqual(add('w', '--include', bad).code, 0, bad);
    if (existsSync(at('w'))) git(repo, 'worktree', 'remove', '--force', at('w'));
  }
  mkdirSync(at('taken'));
  writeFileSync(at('taken', 'mine.txt'), 'mine');
  assert.notEqual(add('taken').code, 0);
  assert.deepEqual(readdirSync(at('taken')), ['mine.txt']);
});

test('git can remove the worktree', () => {
  add('w');
  git(repo, 'worktree', 'remove', at('w'));
  assert.equal(existsSync(at('w')), false);
  git(repo, 'fsck', '--strict');
});
