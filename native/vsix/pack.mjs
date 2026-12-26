// Makes the extension's packages, each with the program for one system inside.
// Publishes nothing.
//
//   node native/vsix/pack.mjs linux-x64 path/to/codelapse
//
// VS Code picks the package that fits. The files are written to
// native/vsix/out.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '../..');

// The systems of VS Code that each program runs on. The Linux ones need no
// other library, so they also run on Alpine. Windows on ARM runs x64 programs.
const TARGETS = {
  'win32-x64': ['win32-x64', 'win32-arm64'],
  'linux-x64': ['linux-x64', 'alpine-x64'],
  'linux-arm64': ['linux-arm64', 'alpine-arm64'],
  'darwin-arm64': ['darwin-arm64'],
  'darwin-x64': ['darwin-x64'],
};

const [system, program] = process.argv.slice(2);
if (!(system in TARGETS) || !program) {
  console.error(
    `Usage: pack.mjs <${Object.keys(TARGETS).join('|')}> <program>`,
  );
  process.exit(1);
}

const { version } = JSON.parse(
  fs.readFileSync(path.join(root, 'package.json'), 'utf8'),
);
const bin = path.join(root, 'bin');
const out = path.join(here, 'out');
const name = system.startsWith('win32') ? 'codelapse.exe' : 'codelapse';
fs.rmSync(bin, { recursive: true, force: true });
fs.mkdirSync(bin);
fs.mkdirSync(out, { recursive: true });
try {
  fs.copyFileSync(program, path.join(bin, name));
  fs.chmodSync(path.join(bin, name), 0o755);
  for (const target of TARGETS[system]) {
    const windows = process.platform === 'win32';
    const file = path.join('native', 'vsix', 'out');
    execFileSync(
      windows ? 'npx.cmd' : 'npx',
      [
        'vsce',
        'package',
        '--no-dependencies',
        '--target',
        target,
        '--out',
        path.join(file, `codelapse-${target}-${version}.vsix`),
      ],
      {
        cwd: root,
        stdio: 'inherit',
        shell: windows,
        env: { ...process.env, CODELAPSE_PACK: system },
      },
    );
  }
} finally {
  // Left behind, it would be used instead of a newer build.
  fs.rmSync(bin, { recursive: true, force: true });
}
