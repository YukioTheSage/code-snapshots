// Races the Odin program against git on the same files.
//
//   node bench/race.mjs --bin codelapse --dir /tmp/race [--files 2000] [--runs 5]
//
// --dir must not exist yet; it is removed again at the end. Git runs twice:
// as installed, and with its fast settings (parallel checkout, untracked
// cache). After every restore the files are read back and compared.
//
// The Odin program makes sure restored files have reached the drive, which git
// does not. On Linux and macOS that also writes out what other programs left
// waiting, here the files the race itself has just changed. So everything is
// written out before each timed restore, unless --pending is given.

import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';

const { values } = parseArgs({
  options: {
    bin: { type: 'string' },
    dir: { type: 'string' },
    files: { type: 'string', default: '2000' },
    runs: { type: 'string', default: '5' },
    pending: { type: 'boolean', default: false },
  },
});
if (!values.bin || !values.dir) {
  throw new Error('--bin and --dir are needed');
}
const bin = path.resolve(values.bin);
const base = path.resolve(values.dir);
const fileCount = Number(values.files);
const runs = Number(values.runs);
if (fs.existsSync(base)) {
  throw new Error(`${base} already exists`);
}

const contestants = {
  odin: null,
  git: {},
  'git, fast': {
    'checkout.workers': '0',
    'core.untrackedCache': 'true',
    'feature.manyFiles': 'true',
  },
};
const names = Object.keys(contestants);
const home = (name) => path.join(base, name.replace(/\W+/g, '-'));

function run(name, command, ...args) {
  const nowhere = process.platform === 'win32' ? 'NUL' : '/dev/null';
  const started = process.hrtime.bigint();
  const result = spawnSync(command, args, {
    cwd: home(name),
    encoding: 'utf8',
    maxBuffer: 1 << 28,
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: 'race',
      GIT_AUTHOR_EMAIL: 'race@example.com',
      GIT_COMMITTER_NAME: 'race',
      GIT_COMMITTER_EMAIL: 'race@example.com',
      GIT_CONFIG_GLOBAL: nowhere,
      GIT_CONFIG_NOSYSTEM: '1',
    },
  });
  const ms = Number(process.hrtime.bigint() - started) / 1e6;
  if (result.status !== 0) {
    throw new Error(`${name} ${args}: ${result.stdout} ${result.stderr}`);
  }
  return { ms, out: result.stdout.trim() };
}

function save(name) {
  if (!contestants[name]) {
    const { ms, out } = run(name, bin, 'snapshot', 'create', 'race');
    return { ms, id: JSON.parse(out).snapshot.id };
  }
  const add = run(name, 'git', 'add', '-A');
  const commit = run(name, 'git', 'commit', '-q', '--allow-empty', '-m', 'x');
  return {
    ms: add.ms + commit.ms,
    id: run(name, 'git', 'rev-parse', 'HEAD').out,
  };
}

function restore(name, id) {
  return contestants[name]
    ? run(name, 'git', 'reset', '-q', '--hard', id).ms
    : run(name, bin, 'snapshot', 'restore', id).ms;
}

/** Source-like text that compresses about as well as real code. */
function content(i) {
  const lines = [];
  for (let n = 0; n < 20 + (i % 160); n++) {
    const word = crypto.createHash('md5').update(`${i} ${n}`).digest('hex');
    lines.push(`export const v${n} = compute('${word.slice(0, 8)}', ${n});`);
  }
  return `${lines.join('\n')}\n`;
}

const sources = Array.from(
  { length: fileCount },
  (_, i) => `pkg${i % 20}/src/m${i % 7}/file${i}.ts`,
);

function files(name) {
  const hash = crypto.createHash('sha256');
  const walk = (dir) => {
    const entries = fs.readdirSync(dir, { withFileTypes: true });
    entries.sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const entry of entries) {
      const full = path.join(dir, entry.name);
      if (entry.name === '.git' || entry.name === '.snapshots') {
        continue;
      }
      if (entry.isDirectory()) {
        walk(full);
      } else {
        hash.update(path.relative(home(name), full));
        hash.update(fs.readFileSync(full));
      }
    }
  };
  walk(home(name));
  return hash.digest('hex');
}

const pause = (ms) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

// A file changed in the same moment as a save has to be read again by the next
// one, for git too. Waiting and saving once more takes that out of the times.
function settle() {
  pause(2100);
  names.forEach(save);
}

const times = {};
const note = (what, name, ms) => {
  times[what] ??= Object.fromEntries(names.map((n) => [n, []]));
  times[what][name].push(ms);
};
/** Everyone goes first equally often. */
const order = (round) => names.map((_, i) => names[(i + round) % names.length]);

const edit = (name, list, text) => {
  for (const file of list) {
    fs.appendFileSync(path.join(home(name), file), text);
  }
};
const some = (round) =>
  Array.from(
    { length: 100 },
    (_, i) => sources[(i * 97 + round * 13) % fileCount],
  );

try {
  for (const name of names) {
    sources.forEach((file, i) => {
      const full = path.join(home(name), file);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content(i));
    });
    fs.writeFileSync(path.join(home(name), 'package.json'), '{}\n');
    if (contestants[name]) {
      run(name, 'git', 'init', '-q');
      const settings = { 'core.autocrlf': 'false', 'gc.auto': '0' };
      Object.assign(settings, contestants[name]);
      for (const [key, value] of Object.entries(settings)) {
        run(name, 'git', 'config', key, value);
      }
    }
  }
  for (const name of names) {
    note('first save', name, save(name).ms);
  }
  settle();
  for (let round = 0; round < runs; round++) {
    for (const name of order(round)) {
      note('save, nothing changed', name, save(name).ms);
    }
  }
  for (let round = 0; round < runs; round++) {
    names.forEach((name) => edit(name, some(round + 50), `// ${round}\n`));
    for (const name of order(round)) {
      note('save, 100 changed', name, save(name).ms);
    }
  }
  settle();

  const damage = {
    'restore, 100 edited': (name, round) =>
      edit(name, some(round), `// damage ${round}\n`),
    'restore, all edited': (name, round) =>
      edit(name, sources, `// all ${round}\n`),
    'restore, all deleted': (name) => {
      for (let i = 0; i < 20; i++) {
        fs.rmSync(path.join(home(name), `pkg${i}`), { recursive: true });
      }
    },
  };
  for (const [what, harm] of Object.entries(damage)) {
    for (let round = 0; round < runs; round++) {
      const saved = names.map((name) => [name, save(name).id, files(name)]);
      names.forEach((name) => harm(name, round));
      // Saved as well, so that no backup is needed first.
      settle();
      for (const name of order(round)) {
        const [, id, before] = saved.find(([n]) => n === name);
        if (!values.pending && process.platform !== 'win32') {
          spawnSync('sync');
        }
        note(what, name, restore(name, id));
        if (files(name) !== before) {
          throw new Error(`${name} did not bring every file back`);
        }
      }
      settle();
    }
  }
} finally {
  fs.rmSync(base, { recursive: true, force: true });
}

const middle = (list) => [...list].sort((a, b) => a - b)[list.length >> 1];
console.log(`${fileCount} files, ${runs} runs, middle (fastest-slowest) in ms`);
for (const [what, list] of Object.entries(times)) {
  console.log(what);
  for (const name of names) {
    const of = list[name];
    const range = `${Math.min(...of).toFixed(0)}-${Math.max(...of).toFixed(0)}`;
    console.log(
      `  ${name.padEnd(10)} ${middle(of).toFixed(0).padStart(6)}  (${range})`,
    );
  }
}
