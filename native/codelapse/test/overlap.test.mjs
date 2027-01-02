// Agents that work in one folder at the same time: steps that begin before others have
// ended. Every line has to lead to the one that wrote it, or the answer has to say that
// this is not certain.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { workspace } from './engine.mjs';
import { mulberry, ran } from './tests-of-agents.mjs';

const TEXT = 'one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n';

const check = (name, body, settings = {}) =>
  test(name, (t) => {
    const w = workspace(t);
    w.followAgents();
    // Notes between agents would make an edit wait for another one of the same file.
    w.config({ saveAgentRequests: true, agentAlerts: false, ...settings });
    const agent = (name) => {
      const one = new Agent(w, 'claude', name);
      one.tell('UserPromptSubmit', { prompt: `Job of ${name}` });
      return one;
    };
    return body(w, agent, t);
  });

/** An edit in its three parts: the agent's program tells of it, writes it and tells again. */
function steps(w, agent, file, old, text) {
  let end;
  const input = { file_path: w.path(file), old_string: old, new_string: text };
  return [
    () => (end = agent.before('Edit', input)),
    () => w.write(file, w.read(file).replace(old, text)),
    () => end(),
  ];
}

/** The same for a command, of which nobody knows the files. */
function command(w, agent, ...changes) {
  let end;
  return [
    () => (end = agent.before('Bash', { command: 'node change.js && npm test' })),
    () => changes.forEach(([file, old, text]) => w.write(file, w.read(file).replace(old, text))),
    () => end(),
  ];
}

/** All ways to do the parts of several things, each in its order. */
function orders(...counts) {
  if (counts.every((count) => count === 0)) return [[]];
  return counts.flatMap((count, who) =>
    count === 0
      ? []
      : orders(...counts.map((c, i) => (i === who ? c - 1 : c))).map((rest) => [who, ...rest]),
  );
}

function play(order, ...things) {
  const left = things.map((thing) => [...thing]);
  for (const who of order) left[who].shift()();
}

/** Who wrote each line, by the session that asked for it. */
function writers(w, file) {
  const { parts, requests } = w.ok('why', file);
  const sessions = new Map(requests.map((one) => [one.id, one.session]));
  return parts.flatMap((part) =>
    Array.from({ length: part.endLine - part.startLine + 1 }, () => ({
      who: part.by === 'agent' ? sessions.get(part.requestId) : part.by,
      isCertain: part.isCertain !== false,
    })),
  );
}

/** Deletes the snapshots of all steps, as a limit would do some day. */
function forget(w) {
  w.write('later.txt', 'x\n');
  w.create();
  for (const step of w.ok('agent', 'steps').steps) w.ok('snapshot', 'delete', step.id);
}

const writer = (w, file, line) => writers(w, file)[line - 1];
const sure = (who) => ({ who, isCertain: true });

// ---- Edits ----

check('edits of different files keep their agents in any order', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  const all = orders(3, 3);
  assert.equal(all.length, 20);
  for (const [i, order] of all.entries()) {
    const [one, two] = [`one${i}.txt`, `two${i}.txt`];
    w.write(one, TEXT);
    w.write(two, TEXT);
    w.create();
    play(order, steps(w, a, one, 'two', 'by a'), steps(w, b, two, 'seven', 'by b'));
    assert.deepEqual(writer(w, one, 2), sure('a'), `${order}`);
    assert.deepEqual(writer(w, two, 7), sure('b'), `${order}`);
    assert.deepEqual(writer(w, one, 7), sure(i === 0 ? 'older' : 'other'), `${order}`);
  }
});

check('edits of one file are never given to the wrong agent as certain', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  for (const [i, order] of orders(3, 3).entries()) {
    const file = `file${i}.txt`;
    w.write(file, TEXT);
    w.create();
    play(order, steps(w, a, file, 'two', 'by a'), steps(w, b, file, 'seven', 'by b'));
    const found = [writer(w, file, 2), writer(w, file, 7)];
    for (const [k, who] of ['a', 'b'].entries()) {
      assert.ok(found[k].who === who || !found[k].isCertain, `${order}: ${JSON.stringify(found)}`);
    }
    // The step that ends first only has the line of the other one if both were written.
    const writes = [0, 1].map((who) => order.indexOf(who, order.indexOf(who) + 1));
    const ends = [0, 1].map((who) => order.lastIndexOf(who));
    if (Math.max(...writes) > Math.min(...ends)) {
      assert.deepEqual(found.map((one) => one.who), ['a', 'b'], `${order}`);
    }
    if (order[1] === order[2] && order[0] === order[1]) assert.deepEqual(found, [sure('a'), sure('b')], `${order}`);
  }
});

check('three agents at the same moment keep their lines', (w, agent) => {
  const agents = ['a', 'b', 'c'].map(agent);
  const files = ['a.txt', 'b.txt', 'c.txt'];
  const all = orders(3, 3, 3);
  const pick = mulberry(3);
  for (let i = 0; i < 12; i++) {
    files.forEach((file) => w.write(file, TEXT));
    w.create();
    const order = all[Math.floor(pick() * all.length)];
    play(order, ...agents.map((one, k) => steps(w, one, files[k], 'four', `${i} by ${one.session}`)));
    for (const [k, one] of agents.entries()) {
      assert.deepEqual(writer(w, files[k], 4), sure(one.session), `${order}`);
    }
  }
});

check('ranges, new files and deleted steps lead to the same agents', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  w.write('a.txt', TEXT);
  w.create();
  const create = [
    () => (create.end = b.before('Write', { file_path: w.path('new.txt') })),
    () => w.write('new.txt', 'first of b\nsecond of b\n'),
    () => create.end(),
  ];
  play([0, 1, 0, 1, 0, 1], steps(w, a, 'a.txt', 'two\nthree', 'a wrote\na wrote too'), create);
  const look = () => {
    const { parts } = w.ok('why', 'a.txt:2-4');
    assert.deepEqual(
      parts.map((part) => [part.startLine, part.endLine, part.by, part.isCertain]),
      [[2, 3, 'agent', undefined], [4, 4, parts[1].by, parts[1].isCertain]],
    );
    assert.deepEqual(writers(w, 'new.txt'), [sure('b'), sure('b')]);
    assert.deepEqual(writer(w, 'a.txt', 2), sure('a'));
  };
  look();
  forget(w);
  look();
});

// ---- Commands ----

check('what a command wrote is its own, whatever another agent edits meanwhile', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  for (const [i, order] of orders(3, 3).entries()) {
    const [one, two] = [`one${i}.txt`, `two${i}.txt`];
    w.write(one, TEXT);
    w.write(two, TEXT);
    w.create();
    play(order, steps(w, a, one, 'two', 'by a'), command(w, b, [two, 'seven', 'by b']));
    assert.deepEqual(writer(w, one, 2), sure('a'), `${order}`);
    assert.equal(writer(w, two, 7).who, 'b', `${order}`);
  }
});

check('a command and an edit of one file can each be undone', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  const both = TEXT.replace('two', 'by a').replace('seven', 'by b');
  // The command writes, and another agent edits the file before the command has ended.
  for (const first of ['a', 'b']) {
    w.write('x.txt', TEXT);
    w.create();
    play([1, 1, 0, 0, 0, 1], steps(w, a, 'x.txt', 'two', 'by a'), command(w, b, ['x.txt', 'seven', 'by b']));
    assert.equal(w.read('x.txt'), both);
    assert.equal(writer(w, 'x.txt', 2).who, 'a');
    assert.equal(writer(w, 'x.txt', 7).who, 'b');
    const own = (who) => w.ok('agent', 'steps').steps.findLast((step) => step.session === who && !step.undone);
    const [one, other] = first === 'a' ? ['a', 'b'] : ['b', 'a'];
    a.undo(own(one).id);
    assert.equal(w.read('x.txt'), TEXT.replace(...(one === 'a' ? ['seven', 'by b'] : ['two', 'by a'])));
    assert.equal(writer(w, 'x.txt', one === 'a' ? 7 : 2).who, other);
    a.undo(own(other).id);
    assert.equal(w.read('x.txt'), TEXT);
  }
});

check('of two commands at once it is not certain which one wrote a line', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  for (const file of ['a.txt', 'b.txt']) w.write(file, TEXT);
  w.create();
  play([0, 1, 0, 1, 0, 1], command(w, a, ['a.txt', 'two', 'by a']), command(w, b, ['b.txt', 'two', 'by b']));
  const look = () => {
    for (const file of ['a.txt', 'b.txt']) {
      const found = writer(w, file, 2);
      assert.ok(['a', 'b'].includes(found.who));
      assert.equal(found.isCertain, false);
    }
  };
  look();
  // What is noted about a deleted step says so, too.
  forget(w);
  look();
});

check('while a command runs, nobody is ruled out', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  for (const file of ['a.txt', 'b.txt', 'c.txt']) w.write(file, TEXT);
  w.create();
  const [begin, write, end] = command(w, b, ['b.txt', 'two', 'by b']);
  begin();
  write();
  play([0, 0, 0], steps(w, a, 'a.txt', 'two', 'by a'));
  assert.deepEqual(writer(w, 'b.txt', 2), { who: 'other', isCertain: false });
  w.write('b.txt', w.read('b.txt').replace('seven', 'more of b'));
  w.create();
  assert.deepEqual(writer(w, 'b.txt', 7), { who: 'other', isCertain: false });
  end();
  assert.equal(writer(w, 'b.txt', 2).who, 'b');
  assert.equal(writer(w, 'b.txt', 7).who, 'b');
  assert.deepEqual(writer(w, 'a.txt', 2), sure('a'));
  // Nothing runs any more, so now it can only be the user.
  w.write('c.txt', TEXT.replace('two', 'by the user'));
  w.create();
  assert.deepEqual(writer(w, 'c.txt', 2), sure('other'));
});

check('after failed tests, the agent is named whose command wrote the lines', (w, agent) => {
  const [a, b, c] = [agent('a'), agent('b'), agent('c')];
  w.write('src/one.js', TEXT);
  w.write('src/two.js', TEXT);
  ran(c, 'npm test', { prints: 'Tests: 3 passed, 3 total' });
  play([1, 1, 0, 0, 0, 1], steps(w, a, 'src/one.js', 'two', 'by a'), command(w, b, ['src/two.js', 'seven', 'by b']));
  const note = ran(c, 'npm test', { fails: true, prints: 'Tests: 1 failed, 2 passed, 3 total' });
  const parts = note.split(/^\d+\. /m).slice(1);
  const of = (line) => parts.find((part) => part.includes(line));
  assert.match(of('by a'), /Job of a/);
  assert.doesNotMatch(of('by a'), /by b/);
  assert.match(of('by b'), /Job of b/);
}, { agentAlerts: true });

// ---- Copies ----

check('steps that overlapped in a copy keep their agents in the project', (outer, _, t) => {
  fs.rmSync(outer.path('package.json'));
  const at = (dir) => Object.assign(Object.create(Object.getPrototypeOf(outer)), outer, { dir });
  const w = at(outer.path('app'));
  w.write('package.json', '{}\n');
  w.write('a.txt', TEXT);
  w.write('b.txt', TEXT);
  w.followAgents();
  w.config({ saveAgentRequests: true, agentAlerts: false });
  w.create();
  const copy = at(w.ok('copy', 'add', 'both').path);
  const [a, b] = ['a', 'b'].map((name) => {
    const one = new Agent(copy, 'claude', name);
    one.tell('UserPromptSubmit', { prompt: `Job of ${name}` });
    return one;
  });
  play([1, 1, 0, 0, 0, 1], steps(copy, a, 'a.txt', 'two', 'by a'), command(copy, b, ['b.txt', 'seven', 'by b']));
  copy.ok('copy', 'merge');
  assert.deepEqual(writer(w, 'a.txt', 2), sure('a'));
  assert.equal(writer(w, 'b.txt', 7).who, 'b');
});

// ---- Any order of everything ----

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 4);

for (const commands of [0, 1, 3]) {
  for (let seed = 1; seed <= HISTORIES; seed++) {
    check(`any order of 4 agents, ${commands} commands at once, seed ${seed}`, (w, agent) => {
      const random = mulberry(seed * 101 + commands);
      const pick = (below) => Math.floor(random() * below);
      const agents = ['a', 'b', 'c', 'd'].map((name) => ({ name, agent: agent(name) }));
      const files = ['f.txt', 'g.txt', 'h.txt'];
      files.forEach((file) => w.write(file, TEXT));
      w.create();
      let [count, open, all] = [0, 0, 0];
      const put = (who, file) => {
        const lines = w.read(file).split('\n');
        lines.splice(pick(lines.length), 0, `${who} ${++count} wrote`);
        w.write(file, lines.join('\n'));
      };
      const isAtWork = (one) => one.end && !one.file;
      const act = (one) => {
        if (one.end) {
          if (!one.hasWritten || (!one.file && pick(3) === 0)) {
            if (one.file) w.write(one.file, `${w.read(one.file)}\n`.replace(`${one.edit[0]}\n`, `${one.edit[1]}\n`).slice(0, -1));
            else put(one.name, files[pick(files.length)]);
            one.hasWritten = true;
          } else {
            one.end();
            one.end = undefined;
          }
          return;
        }
        one.hasWritten = false;
        if (pick(2) && agents.filter(isAtWork).length < commands) {
          one.file = undefined;
          one.end = one.agent.before('Bash', { command: 'make' });
        } else {
          // Edits of one file at the same moment have a test of their own.
          const taken = agents.filter((other) => other.end).map((other) => other.file);
          const free = files.filter((file) => !taken.includes(file));
          if (free.length === 0) return;
          one.file = free[pick(free.length)];
          const lines = w.read(one.file).split('\n').filter(Boolean);
          const old = lines[pick(lines.length)];
          one.edit = [old, `${old}\n${one.name} ${++count} wrote`];
          const [old_string, new_string] = one.edit;
          one.end = one.agent.before('Edit', { file_path: w.path(one.file), old_string, new_string });
        }
      };
      for (let i = 0; i < 70; i++) {
        // What the user writes while a command runs counts as part of the command.
        if (pick(8) === 0 && !agents.some(isAtWork)) {
          // While an edit of the file goes on, too.
          const free = files.filter((file) => !agents.some((one) => one.end && one.file === file));
          if (free.length) put('user', free[pick(free.length)]);
          if (pick(2)) w.create();
        } else {
          act(agents[pick(agents.length)]);
        }
        // Also in the middle of it, an answer must not be wrong.
        if (i % 10 === 9) verify(false);
      }
      for (const one of agents) while (one.end) act(one);
      w.create();
      verify(true);
      if (commands === 0) assert.equal(open, 0);
      // What a command did to a file that somebody edits at the same time can stay open.
      if (commands === 1) assert.ok(open < all / 4, `${open} of ${all}`);

      function verify(isOver) {
        for (const file of files) {
          const lines = w.read(file).split('\n');
          writers(w, file).forEach((found, i) => {
            const [who, , wrote] = lines[i].split(' ');
            if (!wrote) return;
            const by = who === 'user' ? 'other' : who;
            const text = `${file}, ${lines[i]}: ${JSON.stringify(found)} in ${w.dir}`;
            if (!isOver && found.who === 'unsaved') return;
            assert.ok(found.who === by || !found.isCertain, text);
            if (isOver && !found.isCertain) open++;
            all++;
          });
        }
      }
    });
  }
}
