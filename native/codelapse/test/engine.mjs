// Runs either engine through its command line, so the same tests can be
// pointed at both.
//
//   CODELAPSE_BIN    this program (default: ../target/release/codelapse)
//   CODELAPSE_CLI    today's Node CLI, cli/dist/cli.js

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// Programs that can be run get 755 from the tests, and from this program what the user
// allows for new files, as from git. So these must be the same.
process.umask(0o022);

const here = path.dirname(fileURLToPath(import.meta.url));
const suffix = process.platform === 'win32' ? '.exe' : '';

export const windows = process.platform === 'win32';
export const root = !windows && process.getuid() === 0;

export const program = {
  name: 'new',
  command: [
    path.resolve(
      process.env.CODELAPSE_BIN ??
        path.join(here, '../target/release', `codelapse${suffix}`),
    ),
  ],
};

export const today = process.env.CODELAPSE_CLI && {
  name: 'today',
  command: [process.execPath, path.resolve(process.env.CODELAPSE_CLI)],
};

/**
 * Runs body while nobody may read the file or list the folder at full, or,
 * with what = 'add', while nobody may add or remove anything in the folder.
 */
export function whileBlocked(full, what, body) {
  const everyone = '*S-1-1-0';
  const icacls = (...args) => {
    const { status, stdout, stderr } = spawnSync('icacls', [full, ...args]);
    if (status !== 0) {
      throw new Error(`icacls failed: ${stdout} ${stderr}`);
    }
  };
  const { mode } = fs.statSync(full);
  if (windows) {
    icacls('/deny', `${everyone}:${what === 'add' ? '(WD,AD,DC)' : '(RD)'}`);
  } else {
    fs.chmodSync(full, what === 'add' ? 0o555 : 0);
  }
  try {
    return body();
  } finally {
    if (windows) {
      icacls('/remove:d', everyone);
    } else {
      fs.chmodSync(full, mode & 0o777);
    }
  }
}

/** The settings of whoever runs the tests must not change what they see. */
const cleanEnv = Object.fromEntries(
  Object.entries(process.env).filter(
    ([name]) => name !== 'GEMINI_API_KEY' && !name.startsWith('CODELAPSE_'),
  ),
);

export function workspace(t, engine = program) {
  const dir = fs.realpathSync.native(
    fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-test-')),
  );
  const w = new Workspace(dir, engine);
  t.after(async () => {
    // Windows does not delete a folder that a program still runs in.
    await Promise.all(w.children.map(stop));
    if (!windows) {
      spawnSync('chmod', ['-R', 'u+rwX', dir]);
    }
    // One in the background may take a moment to end by itself. Node tries again only for
    // some errors, and not if a folder inside is still the current one of a program.
    const end = Date.now() + (windows ? 10_000 : 0);
    for (;;) {
      try {
        fs.rmSync(dir, { recursive: true, force: true });
        return;
      } catch (error) {
        if (Date.now() > end) throw error;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
  });
  fs.writeFileSync(path.join(dir, 'package.json'), '{}\n');
  return w;
}

async function stop(child) {
  if (child.exitCode === null && child.signalCode === null) {
    const gone = new Promise((resolve) => child.once('exit', resolve));
    child.kill();
    await gone;
  }
}

class Workspace {
  constructor(dir, engine) {
    this.dir = dir;
    this.engine = engine;
    this.env = {};
    /** Programs to stop when the test ends. */
    this.children = [];
  }

  path(rel) {
    return path.join(this.dir, rel);
  }

  write(rel, content) {
    fs.mkdirSync(path.dirname(this.path(rel)), { recursive: true });
    fs.writeFileSync(this.path(rel), content);
  }

  read(rel, encoding = 'utf8') {
    return fs.readFileSync(this.path(rel), encoding);
  }

  exists(rel) {
    return fs.lstatSync(this.path(rel), { throwIfNoEntry: false }) != null;
  }

  remove(rel) {
    fs.rmSync(this.path(rel), { recursive: true });
  }

  /** As if "agent setup cursor" had been run. The hooks do nothing elsewhere. */
  followAgents() {
    const hook = { command: 'codelapse agent hook cursor' };
    const hooks = { version: 1, hooks: { stop: [hook] } };
    this.write('.cursor/hooks.json', JSON.stringify(hooks));
  }

  config(settings) {
    this.write('.vscode/codelapse.json', JSON.stringify(settings));
  }

  /** The same project, with every command run in one of its folders. */
  within(rel) {
    fs.mkdirSync(this.path(rel), { recursive: true });
    const inner = Object.create(this);
    inner.options = (env) => ({ ...this.options(env), cwd: this.path(rel) });
    return inner;
  }

  /** Every file except the snapshots themselves, with content and mode. */
  files() {
    const found = {};
    const walk = (rel) => {
      for (const entry of fs.readdirSync(this.path(rel), {
        withFileTypes: true,
      })) {
        const name = rel ? `${rel}/${entry.name}` : entry.name;
        if (name === '.snapshots' || name === '.git') {
          continue;
        }
        if (entry.isDirectory()) {
          walk(name);
        } else if (entry.isSymbolicLink()) {
          found[name] = `link ${fs.readlinkSync(this.path(name))}`;
        } else {
          const mode = windows ? '' : fs.statSync(this.path(name)).mode & 0o777;
          found[name] = `${mode} ${this.read(name, 'base64')}`;
        }
      }
    };
    walk('');
    return found;
  }

  options(env) {
    return {
      cwd: this.dir,
      encoding: 'utf8',
      maxBuffer: 1 << 28,
      // Today's core can hang on text with old line endings.
      timeout: windows ? 60_000 : 15_000,
      killSignal: 'SIGKILL',
      env: { ...cleanEnv, ...this.env, ...env },
    };
  }

  /** Runs a command and returns its exit code, JSON answer and stderr. */
  run(args, env = {}) {
    const [file, ...first] = this.engine.command;
    const result = spawnSync(file, [...first, ...args], this.options(env));
    if (result.error) {
      throw result.error;
    }
    const text = result.stdout.trim();
    return {
      code: result.status,
      out: text.startsWith('{') ? JSON.parse(text) : text,
      err: result.stderr,
    };
  }

  start(args) {
    const [file, ...first] = this.engine.command;
    const began = Date.now();
    const child = spawn(file, [...first, ...args], this.options({}));
    let out = '';
    child.stdout.on('data', (data) => (out += data));
    return new Promise((resolve, reject) => {
      child.on('error', reject);
      child.on('close', (code, signal) => {
        try {
          resolve({ code, out: JSON.parse(out) });
        } catch {
          const took = `${Math.round((Date.now() - began) / 1000)} s`;
          reject(new Error(`${args.join(' ')}: ${signal ?? `exit code ${code}`} after ${took} with answer: ${out}`));
        }
      });
    });
  }

  ok(...args) {
    const result = this.run(args);
    if (result.code !== 0 || result.out.success !== true) {
      throw new Error(
        `${args.join(' ')} failed: ${JSON.stringify(result.out)} ${result.err}`,
      );
    }
    return result.out;
  }

  create(description = 'test', ...more) {
    return this.ok('snapshot', 'create', description, ...more).snapshot.id;
  }

  list(...more) {
    return this.ok('snapshot', 'list', ...more).snapshots.map((s) => s.id);
  }

  restore(id, ...more) {
    return this.ok('snapshot', 'restore', id, ...more);
  }
}
