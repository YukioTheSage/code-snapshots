// Steps of AI agents: the hooks before and after each one, and taking one back
// while everything else stays.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { Agent } from './agent.mjs';
import { program, windows, workspace } from './engine.mjs';

const TEN = Array.from({ length: 10 }, (_, i) => `line ${i}\n`).join('');

const check = (name, body, options = {}) =>
  test(name, options, (t) => {
    const a = new Agent(workspace(t));
    a.w.followAgents();
    return body(a, t);
  });

// ---- What counts as a step ----

check('a step holds what it changed and not what was changed before', (a) => {
  const { w } = a;
  w.write('a.txt', 'one\n');
  a.edit('a.txt', 'two\n');
  w.write('mine.txt', 'by the user\n');
  const step = a.run(() => {
    w.write('b.txt', 'new\n');
    w.remove('a.txt');
  });
  assert.deepEqual(step.files, ['a.txt', 'b.txt']);
  assert.equal(step.description, 'Claude Code: Run make');
  assert.equal(step.agent, 'claude');
  assert.equal(step.session, 's1');
  assert.equal(step.turn, 'turn 1');
  assert.equal(a.steps()[0].description, 'Claude Code: Edit a.txt');
  assert.equal(a.steps('--file', 'b.txt').length, 1);
  assert.equal(a.steps('--session', 'other').length, 0);
  assert.equal(a.steps('--limit', '1').length, 1);
});

check('a step that changes nothing leaves nothing behind', (a) => {
  a.w.create();
  a.run(() => {});
  a.before('Read', { file_path: a.w.path('package.json') })();
  assert.equal(a.w.list().length, 1);
  assert.deepEqual(a.steps(), []);
});

check('an edit does not count what others did meanwhile', (a) => {
  const { w } = a;
  w.write('a.txt', 'one\n');
  const step = a.edit('a.txt', 'two\n', () => w.write('mine.txt', 'x\n'));
  assert.deepEqual(step.files, ['a.txt']);
  a.undo(step.id);
  assert.equal(w.read('a.txt'), 'one\n');
  assert.equal(w.read('mine.txt'), 'x\n');
});

check('a step after a restore does not count what was there before', (a) => {
  const { w } = a;
  w.write('a.txt', 'one\n');
  const first = w.create();
  a.run(() => w.remove('a.txt'));
  w.restore(first);
  const step = a.edit('a.txt', 'one\ntwo\n');
  a.undo(step.id);
  assert.equal(w.read('a.txt'), 'one\n');
});

check('steps at the same time are told apart by the files they name', (a) => {
  const { w } = a;
  const b = a.other('s2');
  const endRun = a.before('Bash', { command: 'make' });
  const endEdit = b.before('Write', { file_path: w.path('b.txt') });
  w.write('b.txt', 'b\n');
  w.write('a.txt', 'a\n');
  endRun();
  endEdit();
  const [run, edit] = a.steps();
  assert.deepEqual(run.files, ['a.txt']);
  assert.equal(run.overlaps, undefined);
  assert.deepEqual(edit.files, ['b.txt']);
});

check('two commands at the same time say that they overlap', (a) => {
  const { w } = a;
  w.write('both.txt', TEN);
  const b = a.other('s2');
  const endA = a.before('Bash', { command: 'make' });
  const endB = b.before('Bash', { command: 'make' });
  w.write('both.txt', TEN.replace('line 1\n', 'first\n'));
  endA();
  w.write('both.txt', w.read('both.txt').replace('line 8\n', 'second\n'));
  endB();
  const [first, second] = a.steps();
  assert.equal(first.overlaps, true);
  assert.equal(second.overlaps, true);
  a.undo(first.id);
  assert.equal(w.read('both.txt'), TEN.replace('line 8\n', 'second\n'));
});

check('a step that was cut off counts when the agent stops', (a) => {
  const { w } = a;
  a.before('Bash', { command: 'make' });
  w.write('a.txt', 'a\n');
  a.tell('SubagentStop', { agent_id: 'helper' });
  assert.equal(a.steps().length, 0);
  a.tell('Stop');
  assert.deepEqual(a.last().files, ['a.txt']);
});

check('what changed until the next message is not the agent’s', (a) => {
  const { w } = a;
  a.before('Bash', { command: 'make' });
  w.write('a.txt', 'a\n');
  a.tell('UserPromptSubmit', { prompt: 'and now' });
  a.tell('Stop');
  assert.deepEqual(a.steps(), []);
  assert.deepEqual(a.edit('b.txt', 'b\n').files, ['b.txt']);
});

check('files that only stop being ignored are not taken for new', (a) => {
  const { w } = a;
  w.write('.gitignore', '.env\nold.txt\n');
  w.write('.env', 'SECRET=1\n');
  w.write('kept.txt', 'kept\n');
  const step = a.run(() => w.write('.gitignore', 'kept.txt\n'));
  assert.deepEqual(step.files, ['.gitignore']);
  a.undo(step.id);
  assert.equal(w.read('.env'), 'SECRET=1\n');
  assert.equal(w.read('kept.txt'), 'kept\n');
});

check('a file above the size limit is left alone', (a) => {
  const { w } = a;
  w.config({ maxFileBytes: 100 });
  w.write('grows.txt', 'small\n');
  a.run(() => w.write('grows.txt', 'x'.repeat(200)));
  assert.deepEqual(a.steps(), []);
  assert.equal(w.read('grows.txt').length, 200);
});

// ---- Taking a step back ----

check('undo takes out one step and keeps all that came after', (a) => {
  const { w } = a;
  w.write('a.txt', TEN);
  w.write('gone.txt', 'was here\n');
  const step = a.run(() => {
    w.write('a.txt', TEN.replace('line 1\n', 'agent\nagent\n'));
    w.write('new/deep/b.txt', 'new\n');
    w.remove('gone.txt');
  });
  a.edit('c.txt', 'later step\n');
  w.write('a.txt', w.read('a.txt').replace('line 8\n', 'user\n'));
  w.write('mine.txt', 'by the user\n');

  const shown = a.undo(step.id, '--dry-run');
  assert.deepEqual(shown.changes, {
    added: ['gone.txt'],
    modified: ['a.txt'],
    deleted: ['new/deep/b.txt'],
  });
  assert.equal(w.exists('gone.txt'), false);

  const done = a.undo(step.id);
  assert.deepEqual(done.changes, shown.changes);
  assert.deepEqual(done.keptLaterEditsIn, ['a.txt']);
  assert.equal(w.read('a.txt'), TEN.replace('line 8\n', 'user\n'));
  assert.equal(w.read('gone.txt'), 'was here\n');
  assert.equal(w.exists('new'), false);
  assert.equal(w.read('c.txt'), 'later step\n');
  assert.equal(w.read('mine.txt'), 'by the user\n');
  w.ok('store', 'verify');
});

check('an undo can be undone', (a) => {
  const { w } = a;
  w.write('a.txt', TEN);
  const step = a.edit('a.txt', TEN.replace('line 1\n', 'agent\n'));
  const { snapshot } = a.undo(step.id);
  assert.equal(a.steps()[0].undone, true);
  w.write('a.txt', w.read('a.txt').replace('line 8\n', 'user\n'));
  a.undo(snapshot.id);
  assert.equal(
    w.read('a.txt'),
    TEN.replace('line 1\n', 'agent\n').replace('line 8\n', 'user\n'),
  );
  assert.equal(a.steps()[0].undone, undefined);
  assert.equal(a.steps()[1].undone, true);
});

check('undo refuses when the same lines were changed since', (a) => {
  const { w } = a;
  w.write('a.txt', TEN);
  const step = a.run(() => {
    w.write('a.txt', TEN.replace('line 1\n', 'agent\n'));
    w.write('b.txt', 'agent\n');
    w.write('c.txt', 'agent\n');
  });
  w.write('a.txt', TEN.replace('line 1\n', 'user\n'));
  w.write('b.txt', 'agent\nuser\n');
  const before = w.files();
  const count = w.list().length;
  const refused = w.run(['agent', 'undo', step.id]);
  assert.equal(refused.code, 1);
  assert.equal(refused.out.success, false);
  assert.deepEqual(
    refused.out.conflicts.map((conflict) => conflict.path),
    ['a.txt', 'b.txt'],
  );
  assert.deepEqual(w.files(), before);
  assert.equal(w.list().length, count);

  const { changes, backupSnapshot } = a.undo(step.id, '--skip-conflicts');
  assert.deepEqual(changes.deleted, ['c.txt']);
  assert.equal(backupSnapshot, undefined);
  assert.equal(w.read('a.txt'), TEN.replace('line 1\n', 'user\n'));
  assert.equal(w.read('b.txt'), 'agent\nuser\n');
  assert.equal(w.exists('c.txt'), false);
});

check('work in no snapshot is saved before an undo changes it', (a) => {
  const { w } = a;
  w.write('a.txt', TEN);
  const step = a.edit('a.txt', TEN.replace('line 1\n', 'agent\n'));
  const mixed = w.read('a.txt').replace('line 8\n', 'user\n');
  w.write('a.txt', mixed);
  const { backupSnapshot } = a.undo('last');
  assert.ok(backupSnapshot);
  assert.equal(
    w.ok('snapshot', 'show', backupSnapshot).snapshot.files['a.txt'].content,
    mixed,
  );
  assert.equal(a.steps()[0].id, step.id);
});

check('last goes back one step at a time, and turn takes a whole message', (a) => {
  const { w } = a;
  w.write('a.txt', '0\n');
  a.edit('a.txt', '1\n');
  a.turn = 'turn 2';
  a.edit('a.txt', '2\n');
  a.edit('b.txt', 'b\n');
  a.edit('a.txt', '3\n');
  a.undo('last');
  assert.equal(w.read('a.txt'), '2\n');
  const { steps } = a.undo('last', '--turn');
  assert.equal(steps.length, 2);
  assert.equal(w.read('a.txt'), '1\n');
  assert.equal(w.exists('b.txt'), false);
  a.undo('last');
  assert.equal(w.read('a.txt'), '0\n');
  assert.match(w.run(['agent', 'undo', 'last']).out.error, /no step/);
});

check('an undone step has nothing left to undo', (a) => {
  a.w.write('a.txt', '0\n');
  const step = a.edit('a.txt', '1\n');
  a.undo(step.id);
  const again = a.undo(step.id);
  assert.match(again.message, /nothing left/);
  assert.equal(again.snapshot, undefined);
});

check('a snapshot that is no step cannot be undone', (a) => {
  const { code, out } = a.w.run(['agent', 'undo', a.w.create()]);
  assert.equal(code, 1);
  assert.match(out.error, /not a step/);
});

check('a file can take the place of a folder and go back', (a) => {
  const { w } = a;
  w.write('x/a.txt', 'a\n');
  w.write('y', 'file\n');
  const before = w.files();
  const step = a.run(() => {
    w.remove('x');
    w.write('x', 'now a file\n');
    w.remove('y');
    w.write('y/in.txt', 'now a folder\n');
  });
  a.undo(step.id);
  assert.deepEqual(w.files(), before);
});

check('undo keeps a file that others put into a folder of the step', (a) => {
  const { w } = a;
  const step = a.run(() => w.write('new/a.txt', 'a\n'));
  w.write('new/mine.txt', 'mine\n');
  a.undo(step.id);
  assert.equal(w.exists('new/a.txt'), false);
  assert.equal(w.read('new/mine.txt'), 'mine\n');
});

check('undo does not follow a link out of the project', (a, t) => {
  const { w } = a;
  const outside = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-out-'));
  t.after(() => fs.rmSync(outside, { recursive: true }));
  fs.writeFileSync(path.join(outside, 'a.txt'), 'agent\n');
  w.write('d/a.txt', 'one\n');
  const step = a.edit('d/a.txt', 'agent\n');
  w.remove('d');
  fs.symlinkSync(outside, w.path('d'));
  const { code, out } = w.run(['agent', 'undo', step.id]);
  assert.equal(code, 1);
  assert.match(out.conflicts[0].reason, /folder above/);
  assert.equal(fs.readFileSync(path.join(outside, 'a.txt'), 'utf8'), 'agent\n');
}, { skip: windows });

check('modes and links are undone as well', (a) => {
  const { w } = a;
  w.write('run.sh', TEN);
  fs.symlinkSync('run.sh', w.path('link'));
  const step = a.run(() => {
    fs.chmodSync(w.path('run.sh'), 0o755);
    fs.unlinkSync(w.path('link'));
    fs.symlinkSync('package.json', w.path('link'));
  });
  w.write('run.sh', `${TEN}user\n`);
  fs.chmodSync(w.path('run.sh'), 0o755);
  a.undo(step.id);
  assert.equal(fs.statSync(w.path('run.sh')).mode & 0o111, 0);
  assert.equal(w.read('run.sh'), `${TEN}user\n`);
  assert.equal(fs.readlinkSync(w.path('link')), 'run.sh');
}, { skip: windows });

check('a renamed file survives where capitals do not count', (a) => {
  const { w } = a;
  w.write('readme.md', 'text\n');
  w.create();
  if (!w.exists('.snapshots/store/FORMAT')) {
    // This is how the program finds out.
    w.write('.snapshots/store/FORMAT', '1');
  }
  const step = a.run(() => {
    fs.renameSync(w.path('readme.md'), w.path('README.md'));
  });
  a.undo(step.id);
  assert.ok(fs.readdirSync(w.dir).includes('readme.md'));
  assert.ok(!fs.readdirSync(w.dir).includes('README.md'));
  assert.equal(w.read('readme.md'), 'text\n');
});

check('binary files are undone, but not mixed', (a) => {
  const { w } = a;
  w.write('a.bin', Buffer.from([0, 1, 2]));
  const step = a.run(() => w.write('a.bin', Buffer.from([0, 1, 3])));
  w.write('a.bin', Buffer.from([0, 9, 3]));
  assert.match(
    w.run(['agent', 'undo', step.id]).out.conflicts[0].reason,
    /not text/,
  );
  w.write('a.bin', Buffer.from([0, 1, 3]));
  a.undo(step.id);
  assert.deepEqual(w.read('a.bin', null), Buffer.from([0, 1, 2]));
});

check('old line endings and a missing last break stay', (a) => {
  const { w } = a;
  const text = TEN.replaceAll('\n', '\r\n').slice(0, -2);
  w.write('a.txt', text);
  const step = a.edit('a.txt', text.replace('line 1', 'agent'));
  w.write('a.txt', w.read('a.txt').replace('line 8', 'user'));
  a.undo(step.id);
  assert.equal(w.read('a.txt'), text.replace('line 8', 'user'));
});

check('a step can be undone after the snapshot before it is gone', (a) => {
  const { w } = a;
  w.write('a.txt', 'one\n');
  const step = a.edit('a.txt', 'two\n');
  for (const id of w.list().filter((id) => id !== step.id)) {
    w.ok('snapshot', 'delete', id);
  }
  w.ok('store', 'cleanup');
  w.ok('store', 'verify');
  a.undo(step.id);
  assert.equal(w.read('a.txt'), 'one\n');
});

check('steps make room before snapshots that were taken on purpose', (a) => {
  const { w } = a;
  w.config({ maxSnapshots: 5 });
  const mine = w.create('mine');
  for (let i = 0; i < 10; i++) {
    a.edit('a.txt', `${i}\n`);
  }
  assert.equal(w.list().length, 5);
  assert.ok(w.list().includes(mine));
  a.undo('last');
  assert.equal(w.read('a.txt'), '8\n');
});

// ---- What the programs say ----

check('a long step outlives the limit', (a) => {
  const { w } = a;
  w.config({ maxSnapshots: 3 });
  const mine = w.create('mine');
  w.write('a.txt', 'x\n');
  const end = a.before('Bash', { command: 'make' });
  const other = a.other('s2');
  for (let i = 0; i < 6; i++) {
    other.edit(`other${i}.txt`, 'x\n');
  }
  w.write('made.txt', 'x\n');
  end();
  assert.deepEqual(a.last().files, ['made.txt']);
  assert.ok(w.list().includes(mine));
  // Now the limit counts again, also after a step that was given up.
  assert.equal(w.list().length, 3);
  a.before('Bash', { command: 'make' });
  for (let i = 0; i < 6; i++) {
    other.edit(`other${i}.txt`, 'y\n');
  }
  assert.ok(w.list().length > 6);
  a.tell('UserPromptSubmit', { prompt: 'next' });
  assert.equal(w.list().length, 3);
});

check('Codex names its files in a patch', (a) => {
  const { w } = a;
  a.name = 'codex';
  w.write('a.txt', 'one\n');
  const command = '*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+two\n*** End Patch';
  const after = a.before('apply_patch', { command });
  w.write('a.txt', 'two\n');
  w.write('mine.txt', 'mine\n');
  after();
  assert.deepEqual(a.last().files, ['a.txt']);
  assert.equal(a.last().description, 'Codex: apply_patch a.txt');
});

check('Copilot gives no ID and no turn', (a) => {
  const { w } = a;
  a.name = 'copilot';
  a.turn = '';
  const step = (file) => {
    const fields = { tool_name: 'bash', tool_input: { command: file } };
    a.tell('PreToolUse', fields);
    w.write(file, 'x\n');
    a.tell('PostToolUse', fields);
  };
  a.tell('UserPromptSubmit', { prompt: 'one' });
  step('a.txt');
  a.tell('UserPromptSubmit', { prompt: 'two' });
  step('b.txt');
  step('c.txt');
  const [first, second, third] = a.steps();
  assert.ok(first.turn);
  assert.notEqual(first.turn, second.turn);
  assert.equal(second.turn, third.turn);
  a.undo('last', '--turn');
  assert.ok(w.exists('a.txt') && !w.exists('b.txt') && !w.exists('c.txt'));
});

check('the terminal app of Grok Build is known in the hooks of Claude Code', (a) => {
  const { w } = a;
  w.write('a.txt', 'one\ntwo\n');
  a.tell('UserPromptSubmit', { prompt: 'Make it TWO' });
  const input = { file_path: w.path('a.txt'), old_string: 'two', new_string: 'TWO' };
  const said = (event) => ({
    hookEventName: event,
    sessionId: a.session,
    workspaceRoot: w.dir,
    timestamp: '2027-01-02T09:00:00Z',
    tool_name: 'search_replace',
    tool_input: input,
    tool_use_id: 't1',
  });
  a.tell('PreToolUse', said('pre_tool_use'));
  w.write('a.txt', 'one\nTWO\n');
  a.tell('PostToolUse', said('post_tool_use'));
  assert.equal(a.last().agent, 'cursor');
  assert.equal(a.last().description, 'Grok Build: search_replace a.txt');

  // It passes on what the hooks say, as its guide tells, so its edits can be held.
  const other = a.other('s2');
  const read = { tool_name: 'Read', tool_input: { file_path: w.path('a.txt') }, tool_use_id: 'r' };
  other.tell('PostToolUse', read);
  input.old_string = 'TWO';
  input.new_string = '2';
  a.tell('PreToolUse', { ...said('pre_tool_use'), tool_use_id: 't2' });
  w.write('a.txt', 'one\n2\n');
  a.tell('PostToolUse', { ...said('post_tool_use'), tool_use_id: 't2' });
  const late = { ...said('pre_tool_use'), tool_use_id: 't3', sessionId: 's2' };
  late.tool_input = { file_path: w.path('a.txt'), old_string: '2', new_string: 'two' };
  const { hookSpecificOutput } = JSON.parse(other.tell('PreToolUse', late));
  assert.equal(hookSpecificOutput.permissionDecision, 'deny');
  assert.match(hookSpecificOutput.permissionDecisionReason, /another agent/);
});

check('a program that also runs the hooks of another is heard once', (a) => {
  const { w } = a;
  const own = new Agent(w, 'copilot');
  const fields = {
    tool_name: 'bash',
    tool_input: { command: 'make' },
    timestamp: '2026-12-26T00:00:00Z',
  };
  for (const event of ['PreToolUse', 'PostToolUse']) {
    a.tell(event, fields);
    own.tell(event, fields);
    w.write('a.txt', 'a\n');
  }
  assert.equal(a.steps().length, 1);
  assert.equal(a.last().agent, 'copilot');

  // Copilot 1.0 numbers its tools and gives both the same.
  fields.tool_use_id = 'call_1';
  for (const event of ['PreToolUse', 'PostToolUse']) {
    a.tell(event, fields);
    own.tell(event, fields);
    w.write('b.txt', 'b\n');
  }
  assert.equal(a.steps().length, 2);
  assert.equal(a.last().overlaps, undefined);
});

check('Grok Build, once Cursor, has names of its own for the same things', (a) => {
  const { w } = a;
  a.name = 'cursor';
  const said = {
    session_id: undefined,
    prompt_id: undefined,
    cwd: undefined,
    conversation_id: 'c1',
    generation_id: 'g1',
    workspace_roots: [windows ? `/${w.dir.replaceAll('\\', '/')}` : w.dir],
    tool_name: 'Shell',
    tool_input: { command: 'npm test' },
    tool_use_id: 't1',
  };
  a.tell('beforeSubmitPrompt', { ...said, prompt: 'x' });
  a.tell('preToolUse', said);
  w.write('a.txt', 'a\n');
  a.tell('postToolUse', said);
  assert.equal(a.last().description, 'Grok Build: Run npm');
  assert.equal(a.last().session, 'c1');
  assert.equal(a.last().turn, 'g1');
});

check('commands are not kept, as they can hold a password', (a) => {
  a.run((w) => w.write('a.txt', 'a\n'), {
    command: 'KEY=hunter2 curl -u me:hunter2 x',
  });
  assert.equal(a.last().description, 'Claude Code: Run curl');
  const store = a.w.path('.snapshots/store');
  const names = ['agents', 'records'].map((name) => path.join(store, name));
  for (const record of fs.readdirSync(path.join(store, 'snapshots'))) {
    names.push(path.join(store, 'snapshots', record));
  }
  for (const name of names.filter((name) => fs.existsSync(name))) {
    assert.ok(!fs.readFileSync(name).includes('hunter2'), name);
  }
});

check('an agent in a folder of the project uses the same store', (a) => {
  const { w } = a;
  fs.mkdirSync(w.path('.git'));
  w.write('packages/x/package.json', '{}');
  const cwd = w.path('packages/x');
  const fields = {
    cwd,
    tool_name: 'Write',
    tool_input: { file_path: 'a.txt' },
    tool_use_id: '1',
  };
  a.tell('PreToolUse', fields);
  w.write('packages/x/a.txt', 'a\n');
  a.tell('PostToolUse', fields);
  assert.deepEqual(a.last().files, ['packages/x/a.txt']);
  assert.equal(w.exists('packages/x/.snapshots'), false);
});

check('an agent that left the project is still followed', (a, t) => {
  const { w } = a;
  const away = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-away-'));
  t.after(() => fs.rmSync(away, { recursive: true, force: true }));
  const fields = { tool_name: 'Bash', tool_input: {}, tool_use_id: '1' };
  const env = { CLAUDE_PROJECT_DIR: w.dir };
  a.tell('PreToolUse', fields);
  w.write('a.txt', 'a\n');
  a.tell('PostToolUse', { ...fields, cwd: away }, env);
  assert.deepEqual(a.last().files, ['a.txt']);
  assert.deepEqual(fs.readdirSync(away), []);
});

test('hooks do nothing in a project that was not set up', (t) => {
  const a = new Agent(workspace(t));
  fs.mkdirSync(a.w.path('.git'));
  a.before('Bash', { command: 'make' })();
  assert.equal(a.w.exists('.snapshots'), false);
});

check('a worktree of the project has steps of its own', (a) => {
  const { w } = a;
  const git = (...args) => {
    const who = ['-c', 'user.name=t', '-c', 'user.email=t@example.com'];
    const { status, stderr } = spawnSync('git', [...who, ...args], {
      cwd: w.dir,
      encoding: 'utf8',
    });
    assert.equal(status, 0, stderr);
  };
  git('init', '-q');
  git('add', 'package.json');
  git('commit', '-qm', 'x');
  git('worktree', 'add', '-q', '.claude/worktrees/one');
  const cwd = w.path('.claude/worktrees/one');
  const fields = { cwd, tool_name: 'Bash', tool_input: {}, tool_use_id: '1' };
  a.tell('PreToolUse', fields);
  w.write('.claude/worktrees/one/a.txt', 'a\n');
  a.tell('PostToolUse', fields);
  assert.equal(a.steps().length, 0);
  assert.ok(w.exists('.claude/worktrees/one/.snapshots'));
});

check('steps are found from a folder that looks like a project', (a) => {
  const { w } = a;
  w.write('app/package.json', '{}');
  a.run(() => w.write('app/a.txt', 'a\n'));
  const [file, ...first] = w.engine.command;
  const run = (...args) =>
    JSON.parse(
      spawnSync(file, [...first, 'agent', ...args], {
        ...w.options({}),
        cwd: w.path('app'),
      }).stdout,
    );
  assert.equal(run('steps').steps.length, 1);
  assert.deepEqual(run('undo', 'last').changes.deleted, ['app/a.txt']);
});

check('a hook that fails says so and does not stop the agent', (a) => {
  const { w } = a;
  w.write('.snapshots', 'a file where the folder should be');
  const fields = { tool_name: 'Bash', tool_input: {}, tool_use_id: '1' };
  const said = JSON.parse(a.tell('PreToolUse', fields));
  assert.match(said.systemMessage, /could not save/);
  a.name = 'copilot';
  assert.match(a.tell('PreToolUse', fields), /^CodeLapse could not/);
});

// ---- Setup ----

const bare = (name, body) =>
  test(name, (t) => body(new Agent(workspace(t)), t));

/** A folder with this program under its usual name, for the PATH. */
function onPath(w, t) {
  const bin = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-bin-'));
  t.after(() => fs.rmSync(bin, { recursive: true, force: true }));
  const name = windows ? 'codelapse.exe' : 'codelapse';
  fs.copyFileSync(program.command[0], path.join(bin, name));
  const key = Object.keys(process.env).find((k) => /^path$/i.test(k)) ?? 'PATH';
  w.env = { [key]: `${bin}${path.delimiter}${process.env[key]}` };
}

bare('Grok Build can be set up by its new name and by its old one', (a, t) => {
  const { w } = a;
  onPath(w, t);
  for (const name of ['grok', 'cursor', 'grok,cursor']) {
    const { results } = w.ok('agent', 'setup', name);
    assert.equal(results[0].file, '.cursor/hooks.json');
    assert.match(results[0].note, /Grok Build/);
    const hooks = w.read('.cursor/hooks.json');
    assert.equal(hooks.match(/codelapse agent hook cursor/g).length, 5);
    assert.ok(!hooks.includes('grok'));
  }
  w.ok('agent', 'remove', 'grok');
  assert.ok(!w.exists('.cursor/hooks.json') || !w.read('.cursor/hooks.json').includes('codelapse'));
});

bare('setup adds hooks, once, and keeps everything else', (a, t) => {
  const { w } = a;
  onPath(w, t);
  const mine = {
    permissions: { allow: ['Bash(ls)'] },
    hooks: {
      PreToolUse: [
        { matcher: 'Bash', hooks: [{ type: 'command', command: 'mine' }] },
      ],
      SessionStart: [{ hooks: [{ type: 'command', command: 'hello' }] }],
    },
  };
  const file = '.claude/settings.local.json';
  w.write(file, JSON.stringify(mine));
  const setup = () =>
    w.ok('agent', 'setup', 'all').results.map((result) => result.action);
  assert.deepEqual(setup(), Array(4).fill('installed'));
  const first = JSON.parse(w.read(file));
  assert.equal(first.hooks.PreToolUse.length, 2);
  assert.deepEqual(first.permissions, mine.permissions);
  assert.deepEqual(setup(), Array(4).fill('unchanged'));

  const { results } = w.ok('agent', 'remove', 'all');
  assert.deepEqual(
    results.map((result) => result.action),
    Array(4).fill('removed'),
  );
  assert.deepEqual(JSON.parse(w.read(file)), mine);
  for (const { file: other } of results.slice(1)) {
    assert.equal(w.exists(other), false, other);
  }
});

bare('setup warns when few snapshots are kept', (a, t) => {
  const { w } = a;
  onPath(w, t);
  assert.equal(w.ok('agent', 'setup', 'codex').warning, undefined);
  w.config({ maxSnapshots: 50 });
  assert.match(w.ok('agent', 'setup', 'codex').warning, /keeps 50 snapshots/);
});

bare('setup changes nothing it does not understand', (a, t) => {
  const { w } = a;
  onPath(w, t);
  const fails = (name, reason) => {
    const { code, out } = w.run(['agent', 'setup', name]);
    assert.equal(code, 1);
    assert.match(out.error, reason);
  };
  w.write('.cursor/hooks.json', '{ // mine\n}');
  fails('cursor', /Correct the file/);
  assert.equal(w.read('.cursor/hooks.json'), '{ // mine\n}');
  w.write('.codex/hooks.json', '{"hooks":[]}');
  fails('codex', /does not look like/);
  fails('vim', /Unknown agent/);
  if (!windows) {
    fs.symlinkSync(os.tmpdir(), w.path('.claude'));
    fails('claude', /is a link/);
  }
});

bare('setup wants this version on the PATH', (a) => {
  a.w.env = { PATH: windows ? process.env.SystemRoot + '\\System32' : '/nowhere' };
  const { code, out } = a.w.run(['agent', 'setup', 'claude']);
  assert.equal(code, 1);
  assert.match(out.error, /npm install/);
  assert.equal(a.w.exists('.claude'), false);
});
