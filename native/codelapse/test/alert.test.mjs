// What agents hear about each other's work while they are at it: notes after a step, and
// edits that are held once because they would not fit.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

const USERS = `const users = [
  { id: 1, name: 'Ann' },
];

function getUser(id) {
  return users.find((user) => user.id === id);
}

function count() {
  return users.length;
}

module.exports = { getUser, count };
`;

/** A project in a folder of its own, so that its copies are cleaned up with it. */
function project(t) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path('app'));
  w.write('package.json', '{}\n');
  w.write('src/users.js', USERS);
  w.write('src/other.js', 'exports.other = 1;\n');
  w.followAgents();
  return w;
}

const check = (name, body) => test(name, (t) => body(project(t), t));

/** Plays the part of an agent's program, which does as the hooks say. */
class Agent {
  constructor(w, name = 'claude', session = `s-${w.dir}`) {
    Object.assign(this, { w, name, session, count: 0 });
  }

  tell(event, fields = {}) {
    const [file, ...first] = this.w.engine.command;
    const result = spawnSync(file, [...first, 'agent', 'hook', this.name], {
      ...this.w.options({}),
      input: JSON.stringify({
        session_id: this.session,
        cwd: this.w.dir,
        hook_event_name: event,
        prompt_id: 'p',
        ...fields,
      }),
    });
    assert.equal(result.status, 0);
    assert.equal(result.stderr, '');
    if (!result.stdout) return {};
    const answer = JSON.parse(result.stdout);
    assert.equal(answer.systemMessage, undefined, answer.systemMessage);
    assert.equal(answer.hookSpecificOutput.hookEventName, event);
    return answer.hookSpecificOutput;
  }

  asked(prompt) {
    assert.deepEqual(this.tell('UserPromptSubmit', { prompt }), {});
    return this;
  }

  /** One use of a tool. Returns what the agent hears, and whether the tool did not run. */
  use(tool, input, body = () => {}) {
    const fields = {
      tool_name: tool,
      tool_input: input,
      tool_use_id: `${this.session}-${++this.count}`,
    };
    const { permissionDecision, permissionDecisionReason } = this.tell('PreToolUse', fields);
    if (permissionDecision === 'deny') {
      return { held: permissionDecisionReason };
    }
    assert.equal(permissionDecision, undefined);
    body();
    return { note: this.tell('PostToolUse', fields).additionalContext };
  }

  read(file) {
    return this.use('Read', { file_path: this.w.path(file) });
  }

  edit(file, old, text) {
    const input = { file_path: this.w.path(file), old_string: old, new_string: text };
    return this.use('Edit', input, () =>
      this.w.write(file, this.w.read(file).replace(old, () => text)),
    );
  }

  create(file, content) {
    const input = { file_path: this.w.path(file), content };
    return this.use('Write', input, () => this.w.write(file, content));
  }

  run(command, body) {
    return this.use('Bash', { command }, body);
  }

  take(...name) {
    let out;
    const { note } = this.run('codelapse copy take', () => {
      out = this.w.ok('copy', 'take', ...name);
    });
    assert.equal(note, undefined);
    return out;
  }
}

/** Two copies with an agent in each. */
function two(w, name) {
  return ['one', 'two'].map(
    (copy) => new Agent(at(w, w.ok('copy', 'add', copy).path), name),
  );
}

const nothing = { note: undefined };

check('whoever reads a file hears that another agent changed it, once', (w) => {
  const [one, two_] = two(w);
  two_.asked('Make  names\nupper case');
  assert.deepEqual(one.read('src/users.js').note.match(/It was asked: "(.*)"/)[1], 'Make names upper case');
  two_.edit('src/users.js', "'Ann'", "'ANN'");
  assert.deepEqual(one.read('src/other.js'), nothing);
  const { note } = one.read('src/users.js');
  assert.match(note, /The agent in copy two changed src\/users\.js while working on: "Make names upper case"/);
  assert.match(note, /-  \{ id: 1, name: 'Ann' \},\n\+  \{ id: 1, name: 'ANN' \},/);
  assert.match(note, /Run "codelapse copy take two" now/);
  assert.deepEqual(one.read('src/users.js'), nothing);
  // A helper has not heard it, and neither has another session.
  const other = new Agent(one.w, 'claude', 'new');
  assert.match(other.read('src/users.js').note, /ANN/);

  // The next change is news again, and what was taken is not.
  two_.edit('src/users.js', 'users.length', 'users.length + 0');
  assert.match(one.read('src/users.js').note, /users\.length \+ 0/);
  one.take();
  assert.deepEqual(one.read('src/users.js'), nothing);
  assert.deepEqual(two_.read('src/users.js'), nothing);
});

check('an edit of the same lines is held once and not made', (w) => {
  const [one, two_] = two(w);
  two_.asked('Names in capitals').edit('src/users.js', "'Ann'", "'ANN'");
  const before = one.w.files();
  const steps = one.w.ok('agent', 'steps').steps.length;
  const { held } = one.edit('src/users.js', "'Ann'", "'Anna'");
  assert.match(held, /src\/users\.js is as it was: your edit was not made yet/);
  assert.match(held, /Names in capitals/);
  assert.match(held, /make it again and it goes through/);
  assert.deepEqual(one.w.files(), before);
  assert.equal(one.w.ok('agent', 'steps').steps.length, steps);
  assert.deepEqual(one.w.ok('copy', 'list').copies[0].underWay, undefined);

  // It may insist, and is not told the same again.
  assert.deepEqual(one.edit('src/users.js', "'Ann'", "'Anna'"), nothing);
  assert.equal(one.w.ok('agent', 'steps').steps.length, steps + 1);
  assert.deepEqual(one.edit('src/users.js', 'users.length', 'users.length * 1'), nothing);
  // Now the other one is about to change what this one changed.
  assert.match(two_.edit('src/users.js', "'ANN'", "'ANNE'").note, /'Anna'[^]*This clashes/);
});

check('taking the work of the other makes the edit fit', (w) => {
  const [one, two_] = two(w);
  two_.edit('src/users.js', "'Ann'", "'ANN'");
  assert.ok(one.edit('src/users.js', "name: 'Ann'", "name: 'Ann', age: 3").held);
  one.take('two');
  assert.deepEqual(one.edit('src/users.js', "name: 'ANN'", "name: 'ANN', age: 3"), nothing);
  for (const name of ['two', 'one']) {
    assert.equal(w.ok('copy', 'merge', name).conflicts, undefined);
  }
  assert.match(w.read('src/users.js'), /name: 'ANN', age: 3/);
});

check('new code that uses a name that is gone is held', (w) => {
  const [one, two_] = two(w);
  one.asked('Rename getUser').edit('src/users.js', 'getUser(id) {', 'findAccount(id) {');
  const code = "const { getUser } = require('./users');\ngetUser(1);\n";
  const { held } = two_.create('src/checkout.js', code);
  assert.match(held, /src\/checkout\.js is as it was: .* it uses getUser, which was changed/);
  assert.match(held, /\+function findAccount\(id\) \{/);
  assert.ok(!two_.w.exists('src/checkout.js'));
  assert.deepEqual(two_.create('src/checkout.js', code), nothing);
  assert.deepEqual(two_.create('src/again.js', code), nothing);
});

check('whoever renames something hears that new code elsewhere uses it', (w) => {
  const [one, two_] = two(w);
  two_.create('src/checkout.js', "const { getUser } = require('./users');\ngetUser(1);\n");
  const { note } = one.edit('src/users.js', 'getUser(id) {', 'findAccount(id) {');
  assert.match(note, /You just changed getUser in src\/users\.js, and the agent in copy two uses it in src\/checkout\.js|copy two uses it in src\/checkout\.js/);
  assert.deepEqual(one.edit('src/users.js', 'findAccount(id) {', 'findOne(id) {'), nothing);
});

check('new code that uses something with another inside is made and noted', (w) => {
  const [one, two_] = two(w);
  one.edit('src/users.js', 'user.id === id', 'user.id === Number(id)');
  const code = "const { getUser } = require('./users');\ngetUser(1);\n";
  const { note } = two_.create('src/checkout.js', code);
  assert.match(note, /What you just wrote in src\/checkout\.js uses getUser, which other work changes/);
  assert.match(note, /Number\(id\)/);
  assert.ok(two_.w.exists('src/checkout.js'));
});

check('work that fits together is not disturbed', (w) => {
  const [one, two_] = two(w);
  one.edit('src/users.js', 'return users.length', 'return users.length + 0');
  assert.deepEqual(
    two_.create('test/users.js', "const { getUser } = require('../src/users');\ngetUser(1);\n"),
    nothing,
  );
  assert.deepEqual(two_.edit('src/other.js', '1', '2'), nothing);
  // In the same file but not in the same lines it only hears about it.
  assert.match(two_.edit('src/users.js', "'Ann'", "'Bo'").note, /users\.length \+ 0/);
});

check('a word in a text is no use of a name', (w) => {
  const [a, b] = two(w);
  a.edit('src/users.js', 'getUser(id) {\n  return', 'findUser(id) {\n  return');
  assert.deepEqual(b.create('NOTES.md', 'getUser is slow.\n'), nothing);
});

check('files that one deleted or renamed are told of', (w) => {
  const [one, two_] = two(w);
  one.run('git mv', () => {
    one.w.remove('src/users.js');
    one.w.write('src/people.js', USERS.replace("'Ann'", "'ANN'"));
    one.w.remove('src/other.js');
  });
  assert.match(two_.read('src/other.js').note, /deleted src\/other\.js/);
  const { held } = two_.edit('src/users.js', "'Ann'", "'Bo'");
  assert.match(held, /renamed src\/users\.js to src\/people\.js/);
  assert.match(two_.run('rm x', () => two_.w.write('src/people.js', 'x\n')).note, /This clashes/);
});

check('the project and its copies hear about each other', (w) => {
  const [one] = two(w);
  const main = new Agent(w);
  main.asked('Work here').edit('src/users.js', "'Ann'", "'ANN'");
  const { held } = one.edit('src/users.js', "'Ann'", "'Bo'");
  assert.match(held, /The agent in the project itself changed/);
  assert.match(held, /Run "codelapse copy update" now/);
  one.w.ok('copy', 'update');
  assert.deepEqual(one.read('src/users.js'), nothing);

  one.edit('src/users.js', 'users.length', 'users.length + 1');
  const { note } = main.read('src/users.js');
  assert.match(note, /That work will be merged into this folder/);
  assert.doesNotMatch(note, /codelapse copy/);
  w.ok('copy', 'merge', 'one');
  assert.deepEqual(new Agent(w, 'claude', 'new').read('src/users.js'), nothing);
});

check('an agent hears of files that a command shows or changes', (w) => {
  const [one, two_] = two(w, 'codex');
  one.run('sed -i', () => one.w.write('src/users.js', USERS.replace("'Ann'", "'ANN'")));
  assert.deepEqual(two_.run('npm test'), nothing);
  assert.match(two_.run('sed -n 1,20p src/users.js').note, /'ANN'/);
  one.run('sed -i', () => one.w.write('src/other.js', 'exports.other = 2;\n'));
  const { note } = two_.run('make', () => two_.w.write('src/other.js', 'exports.other = 3;\n'));
  assert.match(note, /This clashes with what you have in that file now/);
});

check('every program is told in its own way', (w) => {
  const [one] = two(w);
  one.edit('src/users.js', "'Ann'", "'ANN'");
  const dir = w.path('../app-copies/two');
  const patch = "*** Begin Patch\n*** Update File: src/users.js\n@@\n-  { id: 1, name: 'Ann' },\n+  { id: 1, name: 'Bo' },\n*** End Patch";
  const codex = new Agent(at(w, dir), 'codex', 'c1');
  assert.match(codex.use('apply_patch', { command: patch }).held, /'ANN'/);

  const fields = {
    session_id: 'c2',
    cwd: dir,
    hook_event_name: 'PreToolUse',
    tool_name: 'edit',
    tool_input: { path: `${dir}/src/users.js`, old_str: "'Ann'", new_str: "'Bo'" },
  };
  const tell = (name, more = {}) => {
    const [file, ...first] = w.engine.command;
    const { stdout } = spawnSync(file, [...first, 'agent', 'hook', name], {
      ...w.options({}),
      input: JSON.stringify({ ...fields, ...more }),
    });
    return stdout && JSON.parse(stdout);
  };
  const said = tell('copilot');
  assert.equal(said.permissionDecision, 'deny');
  assert.equal(said.hookSpecificOutput.permissionDecision, 'deny');
  assert.equal(said.permissionDecisionReason, said.hookSpecificOutput.permissionDecisionReason);
  // Nobody has seen Cursor pass a reason on to its agent.
  assert.equal(tell('cursor', { session_id: 'c3' }), '');
});

check('it can be turned off, and then no request is kept', (w) => {
  w.config({ agentAlerts: false });
  const [one, two_] = two(w);
  two_.asked('a secret plan').edit('src/users.js', "'Ann'", "'ANN'");
  assert.deepEqual(one.read('src/users.js'), nothing);
  assert.deepEqual(one.edit('src/users.js', "'Ann'", "'Bo'"), nothing);
  for (const { w: side } of [one, two_]) {
    assert.doesNotMatch(side.read('.snapshots/store/agents'), /secret/);
  }
});

check('a folder that only says it is a copy is not listened to', (w) => {
  const [one, two_] = two(w);
  two_.edit('src/users.js', "'Ann'", "'ANN'");
  const of = JSON.parse(two_.w.read('.snapshots/store/copy-of'));
  two_.w.write('.snapshots/store/copy-of', JSON.stringify({ ...of, project: '/elsewhere' }));
  assert.deepEqual(one.read('src/users.js'), nothing);
  two_.w.write('.snapshots/store/copy-of', JSON.stringify({ ...of, id: 'f'.repeat(32) }));
  assert.deepEqual(one.read('src/users.js'), nothing);
  two_.w.write('.snapshots/store/copy-of', JSON.stringify(of));
  assert.match(one.read('src/users.js').note, /ANN/);
  // Nor does the project have to know whoever names it.
  const list = JSON.parse(w.read('.snapshots/store/copies'));
  list.copies = list.copies.filter(({ name }) => name !== 'one');
  w.write('.snapshots/store/copies', JSON.stringify(list));
  assert.deepEqual(new Agent(one.w, 'claude', 'new').read('src/users.js'), nothing);
});

check('others that are busy or broken stop nobody', (w) => {
  const [one, two_] = two(w);
  two_.edit('src/users.js', "'Ann'", "'ANN'");
  two_.w.write('.snapshots/store/format', '99');
  assert.deepEqual(one.read('src/users.js'), nothing);
  one.w.write('.snapshots/store/told', '\0\0garbage');
  two_.w.write('.snapshots/store/format', '1');
  assert.match(one.read('src/users.js').note, /ANN/);
  fs.rmSync(two_.w.dir, { recursive: true });
  assert.deepEqual(one.edit('src/users.js', "'Ann'", "'Bo'"), nothing);
  w.write('.snapshots/store/copies', '{ "copies": 3');
  assert.deepEqual(one.edit('src/users.js', "'Bo'", "'Cy'"), nothing);
});

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}

check('agents that listen never end up with a clash', (w) => {
  const SLOTS = 6;
  const start = Array.from({ length: SLOTS }, (_, i) => `slot ${i}: 0\n-\n-\n`).join('');
  const stats = { edits: 0, holds: 0, needless: 0 };
  for (let seed = 1; seed <= Number(process.env.HISTORIES ?? 4); seed++) {
    const pick = randomizer(Number(process.env.SEED ?? 1) * 1000 + seed);
    for (const file of ['a.txt', 'b.txt']) w.write(file, start);
    const names = ['x', 'y', 'z'].map((name) => `${name}${seed}`);
    const agents = names.map((name) => new Agent(at(w, w.ok('copy', 'add', name).path)));
    let count = 0;
    const written = new Map();
    for (let i = 0; i < 24; i++) {
      const agent = agents[pick(3)];
      const file = ['a.txt', 'b.txt'][pick(2)];
      const slot = pick(SLOTS);
      const lineOf = (side) => side.w.read(file).split('\n')[slot * 3];
      const old = lineOf(agent);
      const token = `slot ${slot}: ${++count}`;
      stats.edits++;
      const { held } = agent.edit(file, old, token);
      if (held) {
        stats.holds++;
        assert.equal(lineOf(agent), old);
        const follow = (text) => {
          for (const [, command] of text.matchAll(/Run "codelapse (.*?)" now/g)) {
            const out = agent.w.ok(...command.split(' '));
            assert.equal(out.conflicts, undefined, `${seed} ${i}: ${command}`);
          }
        };
        // It takes the work of whoever it is told of, until its edit fits.
        follow(held);
        if (lineOf(agent) === old) stats.needless++;
        let again = agent.edit(file, lineOf(agent), token);
        for (let j = 0; again.held && j < 3; j++) {
          follow(again.held);
          again = agent.edit(file, lineOf(agent), token);
        }
        assert.equal(again.held, undefined);
      }
      written.set(`${file} ${slot}`, token);
      if (pick(6) === 0) {
        const name = names[agents.indexOf(agent)];
        const { out } = w.run(['copy', 'merge', name]);
        assert.ok(out.success, JSON.stringify(out.conflicts));
      }
    }
    for (const name of names) {
      const { out } = w.run(['copy', 'merge', name]);
      assert.ok(out.success, `${seed}: ${JSON.stringify(out)}`);
    }
    for (const [key, token] of written) {
      const [file, slot] = key.split(' ');
      assert.equal(w.read(file).split('\n')[slot * 3], token, `${seed}: ${key}`);
    }
    for (const name of names) w.ok('copy', 'remove', name);
  }
  if (process.env.STATS) console.log(stats);
  assert.ok(stats.holds > 0);
  assert.equal(stats.needless, 0);
});
