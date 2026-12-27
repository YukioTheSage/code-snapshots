// Requests of agents that worked in copies: a merge brings them along with the lines, and
// says whose work it brought.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { workspace } from './engine.mjs';

/** An agent in a folder of its own: the project or one of its copies. */
class Worker extends Agent {
  ask(prompt) {
    this.turn = `turn ${++this.count}`;
    this.tell('UserPromptSubmit', { prompt });
    this.asked = prompt;
  }

  answer(text = 'Done') {
    this.tell('Stop', { last_assistant_message: text });
  }

  /** An edit, whatever the agent hears about others. */
  put(file, content) {
    const id = `${this.session}-${++this.count}`;
    const input = { file_path: this.w.path(file) };
    const fields = { tool_name: 'Edit', tool_input: input, tool_use_id: id };
    this.tell('PreToolUse', fields);
    this.w.write(file, content);
    this.tell('PostToolUse', fields);
  }

  /** The requests that the lines of a file were written for. */
  reasons(file) {
    const { parts, requests } = this.w.ok('why', file);
    const texts = new Map(requests.map((r) => [r.id, r.request]));
    return parts.flatMap((part) =>
      Array.from(
        { length: part.endLine - part.startLine + 1 },
        () => texts.get(part.requestId) ?? part.by,
      ),
    );
  }
}

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

function project(t, settings = {}) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path('app'));
  w.write('package.json', '{}\n');
  w.write('a.txt', 'one\ntwo\nthree\nfour\nfive\n');
  w.followAgents();
  w.config({ saveAgentRequests: true, agentAlerts: false, ...settings });
  w.create();
  const main = new Worker(w, 'claude', 's-main');
  const add = (name) => {
    const { path } = w.ok('copy', 'add', name);
    return new Worker(at(w, path), 'claude', `s-${name}`);
  };
  return { w, main, add };
}

const check = (name, body, settings) =>
  test(name, (t) => body(project(t, settings), t));

check(
  'a merge brings the request, and later its answer',
  ({ w, main, add }) => {
    const a = add('a');
    a.ask('Change two');
    a.put('a.txt', 'one\nTWO by a\n}\nthree\nfour\nfive\n');
    a.w.ok('copy', 'merge');
    assert.deepEqual(main.reasons('a.txt'), [
      'older',
      'Change two',
      'Change two',
      'older',
      'older',
      'older',
    ]);
    a.answer('Two is changed.');
    const { parts, requests } = w.ok('why', 'a.txt:2');
    assert.equal(requests[0].answer, 'Two is changed.');
    assert.equal(parts[0].by, 'agent');
    assert.equal(parts[0].description, 'Merged copy a into the project');
    assert.ok(parts[0].stepInCopy);
    const [listed] = w.ok('agent', 'requests').requests;
    assert.deepEqual(listed.files, ['a.txt']);
    assert.deepEqual(listed.merges, [parts[0].snapshot]);
    assert.equal(listed.deletedSteps, undefined);

    // It outlives the copy, and the request itself leads to the merge.
    w.ok('copy', 'remove', 'a');
    assert.equal(main.reasons('a.txt:2')[0], 'Change two');
    const { code, out } = w.run(['agent', 'undo', listed.id]);
    assert.equal(code, 1);
    assert.match(out.error, new RegExp(`agent undo ${parts[0].snapshot}`));
    w.ok('agent', 'undo', parts[0].snapshot);
    assert.equal(w.ok('agent', 'requests').requests[0].undone, true);
  },
);

check(
  'work that went through other copies keeps its request',
  ({ w, main, add }) => {
    const [a, b, c] = ['a', 'b', 'c'].map(add);
    a.ask('First');
    a.put('a.txt', 'one, a\ntwo\nthree\nfour\nfive\n');
    b.ask('Second');
    b.w.ok('copy', 'take', 'a');
    b.put('a.txt', 'one, a\ntwo\nthree, b\nfour\nfive\n');
    c.w.ok('copy', 'take', 'b');
    c.ask('Third');
    c.put('a.txt', 'one, a\ntwo\nthree, b\nfour\nfive, c\n');
    const all = ['First', 'older', 'Second', 'older', 'Third'];
    assert.deepEqual(c.reasons('a.txt'), all);
    const merged = c.w.ok('copy', 'merge');
    assert.deepEqual(main.reasons('a.txt'), all);

    // Nobody has merged a and b yet, and their agents are not done.
    assert.deepEqual(merged.alsoFrom, [
      { copy: 'a', isAtWork: true },
      { copy: 'b', isAtWork: true },
    ]);
    assert.match(merged.message, /taken work from copies a, b.*half done/);
  },
);

check('a merge only names other copies if their work is new', ({ add }) => {
  const [a, b] = ['a', 'b'].map(add);
  a.ask('First');
  a.put('a.txt', 'one, a\ntwo\nthree\nfour\nfive\n');
  b.ask('Second');
  const taken = b.w.ok('copy', 'take', 'a');
  assert.match(taken.message, /still at work/);
  a.w.ok('copy', 'merge');
  a.answer();
  b.put('a.txt', 'one, a\ntwo\nthree, b\nfour\nfive\n');
  const merged = b.w.ok('copy', 'merge');
  assert.equal(merged.alsoFrom, undefined);
  assert.equal(merged.message, 'Merged copy b: 1 file');
  assert.doesNotMatch(b.w.ok('copy', 'take', 'a').message, /still at work/);
});

check('a renamed file keeps the requests of both sides', ({ w, main, add }) => {
  const a = add('a');
  a.ask('Change five');
  a.put('a.txt', 'one\ntwo\nthree\nfour\nfive, a\n');
  main.ask('Rename it');
  main.run(() => fs.renameSync(w.path('a.txt'), w.path('b.txt')));
  a.w.ok('copy', 'merge');
  assert.equal(main.reasons('b.txt').at(-1), 'Change five');
});

check(
  'nothing is brought along if the project does not want it',
  ({ w, main, add }) => {
    const a = add('a');
    a.ask('Change two');
    a.put('a.txt', 'one\nTWO by a\nthree\nfour\nfive\n');
    w.config({ agentAlerts: false });
    a.w.ok('copy', 'merge');
    assert.equal(main.reasons('a.txt')[1], 'copy');
    assert.equal(w.exists('.snapshots/store/requests'), false);
  },
);

check('a merge says what another copy brought before it', ({ add }) => {
  const [a, b] = ['a', 'b'].map(add);
  a.ask('First');
  a.put('a.txt', 'one, a\ntwo\nthree\nfour\nfive\n');
  b.w.ok('copy', 'take', 'a');
  b.w.ok('copy', 'merge');
  const nothing = a.w.ok('copy', 'merge', '--dry-run');
  assert.deepEqual(nothing.changes.modified, []);
  a.put('own.txt', 'a\n');
  const { message } = a.w.ok('copy', 'merge');
  assert.match(message, /^Merged copy a: 1 file\. .*earlier, with copy b/);
  a.put('own.txt', 'b\n');
  assert.equal(a.w.ok('copy', 'merge').message, 'Merged copy a: 1 file');
});

// ---- One agent that gives out the work ----

/** A helper is told of from the folder where the agent was started. */
function helper(main, copy, id) {
  const use = (tool, input, body) => {
    const key = `${id}-${++main.count}`;
    const fields = {
      agent_id: id,
      tool_name: tool,
      tool_input: input,
      tool_use_id: key,
    };
    main.tell('PreToolUse', fields);
    body?.();
    return main.tell('PostToolUse', fields);
  };
  return {
    edit: (file, text) =>
      use('Edit', { file_path: copy.w.path(file) }, () =>
        copy.w.write(file, text),
      ),
    read: (file) => use('Read', { file_path: copy.w.path(file) }),
    run: (command, body) => use('Bash', { command }, body),
    stop: () => main.tell('SubagentStop', { agent_id: id }),
  };
}

check(
  'helpers in copies are followed like agents that were started there',
  ({ w, main, add }) => {
    const [a, b] = ['a', 'b'].map(add);
    main.ask('Do both');
    const [one, two] = [helper(main, a, 'h1'), helper(main, b, 'h2')];
    one.edit('a.txt', 'one, a\ntwo\nthree\nfour\nfive\n');
    one.run(`cd "${a.w.dir}" && make new`, () => a.w.write('new.txt', 'new\n'));
    assert.deepEqual(
      a.steps().map((step) => step.files),
      [['a.txt'], ['new.txt']],
    );
    assert.deepEqual(main.steps(), []);
    assert.match(two.read('a.txt'), /copy take a/);
    two.edit('a.txt', 'one\ntwo\nthree\nfour\nfive, b\n');

    const taken = () => b.w.ok('copy', 'take', 'a').message;
    assert.match(taken(), /still at work/);
    one.stop();
    a.w.write('more.txt', 'more\n');
    assert.doesNotMatch(taken(), /still at work/);
    const merged = b.w.ok('copy', 'merge');
    assert.deepEqual(merged.alsoFrom, [{ copy: 'a', isAtWork: false }]);
    main.answer('Both are done.');
    assert.deepEqual(main.reasons('a.txt'), [
      'Do both',
      'older',
      'older',
      'older',
      'Do both',
    ]);
    assert.equal(w.ok('why', 'a.txt').requests[0].answer, 'Both are done.');
  },
  { agentAlerts: true },
);

check(
  'a folder that nobody set up gets no steps from a helper',
  ({ w, main }) => {
    const other = at(w, `${w.dir}-other`);
    other.write('a.txt', 'one\n');
    main.ask('Do it');
    helper(main, { w: other }, 'h1').edit('a.txt', 'two\n');
    assert.equal(other.exists('.snapshots'), false);
    assert.deepEqual(main.steps(), []);
  },
);

// ---- Any order ----

function random(seed) {
  let state = seed;
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return (state >> 8) % below;
  };
}

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 6);

for (const maxSnapshots of [1000, 12]) {
  for (let seed = 1; seed <= HISTORIES; seed++) {
    check(
      `any history of copies, ${maxSnapshots} snapshots, seed ${seed}`,
      (p) => history(p, random(seed * 7919 + maxSnapshots), maxSnapshots),
      { maxSnapshots },
    );
  }
}

/** Every line that an agent writes names its request, so that the answer can be checked. */
function history({ w, main, add }, pick, maxSnapshots) {
  const all = [main, ...['a', 'b', 'c'].map(add)];
  const log = [];
  let next = 0;
  for (let i = 0; i < 30; i++) {
    const who = all[pick(all.length)];
    const what = pick(10);
    log.push(`${who.session}:${what}`);
    if (what < 5) {
      if (!who.asked || pick(3) === 0) who.ask(`request ${i}`);
      const lines = who.w.read('a.txt').split('\n').slice(0, -1);
      // Lines apart from each other, as most conflicts would only stop everything.
      const place = pick(lines.length + 1);
      lines.splice(place, pick(2), `${who.asked} wrote ${++next}`);
      who.put('a.txt', lines.map((line) => `${line}\n`).join(''));
    } else if (what === 5) {
      const open = who
        .steps('--limit', '50')
        .filter((s) => !s.undone && !s.undoes);
      if (open.length) {
        who.w.run(['agent', 'undo', open[pick(open.length)].id]);
      }
    } else if (who !== main) {
      const from = all.slice(1).filter((one) => one !== who)[pick(2)];
      const args = [['merge'], ['update'], ['take', from.session.slice(2)]][
        what % 3
      ];
      const { conflicts = [] } = who.w.run(['copy', ...args]).out;
      if (conflicts.length && args[0] !== 'merge') {
        const text = who.w.read('a.txt').split('\n');
        const clean = text.filter((line) => !/^(<{7}|={7}|>{7})/.test(line));
        who.put('a.txt', clean.join('\n'));
      }
    }
  }
  for (const one of all) {
    const lines = one.w.read('a.txt').split('\n').slice(0, -1);
    const got = one.reasons('a.txt');
    lines.forEach((line, at) => {
      // What is left of a conflict goes with the lines around it.
      if (!/\w/.test(line)) return;
      const own = /^(request \d+) wrote/.exec(line)?.[1];
      // A limit may have deleted too much to tell, but nobody is ever named wrongly.
      const isRight = own
        ? got[at] === own ||
          (maxSnapshots < 1000 && !got[at].startsWith('request'))
        : !got[at].startsWith('request');
      assert.ok(
        isRight,
        `${one.session} ${line}: ${got[at]}\n${log} in ${w.dir}`,
      );
    });
  }
}
