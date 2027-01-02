// Makes the npm package that holds the program for one system. Publishes
// nothing.
//
//   node cli/pack.mjs linux-x64 path/to/codelapse
//
// codelapse-cli itself, packed with `npm pack ./cli`, only starts the program.
// It names these packages as optional, so npm installs the one that fits. The
// file is written to cli/out.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const out = path.join(here, 'out');
const cli = JSON.parse(
  fs.readFileSync(path.join(here, 'package.json'), 'utf8'),
);

const [system, program] = process.argv.slice(2);
const name = `codelapse-cli-${system}`;
if (!(name in cli.optionalDependencies) || !program) {
  const systems = Object.keys(cli.optionalDependencies).map((dependency) =>
    dependency.replace('codelapse-cli-', ''),
  );
  console.error(`Usage: pack.mjs <${systems.join('|')}> <program>`);
  process.exit(1);
}
const [platform, arch] = system.split('-');
const file = platform === 'win32' ? 'codelapse.exe' : 'codelapse';
const { version, license, author, homepage, repository, publishConfig } = cli;

const dir = path.join(out, name);
fs.rmSync(dir, { recursive: true, force: true });
fs.mkdirSync(dir, { recursive: true });
fs.copyFileSync(program, path.join(dir, file));
fs.chmodSync(path.join(dir, file), 0o755);
fs.copyFileSync(path.join(here, 'LICENSE'), path.join(dir, 'LICENSE'));
fs.writeFileSync(
  path.join(dir, 'package.json'),
  `${JSON.stringify(
    {
      name,
      version,
      description: `The CodeLapse program for ${system}. Install codelapse-cli instead.`,
      license,
      author,
      homepage,
      repository,
      os: [platform],
      cpu: [arch],
      files: [file],
      preferUnplugged: true,
      publishConfig,
    },
    null,
    2,
  )}\n`,
);
const windows = process.platform === 'win32';
execFileSync(windows ? 'npm.cmd' : 'npm', ['pack', `./${name}`, '--silent'], {
  cwd: out,
  stdio: 'inherit',
  shell: windows,
});
