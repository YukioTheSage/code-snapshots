// Who and what the note after failed tests names. It must leave nobody out, and accuse
// nobody of what another one did.

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { windows, workspace } from './engine.mjs';
import { ask, lastPass, mulberry, partsOf, ran, stop } from './tests-of-agents.mjs';

const five = 'one\ntwo\nthree\nfour\nfive\n';

const check = (name, body, settings = { saveAgentRequests: true }) =>
  test(name, async (t) => {
    const w = workspace(t);
    w.followAgents();
    w.config(settings);
    w.write('src/cart.js', five);
    w.write('src/gift.js', '1\n2\n3\n');
    await body(w, (session) => new Agent(w, 'claude', session));
  });

let turns = 0;

/** One session does one edit for one request, and answers. */
function edit(agent, prompt, file, content) {
  ask(agent, `${agent.session} turn ${++turns}`, prompt);
  agent.edit(file, content);
  stop(agent);
}

const passes = (agent, command = 'npm test', more = {}) =>
  assert.equal(ran(agent, command, { prints: 'Tests: 3 passed, 3 total', ...more }), '');
const fails = (agent, command = 'npm test', more = {}) =>
  ran(agent, command, { fails: true, prints: 'Tests: 1 failed, 2 passed, 3 total', ...more });

// ---- What counts as a pass ----

for (const [name, command, more] of [
  ['that Claude Code put in the background', 'npm test', { response: { backgroundTaskId: 'b1', timedOutAfterMs: 2000 } }],
  ['that was interrupted', 'npm test', { response: { interrupted: true } }],
  ['that only names a test', 'git commit -m "fix npm test"', {}],
  ['that builds the tests', 'cargo test --no-run', {}],
  ['with a failed package behind a pipe', 'go test ./... | tail', { prints: 'ok  \ta\t0.1s\nFAIL\tb\t0.1s' }],
  ['with an error behind a pipe', 'pytest | tail -1', { prints: '3 passed, 1 error in 0.1s' }],
  ['of which Claude Code knows that it failed', 'npm test | tail -1', { response: { hiddenRunFailure: 'tests' } }],
]) {
  check(`a command ${name} is not a pass`, (w, agent) => {
    ran(agent('a'), command, { prints: 'Tests: 1 passed, 1 total', ...more });
    const file = '.snapshots/store/last-check';
    assert.equal(w.exists(file) ? lastPass(w) : undefined, undefined);
  });
}

for (const command of ['cd src && npm test', 'npm test 2>&1', 'npm test 2>&1 | tail -5', 'CI=1 npm test']) {
  check(`"${command}" is followed`, (w, agent) => {
    passes(agent('a'), command);
    edit(agent('b'), 'Break it', 'src/cart.js', five.replace('two', 'TWO'));
    assert.match(fails(agent('a'), command, { fails: !command.includes('tail') }), /Break it/);
  });
}

check('a run that was stopped is no failure', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  const stopped = { fails: true, prints: '' };
  assert.equal(ran(agent('a'), 'npm test', { ...stopped, said: { is_interrupt: true } }), '');
  assert.equal(ran(agent('a'), 'npm test', { ...stopped, code: 143 }), '');
  assert.equal(ran(agent('a'), 'npm test', { ...stopped, said: { error: 'Command timed out after 2m 0s' } }), '');
});

check('a pass of some tests says nothing about the others', (w, agent) => {
  const a = agent('a');
  passes(a);
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  passes(a, 'npm test gift');
  passes(a, 'cargo test', { prints: 'test result: ok. 3 passed; 0 failed' });
  assert.match(fails(a), /Break it/);
  // If all passed, so did these.
  assert.match(fails(agent('c'), 'npm test cart'), /passed at[^]*Break it/);
  // Nothing is known of other tests, so the note does not say that they passed.
  assert.doesNotMatch(fails(a, 'pytest'), /passed at/);
});

check('tests that write a file can pass, and are not blamed on an agent', (w, agent) => {
  const a = agent('a');
  const during = (text) => () => w.write('report.xml', text);
  passes(a, 'npm test', { during: during('1') });
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  const note = fails(a, 'npm test', { during: during('2') });
  assert.match(note, /The tests write these themselves: report\.xml/);
  const parts = partsOf(note);
  assert.equal(parts.length, 1, note);
  assert.match(parts[0], /Break it[^]*src\/cart\.js/);
});

check('what always failed is not news, and what is new is found from its last pass', (w, agent) => {
  const a = agent('a');
  const failing = (...names) => ({
    prints: `${names.map((name) => `FAILED t.py::${name} - x\n`).join('')}${names.length} failed, 5 passed`,
  });
  fails(a, 'pytest', failing('old'));
  assert.equal(fails(a, 'pytest', failing('old')), '');
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  assert.match(fails(a, 'pytest', failing('old', 'cart')), /Break it/);
  edit(agent('c'), 'Go on', 'src/gift.js', 'y\n');
  // It failed in the last run, too, but the reason is from before that one.
  const note = fails(a, 'pytest', failing('old', 'cart'));
  assert.match(note, /Break it/);
  assert.match(note, /Go on/);
  // Only the end of the output, and no more failures than before.
  assert.equal(fails(a, 'pytest', { prints: 'FAILED t.py::old - x\n1 failed, 5 passed' }), '');
});

// ---- Who did it ----

check('nobody is accused of a line from before the pass', (w, agent) => {
  edit(agent('old'), 'The old request', 'src/cart.js', five.replace('five', 'FIVE'));
  passes(agent('a'));
  edit(agent('new'), 'The new request', 'src/cart.js', 'ONE\ntwo\nthree\nfour\nFIVE\n');
  const note = fails(agent('a'));
  assert.match(note, /The new request/);
  assert.doesNotMatch(note, /The old request|FIVE/);
});

check('each one is shown only its own lines of a file', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Request B', 'src/cart.js', five.replace('one', 'ONE'));
  edit(agent('c'), 'Request C', 'src/cart.js', 'ONE\ntwo\nthree\nfive\n');
  w.write('src/cart.js', 'ONE\ntwo\nTHREE\nfive\n');
  const parts = partsOf(fails(agent('a')));
  const of = (text) => parts.find((part) => part.includes(text));
  const lines = (part) => part.match(/^ {3}[-+].*$/gm).map((line) => line.trim());
  assert.equal(parts.length, 3);
  assert.deepEqual(lines(of('Request B')), ['-one', '+ONE']);
  // A line that is gone has somebody who deleted it.
  assert.deepEqual(lines(of('Request C')), ['-four']);
  assert.deepEqual(lines(of('Not by an agent')), ['-three', '+THREE']);
});

check('what was put right again is nobody\'s fault', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Request B', 'src/cart.js', 'x\n');
  edit(agent('c'), 'Request C', 'src/cart.js', five);
  edit(agent('d'), 'Request D', 'src/gift.js', 'x\n');
  const note = fails(agent('a'));
  assert.match(note, /Request D/);
  assert.doesNotMatch(note, /Request [BC]|cart/);
});

check('a new name for a file does not hide who changed it before', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Request B', 'src/cart.js', five.replace('two', 'TWO'));
  const c = agent('c');
  ask(c, 'c', 'Rename it');
  c.run(() => fs.renameSync(w.path('src/cart.js'), w.path('src/basket.js')), { command: 'git mv' });
  stop(c);
  const parts = partsOf(fails(agent('a')));
  const part = parts.find((part) => part.includes('Request B'));
  assert.match(part, /src\/basket\.js \(was src\/cart\.js\)[^]*-two\n {3}\+TWO/);
});

check('only the user changed something', (w, agent) => {
  passes(agent('a'));
  w.write('src/cart.js', 'x\n');
  const note = fails(agent('a'));
  assert.match(note, /1 file changed in this project\./);
  assert.match(note, /Not by an agent, so by the user or another program/);
  assert.match(note, /Do not take these changes back without a yes from the user/);
  assert.doesNotMatch(note, /session|agent undo|asked/);
});

check('an edit by others while the tests run is not lost', (w, agent) => {
  passes(agent('a'), 'npm test', {
    during: () => edit(agent('b'), 'In between', 'src/cart.js', 'x\n'),
  });
  assert.match(fails(agent('a')), /In between[^]*src\/cart\.js/);
  // The tests saw one version and passed. Now it is as before, and they fail.
  passes(agent('a'));
  passes(agent('a'), 'npm test', { during: () => w.write('src/gift.js', 'y\n') });
  w.write('src/gift.js', '1\n2\n3\n');
  assert.match(fails(agent('a')), /changed while the tests ran then, and were changed back since: src\/gift\.js/);
});

check('an agent hears who is still at work, and never that about itself', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  passes(a);
  ask(a, 'a', 'My own task');
  a.edit('src/gift.js', 'x\n');
  ask(b, 'b', 'The other task');
  b.edit('src/cart.js', 'x\n');
  const [other, own] = partsOf(fails(a));
  assert.match(other, /Another Claude Code session, still at work[^]*The other task[^]*Leave its edits alone/);
  assert.match(own, /^You\.\n[^]*My own task/);
  assert.doesNotMatch(own, /at work|alone/);

  stop(b);
  assert.match(fails(a), /session, finished/);
  // A message of Claude Code itself wakes it, and it goes on.
  b.turn = 'notice';
  b.tell('UserPromptSubmit', { prompt: '<task-notification>\n<status>completed</status>\n</task-notification>' });
  assert.match(fails(a), /session, still at work/);
});

check('an agent at work for long without a new message is still at work', (w, agent) => {
  const b = agent('b');
  passes(agent('a'));
  ask(b, 'b', 'A long task');
  b.edit('src/cart.js', 'x\n');
  const file = w.path('.snapshots/store/agents');
  const turns = (change) => {
    const all = JSON.parse(fs.readFileSync(file, 'utf8'));
    all.turns.filter((turn) => turn.session === 'b').forEach(change);
    fs.writeFileSync(file, JSON.stringify(all));
  };
  turns((turn) => (turn.at -= 3600_000));
  assert.match(fails(agent('a')), /still at work/);
});

check('a repeated note is short, until something changes', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  assert.match(fails(agent('a')), /Break it/);
  assert.match(fails(agent('a')), /still fail, and nothing changed since the last note/);
  assert.match(fails(agent('c')), /Break it/);
  edit(agent('b'), 'And more', 'src/gift.js', 'x\n');
  assert.match(fails(agent('a')), /And more/);
});

// ---- Requests ----

check('after a background notice the edits still belong to the request', (w, agent) => {
  const a = agent('a');
  passes(agent('b'));
  ask(a, 'turn 1', 'The real request');
  stop(a);
  ask(a, 'turn 2', '<task-notification>\n<status>completed</status>\n</task-notification>');
  a.edit('src/cart.js', 'x\n');
  a.tell('Stop', { last_assistant_message: 'The last answer' });
  const { requests } = w.ok('why', 'src/cart.js:1');
  assert.deepEqual(requests.map((one) => [one.request, one.answer]), [
    ['The real request', 'The last answer'],
  ]);
  assert.match(fails(agent('b')), /The real request/);
});

check('an older request is not shown for a newer one', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'First', 'src/cart.js', 'x\n');
  ask(agent('b'), 'another', 'Second');
  const note = fails(agent('a'));
  // Without saveAgentRequests, only the last one is known, and it is not for this edit.
  assert.doesNotMatch(note, /Second/);
  assert.match(note, /src\/cart\.js/);
}, {});

check('no password gets into the note or the store', (w, agent) => {
  const secret = 'hunter2secret';
  passes(agent('a'), `DB_PASSWORD=${secret} npm test`);
  edit(agent('b'), `Use the password: ${secret} please`, 'src/cart.js', `const password = "${secret}";\n`);
  const note = fails(agent('a'), `DB_PASSWORD=${secret} npm test`);
  assert.match(note, /\[hidden\]/);
  assert.ok(!note.includes(secret), note);
  for (const name of ['last-check', 'agents', 'told']) {
    assert.ok(!fs.readFileSync(w.path(`.snapshots/store/${name}`), 'utf8').includes(secret), name);
  }
});

check('with many changes, every suspect is named or counted, and the advice stays', (w, agent) => {
  passes(agent('a'));
  for (let k = 0; k < 12; k++) {
    edit(agent(`s${k}`), `Request ${k} ${'word '.repeat(100)}`, `src/n${k}.js`, 'line\n'.repeat(200));
  }
  for (let i = 0; i < 300; i++) w.write(`lib/a/long/name/for/a/folder/f${i}.js`, 'x\n'.repeat(99));
  const note = fails(agent('a'), 'npm test', { prints: `at f (${w.dir}/src/n3.js:1:2)\n1 failed` });
  assert.ok(Buffer.byteLength(note) <= 6000, `${note.length}`);
  for (let k = 0; k < 12; k++) assert.ok(note.includes(`src/n${k}.js`), `n${k}`);
  // The file that the output names comes first, although others are newer.
  assert.match(partsOf(note)[0], /Request 3 [^]*n3\.js/);
  const named = note.match(/lib\/.*\.js/g).length;
  assert.equal(named + Number(note.match(/and (\d+) more files/)[1]), 300);
  assert.match(note, /that is for the user to decide/);
  const [, from, to] = note.match(/snapshot compare (\S+) (\S+)"/);
  assert.ok(w.ok('snapshot', 'compare', from, to));
});

// ---- Limits, copies, and several at once ----

check('the limit keeps the state that passed, also while agents work', (w, agent) => {
  passes(agent('a'));
  const { snapshot } = lastPass(w);
  for (let i = 0; i < 12; i++) edit(agent('b'), `Request ${i}`, 'src/gift.js', `${i}\n`);
  const ids = () => w.ok('snapshot', 'list').snapshots.map((one) => one.id);
  assert.ok(ids().includes(snapshot));
  edit(agent('c'), 'Break it', 'src/cart.js', 'x\n');
  const note = fails(agent('a'));
  // The steps that are gone have left a note with their request, and nobody is guessed.
  assert.match(note, /Break it/);
  assert.match(note, /Request 11/);
  // Once there is a newer pass, the old one goes.
  passes(agent('a'));
  for (let i = 0; i < 6; i++) edit(agent('b'), `More ${i}`, 'src/gift.js', `m${i}\n`);
  assert.ok(!ids().includes(snapshot));
  assert.ok(ids().length <= 8, `${ids().length}`);
}, { saveAgentRequests: true, maxSnapshots: 5 });

check('if steps were deleted and nothing tells who it was, the note says so', (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  for (let i = 0; i < 12; i++) edit(agent('c'), `Request ${i}`, 'src/gift.js', `${i}\n`);
  const note = fails(agent('a'));
  const part = partsOf(note).find((part) => part.includes('cart.js'));
  assert.match(part, /Not known by whom/);
}, { maxSnapshots: 5 });

for (const saveAgentRequests of [true, false]) {
  check(`after merges, each copy has its own changes (saveAgentRequests ${saveAgentRequests})`, (w, agent) => {
    passes(agent('a'));
    const copies = ['left', 'right'].map((name) => {
      const { path: dir } = w.ok('copy', 'add', name);
      const at = Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });
      at.followAgents();
      at.config({ saveAgentRequests });
      return [at, new Agent(at, 'claude', `in ${name}`)];
    });
    const [[left, inLeft], [right, inRight]] = copies;
    edit(inLeft, 'Left request', 'src/cart.js', five.replace('one', 'ONE'));
    // This one is not merged, so it did nothing here. It hears of the other copy.
    ask(inRight, 'right', 'Right request');
    const fields = { tool_name: 'Write', tool_input: { file_path: right.path('src/cart.js') } };
    inRight.tell('PreToolUse', { ...fields, tool_use_id: 'r' });
    right.write('src/cart.js', five.replace('five', 'FIVE'));
    assert.match(inRight.tell('PostToolUse', { ...fields, tool_use_id: 'r' }), /Left request/);
    stop(inRight);
    left.ok('copy', 'merge');
    edit(inLeft, 'Later request', 'src/gift.js', 'later\n');
    const note = fails(agent('a'));
    if (saveAgentRequests) {
      assert.match(note, /Left request[^]*src\/cart\.js[^]*-one\n {3}\+ONE/);
    } else {
      // Only the last request of a copy is known, and that came after the merge.
      assert.match(note, /Merged copy left|merg/i);
    }
    assert.doesNotMatch(note, /Right request|Later request|FIVE/);
    assert.doesNotMatch(note, /still at work/);
  }, { saveAgentRequests });
}

check('several background runs at once each get their own result', (w, agent) => {
  const a = agent('a');
  const notice = (id, status, end) => `<task-notification>
<task-id>${id}</task-id>
<output-file>/nowhere/${id}</output-file>
<status>${status}</status>
<summary>Background command "Fetch latest data" ${end}</summary>
</task-notification>`;
  const start = (command, id) =>
    ran(a, command, {
      input: { run_in_background: true },
      response: { backgroundTaskId: id, backgroundOutputPath: `${w.dir}/${id}.out` },
    });
  start('npm test cart', 'b1');
  start('npm test gift', 'b2');
  start('npm run deploy', 'b3');
  const tell = (text) => {
    const heard = a.tell('UserPromptSubmit', { prompt: text });
    return heard && JSON.parse(heard).hookSpecificOutput.additionalContext;
  };
  assert.equal(tell(notice('b3', 'completed', 'completed (exit code 0)')), '');
  assert.equal(lastPass(w), undefined);
  assert.equal(tell(`${notice('b1', 'completed', 'completed (exit code 0)')}\n${notice('b2', 'killed', 'was stopped')}`), '');
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  assert.doesNotMatch(fails(a, 'npm test gift'), /passed at/);
  assert.match(fails(agent('c'), 'npm test cart'), /passed at[^]*Break it/);
  // A very long output counts by its end.
  start('npm test cart', 'b4');
  edit(agent('b'), 'Break more', 'src/gift.js', 'x\n');
  w.write('b4.out', `${'\u00e4 long line\n'.repeat(200_000)}Tests: 1 failed, 2 passed\n`);
  assert.match(tell(notice('b4', 'failed', 'failed with exit code 1')), /Break more/);
  // Nothing waits any more.
  assert.equal(tell(notice('b4', 'failed', 'failed with exit code 1')), '');
});

check('agents that run tests at the same moment do not lose a result', async (w, agent) => {
  passes(agent('a'));
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  const [file, ...first] = w.engine.command;
  const tell = (session, event, more) =>
    new Promise((resolve) => {
      const child = spawn(file, [...first, 'agent', 'hook', 'claude'], w.options({}));
      let out = '';
      child.stdout.on('data', (data) => (out += data));
      child.on('close', () => resolve(out));
      const command = session.endsWith('0') ? 'npm test gift' : 'npm test';
      child.stdin.end(
        JSON.stringify({
          session_id: session,
          cwd: w.dir,
          hook_event_name: event,
          tool_name: 'Bash',
          tool_input: { command },
          tool_use_id: session,
          ...more,
        }),
      );
    });
  const sessions = Array.from({ length: 11 }, (_, i) => `s${i}`);
  await Promise.all(sessions.map((one) => tell(one, 'PreToolUse', {})));
  const notes = await Promise.all(
    sessions.map((one) =>
      one.endsWith('0')
        ? tell(one, 'PostToolUse', { tool_response: { stdout: '1 passed', interrupted: false } })
        : tell(one, 'PostToolUseFailure', { error: 'Exit code 1\n1 failed' }),
    ),
  );
  for (const [i, note] of notes.entries()) {
    if (sessions[i].endsWith('0')) assert.equal(note, '');
    else assert.match(note, /Break it/, `${i}`);
  }
  const { runs } = JSON.parse(fs.readFileSync(w.path('.snapshots/store/last-check'), 'utf8'));
  assert.equal(runs.filter((run) => !run.failed).length, 2);
});

// ---- codelapse check ----

check('check ends as the tests do, in the folder where it was run', (w) => {
  const script = 'console.log(process.cwd()); console.error("to err"); process.exit(+process.argv[1])';
  const run = (code, options = {}) => w.run(['check', 'node', '-e', script, `${code}`], options);
  assert.equal(run(0).code, 0);
  assert.equal(run(7).code, 7);
  const inside = Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir: w.path('src') });
  assert.match(String(inside.run(['check', 'node', '-e', script, '0']).out), /src$/m);
  // It passed, whatever the tests print on the way.
  const prints = 'console.log("2 failed"); console.log("FAIL x")';
  assert.equal(w.run(['check', 'node', '-e', prints]).code, 0);
  assert.equal(w.run(['check', 'no-such-program-here']).code, 1);
});

test('check ends like a run that was killed, and that is no failure', { skip: windows }, (t) => {
  const w = workspace(t);
  w.write('a.js', '1\n');
  assert.equal(w.run(['check', 'node', '-e', '0']).code, 0);
  w.write('a.js', '2\n');
  const killed = w.run(['check', 'sh', '-c', 'kill -9 $$']);
  assert.equal(killed.code, 137);
  assert.doesNotMatch(String(killed.out), /CodeLapse/);
});

check('check shows the output while the tests run', async (w) => {
  const [file, ...first] = w.engine.command;
  const wait = 'console.log("first"); setTimeout(() => console.log("last"), 1500)';
  const child = spawn(file, [...first, 'check', 'node', '-e', wait], w.options({}));
  const seen = [];
  child.stdout.on('data', (data) => seen.push([Date.now(), String(data)]));
  await new Promise((resolve) => child.on('close', resolve));
  const at = (text) => seen.find(([, data]) => data.includes(text))[0];
  assert.ok(at('last') - at('first') > 700, JSON.stringify(seen));
});

check('an agent that runs check hears it once', (w, agent) => {
  assert.equal(w.run(['check', 'node', '-e', '0']).code, 0);
  edit(agent('b'), 'Break it', 'src/cart.js', 'x\n');
  assert.equal(fails(agent('a'), 'codelapse check npm test'), '');
});

// ---- Random histories, with a model of who wrote what ----

test('102 breaks: the edit behind each is there, with its agent', { timeout: 300_000 }, (t) => {
  // The trial from the plan: 3 agents, 4 to 17 edits, a quarter of them first half-done.
  let missing = 0;
  for (let h = 0; h < 102; h++) {
    const w = workspace(t);
    w.followAgents();
    w.config({ saveAgentRequests: true });
    const rand = mulberry(h * 7919 + 3);
    const some = (n) => Math.floor(rand() * n);
    const unit = (i, by = `n * ${i + 2}`) =>
      `// module ${i}\nfunction price${i}(n) {\n  const cents = ${by};\n  return cents;\n}\n`;
    for (let i = 0; i < 8; i++) w.write(`src/m${i}.js`, unit(i));
    const agents = ['A', 'B', 'C'].map((name) => new Agent(w, 'claude', name));
    for (const one of agents) ask(one, one.session, `Task of agent ${one.session}`);
    passes(agents[0], 'node test.js');
    const c = some(8);
    const text = (i) => fs.readFileSync(w.path(`src/m${i}.js`), 'utf8');
    const culprits = [];
    const count = 4 + some(14);
    const breaks = new Set([some(count), ...(h % 4 === 1 ? [some(count)] : [])]);
    for (let k = 0; k < count; k++) {
      const one = agents[some(3)];
      if (breaks.has(k)) {
        // Every fourth time, two edits only fail together.
        const mark = `broken ${k}`;
        one.edit(`src/m${c}.js`, `${text(c)}// ${mark}\n`);
        culprits.push([one.session, mark]);
        continue;
      }
      const i = (c + 1 + some(7)) % 8;
      if (rand() < 0.25) one.edit(`src/m${i}.js`, text(i).replace('function ', 'function ( '));
      one.edit(`src/m${i}.js`, text(i).replace(/.*\n/, `// ${k}\n`).replace('( ', ''));
    }
    const note = ran(agents[some(3)], 'node test.js', { fails: true, prints: `not ok show${c}` });
    for (const [session, mark] of culprits) {
      const part = partsOf(note).find((part) => `${part}\n`.includes(`+// ${mark}\n`));
      const isRight = part?.includes(`Task of agent ${session}"`) && part.includes(`src/m${c}.js`);
      if (!isRight) missing++;
    }
  }
  assert.equal(missing, 0);
});

test('random edits by agents and the user are never mixed up', { timeout: 300_000 }, (t) => {
  for (let h = 0; h < 40; h++) {
    const w = workspace(t);
    w.followAgents();
    w.config({ saveAgentRequests: true });
    const rand = mulberry(h + 1);
    const some = (n) => Math.floor(rand() * n);
    const names = ['A', 'B', 'C'];
    const agents = names.map((name) => new Agent(w, 'claude', name));
    // No two lines are the same, so there is one way to compare the texts.
    let next = 0;
    const line = (by) => ({ text: `line ${next++}`, by });
    const files = new Map();
    for (let f = 0; f < 3; f++) {
      const lines = Array.from({ length: 6 }, () => line());
      files.set(`f${f}.txt`, { lines, deleted: [] });
      w.write(`f${f}.txt`, `${lines.map((one) => one.text).join('\n')}\n`);
    }
    const reader = new Agent(w, 'claude', 'R');
    for (const one of agents) ask(one, `${one.session} 0`, `Task of ${one.session}`);
    passes(reader);
    for (let k = 0; k < 12; k++) {
      const by = [...names, 'user'][some(4)];
      const name = `f${some(3)}.txt`;
      const file = files.get(name);
      const at = some(file.lines.length + 1);
      const what = some(3);
      if (what > 0) {
        for (const gone of file.lines.splice(at, 1 + some(2))) {
          if (gone.by === undefined) file.deleted.push([gone.text, by]);
        }
      }
      if (what < 2) file.lines.splice(at, 0, line(by));
      const text = file.lines.map((one) => `${one.text}\n`).join('');
      if (by === 'user') w.write(name, text);
      else agents[names.indexOf(by)].edit(name, text);
    }
    const wanted = {};
    const add = (by, text) => (wanted[by] ??= []).push(text);
    for (const { lines, deleted } of files.values()) {
      for (const one of lines) if (one.by !== undefined) add(one.by, `+${one.text}`);
      for (const [text, by] of deleted) add(by, `-${text}`);
    }
    const note = fails(reader);
    const found = {};
    for (const part of partsOf(note)) {
      const by = part.match(/Task of (\w)/)?.[1] ?? (part.startsWith('Not by') ? 'user' : part);
      found[by] = [...part.matchAll(/^ {3}([-+]line \d+)$/gm)].map((match) => match[1]);
    }
    const sorted = (all) =>
      Object.fromEntries(Object.entries(all).sort().map(([by, list]) => [by, list.sort()]));
    assert.deepEqual(sorted(found), sorted(wanted), `history ${h}\n${note}`);
  }
});
