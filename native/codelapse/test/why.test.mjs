// What the user asked agents for: saving it, finding the request behind a line, and
// undoing or deleting it.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { windows, workspace } from './engine.mjs';

const check = (name, body, options = {}) =>
  test(name, options, (t) => {
    const a = new Asked(workspace(t));
    a.w.followAgents();
    a.w.config({ saveAgentRequests: true });
    return body(a, a.w, t);
  });

class Asked extends Agent {
  /** The user sends a message. */
  ask(prompt, turn = `turn ${++this.count}`) {
    this.turn = turn;
    this.tell('UserPromptSubmit', { prompt });
  }

  answer(text) {
    this.tell('Stop', { last_assistant_message: text });
  }

  requests(...more) {
    return this.w.ok('agent', 'requests', ...more).requests;
  }

  why(place) {
    return this.w.ok('why', place);
  }

  /** Who wrote each line, in short. */
  short(place) {
    const { parts } = this.why(place);
    return parts.map((p) => `${p.startLine}-${p.endLine} ${p.by}`);
  }

  /** The request that a line is there for. */
  reason(place) {
    const { parts, requests } = this.why(place);
    assert.equal(parts.length, 1);
    return requests.find((r) => r.id === parts[0].requestId)?.request;
  }
}

const folder = (w) => w.path('.snapshots/store/requests');
const saved = (w) =>
  fs.existsSync(folder(w)) ? fs.readdirSync(folder(w)) : [];
/** All that the program wrote outside of the packed files. */
const kept = (w) => {
  const names = fs.readdirSync(w.path('.snapshots'), { recursive: true });
  const files = names.map((name) => w.path(`.snapshots/${name}`));
  return files
    .filter((file) => fs.statSync(file).isFile())
    .map((file) => fs.readFileSync(file, 'latin1'))
    .join('\n');
};

// ---- Saving ----

check('a request and its answer are saved with the steps', (a, w) => {
  a.ask('Make the greeting friendly');
  const one = a.edit('a.txt', 'hello friend\n');
  const two = a.edit('b.txt', 'hi there\n');
  a.answer('Both files say hello now.');
  const [request, ...others] = a.requests();
  assert.deepEqual(others, []);
  assert.equal(request.request, 'Make the greeting friendly');
  assert.equal(request.answer, 'Both files say hello now.');
  assert.equal(request.agent, 'claude');
  assert.deepEqual(request.steps, [one.id, two.id]);
  assert.deepEqual(request.files, ['a.txt', 'b.txt']);
  assert.equal(two.requestId, request.id);
  assert.equal(two.request, request.request);
  assert.equal(a.requests('--file', 'b.txt').length, 1);
  assert.equal(a.requests('--file', 'c.txt').length, 0);
  if (!windows) {
    const file = `${folder(w)}/${request.id}.json`;
    assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  }
});

check('nothing is saved unless the user wants it', (a, w) => {
  w.config({ agentAlerts: false });
  a.ask('A private matter');
  const step = a.edit('a.txt', 'hello\n');
  a.answer('A private answer');
  assert.deepEqual(saved(w), []);
  assert.ok(!kept(w).includes('rivate'));
  assert.match(w.ok('agent', 'requests').note, /saveAgentRequests true/);
  const why = a.why('a.txt:1');
  assert.equal(why.parts[0].requestId, step.requestId);
  assert.equal(why.parts[0].agent, 'claude');
  assert.match(why.note, /saveAgentRequests true/);
});

check('a request after which no file changed is not saved', (a, w) => {
  a.ask('What does this do?');
  a.before('Read', { file_path: w.path('package.json') })();
  a.answer('It says hello.');
  a.ask('And that?');
  assert.deepEqual(saved(w), []);
  assert.ok(!kept(w).includes('What does this do'));
  assert.ok(!kept(w).includes('It says hello'));
});

check('passwords and keys are taken out before anything is written', (a, w) => {
  const key = 'sk-ant-' + 'api03-Zx81kQpLw93mVbN7';
  a.ask(`Log in with password=hunter2hunter and ${key}`);
  assert.ok(!kept(w).includes('hunter2hunter'));
  a.edit('a.txt', 'x\n');
  a.answer(`I used ${key}`);
  const [request] = a.requests();
  assert.match(request.request, /^Log in with password=\[hidden\]/);
  assert.equal(request.answer, 'I used [hidden]');
  assert.ok(!kept(w).includes('hunter2hunter'));
  assert.ok(!kept(w).includes('Zx81kQpLw93mVbN7'));
});

check('a very long request is cut, also between wide letters', (a) => {
  a.ask('ä'.repeat(9000));
  a.edit('a.txt', 'x\n');
  assert.equal(a.requests()[0].request, `${'ä'.repeat(4000)}...`);
});

check('a helper of the agent does not give the answer', (a) => {
  a.ask('Do it');
  a.edit('a.txt', 'x\n');
  a.tell('SubagentStop', { agent_id: 'h1', last_assistant_message: 'helper' });
  assert.equal(a.requests()[0].answer, undefined);
  a.answer('Done');
  assert.equal(a.requests()[0].answer, 'Done');
});

check('two agents at the same time keep their own requests', (a, w) => {
  const b = new Asked(w, 'claude', 's2');
  a.ask('First', 'same');
  b.ask('Second', 'same');
  a.edit('a.txt', 'aaa\n');
  b.edit('b.txt', 'bbb\n');
  assert.equal(a.reason('a.txt:1'), 'First');
  assert.equal(a.reason('b.txt:1'), 'Second');
});

// ---- Why a line is there ----

check('each line leads to the request that it was written for', (a, w) => {
  w.write('a.txt', 'one\ntwo\nthree\n');
  a.ask('Add a title');
  a.edit('a.txt', 'title\none\ntwo\nthree\n');
  w.write('a.txt', 'title\none\nmine\ntwo\nthree\n');
  a.ask('Add an end');
  a.edit('a.txt', 'title\none\nmine\ntwo\nthree\nthe end\n');
  w.write('a.txt', 'title\none\nmine\ntwo\nthree\nthe end\nnot saved\n');
  assert.deepEqual(a.short('a.txt'), [
    '1-1 agent',
    '2-2 older',
    '3-3 other',
    '4-5 older',
    '6-6 agent',
    '7-7 unsaved',
  ]);
  assert.equal(a.reason('a.txt:1'), 'Add a title');
  assert.equal(a.reason('a.txt:6'), 'Add an end');
  assert.equal(a.reason('a.txt:6:4'), 'Add an end');
  assert.deepEqual(a.short('a.txt:3-4'), ['3-3 other', '4-4 older']);
  assert.equal(a.why('a.txt:3-4').text, 'mine\ntwo');
  assert.equal(a.why('a.txt').text, undefined);
});

check('a place that is not there is an error', (a, w) => {
  w.write('a.txt', 'one\n');
  w.write('b.bin', Buffer.from([0, 1, 2]));
  const error = (place) => {
    const { code, out } = w.run(['why', place]);
    assert.equal(code, 1);
    return out.error;
  };
  assert.match(error('a.txt:2'), /a\.txt has 1 line$/);
  assert.match(error('no.txt:1'), /There is no file no\.txt/);
  assert.match(error('b.bin'), /is not text/);
  assert.match(error('../a.txt:1'), /not inside the workspace/);
  w.write('empty.txt', '');
  assert.deepEqual(a.why('empty.txt').parts, []);
});

check('lines keep their request after an undo and its undo', (a, w) => {
  a.ask('First');
  a.edit('a.txt', 'one\ntwo\n');
  a.ask('Second');
  const second = a.edit('a.txt', 'one\nthree\n');
  const { snapshot } = a.undo(second.id);
  assert.equal(w.read('a.txt'), 'one\ntwo\n');
  assert.equal(a.reason('a.txt'), 'First');
  a.undo(snapshot.id);
  assert.equal(w.read('a.txt'), 'one\nthree\n');
  assert.equal(a.reason('a.txt:1'), 'First');
  assert.equal(a.reason('a.txt:2'), 'Second');
});

check('lines keep their request after a restore', (a, w) => {
  a.ask('First');
  const first = a.edit('a.txt', 'one\n');
  a.ask('Second');
  a.edit('a.txt', 'other\n');
  w.restore(first.id);
  assert.equal(a.reason('a.txt:1'), 'First');
  a.ask('Third');
  a.edit('a.txt', 'one\nmore\n');
  assert.equal(a.reason('a.txt:1'), 'First');
  assert.equal(a.reason('a.txt:2'), 'Third');
});

check('lines keep their request when a file gets another name', (a, w) => {
  const text = 'alpha\nbeta\ngamma\ndelta\n';
  a.ask('First');
  a.edit('src/a.txt', text);
  a.ask('Move it');
  a.run(() => {
    w.remove('src/a.txt');
    w.write('lib/b.txt', `${text}epsilon\n`);
  });
  assert.equal(a.reason('lib/b.txt:1-4'), 'First');
  assert.equal(a.reason('lib/b.txt:5'), 'Move it');
});

check('a merge of a copy is told from the work of the user', (a, w) => {
  w.write('a.txt', 'one\n');
  w.create();
  const { path: dir } = w.ok('copy', 'add', 'fix');
  fs.writeFileSync(`${dir}/a.txt`, 'one\nfrom the copy\n');
  w.ok('copy', 'merge', 'fix');
  assert.deepEqual(a.short('a.txt'), ['1-1 older', '2-2 copy']);
  assert.match(a.why('a.txt:2').parts[0].description, /fix/);
  w.ok('copy', 'remove', 'fix');
});

check('the request outlives a step that a limit deleted', (a, w) => {
  w.config({ saveAgentRequests: true, maxSnapshots: 3 });
  a.ask('Write the function');
  a.edit('a.js', 'function f() {\n  return 1;\n}\n');
  a.answer('It is written.');
  a.ask('Others');
  for (let i = 0; i < 6; i++) {
    a.edit('b.txt', `${i}\n`);
  }
  assert.ok(!a.steps().some((step) => step.files.includes('a.js')));
  const { parts, requests } = a.why('a.js');
  assert.equal(parts.length, 1);
  assert.equal(parts[0].by, 'agent');
  assert.match(parts[0].deletedStep, /^snapshot-/);
  assert.equal(requests[0].request, 'Write the function');
  assert.equal(requests[0].answer, 'It is written.');
  const [request] = a.requests();
  assert.equal(request.deletedSteps, 1);
  assert.deepEqual(request.files, ['a.js']);
});

// ---- Undoing and deleting ----

check('undoing a request takes back all its steps and nothing else', (a, w) => {
  w.write('a.txt', 'one\n');
  a.ask('First');
  a.edit('a.txt', 'one\nfirst\n');
  a.edit('new.txt', 'x\n');
  const [first] = a.requests();
  a.ask('Second');
  a.edit('b.txt', 'second\n');
  const { steps } = a.undo(first.id.slice(0, 14));
  assert.equal(steps.length, 2);
  assert.equal(w.read('a.txt'), 'one\n');
  assert.ok(!w.exists('new.txt'));
  assert.equal(w.read('b.txt'), 'second\n');
  assert.deepEqual(
    a.requests().map((r) => r.undone),
    [true, undefined],
  );
  assert.match(w.run(['agent', 'undo', first.id]).out.error, /undone already/);
  assert.match(w.run(['agent', 'undo', 'request-']).out.error, /matches 2/);
  assert.match(w.run(['agent', 'undo', 'request-no']).out.error, /no steps/);
});

check('a request can be undone though its text was not saved', (a, w) => {
  w.config({});
  a.ask('First');
  const step = a.edit('a.txt', 'one\n');
  a.undo(step.requestId);
  assert.ok(!w.exists('a.txt'));
});

check('a deleted request is gone, and the snapshots stay', (a, w) => {
  a.ask('Secret plan');
  a.edit('a.txt', 'one\n');
  a.ask('Other plan');
  a.edit('b.txt', 'two\n');
  const [first] = a.requests();
  w.ok('agent', 'forget', first.id);
  assert.ok(!kept(w).includes('Secret plan'));
  assert.equal(a.requests().length, 1);
  assert.equal(a.reason('a.txt:1'), undefined);
  assert.equal(w.ok('agent', 'forget', 'all').forgotten, 1);
  assert.ok(!kept(w).includes('Other plan'));
  assert.equal(a.steps().length, 2);
  // The agent is still at work on it, which must not bring it back.
  a.edit('b.txt', 'three\n');
  assert.deepEqual(saved(w), []);
  assert.match(w.run(['agent', 'forget', '../x']).out.error, /no request/);
});

check(
  'a link in the store of a stranger is not followed',
  (a, w) => {
    a.ask('First');
    const step = a.edit('a.txt', 'one\n');
    const file = `${folder(w)}/${step.requestId}.json`;
    fs.renameSync(file, w.path('elsewhere.json'));
    fs.symlinkSync(w.path('elsewhere.json'), file);
    assert.deepEqual(a.requests(), []);
    w.ok('agent', 'forget', 'all');
    assert.ok(w.exists('elsewhere.json'));
    fs.rmdirSync(folder(w));
    fs.symlinkSync(w.dir, folder(w));
    assert.match(w.run(['agent', 'requests']).out.error, /Refusing to use/);
  },
  { skip: windows },
);

check('a damaged request does not get in the way', (a, w) => {
  a.ask('First');
  const step = a.edit('a.txt', 'one\n');
  fs.writeFileSync(`${folder(w)}/${step.requestId}.json`, '{"id": 3');
  assert.deepEqual(a.requests(), []);
  assert.equal(a.why('a.txt:1').parts[0].agent, 'claude');
  a.edit('a.txt', 'two\n');
  a.answer('Done');
});

// ---- Any order ----

// ---- For people ----

/** What the program shows in a terminal. "script" of Linux makes one. */
function inTerminal(w, ...args) {
  const words = [...w.engine.command, ...args].map((word) => `'${word}'`).join(' ');
  const { stdout } = spawnSync('script', ['-qec', words, '/dev/null'], w.options({ COLUMNS: '100' }));
  return stdout.replaceAll('\r\n', '\n');
}
const onLinux = {
  skip: process.platform !== 'linux' || spawnSync('script', ['--version']).status !== 0,
};

check('in a terminal, why answers in words', (a, w) => {
  w.write('a.txt', 'one\ntwo\nthree\n');
  w.create();
  a.ask('Add gift cards\nand keep the rest');
  const one = a.edit('a.txt', 'one\ntwo\ngift\nthree\n');
  a.answer('Gift cards are in.');
  // Another session of the same program is told apart by what it was asked.
  const b = new Asked(w, 'claude', 's2');
  b.ask('Write numbers\u001b[31m as digits');
  b.edit('a.txt', '1\ntwo\ngift\nthree\n');
  w.write('a.txt', '1\ntwo\ngift\nmine\n');
  w.create();
  w.write('a.txt', '1\ntwo\ngift\nmine\nnew\n');

  const all = inTerminal(w, 'why', 'a.txt');
  const time = String.raw`at \d\d:\d\d, \d+ seconds? ago`;
  const expected = [
    `^a\\.txt\n\nLine 1: Claude Code wrote this ${time}, for request 1\n`,
    String.raw`Line 2: already in the oldest snapshot, from \d\d:\d\d\n`,
    `Line 3: Claude Code wrote this ${time}, for request 2\n`,
    String.raw`Line 4: not written in a step of an agent, so by you or another program, before \d\d:\d\d\n`,
    'Line 5: in no snapshot yet, so it is not known who wrote this\n\n',
    `Request 1, to Claude Code ${time}:\n  Write numbers\\[31m as digits\n`,
    '  To take back all that was done for it: codelapse agent undo request-[0-9a-f]+\n\n',
    `Request 2, to Claude Code ${time}:\n  Add gift cards and keep the rest\n`,
    '  It answered: Gift cards are in\\.\n',
    `  To take back all that was done for it: codelapse agent undo ${one.requestId}\n$`,
  ];
  assert.match(all, new RegExp(expected.join('')));
  assert.ok(!all.includes('\u001b'));

  // The lines themselves are only shown if they were asked for.
  assert.ok(!all.includes('| gift'));
  const some = inTerminal(w, 'why', 'a.txt:2-3');
  assert.match(some, /Line 2: already [^\n]+\n {5}2 \| two\nLine 3: Claude [^\n]+1\n {5}3 \| gift\n/);
  assert.doesNotMatch(some, /Request 2/);
}, onLinux);

check('everywhere else, and with --json, why answers in JSON', (a, w) => {
  a.ask('Do it');
  a.edit('a.txt', 'x\n');
  const plain = a.why('a.txt:1');
  assert.deepEqual(w.ok('why', 'a.txt:1', '--json'), plain);
  assert.deepEqual(Object.keys(plain.parts[0]).slice(0, 8), [
    'startLine', 'endLine', 'by', 'agent', 'requestId', 'snapshot', 'description', 'timestamp',
  ]);
  assert.equal(plain.parts[0].session, a.session);
  assert.equal(plain.parts[0].isCertain, undefined);
  if (!onLinux.skip) {
    assert.deepEqual(JSON.parse(inTerminal(w, 'why', 'a.txt:1', '--json')), plain);
    assert.equal(inTerminal(w, 'why', 'a.txt:1', '--silent'), '');
    assert.match(inTerminal(w, 'why', 'a.txt:9'), /has 1 line/);
  }
});

check('in a terminal, what is not certain reads so', (a, w) => {
  w.write('a.txt', 'one\ntwo\n');
  w.create();
  a.ask('Job a');
  const b = new Asked(w, 'codex', 's2');
  b.ask('Job b');
  const ends = [a, b].map((one) => one.before('Bash', { command: 'make' }));
  w.write('a.txt', 'one\nby somebody\n');
  w.create();
  assert.match(inTerminal(w, 'why', 'a.txt:2'), /it is not known who wrote this, before .* It can be from you or from an agent/);
  ends[0]();
  const text = inTerminal(w, 'why', 'a.txt:2');
  assert.match(text, /Line 2: probably Claude Code wrote this/);
  assert.match(text, /"Probably" means that several agents were at work/);
  ends[1]();
}, onLinux);

/** The same numbers for the same seed. */
function random(seed) {
  let state = seed;
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return (state >> 8) % below;
  };
}

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 6);

for (const maxSnapshots of [1000, 8]) {
  for (let seed = 1; seed <= HISTORIES; seed++) {
    check(`any history, ${maxSnapshots} snapshots, seed ${seed}`, (a, w) => {
      history(a, w, maxSnapshots, random(seed * 7919 + maxSnapshots));
    });
  }
}

const writer = (line) =>
  line.startsWith('user') ? 'user' : line.split(' ')[0].replace('-', ' ');

/** Every line says who wrote it, so that the answer can be checked. */
function history(a, w, maxSnapshots, pick) {
  w.config({ saveAgentRequests: true, maxSnapshots });
  let file = 'a.txt';
  let next = 0;
  const change = (who) => {
    const lines = w.read(file).split('\n').slice(0, -1);
    for (let i = 0; i <= pick(3); i++) {
      const added = Array.from({ length: pick(3) }, () => `${who} ${++next}\n`);
      const clean = added.map((line) => line.trim());
      lines.splice(pick(lines.length + 1), pick(3), ...clean);
    }
    return lines.map((line) => `${line}\n`).join('');
  };
  w.write(file, '');
  w.write(file, change('user'));
  w.create();
  const log = [];
  for (let i = 0; i < 25; i++) {
    const what = pick(12);
    log.push(what);
    if (what < 5) {
      if (pick(2) || i === 0) {
        a.ask(`request ${i}`);
        a.who = `request ${i}`;
      }
      a.who ??= 'user';
      if (a.who !== 'user') {
        a.edit(file, change(a.who.replace(' ', '-')));
      }
    } else if (what < 8) {
      w.write(file, change('user'));
      if (what === 7) {
        w.create();
      }
    } else if (what < 10) {
      const open = a.steps('--limit', '100').filter((step) => !step.undone);
      if (open.length) {
        const { id } = open[pick(open.length)];
        w.run(['agent', 'undo', id, '--skip-conflicts']);
      }
    } else if (what === 10) {
      const ids = w.list();
      w.restore(ids[pick(ids.length)]);
      file = ['a.txt', 'b.txt', 'c.txt'].find((name) => w.exists(name));
      if (!file) {
        w.write((file = 'a.txt'), change('user'));
      }
    } else if (a.who) {
      const to = ['a.txt', 'b.txt', 'c.txt'].find((name) => name !== file);
      a.run(() => fs.renameSync(w.path(file), w.path(to)));
      file = to;
    }
    if (!w.exists(file)) {
      w.write(file, '');
    }
  }
  const lines = w.read(file).split('\n').slice(0, -1);
  const { parts, requests } = a.why(file);
  const texts = new Map(requests.map((r) => [r.id, r.request]));
  // Where a limit deleted too much to tell, it has to say so.
  const isCertain = (part) => part.by !== 'other' || part.isCertain;
  assert.ok(maxSnapshots < 1000 || parts.every(isCertain));
  const got = parts.flatMap((part) =>
    Array.from({ length: part.endLine - part.startLine + 1 }, (_, i) => {
      const line = lines[part.startLine - 1 + i];
      const by = part.by === 'agent' ? texts.get(part.requestId) : 'user';
      return isCertain(part) || by !== 'user' ? by : writer(line);
    }),
  );
  assert.deepEqual(got, lines.map(writer), `${log} in ${w.dir}`);
}
