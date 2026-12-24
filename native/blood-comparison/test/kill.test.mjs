// Kills a restore or a save at many moments. Whatever the moment, the next
// command must find the files as they were before or as they are in the
// snapshot, never a mix. Both programs take turns at cleaning up.
//
//   BLOOD_PROGRAM, RUST_PROGRAM   the two programs
//   KILL_ROUNDS                   how often each is killed (default 60)

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

const { BLOOD_PROGRAM, RUST_PROGRAM } = process.env;
const rounds = Number(process.env.KILL_ROUNDS ?? 60);

function workspace(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-kill-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function fill(dir, text, from, to) {
  for (const entry of fs.readdirSync(dir)) {
    if (entry !== '.snapshots') {
      fs.rmSync(path.join(dir, entry), { recursive: true });
    }
  }
  for (let i = from; i < to; i++) {
    const file = path.join(dir, `d${i % 40}/e${i % 3}/f${i}.txt`);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, `${text} ${i}\n`.repeat(1 + (i % 700)));
  }
}

function files(dir) {
  const found = {};
  for (const name of fs.readdirSync(dir, { recursive: true }).sort()) {
    const full = path.join(dir, name);
    if (!name.startsWith('.snapshots') && fs.statSync(full).isFile()) {
      found[name] = fs.readFileSync(full, 'utf8');
    }
  }
  return found;
}

function run(program, dir, ...args) {
  const { stdout, stderr } = spawnSync(program, args, {
    cwd: dir,
    encoding: 'utf8',
  });
  const answer = JSON.parse(stdout);
  assert.ok(answer.success, `${args.join(' ')}: ${answer.error} ${stderr}`);
  return { ...answer, stderr };
}

/** Returns whether the program was still running when it was killed. */
function killAfter(ms, program, dir, ...args) {
  return new Promise((resolve) => {
    const child = spawn(program, args, { cwd: dir, stdio: 'ignore' });
    const timer = setTimeout(() => child.kill('SIGKILL'), ms);
    child.on('exit', (_, signal) => {
      clearTimeout(timer);
      resolve(signal === 'SIGKILL');
    });
  });
}

test('a restore killed at any moment is undone or complete', async (t) => {
  const dir = workspace(t);
  // The two share a third of their files, so there is something to create,
  // overwrite and delete each time.
  const states = [];
  for (const [text, from, to] of [
    ['one', 0, 1200],
    ['two', 800, 2000],
  ]) {
    fill(dir, text, from, to);
    const { id } = run(BLOOD_PROGRAM, dir, 'snapshot', 'create', text).snapshot;
    states.push({ id, files: files(dir) });
  }
  const started = performance.now();
  run(BLOOD_PROGRAM, dir, 'snapshot', 'restore', states[0].id);
  const usual = performance.now() - started;
  let at = 0;
  const seen = { killed: 0, undone: 0 };
  for (let round = 0; round < rounds; round++) {
    const wait = (usual * 1.1 * (round + 0.5)) / rounds;
    const args = ['snapshot', 'restore', states[1 - at].id];
    seen.killed += await killAfter(wait, BLOOD_PROGRAM, dir, ...args);
    const next = round % 2 ? BLOOD_PROGRAM : RUST_PROGRAM;
    const { stderr } = run(next, dir, 'snapshot', 'list');
    seen.undone += stderr.includes('were undone');
    const now = files(dir);
    const found = states.findIndex(
      (state) =>
        Object.keys(state.files).length === Object.keys(now).length &&
        Object.entries(now).every(([name, text]) => state.files[name] === text),
    );
    assert.notEqual(found, -1, `a mix of both after ${wait} ms`);
    at = found;
  }
  run(RUST_PROGRAM, dir, 'store', 'verify');
  t.diagnostic(`${JSON.stringify(seen)}, a restore takes ${usual | 0} ms`);
  assert.ok(seen.undone > 0, 'no restore was killed while it made changes');
});

test('a save killed at any moment leaves a sound store', async (t) => {
  const dir = workspace(t);
  let killed = 0;
  for (let round = 0; round < rounds; round++) {
    fill(dir, `round ${round}`, 0, 300);
    const args = ['snapshot', 'create', `${round}`];
    killed += await killAfter(1 + (round * 15) / rounds, BLOOD_PROGRAM, dir, ...args);
    run(RUST_PROGRAM, dir, 'store', 'verify');
  }
  const { id } = run(BLOOD_PROGRAM, dir, 'snapshot', 'create', 'last').snapshot;
  const before = files(dir);
  fill(dir, 'other', 0, 10);
  run(BLOOD_PROGRAM, dir, 'snapshot', 'restore', id);
  assert.deepEqual(files(dir), before);
  t.diagnostic(`${killed} of ${rounds} saves were killed`);
});
