// The prototype's algorithm in Node.js, used only as a benchmark control: it
// shows how much of a result comes from the approach and how much from Odin.
// It handles the clean repository that bench.mjs creates and nothing else.
//
// usage: UV_THREADPOOL_SIZE=<n> node node-worktree.mjs <dest> <sync|async|workers|workers-copy>
//
// All ask for a clone, except workers-copy, which reads and writes each file:
// on Linux, Node's copyFile may share data even when it is not asked to.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  constants,
  copyFile,
  copyFileSync,
  lstat,
  lstatSync,
  mkdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';

// One of the `workers` variant's threads: copies its share of the files and
// sends back their stat data.
if (!isMainThread) {
  const { root, dest, names, bytes } = workerData;
  const stats = names.map((name) => {
    const from = path.join(root, name);
    const to = path.join(dest, name);
    const before = lstatSync(from, { bigint: true });
    if (bytes) writeFileSync(to, readFileSync(from), { mode: Number(before.mode) & 0o777 });
    else copyFileSync(from, to, constants.COPYFILE_FICLONE);
    return [before, lstatSync(to, { bigint: true })].map(
      ({ ctimeNs, birthtimeNs, mtimeNs, size, dev, ino, uid, gid }) =>
        ({ ctimeNs, birthtimeNs, mtimeNs, size, dev, ino, uid, gid }),
    );
  });
  parentPort.postMessage(stats);
  process.exit();
}

const [dest, mode] = process.argv.slice(2);
const root = process.cwd();
const flags = constants.COPYFILE_FICLONE;
const threads = Number(process.env.UV_THREADPOOL_SIZE ?? 4);
const inFlight = 4 * threads;

const git = (...args) =>
  new Promise((resolve) => {
    spawn('git', args, { stdio: ['ignore', 'ignore', 'inherit'] }).on('close', resolve);
  });

const added = git('worktree', 'add', '--quiet', '--no-checkout', '--detach', dest);
const staged = git('diff-index', '--cached', '--quiet', 'HEAD', '--');

const index = readFileSync('.git/index');
const entries = [];
let at = 12;
for (let i = 0; i < index.readUInt32BE(8); i++) {
  const end = index.indexOf(0, at + 62);
  entries.push({ at, name: index.toString('utf8', at + 62, end) });
  at += (62 + (end - at - 62) + 8) & ~7;
}
const bodyEnd = at;
let tree = Buffer.alloc(0);
while (at + 8 <= index.length - 20) {
  const size = index.readUInt32BE(at + 4);
  if (index.toString('latin1', at, at + 4) === 'TREE') tree = index.subarray(at, at + 8 + size);
  at += 8 + size;
}

const STAT_FIELDS = [
  [0, (s) => s.ctimeNs / 1000000000n],
  [4, (s) => s.ctimeNs % 1000000000n],
  [8, (s) => s.mtimeNs / 1000000000n],
  [12, (s) => s.mtimeNs % 1000000000n],
  [36, (s) => s.size],
];
if (process.platform === 'win32') {
  STAT_FIELDS[0][1] = (s) => s.birthtimeNs / 1000000000n;
  STAT_FIELDS[1][1] = (s) => s.birthtimeNs % 1000000000n;
} else {
  STAT_FIELDS.push([16, (s) => s.dev], [20, (s) => s.ino], [28, (s) => s.uid], [32, (s) => s.gid]);
}
const low32 = (value) => Number(value & 0xffffffffn);
const unchanged = (entry, stat) =>
  STAT_FIELDS.every(([offset, get]) => index.readUInt32BE(entry.at + offset) === low32(get(stat)));

if ((await added) !== 0) process.exit(1);
const made = new Set(['.']);
const makeDir = (dir) => {
  if (made.has(dir)) return;
  makeDir(path.posix.dirname(dir));
  mkdirSync(path.join(dest, dir));
  made.add(dir);
};
for (const entry of entries) makeDir(path.posix.dirname(entry.name));

const record = (entry, stat) => {
  for (const [offset, get] of STAT_FIELDS) index.writeUInt32BE(low32(get(stat)), entry.at + offset);
};

const placeSync = () => {
  for (const entry of entries) {
    const from = path.join(root, entry.name);
    const to = path.join(dest, entry.name);
    if (!unchanged(entry, lstatSync(from, { bigint: true }))) throw new Error(`changed: ${entry.name}`);
    copyFileSync(from, to, flags);
    record(entry, lstatSync(to, { bigint: true }));
  }
};

const placeAsync = () =>
  new Promise((resolve, reject) => {
    let next = 0;
    let left = entries.length;
    const step = () => {
      if (next === entries.length) return;
      const entry = entries[next++];
      const from = path.join(root, entry.name);
      const to = path.join(dest, entry.name);
      lstat(from, { bigint: true }, (error, before) => {
        if (error || !unchanged(entry, before)) return reject(error ?? new Error(`changed: ${entry.name}`));
        copyFile(from, to, flags, (copyError) => {
          if (copyError) return reject(copyError);
          lstat(to, { bigint: true }, (statError, after) => {
            if (statError) return reject(statError);
            record(entry, after);
            if (--left === 0) return resolve();
            step();
          });
        });
      });
    };
    for (let i = 0; i < inFlight; i++) step();
  });

const placeWithWorkers = () => {
  const share = Math.ceil(entries.length / threads);
  return Promise.all(
    Array.from({ length: threads }, async (_, i) => {
      const mine = entries.slice(i * share, (i + 1) * share);
      const worker = new Worker(new URL(import.meta.url), {
        workerData: { root, dest, names: mine.map((entry) => entry.name), bytes: mode === 'workers-copy' },
      });
      const stats = await new Promise((resolve, reject) => worker.once('message', resolve).once('error', reject));
      mine.forEach((entry, j) => {
        const [before, after] = stats[j];
        if (!unchanged(entry, before)) throw new Error(`changed: ${entry.name}`);
        record(entry, after);
      });
    }),
  );
};

if (mode === 'sync') placeSync();
else if (mode.startsWith('workers')) await placeWithWorkers();
else await placeAsync();

const body = Buffer.concat([index.subarray(0, bodyEnd), tree]);
const gitDir = readFileSync(path.join(dest, '.git'), 'utf8').trim().slice('gitdir: '.length);
writeFileSync(path.join(gitDir, 'index.lock'), Buffer.concat([body, createHash('sha1').update(body).digest()]));
renameSync(path.join(gitDir, 'index.lock'), path.join(gitDir, 'index'));
if ((await staged) !== 0) throw new Error('staged changes');
