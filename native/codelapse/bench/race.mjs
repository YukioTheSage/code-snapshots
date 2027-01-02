// Races programs with CodeLapse's commands against git on the same files.
//
//   node race.mjs --dir /tmp/race --files 10000 --rounds 15 \
//     --out results.json old=path/to/codelapse new=path/to/another
//
// --no-git races only the programs, which is much quicker on Windows. The first
// program is the one the others are compared with. --dir must not
// exist yet and is removed at the end. Every round starts with the same files
// and no history. Who goes first changes with every round. Everything waiting
// to be written goes to the drive before each timed command, as a restore
// waits for that too. After every restore all files are read back and checked.

import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    dir: { type: 'string' },
    files: { type: 'string', default: '10000' },
    rounds: { type: 'string', default: '15' },
    out: { type: 'string' },
    'no-git': { type: 'boolean' },
  },
});
if (!values.dir || !positionals.length) {
  throw new Error('--dir and at least one name=program are needed');
}
const base = path.resolve(values.dir);
if (fs.existsSync(base)) {
  throw new Error(`${base} already exists`);
}
const fileCount = Number(values.files);
const rounds = Number(values.rounds);

const plain = { 'core.autocrlf': 'false', 'gc.auto': '0' };
const racers = positionals.map((text) => {
  const [name, bin] = text.split('=');
  return { name, bin: path.resolve(bin) };
});
const first = racers[0].name;
if (!values['no-git']) {
  racers.push(
    { name: 'git', git: plain },
    {
      name: 'git, fast',
      git: {
        ...plain,
        'checkout.workers': '0',
        'core.untrackedCache': 'true',
        'feature.manyFiles': 'true',
      },
    },
  );
}
racers.forEach((racer, i) => (racer.dir = path.join(base, `r${i}`)));

const env = {
  ...process.env,
  GIT_AUTHOR_NAME: 'race',
  GIT_AUTHOR_EMAIL: 'race@example.com',
  GIT_COMMITTER_NAME: 'race',
  GIT_COMMITTER_EMAIL: 'race@example.com',
  GIT_CONFIG_GLOBAL: '/dev/null',
  GIT_CONFIG_NOSYSTEM: '1',
};

function run(racer, command, ...args) {
  const started = process.hrtime.bigint();
  const result = spawnSync(command, args, {
    cwd: racer.dir,
    encoding: 'utf8',
    env,
  });
  const ms = Number(process.hrtime.bigint() - started) / 1e6;
  if (result.status !== 0) {
    throw new Error(`${racer.name} ${args}: ${result.stdout} ${result.stderr}`);
  }
  return { ms, out: result.stdout.trim() };
}

/** Saves everything and returns how long it took, without looking up the id. */
function save(racer) {
  if (racer.git) {
    const add = run(racer, 'git', 'add', '-A');
    const commit = run(
      racer,
      'git',
      'commit',
      '-q',
      '--allow-empty',
      '-m',
      'x',
    );
    racer.last = 'HEAD';
    return add.ms + commit.ms;
  }
  const { ms, out } = run(racer, racer.bin, 'snapshot', 'create', 'race');
  racer.last = JSON.parse(out).snapshot.id;
  return ms;
}

function restore(racer, id) {
  if (racer.git) {
    return run(racer, 'git', 'reset', '-q', '--hard', id).ms;
  }
  const { ms, out } = run(racer, racer.bin, 'snapshot', 'restore', id);
  if (JSON.parse(out).backupSnapshot) {
    throw new Error(
      `${racer.name} took a backup, which was not meant to be timed`,
    );
  }
  return ms;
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

const sources = Array.from({ length: fileCount }, (_, i) => ({
  name: `pkg${i % 20}/src/m${i % 7}/file${i}.ts`,
  text: content(i),
}));
const some = (seed) =>
  Array.from(
    { length: 100 },
    (_, i) => sources[(i * 97 + seed * 13) % fileCount],
  );
const edit = (racer, list, text) => {
  for (const { name } of list) {
    fs.appendFileSync(path.join(racer.dir, name), text);
  }
};

function checkFiles(racer, extra = new Map()) {
  const names = fs
    .readdirSync(racer.dir, { recursive: true })
    .filter((name) => name.endsWith('.ts') && !/^\.(git|snapshots)/.test(name));
  if (names.length !== fileCount) {
    throw new Error(`${racer.name}: ${names.length} files`);
  }
  for (const { name, text } of sources) {
    const wanted = text + (extra.get(name) ?? '');
    if (fs.readFileSync(path.join(racer.dir, name), 'utf8') !== wanted) {
      throw new Error(`${racer.name} did not bring back ${name}`);
    }
  }
}

const pause = (ms) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

/** Every place in the order comes up equally often, next to different others. */
function order(round) {
  const turned = racers.map((_, i) => racers[(i + round) % racers.length]);
  return Math.floor(round / racers.length) % 2 ? turned.reverse() : turned;
}

const times = {};
function timed(what, round, body) {
  times[what] ??= Object.fromEntries(racers.map((racer) => [racer.name, []]));
  for (const racer of order(round)) {
    spawnSync('sync');
    times[what][racer.name].push(body(racer));
  }
}

// A file changed in the same moment as a save has to be read again by the next
// one, for git too. Waiting and saving once more takes that out of the times.
function settle() {
  pause(2100);
  racers.forEach(save);
}

const sizes = {};
try {
  for (const racer of racers) {
    for (const { name, text } of sources) {
      const full = path.join(racer.dir, name);
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, text);
    }
    fs.writeFileSync(path.join(racer.dir, 'package.json'), '{}\n');
  }
  for (let round = 0; round < rounds; round++) {
    for (const racer of racers) {
      for (const store of ['.git', '.snapshots']) {
        fs.rmSync(path.join(racer.dir, store), {
          recursive: true,
          force: true,
        });
      }
      if (racer.git) {
        run(racer, 'git', 'init', '-q');
        for (const [key, value] of Object.entries(racer.git)) {
          run(racer, 'git', 'config', key, value);
        }
      }
    }
    pause(2100);
    timed('first save', round, save);
    racers.forEach((racer) => (racer.good = racer.last));
    for (const racer of racers) {
      if (racer.git) {
        racer.good = run(racer, 'git', 'rev-parse', 'HEAD').out;
      }
      if (round === 0) {
        const where = racer.git ? '.git/objects' : '.snapshots/store/packs';
        sizes[racer.name] = Number(
          run(racer, 'du', '-sb', where).out.split('\t')[0],
        );
      }
    }
    timed('save, nothing changed', round, save);
    racers.forEach((racer) => edit(racer, some(round), `// some ${round}\n`));
    timed('save, 100 changed', round, save);

    const back = (what) => {
      settle();
      timed(what, round, (racer) => {
        const ms = restore(racer, racer.good);
        checkFiles(racer);
        return ms;
      });
    };
    back('restore, 100 edited');
    racers.forEach((racer) => edit(racer, sources, `// all ${round}\n`));
    back('restore, all edited');
    for (const racer of racers) {
      for (let i = 0; i < 20; i++) {
        fs.rmSync(path.join(racer.dir, `pkg${i}`), { recursive: true });
      }
    }
    back('restore, all deleted');
  }
} finally {
  fs.rmSync(base, { recursive: true, force: true });
}

const middle = (list) => {
  const sorted = [...list].sort((a, b) => a - b);
  const half = sorted.length >> 1;
  return sorted.length % 2
    ? sorted[half]
    : (sorted[half - 1] + sorted[half]) / 2;
};

/** The range that holds the true middle ratio with 95% confidence, by bootstrap. */
function range(ratios) {
  const middles = Array.from({ length: 4000 }, () =>
    middle(ratios.map(() => ratios[Math.floor(Math.random() * ratios.length)])),
  ).sort((a, b) => a - b);
  return [middles[100], middles[3899]];
}

if (values.out) {
  fs.writeFileSync(
    values.out,
    JSON.stringify({ fileCount, rounds, sizes, times }),
  );
}
console.log(
  `${fileCount} files, ${rounds} rounds, middle (fastest-slowest) in ms`,
);
for (const [what, lists] of Object.entries(times)) {
  console.log(`\n${what}`);
  for (const { name } of racers) {
    const list = lists[name];
    let line = `  ${name.padEnd(14)}${middle(list).toFixed(1).padStart(8)}`;
    line += `  (${Math.min(...list).toFixed(0)}-${Math.max(...list).toFixed(
      0,
    )})`;
    if (name !== first) {
      const ratios = list.map((ms, i) => ms / lists[first][i]);
      const [low, high] = range(ratios);
      const wins = ratios.filter((ratio) => ratio < 1).length;
      line = `${line.padEnd(40)}x${middle(ratios).toFixed(2)} of ${first}`;
      line += ` [${low.toFixed(2)}-${high.toFixed(
        2,
      )}], faster in ${wins}/${rounds}`;
    }
    console.log(line);
  }
}
console.log('\nstored bytes after the first save', sizes);
