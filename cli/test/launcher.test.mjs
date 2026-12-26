// The launcher, with a stand-in for the program.

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const cli = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const manifest = JSON.parse(
  fs.readFileSync(path.join(cli, 'package.json'), 'utf8'),
);
const system = `${process.platform}-${process.arch}`;
const windows = process.platform === 'win32';

/** An installed copy. script is what the program does, or null for none. */
function installed(t, script) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-launcher-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const main = path.join(dir, 'node_modules/codelapse-cli');
  fs.mkdirSync(main, { recursive: true });
  for (const file of ['package.json', 'codelapse.js', 'install.js']) {
    fs.copyFileSync(path.join(cli, file), path.join(main, file));
  }
  if (script !== null) {
    const program = path.join(dir, `node_modules/codelapse-cli-${system}`);
    fs.mkdirSync(program);
    fs.writeFileSync(path.join(program, 'package.json'), '{}');
    const file = path.join(program, 'codelapse');
    fs.writeFileSync(file, `#!/bin/sh\n${script}\n`, { mode: 0o755 });
  }
  return path.join(main, 'codelapse.js');
}

test('every program package has the version of the launcher', () => {
  for (const version of Object.values(manifest.optionalDependencies)) {
    assert.equal(version, manifest.version);
  }
});

test('says what to do when the program is missing', (t) => {
  const { status, stderr } = spawnSync(process.execPath, [installed(t, null)], {
    encoding: 'utf8',
  });
  assert.equal(status, 1);
  assert.match(stderr, /is missing\. Install codelapse-cli again|no program/);
});

test(
  'passes on arguments, input, output and the exit code',
  { skip: windows },
  (t) => {
    const launcher = installed(t, 'echo "$#:$1:$2"; cat; echo no >&2; exit 7');
    const { status, stdout, stderr } = spawnSync(
      process.execPath,
      [launcher, 'a b', '*'],
      { input: 'in', encoding: 'utf8' },
    );
    assert.deepEqual([status, stdout, stderr], [7, '2:a b:*\nin', 'no\n']);
  },
);

test('stops the program when it is stopped', { skip: windows }, async (t) => {
  const launcher = installed(t, 'echo ready; exec sleep 60');
  const child = spawn(process.execPath, [launcher]);
  await new Promise((resolve) => child.stdout.once('data', resolve));
  child.kill('SIGTERM');
  const code = await new Promise((resolve) => child.on('close', resolve));
  assert.equal(code, 128 + os.constants.signals.SIGTERM);
});

/** Runs the install script, and returns whether the command is the program. */
function install(launcher, agent = 'npm/11.0.0') {
  const dir = path.dirname(launcher);
  const { status, stderr } = spawnSync(process.execPath, ['install.js'], {
    cwd: dir,
    env: { ...process.env, npm_config_user_agent: agent },
    encoding: 'utf8',
  });
  assert.deepEqual([status, stderr], [0, '']);
  assert.deepEqual(fs.readdirSync(dir).sort(), [
    'codelapse.js',
    'install.js',
    'package.json',
  ]);
  return fs.readFileSync(launcher, 'utf8').startsWith('#!/bin/sh');
}

test('installing puts the program in place', { skip: windows }, (t) => {
  const launcher = installed(t, 'echo "$1"');
  assert.equal(install(launcher), true);
  // npm rebuild runs it again.
  assert.equal(install(launcher), true);
  const { stdout } = spawnSync(launcher, ['a b'], { encoding: 'utf8' });
  assert.equal(stdout, 'a b\n');
});

test('installing leaves the launcher where it has to stay', (t) => {
  assert.equal(install(installed(t, 'exit 0'), 'yarn/1.22.22 npm/?'), false);
  assert.equal(install(installed(t, null)), false);
});
