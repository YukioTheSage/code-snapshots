// Ports, and the command that runs in each new worktree and copy.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { windows } from './engine.mjs';
import { put, repository } from './repository.mjs';

const check = (name, body, options = {}) =>
  test(name, options, (t) => body(repository(t), t));
const node = (code) =>
  windows
    ? `"${process.execPath}" -e "${code}"`
    : `'${process.execPath}' -e '${code}'`;
const listed = (w, name) =>
  w.wt('list').worktrees.find((one) => one.path === w.at(name));
const read = (w, ...rest) => fs.readFileSync(w.at(...rest), 'utf8');

// ---- Ports ----

check('each worktree and copy has ports of its own', (w) => {
  const ports = [];
  for (const name of ['a', 'b', 'c']) {
    const { port } = w.wt('add', `../${name}`);
    assert.equal(listed(w, name).port, port);
    ports.push(port);
    const copy = w.ok('copy', 'add', name);
    assert.equal(
      w.ok('copy', 'list').copies.find((one) => one.name === name).port,
      copy.port,
    );
    ports.push(copy.port);
  }
  assert.equal(new Set(ports).size, 6);
  for (const port of ports) {
    assert.ok(port >= 20000 && port < 30000 && port % 10 === 0, `${port}`);
  }
  assert.equal('port' in listed(w, 'main'), false);
});

check('the same folder gets the same port again', (w) => {
  const { port } = w.wt('add', '../new');
  w.wt('remove', '../new');
  assert.equal(w.wt('add', '../new', 'other').port, port);
  put(w, 'new', '.env', 'mine');
  w.wt('remove', '../new');
  assert.equal(w.wt('restore').port, port);
  const copy = w.ok('copy', 'add', 'one').port;
  w.ok('copy', 'remove', 'one');
  assert.equal(w.ok('copy', 'add', 'one').port, copy);
});

test('ports that are in use are passed over', async (t) => {
  const w = repository(t);
  const { port } = w.wt('add', '../new');
  w.wt('remove', '../new');
  for (const [host, number] of [
    ['127.0.0.1', port],
    ['0.0.0.0', port + 9],
    ['::1', port + 5],
    // All addresses of both kinds, as most servers for development do it.
    ['::', port + 7],
  ]) {
    const server = net.createServer();
    const opened = await new Promise((resolve) => {
      server.once('error', () => resolve(false));
      server.listen(number, host, () => resolve(true));
    });
    // Not every computer has these addresses.
    if (!opened) continue;
    try {
      const other = w.wt('add', '../new', `b${number}`).port;
      // Not number: that is never the first port of a folder, so this could not fail.
      assert.notEqual(other, port, host);
      w.wt('remove', '../new');
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  }
});

test('ports of many made at once', async (t) => {
  const w = repository(t);
  const start = (i) =>
    i % 2
      ? w.start(['worktree', 'add', `../w${i}`])
      : w.start(['copy', 'add', `c${i}`]);
  const made = await Promise.all([0, 1, 2, 3, 4, 5, 6, 7].map(start));
  const worktrees = made.filter((_, i) => i % 2).map(({ out }) => out.port);
  const copies = made.filter((_, i) => !(i % 2)).map(({ out }) => out.port);
  assert.equal(new Set(worktrees).size, 4);
  assert.equal(new Set(copies).size, 4);
});

// ---- The command ----

check('the command runs in each new worktree and copy', (w) => {
  w.write('.gitignore', 'made\n');
  w.git('commit', '-qam', 'two');
  assert.equal(w.ok('setup').command, null);
  assert.equal(w.wt('add', '../before').setup, undefined);
  const command = node(
    'require("fs").writeFileSync("made", [process.cwd(), process.env.PORT, process.env.CODELAPSE_PORT, process.env.CODELAPSE_PROJECT].join())',
  ).replaceAll(windows ? '("' : '\0', windows ? '(\\"' : '\0');
  const line = windows ? 'echo %CD%,%PORT%,%CODELAPSE_PORT%> made' : command;
  assert.equal(w.ok('setup', line).command, line);
  assert.equal(w.ok('setup').project, w.dir);
  for (const spare of [false, true]) {
    if (spare) {
      w.wt('prepare');
      w.ok('copy', 'prepare');
    }
    const name = `n${spare}`;
    const added = w.wt('add', `../${name}`);
    assert.equal(added.fromSpare, spare);
    assert.equal(added.setup.ok, true, JSON.stringify(added));
    assert.equal(added.setup.command, line);
    const words = read(w, name, 'made').trim().split(',');
    assert.deepEqual(words.slice(0, 3), [w.at(name), `${added.port}`, `${added.port}`]);
    assert.equal(listed(w, name).setup, 'done');

    const copy = w.ok('copy', 'add', name);
    assert.equal(copy.setup.ok, true);
    const inCopy = read(w, 'main-copies', name, 'made').trim().split(',');
    assert.deepEqual(inCopy.slice(0, 2), [copy.path, `${copy.port}`]);
    assert.equal(w.ok('copy', 'list').copies.at(-1).setup, 'done');
  }
  assert.equal(w.wt('add', '../without', '--no-setup').setup, undefined);
  assert.ok(!fs.existsSync(w.at('without', 'made')));
  w.ok('setup', '--off');
  assert.equal(w.wt('add', '../after').setup, undefined);
});

check('it is saved for the user, and never read from the project', (w) => {
  w.write('codelapse-setup', 'touch bad');
  w.write('setup.json', '{"commands":{}}');
  w.config({ setup: 'touch bad', 'worktree.setup': 'touch bad' });
  w.git('add', '-Af');
  w.git('commit', '-qm', 'bad');
  assert.equal(w.wt('add', '../new').setup, undefined);
  w.ok('setup', 'echo ok');
  const file = path.join(w.env.CODELAPSE_HOME, 'setup.json');
  assert.deepEqual(JSON.parse(fs.readFileSync(file, 'utf8')).commands, {
    [w.dir.replaceAll('\\', '/')]: 'echo ok',
  });
  if (!windows) assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  // A clone at another place has no command.
  w.git('clone', '-q', w.dir, w.at('clone'));
  const main = w.dir;
  w.dir = w.at('clone');
  assert.equal(w.ok('setup').command, null);
  // All worktrees of a repository have the same one.
  w.dir = w.at('new');
  assert.equal(w.ok('setup').command, 'echo ok');
  w.dir = main;
  w.ok('copy', 'add', 'one');
  w.dir = w.at('main-copies/one');
  assert.equal(w.ok('setup').command, 'echo ok');
  w.dir = main;
});

check('a command that fails leaves a worktree that works', (w) => {
  w.ok('setup', 'echo first && echo the reason >&2 && exit 3');
  const added = w.wt('add', '../new');
  assert.deepEqual([added.setup.ok, added.setup.exitCode], [false, 3]);
  assert.match(added.setup.output, /first\s+the reason/);
  assert.match(added.warnings.at(-1), /ended with code 3.*setup --run/);
  assert.match(fs.readFileSync(added.setup.log, 'utf8'), /the reason/);
  assert.equal(listed(w, 'new').setup, 'failed');
  assert.equal(w.gitIn(w.at('new'), 'status', '--porcelain'), '');

  const main = w.dir;
  assert.match(w.run(['setup', '--run']).out.error, /the project itself/);
  w.dir = w.at('new');
  const again = w.run(['setup', '--run']);
  assert.equal(again.code, 1);
  assert.equal(again.out.setup.exitCode, 3);
  w.dir = main;
  w.ok('setup', 'exit 0');
  w.dir = w.at('new');
  assert.equal(w.ok('setup', '--run').setup.ok, true);
  w.dir = main;
  assert.equal(listed(w, 'new').setup, 'done');
  assert.equal(w.run(['setup', 'a', '--off']).code, 1);
  assert.equal(w.run(['setup', ' ']).code, 1);
});

check('one that waits for an answer, or for ever, ends', (w) => {
  w.ok('setup', windows ? 'set /p x=' : 'read x || exit 7');
  assert.equal(w.wt('add', '../reads').setup.ok, false);

  w.env = { ...w.env, CODELAPSE_SETUP_SECONDS: '1' };
  w.ok('setup', node('setTimeout(() => 0, 60000)'));
  const started = Date.now();
  const { setup, warnings } = w.wt('add', '../waits');
  assert.ok(Date.now() - started < 10_000);
  assert.deepEqual([setup.ok, setup.timedOut], [false, true]);
  assert.match(warnings.at(-1), /took too long/);
});

check('a server that it leaves behind is not waited for', (w) => {
  const line = `${node('setTimeout(() => 0, 4000)')} & echo started`;
  w.ok('setup', line);
  const started = Date.now();
  assert.equal(w.wt('add', '../new').setup.ok, true);
  assert.ok(Date.now() - started < 3000);
}, { skip: windows });

test('while it runs, and when it is killed', { skip: windows }, async (t) => {
  const w = repository(t);
  w.ok('setup', 'echo $$ > pid; sleep 30');
  const running = w.start(['worktree', 'add', '../new']).catch(() => 'killed');
  const pid = w.at('new', 'pid');
  while (!fs.existsSync(pid) || !fs.readFileSync(pid, 'utf8').trim()) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  assert.equal(listed(w, 'new').setup, 'running');
  // The worktree is complete, and others can be made and removed.
  assert.equal(listed(w, 'new').unfinished, undefined);
  w.wt('add', '../other', '--no-setup');
  w.wt('remove', '../other');
  const { out } = w.run(['worktree', 'remove', '../new', '--force']);
  assert.match(out.error, /setup command is still running/);
  const setupPid = read(w, 'new', 'pid').trim();
  const parent = Number(
    spawnSync('ps', ['-o', 'ppid=', '-p', setupPid], { encoding: 'utf8' })
      .stdout,
  );
  process.kill(parent, 'SIGKILL');
  await running;
  assert.equal(listed(w, 'new').setup, 'unfinished');
  process.kill(-Number(read(w, 'new', 'pid')), 'SIGKILL');
  w.wt('remove', '../new', '--force');
});

check('through the API', (w) => {
  w.ok('setup', 'exit 4');
  const call = (method, data) =>
    w.ok('api', method, '--data', JSON.stringify(data));
  const added = call('createWorktree', { path: '../a' });
  assert.equal((added.result ?? added).setup.exitCode, 4);
  const none = call('createWorktree', { path: '../b', noSetup: true });
  assert.equal((none.result ?? none).setup, undefined);
});
