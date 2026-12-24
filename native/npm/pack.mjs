// Makes the npm packages. Publishes nothing.
//
//   node native/npm/pack.mjs program linux-x64 path/to/codelapse
//   node native/npm/pack.mjs launcher
//
// Every system has its own package with only the program in it. The launcher,
// codelapse-cli, names them all as optional, so npm installs the one that
// fits. The files are written to native/npm/out.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '../..');
const out = path.join(here, 'out');
const { version } = JSON.parse(
  fs.readFileSync(path.join(here, 'version.json'), 'utf8'),
);

const SYSTEMS = [
  'win32-x64',
  'linux-x64',
  'linux-arm64',
  'darwin-arm64',
  'darwin-x64',
];

const shared = {
  version,
  license: 'MIT',
  author: 'YukioTheSage',
  homepage: 'https://github.com/YukioTheSage/code-snapshots',
  repository: {
    type: 'git',
    url: 'git+https://github.com/YukioTheSage/code-snapshots.git',
  },
  publishConfig: { access: 'public', registry: 'https://registry.npmjs.org/' },
};

function pack(name, manifest, files) {
  const dir = path.join(out, name);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  for (const [target, source, mode = 0o644] of files) {
    fs.copyFileSync(source, path.join(dir, target));
    fs.chmodSync(path.join(dir, target), mode);
  }
  fs.writeFileSync(
    path.join(dir, 'package.json'),
    `${JSON.stringify({ name, ...shared, ...manifest }, null, 2)}\n`,
  );
  const windows = process.platform === 'win32';
  execFileSync(windows ? 'npm.cmd' : 'npm', ['pack', `./${name}`, '--silent'], {
    cwd: out,
    stdio: 'inherit',
    shell: windows,
  });
}

const [what, system, program] = process.argv.slice(2);
if (what === 'program' && SYSTEMS.includes(system) && program) {
  const [platform, arch] = system.split('-');
  const file = platform === 'win32' ? 'codelapse.exe' : 'codelapse';
  pack(
    `codelapse-cli-${system}`,
    {
      description: `The CodeLapse program for ${system}. Install codelapse-cli instead.`,
      os: [platform],
      cpu: [arch],
      files: [file],
      preferUnplugged: true,
    },
    [
      [file, program, 0o755],
      ['LICENSE', path.join(root, 'LICENSE')],
    ],
  );
} else if (what === 'launcher') {
  const docs = ['README.md', 'HELP.md', 'API.md', 'AI_GUIDE.md'];
  const old = JSON.parse(
    fs.readFileSync(path.join(root, 'cli/package.json'), 'utf8'),
  );
  pack(
    'codelapse-cli',
    {
      description:
        'Command line for CodeLapse snapshots: save, restore, compare and manage versions of a project folder',
      keywords: old.keywords,
      bin: { codelapse: 'codelapse.js', cl: 'codelapse.js' },
      engines: old.engines,
      files: ['codelapse.js', ...docs],
      optionalDependencies: Object.fromEntries(
        SYSTEMS.map((name) => [`codelapse-cli-${name}`, version]),
      ),
    },
    [
      ['codelapse.js', path.join(here, 'codelapse.js'), 0o755],
      ['LICENSE', path.join(root, 'LICENSE')],
      ...docs.map((name) => [name, path.join(root, 'cli', name)]),
    ],
  );
} else {
  console.error(
    `Usage: pack.mjs program <${SYSTEMS.join('|')}> <file>, or pack.mjs launcher`,
  );
  process.exit(1);
}
