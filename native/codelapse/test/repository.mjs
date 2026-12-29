// A git repository for tests, with room for worktrees and copies next to it.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { windows, workspace } from './engine.mjs';

export const env = {
  GIT_AUTHOR_NAME: 'A',
  GIT_AUTHOR_EMAIL: 'a@example.com',
  GIT_COMMITTER_NAME: 'A',
  GIT_COMMITTER_EMAIL: 'a@example.com',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: windows ? 'NUL' : '/dev/null',
  // Tests say themselves when to tidy.
  CODELAPSE_NO_BACKGROUND: '1',
};

/** A repository in a folder of its own, with room for worktrees next to it. */
export function repository(t, engine) {
  const w = workspace(t, engine);
  w.base = w.dir;
  // The home folder of whoever runs the tests stays as it is.
  w.env = {
    ...env,
    CODELAPSE_HOME: path.join(w.base, 'home'),
    npm_config_cache: path.join(w.base, 'npm-cache'),
  };
  w.dir = path.join(w.base, 'main');
  fs.mkdirSync(w.dir);
  w.at = (name, ...rest) => path.join(w.base, name, ...rest);
  w.gitIn = (dir, ...args) =>
    execFileSync('git', args, {
      cwd: dir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, ...env },
    });
  w.git = (...args) => w.gitIn(w.dir, ...args);
  w.wt = (...args) => w.ok('worktree', ...args);
  w.git('init', '-q', '-b', 'main');
  w.git('config', 'core.autocrlf', 'false');
  w.write('.gitignore', 'node_modules\n*.log\n.env\n');
  w.write('a.txt', 'a\n');
  w.write('empty', '');
  w.write('src/deep/er/b.ts', 'b\n'.repeat(5000));
  w.write('src/deep-sibling/c.ts', 'c');
  w.write('src/with space/naïve 文件.md', 'unicode\n');
  w.write('big.bin', Buffer.alloc(3 * 1024 * 1024 + 17, 'xyz'));
  for (let i = 0; i < 120; i++) {
    w.write(`many/${i}.txt`, `${i}\n`);
  }
  if (!windows) {
    w.write('run.sh', '#!/bin/sh\n');
    fs.chmodSync(w.path('run.sh'), 0o755);
    fs.symlinkSync('src/deep', w.path('link'));
  }
  w.git('add', '-A');
  w.git('commit', '-q', '-m', 'one');
  settle(w);
  return w;
}

/** Makes git's list newer than the files, as it is after a second of rest. */
export function settle(w) {
  const old = Date.now() / 1000 - 100;
  const files = w.git('ls-files', '-z').split('\0').filter(Boolean);
  for (const file of files) {
    fs.lutimesSync(w.path(file), old, old);
  }
  w.git('update-index', '-q', '--refresh');
}

export function tree(top, dir = '') {
  return fs
    .readdirSync(path.join(top, dir), { withFileTypes: true })
    .filter((entry) => entry.name !== '.git')
    .flatMap((entry) => {
      const rel = [dir, entry.name].filter(Boolean).join('/');
      const full = path.join(top, rel);
      if (entry.isDirectory()) {
        return [`${rel}/`, ...tree(top, rel)];
      }
      if (entry.isSymbolicLink()) {
        return [`${rel} -> ${fs.readlinkSync(full)}`];
      }
      const mode = windows ? '' : fs.statSync(full).mode.toString(8);
      return [`${rel} ${mode} ${fs.readFileSync(full, 'base64')}`];
    })
    .sort();
}

/** Writes a file into a worktree. */
export function put(w, name, file, text = `${file}\n`) {
  const full = w.at(name, file);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, text);
  return full;
}

/** All that is there, with modes, and what git says about it. */
export const looks = (w, name) => ({
  files: tree(w.at(name)),
  status: w.gitIn(w.at(name), 'status', '--porcelain=v2', '--ignored', '--branch'),
  staged: w.gitIn(w.at(name), 'ls-files', '-s'),
});
