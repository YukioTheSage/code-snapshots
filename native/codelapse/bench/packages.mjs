// Compares plain and compressed copies of installed packages in new worktrees.
// Compression is only for NTFS. Elsewhere both do the same.
//
//   node bench/packages.mjs --project <folder> --dir <new folder> [--rounds 10]
//     [--program <codelapse>]
//
// The project needs a package.json, a lock file and node_modules. It is copied first
// and stays as it is. Each new worktree is checked: all packages must be there and up
// to date, and with --run <script>, Node.js runs that file in node_modules.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const exe = process.platform === 'win32' ? '.exe' : '';
const { values } = parseArgs({
  options: {
    project: { type: 'string' },
    dir: { type: 'string' },
    rounds: { type: 'string', default: '10' },
    run: { type: 'string' },
    program: {
      type: 'string',
      default: path.join(here, `../target/release/codelapse${exe}`),
    },
  },
});
if (!values.project || !values.dir || fs.existsSync(values.dir)) {
  console.error('Name a project with --project, and a new folder with --dir.');
  process.exit(1);
}
const base = path.resolve(values.dir);
const repo = path.join(base, 'main');
const program = path.resolve(values.program);
const env = {
  ...process.env,
  CODELAPSE_NO_BACKGROUND: '1',
  CODELAPSE_HOME: path.join(base, 'home'),
};
const run = (file, args, more = {}) =>
  execFileSync(file, args, { cwd: repo, env: { ...env, ...more }, encoding: 'utf8' });
const worktree = (args, more) => JSON.parse(run(program, ['worktree', ...args], more));

fs.mkdirSync(repo, { recursive: true });
for (const name of ['package.json', 'package-lock.json', 'node_modules']) {
  fs.cpSync(path.join(values.project, name), path.join(repo, name), {
    recursive: true,
    verbatimSymlinks: true,
  });
}
fs.writeFileSync(path.join(repo, '.gitignore'), 'node_modules\n');
run('git', ['init', '-q', '-b', 'main']);
run('git', ['add', '-A']);
const who = ['-c', 'user.name=A', '-c', 'user.email=a@example.com'];
run('git', [...who, 'commit', '-qm', 'one']);

const free = () => {
  const { bavail, bsize } = fs.statfsSync(base);
  return bavail * bsize;
};
const ways = {
  plain: { CODELAPSE_COMPRESS_PACKAGES: '' },
  compressed: { CODELAPSE_COMPRESS_PACKAGES: '1' },
};
const found = Object.fromEntries(Object.keys(ways).map((way) => [way, { ms: [], mb: [] }]));
for (let round = 0; round < Number(values.rounds); round++) {
  const order = Object.keys(ways);
  if (round % 2) order.reverse();
  for (const way of order) {
    const before = free();
    const started = performance.now();
    const made = worktree(['add', '../new'], ways[way]);
    found[way].ms.push(performance.now() - started);
    found[way].mb.push((before - free()) / (1 << 20));
    assert.deepEqual(made.packages.copied, ['node_modules']);
    if (values.run) {
      const script = path.join(made.path, 'node_modules', values.run);
      execFileSync(process.execPath, [script, '--version'], { cwd: made.path });
    }
    worktree(['remove', '../new', '--force', '--no-backup']);
    run('git', ['branch', '-D', 'new']);
    worktree(['tidy']);
  }
}
const middle = (all) => all.sort((a, b) => a - b)[all.length >> 1];
for (const [way, { ms, mb }] of Object.entries(found)) {
  const range = `${Math.round(Math.min(...ms))} to ${Math.round(Math.max(...ms))}`;
  console.log(
    `${way}: ${Math.round(middle(ms))} ms (${range}), ${Math.round(middle(mb))} MB, medians of ${ms.length}`,
  );
}
