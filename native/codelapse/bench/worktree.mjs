// Races `codelapse worktree add` and `codelapse copy add` against `git worktree add`.
//
//   node bench/worktree.mjs --dir <new folder> [--files 10000] [--extra 0]
//     [--rounds 7] [--program <codelapse>]
//
// --extra adds that many files in node_modules, which git does not track. They
// are then included by codelapse; git has no way to do that.
//
// Every round makes one worktree in each way, in a different order each time,
// and checks that git finds nothing wrong with it. The first `git status` in
// each is timed as well: git reads files again that are as new as its list.

import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const exe = process.platform === 'win32' ? '.exe' : '';
const { values } = parseArgs({
  options: {
    dir: { type: 'string' },
    files: { type: 'string', default: '10000' },
    extra: { type: 'string', default: '0' },
    rounds: { type: 'string', default: '7' },
    program: {
      type: 'string',
      default: path.join(here, `../target/release/codelapse${exe}`),
    },
  },
});
const [files, extra, rounds] = ['files', 'extra', 'rounds'].map((name) =>
  Number(values[name]),
);
if (!values.dir || fs.existsSync(values.dir)) {
  console.error('Name a folder that does not exist yet with --dir.');
  process.exit(1);
}
const base = path.resolve(values.dir);
const repo = path.join(base, 'repo');
const program = path.resolve(values.program);
const env = { ...process.env, CODELAPSE_NO_BACKGROUND: '1' };
const run = (cwd, file, ...args) =>
  execFileSync(file, args, { cwd, env, encoding: 'utf8', maxBuffer: 1 << 28 });
const git = (...args) => run(repo, 'git', ...args);
const lapse = (...args) => run(repo, program, 'worktree', ...args);

let seed = 7;
const random = () =>
  (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;

function fill(top, count) {
  for (let i = 0; i < count; i++) {
    const dir = path.join(repo, top, `p${i % 40}`, `m${((i / 40) | 0) % 25}`);
    fs.mkdirSync(dir, { recursive: true });
    const lines = Array.from(
      { length: 20 + random() * 330 },
      (_, n) => `const v${n} = ${(random() * 1e6) | 0};\n`,
    );
    fs.writeFileSync(path.join(dir, `f${i}.ts`), lines.join(''));
  }
}

fs.mkdirSync(repo, { recursive: true });
git('init', '-q');
git('config', 'user.name', 'bench');
git('config', 'user.email', 'bench@example.invalid');
git('config', 'core.autocrlf', 'false');
fs.writeFileSync(path.join(repo, '.gitignore'), 'node_modules\n');
fill('src', files);
fill('node_modules', extra);
git('add', '-A');
git('commit', '-qm', 'one');
const include = extra ? ['--include', 'node_modules'] : [];
const cores = os.availableParallelism();

const ways = {
  git: (to) => git('worktree', 'add', '-q', '--detach', to),
  [`git, ${cores} workers`]: (to) =>
    git(
      ...['-c', `checkout.workers=${cores}`],
      ...['worktree', 'add', '-q', '--detach', to],
    ),
  'codelapse, copy': (to) => {
    const answer = JSON.parse(lapse('add', to, '--detach', ...include));
    assert.equal(answer.fromSpare, false);
  },
  'codelapse, spare': (to) => {
    const answer = JSON.parse(lapse('add', to, '--detach', ...include));
    assert.equal(answer.fromSpare, true);
  },
};
const own = (isSpare) => (to) => {
  const args = ['copy', 'add', 'made', '--path', to, ...include];
  assert.equal(JSON.parse(run(repo, program, ...args)).fromSpare, isSpare);
};
// These are no worktrees, so git knows nothing of them.
ways['copy add'] = own(false);
ways['copy add, spare'] = own(true);
const times = Object.fromEntries(
  Object.keys(ways).map((name) => [name, { add: [], status: [] }]),
);
const timed = (list, action) => {
  const start = performance.now();
  const result = action();
  list.push(performance.now() - start);
  return result;
};

// The list of files must be older than now, as it is in a real project.
const pause = (ms) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
pause(1100);
git('status');

const names = Object.keys(ways);
for (let round = 0; round <= rounds; round++) {
  for (let i = 0; i < names.length; i++) {
    const name = names[(i + round) % names.length];
    const isSpare = name.endsWith('spare');
    const isCopy = name.startsWith('copy');
    for (const what of ['worktree', 'copy']) {
      const count = isSpare && isCopy === (what === 'copy') ? '1' : '0';
      run(repo, program, what, 'prepare', '--count', count, ...include);
    }
    if (process.platform === 'linux') {
      spawnSync('sync');
    }
    const to = path.join(base, 'made');
    // The first round only warms up.
    const kept = round ? times[name] : { add: [], status: [] };
    timed(kept.add, () => ways[name](to));
    if (!isCopy) {
      const status = timed(kept.status, () =>
        run(to, 'git', 'status', '--porcelain'),
      );
      assert.equal(status, '');
      assert.equal(
        spawnSync('git', ['diff-files', '--quiet'], { cwd: to }).status,
        0,
      );
    }
    const count = (top) =>
      fs
        .readdirSync(path.join(to, top), { recursive: true })
        .filter((file) => file.endsWith('.ts')).length;
    assert.equal(count('src'), files);
    if (extra && !name.startsWith('git')) {
      assert.equal(count('node_modules'), extra);
    }
    if (isCopy) {
      run(repo, program, 'copy', 'remove', 'made');
    } else {
      git('worktree', 'remove', '--force', to);
    }
  }
}
const starts = [];
for (let i = 0; i < 20; i++) {
  timed(starts, () => git('--version'));
}

const median = (list) => list.toSorted((a, b) => a - b)[list.length >> 1];
console.log(
  `${files} files, ${extra} more in node_modules, ${rounds} rounds, medians (fastest) in ms`,
);
for (const [name, { add, status }] of Object.entries(times)) {
  const show = (list) =>
    `${median(list).toFixed(0)} (${Math.min(...list).toFixed(0)})`;
  const first = status.length ? `first status ${show(status)}` : '';
  console.log(`${name.padEnd(20)} add ${show(add).padEnd(12)} ${first}`);
}
console.log(`starting git alone: ${median(starts).toFixed(1)}`);
fs.rmSync(base, { recursive: true });
