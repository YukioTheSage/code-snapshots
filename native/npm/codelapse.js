#!/usr/bin/env node
// Starts the CodeLapse program for this system. npm installs it next to this
// package, as one of the optional dependencies.
'use strict';

const { spawn } = require('node:child_process');
const { constants } = require('node:os');

const system = `${process.platform}-${process.arch}`;
const file = process.platform === 'win32' ? 'codelapse.exe' : 'codelapse';
let program;
try {
  program = require.resolve(`codelapse-cli-${system}/${file}`);
} catch {
  const known = Object.keys(
    require('./package.json').optionalDependencies,
  ).includes(`codelapse-cli-${system}`);
  console.error(
    known
      ? `codelapse: the package codelapse-cli-${system} is missing. Install codelapse-cli again without --omit=optional.`
      : `codelapse: there is no program for ${system} yet.`,
  );
  process.exit(1);
}

const child = spawn(program, process.argv.slice(2), {
  stdio: 'inherit',
  windowsHide: true,
});
// The terminal sends Ctrl+C to both; the program decides when to end.
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.on(signal, () => signal !== 'SIGINT' && child.kill(signal));
}
child.on('error', (error) => {
  console.error(`codelapse: cannot start ${program}: ${error.message}`);
  process.exit(1);
});
child.on('close', (code, signal) => {
  process.exit(code ?? 128 + (constants.signals[signal] ?? 0));
});
