// Races the prototype against `git worktree add`.
//
// usage: node bench.mjs --wt <binary> --dir <folder on the disk to test>
//                       [--runs 7] [--files 10000] [--label text] [--json file]
import { execFileSync, spawnSync } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, rmSync, statfsSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const { values: opts } = parseArgs({
  options: {
    wt: { type: 'string' },
    dir: { type: 'string' },
    runs: { type: 'string', default: '7' },
    files: { type: 'string', default: '10000' },
    label: { type: 'string', default: 'disk' },
    json: { type: 'string' },
  },
});
if (!opts.wt || !opts.dir) throw new Error('--wt and --dir are required');
const wt = path.resolve(opts.wt);
const runs = Number(opts.runs);
const cores = String(os.availableParallelism());
const nodeControl = fileURLToPath(new URL('node-worktree.mjs', import.meta.url));

const base = path.resolve(opts.dir, 'wt-bench');
const repo = path.join(base, 'repo');
const dest = path.join(base, 'dest');
if (existsSync(base)) throw new Error(`${base} already exists; remove it first`);
mkdirSync(repo, { recursive: true });

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8', maxBuffer: 1 << 28 });

// A fixed seed, so that every machine gets the same repository.
let seed = 42;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const words = Array.from({ length: 4000 }, () => Math.floor(random() * 36 ** 6).toString(36));

// Source-like sizes: median 3 KB, a long tail, at most 512 KB.
const fileBody = () => {
  const normal = Math.sqrt(-2 * Math.log(1 - random())) * Math.cos(2 * Math.PI * random());
  const size = Math.min(512 * 1024, Math.max(40, Math.round(3000 * Math.exp(1.2 * normal))));
  let text = '';
  while (text.length < size) text += words[Math.floor(random() * words.length)] + (random() < 0.12 ? ';\n' : ' ');
  return text.slice(0, size);
};
const fill = (top, count) => {
  let bytes = 0;
  for (let i = 0; i < count; i++) {
    const dir = path.join(top, `pkg${Math.floor(i / 500)}`, `mod${Math.floor(i / 20) % 25}`);
    if (i % 20 === 0) mkdirSync(dir, { recursive: true });
    const body = fileBody();
    bytes += body.length;
    writeFileSync(path.join(dir, `file${i}.ts`), body);
  }
  return bytes;
};

git(repo, 'init', '--quiet');
for (const [key, value] of [
  ['user.name', 'bench'],
  ['user.email', 'bench@example.invalid'],
  ['core.autocrlf', 'false'],
  ['gc.auto', '0'],
])
  git(repo, 'config', key, value);
const trackedBytes = fill(path.join(repo, 'src'), Number(opts.files));
writeFileSync(path.join(repo, '.gitignore'), 'node_modules\n');
git(repo, 'add', '.');
git(repo, 'commit', '--quiet', '-m', 'bench');
git(repo, 'repack', '-adq');
const ignoredBytes = fill(path.join(repo, 'node_modules'), Number(opts.files));
// Files as new as the index have to be re-read, as git would. Real checkouts
// are older than that.
spawnSync(process.execPath, ['-e', 'setTimeout(() => {}, 1500)']);
rmSync(path.join(repo, '.git', 'index'));
git(repo, 'reset', '--quiet');

const flush = () => {
  if (process.platform !== 'win32') execFileSync('sync');
};
const timed = (command, args, env) => {
  const start = process.hrtime.bigint();
  const result = spawnSync(command, args, { cwd: repo, encoding: 'utf8', env: { ...process.env, ...env } });
  const ms = Number(process.hrtime.bigint() - start) / 1e6;
  if (result.status !== 0) throw new Error(`${command} ${args.join(' ')} failed: ${result.stderr || result.error}`);
  return { ms, stdout: result.stdout };
};

const gitAdd = (workers) => () =>
  timed('git', ['-c', `checkout.workers=${workers}`, 'worktree', 'add', '--quiet', '--detach', dest]);
const odin = (mode, threads, ...extra) => () =>
  timed(wt, ['add', dest, '--mode', mode, '--threads', threads, ...extra]);
const node = (mode, threads) => () =>
  timed(process.execPath, [nodeControl, dest, mode], { UV_THREADPOOL_SIZE: threads });

const contenders = {
  'git worktree add': gitAdd(1),
  [`git, checkout.workers=${cores}`]: gitAdd(cores),
  'Odin, byte copy, 1 thread': odin('copy', '1'),
  [`Odin, byte copy, ${cores} threads`]: odin('copy', cores),
  'Odin, clone if possible, 1 thread': odin('auto', '1'),
  [`Odin, clone if possible, ${cores} threads`]: odin('auto', cores),
  'Node.js, clone if possible, 1 thread': node('sync', '1'),
  [`Node.js, clone if possible, async, ${cores} threads`]: node('async', cores),
  [`Node.js, byte copy, ${cores} workers`]: node('workers-copy', cores),
  [`Node.js, clone if possible, ${cores} workers`]: node('workers', cores),
  [`Odin, byte copy, ${cores} threads, plus node_modules`]: odin('copy', cores, '--include', 'node_modules'),
  [`Odin, clone if possible, ${cores} threads, plus node_modules`]: odin('auto', cores, '--include', 'node_modules'),
};

const median = (list) => {
  const sorted = [...list].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};

const freeBytes = () => {
  const { bavail, bsize } = statfsSync(base);
  return bavail * bsize;
};

const times = {};
const details = {};
const diskBytes = {};
const names = Object.keys(contenders);
for (let round = 0; round <= runs; round++) {
  // Rotate the order, so that no contender always follows the same one.
  for (let i = 0; i < names.length; i++) {
    const name = names[(i + round) % names.length];
    flush();
    const before = round === 0 ? freeBytes() : 0;
    const { ms, stdout } = contenders[name]();
    if (round === 0) {
      // The warm-up round is where results are checked, outside the timing.
      flush();
      diskBytes[name] = before - freeBytes();
      const status = git(dest, 'status', '--porcelain');
      if (status !== '') throw new Error(`${name} left a dirty worktree:\n${status.slice(0, 500)}`);
      if (git(dest, 'ls-files', '-s') !== git(repo, 'ls-files', '-s')) throw new Error(`${name}: wrong index`);
    } else {
      (times[name] ??= []).push(ms);
      if (stdout.startsWith('{')) (details[name] ??= []).push(JSON.parse(stdout));
    }
    git(repo, 'worktree', 'remove', '--force', dest);
  }
}

const baseline = median(times['git worktree add']);
const report = {
  label: opts.label,
  platform: `${os.type()} ${os.release()}`,
  cores: Number(cores),
  git: git(repo, '--version').trim(),
  node: process.version,
  trackedFiles: Number(opts.files) + 1,
  trackedMB: +(trackedBytes / 1e6).toFixed(1),
  nodeModulesFiles: Number(opts.files),
  nodeModulesMB: +(ignoredBytes / 1e6).toFixed(1),
  runs,
  results: names.map((name) => ({
    name,
    medianMs: +median(times[name]).toFixed(1),
    minMs: +Math.min(...times[name]).toFixed(1),
    maxMs: +Math.max(...times[name]).toFixed(1),
    timesFasterThanGit: +(baseline / median(times[name])).toFixed(2),
    diskMB: +(diskBytes[name] / 1e6).toFixed(1),
    lastRun: details[name]?.at(-1),
  })),
};

console.log(`\n${report.label}: ${report.platform}, ${cores} cores, ${report.git}`);
console.log(`${report.trackedFiles} tracked files, ${report.trackedMB} MB; median of ${runs} runs\n`);
console.table(
  Object.fromEntries(
    report.results.map((r) => [
      r.name,
      {
        'median ms': r.medianMs,
        'min ms': r.minMs,
        'max ms': r.maxMs,
        'x git': r.timesFasterThanGit,
        'disk MB': r.diskMB,
        cloned: r.lastRun?.cloned ?? '',
        'files ms': r.lastRun?.ms.files ?? '',
        'git ms': r.lastRun?.ms.git_metadata ?? '',
      },
    ]),
  ),
);
if (opts.json) appendFileSync(opts.json, `${JSON.stringify(report)}\n`);
rmSync(base, { recursive: true, force: true });
