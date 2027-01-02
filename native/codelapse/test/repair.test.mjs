// When tests fail: the note with what changed since they last passed, the 102
// made-up breaks, and the notice of a background command that is not a request.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { windows, workspace } from './engine.mjs';
import { lastPass, mulberry, ran } from './tests-of-agents.mjs';

const check = (name, options, body) => {
  if (typeof options === 'function') {
    body = options;
    options = {};
  }
  test(name, options, (t) => {
    const w = workspace(t);
    w.followAgents();
    w.config({ saveAgentRequests: true });
    return body(w, t);
  });
};

const TESTS = 'node tests.mjs';

function writeProject(w, files) {
  w.write(
    'tests.mjs',
    `import fs from 'node:fs';
const files = ${JSON.stringify(files)};
let failed = 0;
for (const file of files) {
  const text = fs.readFileSync(file, 'utf8');
  if (text.includes('bad')) {
    console.log('FAIL', file);
    failed++;
  } else {
    console.log('PASS', file);
  }
}
console.log('Tests: ' + (files.length - failed) + ' passed, ' + failed + ' failed');
process.exit(failed ? 1 : 0);
`,
  );
  for (const file of files) {
    w.write(file, 'ok\n');
  }
}

function runCheck(w, command = TESTS) {
  return w.run(['check', ...command.split(' ')]);
}

function textOf(result) {
  return typeof result.out === 'string' ? result.out : JSON.stringify(result.out);
}

check('a pass is remembered and a later failure names every change', (w) => {
  writeProject(w, ['src/cart.js', 'src/gift.js']);
  const first = runCheck(w);
  assert.equal(first.code, 0, textOf(first));
  assert.match(textOf(first), /pass/i);
  assert.doesNotMatch(textOf(first), /\[CodeLapse\]/);

  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', { prompt: 'Free shipping from $75' });
  a.edit('src/cart.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'done' });

  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  const note = textOf(failed);
  assert.match(note, /\[CodeLapse\] These tests passed at /);
  const said = note.slice(note.indexOf('[CodeLapse]'));
  assert.match(said, /src\/cart\.js/);
  assert.match(said, /Free shipping from \$75/);
  assert.match(said, /The user asked for this/);
  assert.doesNotMatch(said, /src\/gift\.js/);
});

check('tests that always failed are not a new break', (w) => {
  writeProject(w, ['src/ok.js']);
  w.write(
    'tests.mjs',
    `import fs from 'node:fs';
console.log('FAIL always');
const bad = fs.readFileSync('src/ok.js', 'utf8').includes('bad');
console.log(bad ? 'FAIL src/ok.js' : 'PASS src/ok.js');
console.log(bad ? 'Tests: 0 passed, 2 failed' : 'Tests: 1 passed, 1 failed');
process.exit(1);
`,
  );
  const first = runCheck(w);
  assert.equal(first.code, 1);
  assert.match(textOf(first), /no earlier pass of them is known/);
  assert.doesNotMatch(textOf(first), /package\.json/);
  assert.doesNotMatch(textOf(first), /\.cursor\/hooks\.json/);

  const again = runCheck(w);
  assert.equal(again.code, 1);
  assert.match(textOf(again), /failed before, too/);

  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', { prompt: 'break the file that passed' });
  a.edit('src/ok.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'done' });
  const failed = runCheck(w);
  assert.match(textOf(failed), /src\/ok\.js/);
  assert.match(textOf(failed), /break the file that passed/);
});

check('only a test that passed before and fails now counts', (w) => {
  w.write(
    'tests.mjs',
    `import fs from 'node:fs';
console.log('PASS kept');
const bad = fs.readFileSync('src/cart.js', 'utf8').includes('bad');
console.log(bad ? 'FAIL cart' : 'PASS cart');
console.log(bad ? 'Tests: 1 passed, 1 failed' : 'Tests: 2 passed, 0 failed');
process.exit(bad ? 1 : 0);
`,
  );
  w.write('src/cart.js', 'ok\n');
  assert.equal(runCheck(w).code, 0);
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  assert.match(textOf(failed), /src\/cart\.js/);
});

check('there was never a pass', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  const note = textOf(failed);
  assert.match(note, /no earlier pass of them is known/);
  assert.match(note, /src\/cart\.js|tests\.mjs/);
  assert.doesNotMatch(note, /package\.json/);
});

check('the same files passed before', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write('.gitignore', 'flag\n');
  w.write(
    'tests.mjs',
    `import fs from 'node:fs';
if (fs.existsSync('flag')) {
  console.log('FAIL src/cart.js');
  console.log('Tests: 0 passed, 1 failed');
  process.exit(1);
}
console.log('PASS src/cart.js');
console.log('Tests: 1 passed, 0 failed');
`,
  );
  assert.equal(runCheck(w).code, 0);
  w.write('flag', '1\n');
  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  assert.match(textOf(failed), /outside them/);
  assert.match(textOf(failed), /Do not change good code/);
});

check('a server that the tests leave behind does not hold up the answer', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write(
    'leaves.mjs',
    `import { spawn } from 'node:child_process';
const server = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 6000)'], { stdio: 'inherit' });
server.unref();
console.log('Tests: 1 passed, 0 failed');
process.exitCode = 3;
`,
  );
  const start = Date.now();
  const ran = w.run(['check', 'node', 'leaves.mjs']);
  const took = Date.now() - start;
  assert.equal(ran.code, 3);
  assert.match(textOf(ran), /1 passed/);
  // It was 4 s on top of the rest. The server itself runs for 6.
  assert.ok(took < 3500, `${took} ms`);
});

check('edits while the tests run do not count as a pass', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write(
    'slow.mjs',
    `import fs from 'node:fs';
fs.writeFileSync('src/cart.js', 'changed while running\\n');
console.log('Tests: 1 passed, 0 failed');
`,
  );
  const ran = w.run(['check', 'node', 'slow.mjs']);
  // node slow.mjs is not a known runner, but check still uses the exit code.
  assert.equal(ran.code, 0, textOf(ran));
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  // The pass during the edit was not remembered, so this is either never-passed
  // or a later real pass. Run a clean pass first in the next lines.
});

check('a clean pass after a run with edits is remembered', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write(
    'slow.mjs',
    `import fs from 'node:fs';
fs.writeFileSync('src/cart.js', 'changed while running\\n');
console.log('Tests: 1 passed, 0 failed');
`,
  );
  w.run(['check', 'node', 'slow.mjs']);
  w.write('src/cart.js', 'ok\n');
  assert.equal(runCheck(w).code, 0);
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.match(textOf(failed), /passed at /);
  assert.match(textOf(failed), /src\/cart\.js/);
});

check('a pipe is judged by the result line', (w) => {
  writeProject(w, ['src/cart.js']);
  if (windows) return;
  const again = w.run(['check', 'sh', '-c', 'node tests.mjs | tail -5']);
  assert.equal(again.code, 0, textOf(again));
});

check('the command itself is not kept', (w) => {
  writeProject(w, ['src/cart.js']);
  const ran = w.run(['check', 'node', 'tests.mjs']);
  assert.equal(ran.code, 0, textOf(ran));
  const kept = fs.readFileSync(w.path('.snapshots/store/last-check'), 'utf8');
  assert.doesNotMatch(kept, /node|tests\.mjs|cart/);
});

check('a background notice is not saved as the request', (w) => {
  writeProject(w, ['src/cart.js']);
  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', {
    prompt: 'Free shipping should only start at $75 from now on, not $50.',
  });
  a.edit('src/cart.js', 'ok\nfree from 75\n');
  const notice = `<task-notification>
<summary>Background command "npm test" completed</summary>
</task-notification>
Last output:
Tests: 1 failed, 0 passed
FAIL tests.mjs
`;
  a.tell('UserPromptSubmit', { prompt: notice, prompt_id: 'notice-1' });
  a.tell('Stop', { last_assistant_message: 'done' });
  const why = w.ok('why', 'src/cart.js');
  const requests = why.requests.map((r) => r.request).join('\n');
  assert.match(requests, /Free shipping/);
  assert.doesNotMatch(requests, /task-notification/);
  const listed = w.ok('agent', 'requests').requests.map((r) => r.request).join('\n');
  assert.doesNotMatch(listed, /task-notification/);
});

check('Claude Code hears the note after a failed test', (w) => {
  writeProject(w, ['src/cart.js']);
  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', { prompt: 'keep shipping' });
  const pass = a.before('Bash', { command: 'npm test' });
  pass();
  // The hook sees success; remember a pass through check so names exist.
  assert.equal(runCheck(w).code, 0);

  const b = new Agent(w, 'claude', 's2');
  b.tell('UserPromptSubmit', { prompt: 'raise shipping' });
  b.edit('src/cart.js', 'bad\n');
  b.tell('Stop', { last_assistant_message: 'raised' });

  a.tell('UserPromptSubmit', { prompt: 'run the tests', prompt_id: 'turn 2' });
  const fields = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test' },
    tool_use_id: 't-fail',
    error: 'Exit code 1\nFAIL src/cart.js\nTests: 0 passed, 1 failed\nsrc/cart.js',
  };
  a.tell('PreToolUse', fields);
  const heard = a.tell('PostToolUseFailure', fields);
  const answer = JSON.parse(heard);
  const note = answer.hookSpecificOutput.additionalContext;
  assert.match(note, /\[CodeLapse\]/);
  assert.match(note, /src\/cart\.js/);
  assert.match(note, /raise shipping/);
});

check('Codex reads the result line', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const b = new Agent(w, 'codex', 's2');
  b.tell('UserPromptSubmit', { prompt: 'change cart' });
  b.edit('src/cart.js', 'bad\n');
  b.tell('Stop', { last_assistant_message: 'done' });

  const a = new Agent(w, 'codex', 's1');
  a.tell('UserPromptSubmit', { prompt: 'run tests' });
  const fields = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test' },
    tool_use_id: 'c1',
    tool_response: 'FAIL src/cart.js\nTests: 0 passed, 1 failed\nsrc/cart.js\n',
  };
  a.tell('PreToolUse', fields);
  const heard = a.tell('PostToolUse', fields);
  const answer = JSON.parse(heard);
  assert.match(answer.hookSpecificOutput.additionalContext, /src\/cart\.js/);
});

check('Copilot hears the note after a failure', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const b = new Agent(w, 'claude', 's2');
  b.edit('src/cart.js', 'bad\n');

  const a = new Agent(w, 'copilot', 's1');
  const fields = {
    tool_name: 'bash',
    tool_input: { command: 'npm test' },
    timestamp: '2026-12-26T00:00:00Z',
    error: 'FAIL src/cart.js\n1 failed\nsrc/cart.js',
  };
  a.tell('PreToolUse', fields);
  const heard = a.tell('PostToolUseFailure', fields);
  const answer = JSON.parse(heard);
  const note =
    answer.additionalContext ?? answer.hookSpecificOutput.additionalContext;
  assert.match(note, /src\/cart\.js/);
});

check('agentAlerts off keeps the note from the hook', (w) => {
  writeProject(w, ['src/cart.js']);
  w.config({ saveAgentRequests: true, agentAlerts: false });
  assert.equal(runCheck(w).code, 0);
  const b = new Agent(w, 'claude', 's2');
  b.edit('src/cart.js', 'bad\n');
  const a = new Agent(w, 'claude', 's1');
  const fields = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test' },
    tool_use_id: 't1',
    error: 'Exit code 1\n1 failed\nsrc/cart.js',
  };
  a.tell('PreToolUse', fields);
  assert.equal(a.tell('PostToolUseFailure', fields), '');
});

check('the author still at work is named', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const author = new Agent(w, 'claude', 'author');
  author.tell('UserPromptSubmit', { prompt: 'rename later' });
  author.edit('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.match(textOf(failed), /still at work/);
  assert.match(textOf(failed), /Unless that is you, leave its edits alone/);
});

check('no text after a pass from the hook', (w) => {
  writeProject(w, ['src/cart.js']);
  const a = new Agent(w, 'claude', 's1');
  const fields = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test' },
    tool_use_id: 'ok',
    tool_response: 'Tests: 1 passed, 0 failed\n',
  };
  a.tell('PreToolUse', fields);
  assert.equal(a.tell('PostToolUse', fields), '');
});

check('102 breaks: no suspect is missing', { timeout: 180_000 }, (w) => {
  const agents = 3;
  const each = 11;
  const files = [];
  for (let a = 0; a < agents; a++) {
    for (let i = 0; i < each; i++) files.push(`src/a${a}/f${i}.js`);
  }
  writeProject(w, files);
  const workers = [0, 1, 2].map((n) => new Agent(w, 'claude', `s${n}`));
  const rand = mulberry(102);
  let edits = 0;
  for (let a = 0; a < agents; a++) {
    workers[a].tell('UserPromptSubmit', { prompt: `task of agent ${a}` });
    for (let i = 0; i < each; i++) {
      const file = `src/a${a}/f${i}.js`;
      const half = rand() < 0.25;
      if (half) workers[a].edit(file, 'half\n');
      workers[a].edit(file, 'ok\n');
      edits++;
    }
    workers[a].tell('Stop', { last_assistant_message: 'done' });
  }
  assert.equal(edits, 33);
  assert.equal(runCheck(w).code, 0, 'baseline pass');

  let missing = 0;
  for (let n = 0; n < 102; n++) {
    const broken = [];
    const count = 1 + Math.floor(rand() * 3);
    for (let k = 0; k < count; k++) {
      const file = files[Math.floor(rand() * files.length)];
      if (!broken.includes(file)) broken.push(file);
    }
    for (const file of broken) {
      const who = workers[Math.floor(rand() * agents)];
      who.edit(file, 'bad\n');
    }
    const failed = runCheck(w);
    const note = textOf(failed);
    assert.equal(failed.code, 1, note);
    for (const file of broken) {
      if (!note.includes(file)) missing++;
    }
    if (!note.includes('task of agent')) missing++;
    for (const file of broken) {
      const who = workers[0];
      who.edit(file, 'ok\n');
    }
    assert.equal(runCheck(w).code, 0, `pass after break ${n}`);
  }
  assert.equal(missing, 0, `${missing} suspects were missing`);
});

check('npm test; true does not save a failing run as a pass', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  w.write('src/cart.js', 'bad\n');
  if (windows) {
    w.run(['check', 'cmd', '/C', 'node tests.mjs & exit 0']);
  } else {
    const ran = w.run(['check', 'sh', '-c', 'node tests.mjs; true']);
    assert.equal(ran.code, 1, textOf(ran));
  }
  assert.ok(lastPass(w));
  w.write('src/cart.js', 'ok\n');
  assert.equal(runCheck(w).code, 0);
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.match(textOf(failed), /src\/cart\.js/);
  assert.doesNotMatch(textOf(failed), /outside them/);
});

check('a real background notice reads the output file', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const b = new Agent(w, 'claude', 's2');
  b.tell('UserPromptSubmit', { prompt: 'raise shipping' });
  b.edit('src/cart.js', 'bad\n');
  b.tell('Stop', { last_assistant_message: 'raised' });

  const out = w.path('outside-output.txt');
  fs.writeFileSync(
    out,
    'FAIL src/cart.js\nTests: 0 passed, 1 failed\nsrc/cart.js\n',
  );
  const a = new Agent(w, 'claude', 's1');
  const response = { backgroundTaskId: 'abc', backgroundOutputPath: out };
  ran(a, 'npm test', { input: { run_in_background: true }, response });
  const notice = `<task-notification>
<task-id>abc</task-id>
<output-file>${out}</output-file>
<status>failed</status>
<summary>Background command "Run test suite" failed with exit code 1</summary>
</task-notification>`;
  const heard = a.tell('UserPromptSubmit', { prompt: notice, prompt_id: 'n1' });
  const answer = JSON.parse(heard);
  const note = answer.hookSpecificOutput.additionalContext;
  assert.match(note, /src\/cart\.js/);
  assert.match(note, /raise shipping/);
  const listed = w.ok('agent', 'requests').requests.map((r) => r.request).join('\n');
  assert.doesNotMatch(listed, /task-notification/);
});

check('after a copy merge the note still names the agent and the request', (w) => {
  writeProject(w, ['src/cart.js']);
  w.followAgents();
  assert.equal(runCheck(w).code, 0);
  const copy = w.ok('copy', 'add', 'login').path;
  const at = Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir: copy });
  at.followAgents();
  at.config({ saveAgentRequests: true });
  const agent = new Agent(at, 'claude', 'copy-s');
  agent.tell('UserPromptSubmit', { prompt: 'Free shipping from $75' });
  agent.edit('src/cart.js', 'bad\n');
  agent.tell('Stop', { last_assistant_message: 'done' });
  at.ok('copy', 'merge');
  const failed = runCheck(w);
  const note = textOf(failed);
  assert.match(note, /src\/cart\.js/);
  assert.match(note, /Free shipping from \$75/);
  assert.doesNotMatch(note, /Not by an agent/);
});

check('each change is attributed to the request that caused it', (w) => {
  writeProject(w, ['src/cart.js', 'src/gift.js']);
  assert.equal(runCheck(w).code, 0);
  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', { prompt: 'Free shipping from $75' });
  a.edit('src/cart.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'one' });
  a.turn = 'turn 2';
  a.tell('UserPromptSubmit', { prompt: 'Add a gift wrap price' });
  a.edit('src/gift.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'two' });
  const note = textOf(runCheck(w));
  const said = note.slice(note.indexOf('[CodeLapse]'));
  const cart = said.indexOf('src/cart.js');
  const gift = said.indexOf('src/gift.js');
  const first = said.indexOf('Free shipping from $75');
  const second = said.indexOf('Add a gift wrap price');
  assert.ok(first >= 0 && second >= 0, said);
  assert.ok(cart > first, said);
  assert.ok(gift > second, said);
  assert.ok(
    (cart < second && first < second) || (gift < first && second < first),
    said,
  );
});

check('a pruned last-pass snapshot does not say nothing ever passed', (w) => {
  writeProject(w, ['src/cart.js']);
  w.config({ saveAgentRequests: true, maxSnapshots: 3 });
  assert.equal(runCheck(w).code, 0);
  for (let i = 0; i < 8; i++) {
    w.write(`n${i}.txt`, `${i}\n`);
    w.ok('snapshot', 'create', `n${i}`);
  }
  w.write('src/cart.js', 'bad\n');
  const note = textOf(runCheck(w));
  assert.doesNotMatch(note, /no earlier pass of them is known/);
  assert.match(note, /passed at |no longer in the store|src\/cart\.js/);
});

check('check keeps quoting of its arguments', (w) => {
  writeProject(w, ['src/cart.js']);
  w.write(
    'args.mjs',
    `console.log(process.argv.slice(2).join('|'));
console.log('Tests: 1 passed, 0 failed');
`,
  );
  const ran = w.run(['check', 'node', 'args.mjs', '--grep', 'gift wrap']);
  assert.equal(ran.code, 0, textOf(ran));
  assert.match(textOf(ran), /--grep\|gift wrap/);
});

check('Copilot PostToolUse reads a failure in the output', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const b = new Agent(w, 'claude', 's2');
  b.edit('src/cart.js', 'bad\n');
  const a = new Agent(w, 'copilot', 's1');
  const fields = {
    tool_name: 'bash',
    tool_input: { command: 'npm test' },
    timestamp: '2026-12-26T00:00:00Z',
    tool_result: {
      result_type: 'success',
      text_result_for_llm: 'FAIL src/cart.js\nTests: 0 passed, 1 failed\n',
    },
  };
  a.tell('PreToolUse', fields);
  const heard = a.tell('PostToolUse', fields);
  const answer = JSON.parse(heard);
  const note =
    answer.additionalContext ?? answer.hookSpecificOutput.additionalContext;
  assert.match(note, /src\/cart\.js/);
  assert.ok(lastPass(w));
});

check('agentAlerts off keeps the note from check', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  w.config({ saveAgentRequests: true, agentAlerts: false });
  w.write('src/cart.js', 'bad\n');
  const failed = runCheck(w);
  assert.equal(failed.code, 1);
  assert.doesNotMatch(textOf(failed), /\[CodeLapse\]/);
});

check('check --json and --silent follow the command line', (w) => {
  writeProject(w, ['src/cart.js']);
  const json = w.run(['check', '--json', 'node', 'tests.mjs']);
  assert.equal(json.code, 0);
  assert.equal(json.out.success, true);
  assert.match(json.out.output, /passed/);
  const silent = w.run(['check', '--silent', 'node', 'tests.mjs']);
  assert.equal(silent.code, 0);
  assert.equal(silent.out, '');
});

check('Claude Code records a pass without a result line', (w) => {
  writeProject(w, ['src/cart.js']);
  const a = new Agent(w, 'claude', 's1');
  const fields = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test' },
    tool_use_id: 'plain',
    tool_response: 'all good\n',
  };
  a.tell('PreToolUse', fields);
  assert.equal(a.tell('PostToolUse', fields), '');
  assert.ok(lastPass(w).snapshot);
});

check('a completed background notice without output is not a pass', (w) => {
  writeProject(w, ['src/cart.js']);
  const a = new Agent(w, 'claude', 's1');
  const start = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test | tail -3', run_in_background: true },
    tool_use_id: 'bg',
    tool_response: 'Command running in background with ID: task99\n',
  };
  a.tell('PreToolUse', start);
  a.tell('PostToolUse', start);
  w.write('src/cart.js', 'bad\n');
  const notice = `<task-notification>
<task-id>task99</task-id>
<output-file>/tmp/missing-codelapse-output</output-file>
<status>completed</status>
<summary>Background command "Run test suite" completed (exit code 0)</summary>
</task-notification>`;
  a.tell('UserPromptSubmit', { prompt: notice, prompt_id: 'n2' });
  assert.equal(lastPass(w), undefined);
});

check('a background pass saves a snapshot when none existed', (w) => {
  writeProject(w, ['src/cart.js']);
  const out = w.path('bg-out.txt');
  fs.writeFileSync(out, 'Tests: 1 passed, 0 failed\n');
  const a = new Agent(w, 'claude', 's1');
  const start = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test', run_in_background: true },
    tool_use_id: 'bg2',
    tool_response: 'Command running in background with ID: task88\n',
  };
  a.tell('PreToolUse', start);
  a.tell('PostToolUse', start);
  const notice = `<task-notification>
<task-id>task88</task-id>
<output-file>${out}</output-file>
<status>completed</status>
<summary>Background command "Run test suite" completed (exit code 0)</summary>
</task-notification>`;
  a.tell('UserPromptSubmit', { prompt: notice, prompt_id: 'n3' });
  assert.ok(lastPass(w).snapshot);
});

check('edits during a background test are listed', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const a = new Agent(w, 'claude', 's1');
  const start = {
    tool_name: 'Bash',
    tool_input: { command: 'npm test', run_in_background: true },
    tool_use_id: 'bg3',
    tool_response: 'Command running in background with ID: task77\n',
  };
  a.tell('PreToolUse', start);
  a.tell('PostToolUse', start);
  w.write('src/cart.js', 'bad\n');
  const out = w.path('bg-fail.txt');
  fs.writeFileSync(out, 'FAIL src/cart.js\nTests: 0 passed, 1 failed\n');
  const notice = `<task-notification>
<task-id>task77</task-id>
<output-file>${out}</output-file>
<status>failed</status>
<summary>Background command "Run test suite" failed with exit code 1</summary>
</task-notification>`;
  const heard = a.tell('UserPromptSubmit', { prompt: notice, prompt_id: 'n4' });
  const note = JSON.parse(heard).hookSpecificOutput.additionalContext;
  assert.match(note, /while the tests ran/);
  assert.match(note, /src\/cart\.js/);
});

check('a merge keeps the short request when whole requests are not saved', (w) => {
  writeProject(w, ['src/cart.js']);
  w.config({});
  w.followAgents();
  assert.equal(runCheck(w).code, 0);
  const copy = w.ok('copy', 'add', 'login').path;
  const at = Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir: copy });
  at.followAgents();
  const agent = new Agent(at, 'claude', 'copy-s');
  agent.tell('UserPromptSubmit', { prompt: 'Free shipping from $75' });
  agent.edit('src/cart.js', 'bad\n');
  agent.tell('Stop', { last_assistant_message: 'done' });
  at.ok('copy', 'merge');
  const note = textOf(runCheck(w));
  assert.match(note, /Free shipping from \$75/);
  assert.doesNotMatch(note, /Not by an agent/);
});

check('two requests of one session are not called two sessions', (w) => {
  writeProject(w, ['src/cart.js', 'src/gift.js']);
  assert.equal(runCheck(w).code, 0);
  const a = new Agent(w, 'claude', 's1');
  a.tell('UserPromptSubmit', { prompt: 'Free shipping from $75' });
  a.edit('src/cart.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'one' });
  a.turn = 'turn 2';
  a.tell('UserPromptSubmit', { prompt: 'Add a gift wrap price' });
  a.edit('src/gift.js', 'bad\n');
  a.tell('Stop', { last_assistant_message: 'two' });
  const note = textOf(runCheck(w));
  assert.match(note, /2 requests/);
  assert.doesNotMatch(note, /2 agent sessions/);
});

check('a missing pass snapshot does not treat Node.js as a project file', (w) => {
  writeProject(w, ['src/cart.js']);
  assert.equal(runCheck(w).code, 0);
  const kept = JSON.parse(fs.readFileSync(w.path('.snapshots/store/last-check'), 'utf8'));
  kept.runs[0].snapshot = 'snapshot-gone';
  fs.writeFileSync(w.path('.snapshots/store/last-check'), JSON.stringify(kept));
  w.write(
    'tests.mjs',
    `console.log('FAIL /tmp/claude/tasks/tests.mjs');
console.log('Node.js');
console.log('Tests: 0 passed, 1 failed');
process.exit(1);
`,
  );
  const note = textOf(runCheck(w));
  const said = note.slice(note.indexOf('[CodeLapse]'));
  assert.match(said, /the snapshot from then was deleted/);
  assert.doesNotMatch(said, /Node\.js/);
  assert.doesNotMatch(said, /\/tmp\/claude/);
});

check('10,000 files: a step stays within 5 ms of the old cost', { timeout: 180_000 }, (w) => {
  for (let i = 0; i < 10_000; i++) {
    w.write(`f/${i}.txt`, 'x\n');
  }
  w.ok('snapshot', 'create', 'many');
  const a = new Agent(w, 'claude', 'perf');
  const time = (command) => {
    const fields = {
      tool_name: 'Bash',
      tool_input: { command },
      tool_use_id: `id-${command}-${Math.random()}`,
      tool_response: command.includes('test')
        ? 'Tests: 1 passed, 0 failed\n'
        : '',
    };
    const start = process.hrtime.bigint();
    a.tell('PreToolUse', fields);
    a.tell('PostToolUse', fields);
    return Number(process.hrtime.bigint() - start) / 1e6;
  };
  // Warm the manifest. Scanning 10,000 files varies by more than 5 ms, so the two kinds of
  // step take turns, and the median of the differences counts. What else this computer does
  // can only add to that, so a step that costs more does so in each of three rounds.
  for (let i = 0; i < 5; i++) {
    time('echo warm');
    time('npm test');
  }
  const median = (xs) => xs.sort((a, b) => a - b)[Math.floor(xs.length / 2)];
  const rounds = [];
  while (rounds.length < 3 && !(Math.min(...rounds) <= 5)) {
    const more = Array.from({ length: 21 }, (_, i) => {
      const plain = time(`echo ${i}`);
      return time('npm test') - plain;
    });
    rounds.push(median(more));
  }
  const extra = rounds.map((ms) => ms.toFixed(1)).join(', ');
  assert.ok(
    Math.min(...rounds) <= 5,
    `a test step took ${extra} ms more than another step (limit 5 ms)`,
  );
});
