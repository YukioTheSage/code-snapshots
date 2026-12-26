// Runs when npm installs the package. On Linux and macOS it puts the program
// itself in the place of codelapse.js, so that a command does not start Node
// first. Where install scripts are off, codelapse.js stays and works as before.
//
// Windows keeps codelapse.js, because npm makes a .cmd there that calls Node.
// So does Yarn, which can start a command with Node on every system.
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const isYarn = /\byarn\//.test(process.env.npm_config_user_agent ?? '');
if (process.platform !== 'win32' && !isYarn) {
  const launcher = path.join(__dirname, 'codelapse.js');
  const copy = `${launcher}.new`;
  try {
    const program = require.resolve(
      `codelapse-cli-${process.platform}-${process.arch}/codelapse`,
    );
    fs.rmSync(copy, { force: true });
    fs.linkSync(program, copy);
    // In one step, so there is always a command that works.
    fs.renameSync(copy, launcher);
  } catch {
    // Only slower. codelapse.js says what is wrong if the program is missing.
  }
  // Renaming does nothing when both are the same file already.
  fs.rmSync(copy, { force: true });
}
