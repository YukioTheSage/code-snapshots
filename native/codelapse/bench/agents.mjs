// Times what agents make the program do: the hooks before and after each step,
// undoing one, and copies of the project for several agents.
//
//   node agents.mjs --dir /tmp/agents --files 10000 --rounds 15 \
//     old=path/to/codelapse new=path/to/another
//
// --requests saves what the user asks for, and times codelapse why.
// The first program is the one the others are compared with, so name the same one
// twice to see how much is noise. --history makes so many steps first. --only
// steps, --only copies or --only alerts, leaves out the rest. --dir must not exist yet
// and is removed at the end. Each program works in a project of its own, and they
// take turns in going first.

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
    history: { type: 'string', default: '0' },
    only: { type: 'string', default: '' },
    requests: { type: 'boolean', default: false },
  },
});
if (!values.dir || !positionals.length) {
  throw new Error('--dir and at least one name=program are needed');
}
const base = path.resolve(values.dir);
if (fs.existsSync(base)) throw new Error(`${base} exists`);
const [files, rounds, history] = ['files', 'rounds', 'history'].map((key) =>
  Number(values[key]),
);

// What runs on after a command would slow down the next one.
const env = { ...process.env, CODELAPSE_NO_BACKGROUND: '1' };
const nameOf = (i) => `pkg${i % 20}/src/m${i % 7}/file${i}.ts`;
const textOf = (i, version = 0) => {
  const line = (_, n) => {
    const hash = crypto.createHash('md5').update(`${i} ${n}`).digest('hex');
    return `export const v${n} = compute('${hash.slice(0, 8)}', ${n});\n`;
  };
  const lines = Array.from({ length: 20 + (i % 160) }, line);
  if (version) lines[3] = `// version ${version}\n`;
  return lines.join('');
};

class Racer {
  constructor(text) {
    const [name, bin] = text.split('=');
    this.name = name;
    this.bin = path.resolve(bin);
    this.dir = path.join(base, name, 'app');
    this.count = 0;
    this.turn = 1;
    for (let i = 0; i < files; i++) this.write(i, 0);
    // The setup itself wants the program on the PATH.
    const settings = path.join(this.dir, '.claude/settings.local.json');
    fs.mkdirSync(path.dirname(settings));
    const command = 'codelapse agent hook claude';
    const hooks = { Stop: [{ hooks: [{ type: 'command', command }] }] };
    fs.writeFileSync(settings, JSON.stringify({ hooks }));
    if (values.requests) {
      const config = path.join(this.dir, '.vscode/codelapse.json');
      fs.mkdirSync(path.dirname(config));
      fs.writeFileSync(config, JSON.stringify({ saveAgentRequests: true }));
    }
    this.run('snapshot', 'create', 'first');
    const help = spawnSync(this.bin, ['copy', '--help'], { encoding: 'utf8' });
    const why = spawnSync(this.bin, ['why', '--help'], { encoding: 'utf8' });
    this.canExplain = why.status === 0;
    this.canPrepare = help.stdout.includes('prepare');
  }

  write(i, version, dir = this.dir) {
    const file = path.join(dir, nameOf(i));
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, textOf(i, version));
  }

  spawn(args, options = {}) {
    const started = performance.now();
    const result = spawnSync(this.bin, args, { cwd: this.dir, env, ...options });
    const ms = performance.now() - started;
    if (result.status !== 0 || (options.input && `${result.stderr}`)) {
      throw new Error(`${this.name} ${args}: ${result.stdout}${result.stderr}`);
    }
    this.said = `${result.stdout}`;
    return ms;
  }

  run(...args) {
    return this.spawn(args);
  }

  hook(event, more = {}) {
    const said = {
      session_id: 's1',
      prompt_id: `turn ${this.turn}`,
      prompt: 'Make the greeting friendly',
      cwd: this.dir,
      hook_event_name: event,
      ...more,
    };
    return this.spawn(['agent', 'hook', 'claude'], {
      input: JSON.stringify(said),
    });
  }

  /** An edit names its file, and a command does not. */
  step(tool, i) {
    const file = path.join(this.dir, nameOf(i));
    return {
      tool_name: tool,
      tool_use_id: `${++this.count}`,
      tool_input:
        tool === 'Edit' ? { file_path: file } : { command: 'make all' },
    };
  }
}

const times = new Map();
const time = (what, racer, ms) => {
  if (!times.has(what)) times.set(what, {});
  (times.get(what)[racer.name] ??= []).push(ms);
};

let version = 0;
function steps(round, racers) {
  for (const tool of ['Edit', 'Bash']) {
    version++;
    const kind = tool === 'Edit' ? 'edit' : 'command';
    const at = (round * 37 + version) % files;
    const all = racers.map((racer) => [racer, racer.step(tool, at)]);
    for (const [racer, step] of all) {
      time(`before ${kind}`, racer, racer.hook('PreToolUse', step));
    }
    for (const [racer] of all) racer.write(at, version);
    for (const [racer, step] of all) {
      time(`after ${kind}`, racer, racer.hook('PostToolUse', step));
    }
  }
  const looks = { tool_name: 'Bash', tool_input: { command: 'ls' } };
  for (const racer of racers) {
    const step = { ...looks, tool_use_id: `${++racer.count}` };
    racer.hook('PreToolUse', step);
    time('after nothing', racer, racer.hook('PostToolUse', step));
  }
  for (const racer of racers) {
    racer.turn += values.requests ? 1 : 0;
    time('user message', racer, racer.hook('UserPromptSubmit'));
  }
  for (const racer of racers) {
    time('agent steps', racer, racer.run('agent', 'steps'));
  }
  if (racers.every((racer) => racer.canExplain) && values.requests) {
    const name = nameOf((round * 37 + version) % files);
    for (const racer of racers) {
      time('why, one line', racer, racer.run('why', `${name}:1`));
    }
  }
  for (const racer of racers) {
    time('undo last', racer, racer.run('agent', 'undo', 'last'));
  }
}

function copies(round, racers) {
  const copy = (racer) => path.join(racer.dir, '../app-copies/one');
  for (const racer of racers) {
    time('copy add', racer, racer.run('copy', 'add', 'one'));
  }
  version++;
  for (const racer of racers) {
    for (let i = 0; i < 100; i++) {
      racer.write((i * 97 + round) % files, version, copy(racer));
    }
  }
  for (const racer of racers) {
    time('copy list', racer, racer.run('copy', 'list'));
  }
  for (const racer of racers) {
    time('copy merge 100', racer, racer.run('copy', 'merge', 'one'));
  }
  version++;
  for (const racer of racers) {
    for (let i = 0; i < 10; i++) racer.write((i * 89 + round) % files, version);
  }
  for (const racer of racers) {
    time('copy update 10', racer, racer.run('copy', 'update', 'one'));
  }
  for (const racer of racers) {
    time('copy remove', racer, racer.run('copy', 'remove', 'one'));
  }
  // The project has moved on a little since the spare was made.
  if (!racers.every((racer) => racer.canPrepare)) return;
  for (const racer of racers) racer.run('copy', 'prepare');
  version++;
  for (const racer of racers) {
    for (let i = 0; i < 10; i++) racer.write((i * 83 + round) % files, version);
  }
  for (const racer of racers) {
    time('copy add, spare', racer, racer.run('copy', 'add', 'one'));
  }
  for (const racer of racers) {
    racer.run('copy', 'remove', 'one');
    racer.run('copy', 'prepare', '--count', '0');
  }
}

/** Steps in one of three copies, while the agents in the others changed 20 files each. */
function alerts(round, racers) {
  const names = ['one', 'two', 'three'];
  const copy = (racer, name) => path.join(racer.dir, '../app-copies', name);
  if (round === 0) {
    for (const racer of racers) {
      for (const name of names) racer.run('copy', 'add', name);
    }
  }
  version++;
  for (const racer of racers) {
    for (let i = 0; i < 20; i++) {
      racer.write((i * 97 + round) % files, version, copy(racer, 'two'));
      racer.write((i * 89 + round) % files, version, copy(racer, 'three'));
    }
    // Others hear of changes when they are saved, as after a step.
    for (const name of ['two', 'three']) {
      racer.spawn(['snapshot', 'create', 'step'], { cwd: copy(racer, name) });
    }
  }
  const step = (racer, tool, i, input) => ({
    cwd: copy(racer, 'one'),
    tool_name: tool,
    tool_use_id: `${++racer.count}`,
    tool_input: { file_path: path.join(copy(racer, 'one'), nameOf(i)), ...input },
  });
  // Nobody else changes the first file. The other one is changed in copy two, elsewhere.
  for (const [what, i] of [
    ['', (5000 + round) % files],
    [', shared', (97 + round) % files],
  ]) {
    for (const racer of racers) {
      const read = step(racer, 'Read', i);
      time(`read${what}`, racer, racer.hook('PostToolUse', read));
      // An older program tells nothing, so say what is compared.
      if (what && round === 0) {
        const heard = racer.said.includes('opy two') ? 'tells' : 'does not tell';
        console.log(`${racer.name} ${heard} what others change`);
      }
    }
    const last = `, ${19 + (i % 160)});\n`;
    // Every file that others changed has a v7 too.
    const line = `export const w${version} = compute(v7, ${version});\n`;
    const input = { old_string: last, new_string: last + line };
    const all = racers.map((racer) => [racer, step(racer, 'Edit', i, input)]);
    for (const [racer, edit] of all) {
      time(`before edit${what}`, racer, racer.hook('PreToolUse', edit));
    }
    for (const [racer, edit] of all) {
      fs.appendFileSync(edit.tool_input.file_path, line);
      time(`after edit${what}`, racer, racer.hook('PostToolUse', edit));
    }
  }
}

const middle = (list) => {
  const sorted = [...list].sort((a, b) => a - b);
  const half = sorted.length >> 1;
  return sorted.length % 2
    ? sorted[half]
    : (sorted[half - 1] + sorted[half]) / 2;
};

try {
  const racers = positionals.map((text) => new Racer(text));
  for (const racer of racers) {
    for (let i = 0; i < history; i++) {
      const step = racer.step('Edit', i % files);
      racer.hook('PreToolUse', step);
      racer.write(i % files, `h${i}`);
      racer.hook('PostToolUse', step);
    }
  }
  // A file that was just written is read again by the next save.
  await new Promise((done) => setTimeout(done, 2500));
  for (const racer of racers) racer.run('snapshot', 'create', 'settled');
  for (let round = 0; round < rounds; round++) {
    const turn = round % racers.length;
    const order = [...racers.slice(turn), ...racers.slice(0, turn)];
    if (!values.only || values.only === 'steps') steps(round, order);
    if (!values.only || values.only === 'copies') copies(round, order);
  }
  // Last, as the copies stay.
  for (let round = 0; round < rounds; round++) {
    const turn = round % racers.length;
    const order = [...racers.slice(turn), ...racers.slice(0, turn)];
    if (!values.only || values.only === 'alerts') alerts(round, order);
  }
  const names = racers.map((racer) => racer.name);
  console.log(''.padEnd(20), ...names.map((name) => name.padStart(18)));
  for (const [what, all] of times) {
    const first = all[names[0]];
    const cells = names.map((name) => {
      const ratio = middle(all[name].map((ms, i) => ms / first[i]));
      return `${middle(all[name]).toFixed(1)} (x${ratio.toFixed(2)})`;
    });
    console.log(what.padEnd(20), ...cells.map((cell) => cell.padStart(18)));
  }
} finally {
  fs.rmSync(base, { recursive: true, force: true });
}
