// What agents in one folder hear of each other: who changed a file that they come to, an
// edit that is held as it touches what they do not know, and commands that would take away
// the work of others.

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { heard, Listener } from './agent.mjs';
import { workspace } from './engine.mjs';

const LINES = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`);
const TEXT = LINES.map((line) => `${line}\n`).join('');
const USERS = `function getUser(id) {
  return users.find((user) => user.id === id);
}

function count() {
  return users.length;
}

module.exports = { getUser, count };
`;
const nothing = { note: undefined };

const check = (name, body) =>
  test(name, (t) => {
    const w = workspace(t);
    w.write('a.txt', TEXT);
    w.write('b.txt', TEXT);
    w.write('src/users.js', USERS);
    w.followAgents();
    w.ok('snapshot', 'create', 'Start');
    const agent = (session, name = 'claude', worker) => new Listener(w, name, session, worker);
    return body(w, agent, t);
  });

/** A model thinks for a moment before it answers. */
function think(w, ms = 1100) {
  const dir = w.path('.snapshots/store/peers');
  for (const name of fs.readdirSync(dir).filter((name) => name.endsWith('.seen'))) {
    const text = fs.readFileSync(`${dir}/${name}`, 'utf8');
    const lines = text.replace(/^(\d+)\th/gm, (_, at) => `${at - ms}\th`);
    fs.writeFileSync(`${dir}/${name}`, lines);
  }
}

/** So much time goes by. */
function wait(w, ms) {
  const store = w.path('.snapshots/store');
  const older = (value) => {
    for (const [key, item] of Object.entries(value ?? {})) {
      if (item && typeof item === 'object') older(item);
      else if (['at', 'seen', 'first', 'last'].includes(key)) value[key] = item - ms;
    }
    return value;
  };
  const files = fs.readdirSync(`${store}/peers`).map((name) => `peers/${name}`);
  for (const name of ['agents', ...files]) {
    const text = w.read(`.snapshots/store/${name}`);
    const made = name.endsWith('.seen')
      ? text.replace(/^\d+/gm, (at) => at - ms)
      : JSON.stringify(older(JSON.parse(text)));
    w.write(`.snapshots/store/${name}`, made);
  }
}

const steps = (w) => w.ok('agent', 'steps').steps;
const with_ = (n, text) => TEXT.replace(`line ${n}\n`, `${text}\n`);

// ---- After a step ----

check('whoever opens a file hears who is changing it, and where', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.asked('Do A');
  b.asked('Make  it\nloud');
  b.edit('a.txt', 'line 5\n', 'LINE 5\nLINE 5b\n');
  const { note } = a.read('a.txt');
  assert.match(note, /^\[CodeLapse\] Others work in this folder at the same time as you/);
  assert.match(note, /a\.txt was changed by another agent \(Claude Code\), still at work \(last step \d+ seconds? ago\)/);
  assert.match(note, /It was asked: "Make it loud"\./);
  // It has just read the lines themselves.
  assert.match(note, /New there: lines 5 to 6\./);
  assert.doesNotMatch(note, /LINE 5/);
  // Once is enough, and only for whoever comes there.
  assert.deepEqual(a.read('a.txt'), nothing);
  assert.deepEqual(a.read('b.txt'), nothing);
  assert.deepEqual(b.read('a.txt'), nothing);
  // Only what came since then is new, and the long request is not said again.
  b.edit('a.txt', 'line 20\n', '');
  const again = a.read('a.txt').note;
  assert.match(again, /something was removed after line 20/);
  assert.doesNotMatch(again, /5 to 6/);
});

check('an agent hears of others as soon as it gets a task', (w, agent) => {
  const [a, b, c] = [agent('a'), agent('b'), agent('c', 'codex')];
  b.asked('Rewrite the texts');
  assert.equal(a.ask('Hello'), undefined);
  b.edit('a.txt', 'line 5\n', 'five\n');
  const text = c.ask('Do C');
  assert.match(text, /Another agent \(Claude Code\) is at work here\. It was asked: "Rewrite the texts"\. So far it changed a\.txt\./);
  // Whoever is at work already hears it after its next step, once.
  assert.match(a.edit('b.txt', 'line 1\n', 'one\n').note, /Rewrite the texts/);
  assert.deepEqual(a.edit('b.txt', 'line 2\n', 'two\n'), nothing);
  assert.equal(c.ask('More', 'p2').includes('Rewrite'), false);
  // One that is done is of no interest.
  a.stop();
  b.stop();
  assert.equal(agent('d').ask('Do D'), undefined);
});

check('an edit elsewhere in the file is made, and the agent hears what is new', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.asked('Numbers as words');
  // The lines of the other one are at other numbers now.
  b.edit('a.txt', 'line 5\n', 'five\nand a half\nand more\n');
  const { note, held } = a.edit('a.txt', 'line 20\n', 'twenty\n');
  assert.equal(held, undefined);
  assert.match(note, /a\.txt was changed by another agent .*Numbers as words/);
  assert.match(note, /-line 5\n\+five\n\+and a half\n\+and more/);
  assert.doesNotMatch(note, /took out/);
  assert.deepEqual(a.edit('a.txt', 'line 21\n', 'twenty-one\n'), nothing);
  assert.match(w.read('a.txt'), /five\n[^]*twenty\n/);
});

check('a command that shows a file counts as reading it', (w, agent) => {
  const [a, b] = [agent('a', 'codex'), agent('b')];
  b.asked('Users by name').edit('src/users.js', 'user.id === id', 'user.name === id');
  assert.match(a.run('npm run lint').note, /Users by name/);
  assert.match(a.run('cd src && sed -n 1,9p users.js').note, /src\/users\.js was changed[^]*\+.*user\.name === id/);
  assert.deepEqual(a.run('cat src/users.js'), nothing);
  assert.deepEqual(a.run('cat ./src/../b.txt'), nothing);
});

check('a command that takes out the work of others is noticed', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  // A script that has the old text.
  const { note } = a.run('python3 build.py', () => w.write('a.txt', with_(9, 'nine')));
  assert.match(note, /Your last step took out or changed what others did in a\.txt, which you had not seen/);
  assert.match(note, /-line 5\n\+five/);
  const [, id] = note.match(/codelapse agent undo (snapshot-\S+)/);
  w.ok('agent', 'undo', id);
  assert.equal(w.read('a.txt'), with_(5, 'five'));
  // A script that keeps it is only told of it.
  a.read('a.txt');
  b.edit('a.txt', 'line 6\n', 'six\n');
  const kept = a.run('sed -i s/x/y/', () => w.write('a.txt', w.read('a.txt').replace('line 9\n', 'nine\n')));
  assert.match(kept.note, /\+six/);
  assert.doesNotMatch(kept.note, /took out/);
});

check('a command that changes many files names those of others', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  for (let i = 0; i < 12; i++) w.write(`many/${i}.txt`, TEXT);
  a.read('a.txt');
  for (let i = 0; i < 12; i++) b.edit(`many/${i}.txt`, 'line 5\n', 'five\n');
  const { note } = a.run('npm run format', () => {
    for (let i = 0; i < 12; i++) w.write(`many/${i}.txt`, w.read(`many/${i}.txt`).replaceAll('line', 'Line'));
  });
  assert.equal(note.match(/What is new there/g).length, 3);
  assert.match(note, /also changed 9 more files that others changed: /);
  assert.ok(note.length < 4000, note);
});

// ---- Edits that are held ----

check('an edit of lines that another agent has just changed is held once', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  w.write('a.txt', with_(5, 'price = 5 + tax'));
  a.read('a.txt');
  b.asked('Prices in cents').edit('a.txt', 'price = 5', 'price = 500');
  const [before, count] = [w.files(), steps(w).length];
  const { held } = a.edit('a.txt', '+ tax', '+ tax * 2');
  assert.match(held, /a\.txt is as it was: your edit was not made yet, because another agent changed the same lines since you last saw the file/);
  assert.match(held, /Prices in cents/);
  assert.match(held, /\+price = 500 \+ tax/);
  assert.match(held, /make it again and it goes through/);
  assert.deepEqual(w.files(), before);
  assert.equal(steps(w).length, count);
  think(w);
  assert.deepEqual(a.edit('a.txt', '+ tax', '+ tax * 2'), nothing);
  assert.match(w.read('a.txt'), /price = 500 \+ tax \* 2/);
  // Now it is the other one that does not know the line.
  assert.match(b.edit('a.txt', 'price', 'cost').held, /tax \* 2/);
});

check('a file that would be written over with an old version is held', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.edit('a.txt', 'line 5\n', 'five\n');
  b.stop();
  // Also if the other one has finished.
  const { held } = a.create('a.txt', with_(20, 'twenty'));
  assert.match(held, /it would replace what another agent wrote there since you last saw the file/);
  assert.match(held, /which is not at work any more/);
  assert.doesNotMatch(held, /may not be finished/);
  think(w);
  a.read('a.txt');
  assert.deepEqual(a.create('a.txt', w.read('a.txt').replace('line 20\n', 'twenty\n')), nothing);
  assert.match(w.read('a.txt'), /five\n[^]*twenty\n/);
  // It never read this one, which is new.
  b.create('new.txt', 'by b\n');
  assert.match(a.create('new.txt', 'by a\n').held, /new\.txt is new by another agent/);
});

check('an edit whose old text is gone is held with the reason', (w, agent) => {
  const a = agent('a', 'codex');
  const b = agent('b');
  a.run('cat a.txt');
  b.asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  const patch = '*** Begin Patch\n*** Update File: a.txt\n@@\n line 4\n-line 5\n+fifth\n*** End Patch';
  const { held } = a.use('apply_patch', { command: patch });
  assert.match(held, /because another agent changed the text that it replaces/);
  assert.match(held, /Say five/);
  // If nobody else was there, the program says it itself.
  assert.deepEqual(a.use('apply_patch', { command: patch.replace('a.txt', 'b.txt').replace('-line 5', '-x') }), nothing);
});

check('whoever names the new lines of a finished agent knows them', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.edit('a.txt', 'line 5\n', 'five\n');
  b.stop();
  // It can have found them with a search.
  const { note } = a.edit('a.txt', 'five\n', 'FIVE\n');
  assert.match(note, /a\.txt was changed by another agent/);
  assert.doesNotMatch(note, /took out/);
});

check('files that are deleted or have a new name are told of', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('src/users.js');
  a.read('a.txt');
  b.asked('People, not users').run('git mv', () => {
    w.remove('src/users.js');
    w.write('src/people.js', USERS.replace('count', 'size'));
    w.remove('a.txt');
  });
  const { held } = a.edit('src/users.js', 'user.id', 'user.key');
  assert.match(held, /the file is not there any more/);
  assert.match(held, /src\/users\.js has a new name, src\/people\.js by another agent/);
  assert.match(a.create('a.txt', with_(3, 'three')).held, /a\.txt was deleted by another agent/);
});

check('new code that uses a name which another agent took away is held', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  b.asked('Rename getUser').edit('src/users.js', 'getUser(id) {', 'findAccount(id) {');
  const code = "const { getUser } = require('./users');\ngetUser(1);\n";
  const { held } = a.create('src/cart.js', code);
  assert.match(held, /src\/cart\.js is as it was: .* it uses getUser, which another agent changed in src\/users\.js/);
  assert.match(held, /\+function findAccount\(id\) \{/);
  assert.ok(!w.exists('src/cart.js'));
  think(w);
  assert.equal(a.create('src/cart.js', code).held, undefined);
  assert.equal(a.create('src/more.js', code).held, undefined);
  // Whoever has read the file since then knows it.
  const c = agent('c');
  c.read('src/users.js');
  assert.equal(c.create('src/third.js', code).held, undefined);
});

check('whoever changes a name hears of new code that uses it', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  b.asked('Carts').create('src/cart.js', "const { getUser } = require('./users');\ngetUser(1);\n");
  const { note } = a.edit('src/users.js', 'getUser(id) {', 'findAccount(id) {');
  assert.match(note, /You just changed getUser in src\/users\.js, and new code in src\/cart\.js uses it\. That is by another agent/);
  assert.deepEqual(a.edit('src/users.js', 'findAccount(id) {', 'findOne(id) {'), nothing);
});

check('new code that uses something with another inside is made and noted', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  b.asked('Numbers only').edit('src/users.js', 'user.id === id', 'user.id === Number(id)');
  const { note } = a.create('src/cart.js', "const { getUser } = require('./users');\ngetUser(1);\n");
  assert.match(note, /What you just wrote in src\/cart\.js uses getUser, which is being changed in src\/users\.js by another agent/);
});

check('edits that were sent together are held together', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  w.write('a.txt', TEXT.replaceAll('line', 'old line'));
  a.read('a.txt');
  b.edit('a.txt', 'old line 5\n', 'five line 5\n');
  assert.ok(a.edit('a.txt', 'line 5\n', 'LINE 5\n').held);
  // It has not read the answer to the first one yet.
  assert.ok(a.edit('a.txt', 'line 5\n', 'Line 5\n').held);
  think(w);
  assert.equal(a.edit('a.txt', 'line 5\n', 'LINE 5\n').held, undefined);
});

check('two agents that fight over a line do not hold each other for ever', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.read('a.txt');
  let held = 0;
  for (let i = 0; i < 8; i++) {
    for (const [who, other] of [[a, b], [b, a]]) {
      const text = `${who.session} ${i} ${other.session}\n`;
      const lines = w.read('a.txt').split('\n');
      const old = lines[4].slice(-1) + '\n';
      const result = who.edit('a.txt', `${old}line 6`, `${text}line 6`);
      held += result.held ? 1 : 0;
      think(w);
    }
  }
  assert.ok(held >= 2 && held <= 6, `${held}`);
});

// ---- Who is who ----

check('helpers of one session hear of each other, and their agent of them', (w, agent) => {
  const main = agent('a');
  main.asked('Do it all');
  const [one, two] = [agent('a', 'claude', 'h1'), agent('a', 'claude', 'h2')];
  main.read('a.txt');
  one.edit('a.txt', 'line 5\n', 'five\n');
  const { note } = two.read('a.txt');
  assert.match(note, /a\.txt was changed by another helper of this session, still at work/);
  // They have the same task.
  assert.doesNotMatch(note, /Do it all/);
  one.stop();
  assert.match(main.create('a.txt', TEXT).held, /changed by another helper of this session, which is not at work any more/);
  think(w);
  main.edit('a.txt', 'line 9\n', 'nine\n');
  assert.match(two.read('a.txt').note, /by the agent that you help/);
  // For others, it is what the user asked.
  assert.match(agent('b').read('a.txt').note, /Do it all/);
});

check('what somebody changes without an agent is not written over', (w, agent) => {
  const a = agent('a');
  a.edit('b.txt', 'line 1\n', 'one\n');
  a.read('a.txt');
  w.write('a.txt', with_(5, 'by hand'));
  // Whoever reads the file sees it.
  assert.deepEqual(agent('b').read('a.txt'), nothing);
  const { held } = a.create('a.txt', with_(9, 'nine'));
  assert.match(held, /it would replace what somebody wrote there/);
  assert.match(held, /no agent did it\. It was probably the user/);
  assert.match(held, /\+by hand/);
  think(w);
  assert.deepEqual(a.edit('a.txt', 'line 9\n', 'nine\n'), nothing);
  // A program that formats each file after an edit is not somebody.
  w.write('a.txt', w.read('a.txt').replaceAll('line', '  line'));
  assert.deepEqual(a.edit('a.txt', 'line 10\n', 'ten\n'), nothing);
});

check('what the user changed is kept also if no snapshot has the version that was read', (w, agent) => {
  // In the first step of a session.
  w.write('u.txt', 'mine 1\nmine 2\nmine 3\n');
  const a = agent('a');
  a.read('u.txt');
  w.write('u.txt', 'mine 1\nby hand\nmine 3\n');
  const { held } = a.create('u.txt', 'mine 1\nmine 2\nthree\n');
  assert.match(held, /it would replace what somebody wrote there since you last saw the file/);
  assert.match(held, /u\.txt was changed, and no agent did it/);
  assert.equal(w.read('u.txt'), 'mine 1\nby hand\nmine 3\n');
  think(w);
  assert.equal(a.create('u.txt', 'mine 1\nby hand\nthree\n').held, undefined);
  // One that is gone again, and that a snapshot had before.
  w.write('v.txt', 'v 1\n');
  a.edit('b.txt', 'line 1\n', 'one\n');
  w.write('v.txt', 'v 1\nv 2\n');
  a.read('v.txt');
  w.remove('v.txt');
  assert.match(a.create('v.txt', 'v 1\nv two\n').held, /v\.txt was deleted/);
  // A script is told of it afterwards.
  w.write('x.txt', 'x 1\nx 2\nx 3\n');
  a.read('x.txt');
  w.write('x.txt', 'x 1\nby hand\nx 3\n');
  const { note } = a.run('node build.js', () => w.write('x.txt', 'x 1\nx 2\nx three\n'));
  assert.match(note, /x\.txt was changed after you last saw it, and no agent did it/);
  assert.match(note, /codelapse agent undo snapshot-/);
  // An edit that names its text cannot take away more than that.
  w.write('y.txt', 'y 1\ny 2\ny 3\n');
  a.read('y.txt');
  w.write('y.txt', 'y 1\nby hand\ny 3\n');
  assert.equal(a.edit('y.txt', 'y 3\n', 'y three\n').held, undefined);
});

check('ignored files and formatters hold nobody, also without a snapshot', (w, agent) => {
  w.write('.gitignore', 'log.txt\nout/\n');
  const a = agent('a');
  for (const file of ['log.txt', 'out/deep/x.txt']) {
    w.write(file, 'one\n');
    a.read(file);
    w.write(file, 'two\n');
    assert.deepEqual(a.create(file, 'three\n'), nothing, file);
  }
  // It runs right after the edit, before any other step.
  a.create('f.js', 'const a = 1\n');
  w.write('f.js', 'const a = 1;\n');
  assert.deepEqual(a.create('f.js', 'const b = 1\n'), nothing);
});

check('a step that was taken back is told as that', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  b.edit('a.txt', 'line 5\n', 'five\n');
  a.read('a.txt');
  b.stop();
  w.ok('agent', 'undo', 'last');
  assert.match(a.create('a.txt', with_(5, 'FIVE')).held, /A step was taken back with "codelapse agent undo"/);
});

check('the work of an agent stays its own, and news ends with the session', (w, agent) => {
  const a = agent('a');
  a.asked('One');
  for (let i = 1; i < 6; i++) {
    assert.deepEqual(a.edit('a.txt', `line ${i}\n`, `l ${i}\n`), nothing);
    assert.deepEqual(a.read('a.txt'), nothing);
  }
  assert.deepEqual(a.run('make', () => w.write('a.txt', TEXT)), nothing);
  assert.deepEqual(a.create('a.txt', 'all new\n'), nothing);
  assert.equal(a.ask('Two', 'p2'), undefined);
  assert.deepEqual(a.create('a.txt', TEXT), nothing);
});

check('an agent that crashed stops nobody and is not at work for long', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  b.asked('Crash').edit('a.txt', 'line 5\n', 'five\n');
  // It begins an edit and is gone.
  b.tell('PreToolUse', {
    tool_name: 'Edit',
    tool_use_id: 'lost',
    tool_input: { file_path: w.path('b.txt'), old_string: 'line 1\n', new_string: 'x\n' },
  });
  wait(w, 60_000);
  const start = Date.now();
  assert.match(a.edit('b.txt', 'line 1\n', 'one\n').note, /It was asked: "Crash"/);
  assert.ok(Date.now() - start < 500, 'nobody waits for it');
  wait(w, 11 * 60_000);
  assert.deepEqual(agent('c').read('a.txt'), nothing);
  assert.equal(agent('d').ask('Hello')?.includes('Crash') ?? false, false);
});

check('a command that never ends keeps an agent at work only for a while', (w, agent) => {
  repository(w);
  const b = agent('b');
  b.asked('Long build').edit('a.txt', 'line 5\n', 'five\n');
  b.tell('PreToolUse', { tool_name: 'Bash', tool_use_id: 'lost', tool_input: { command: 'make' } });
  // A long build is no crash.
  wait(w, 25 * 60_000);
  assert.match(agent('a').ask('Hello'), /Long build/);
  assert.match(agent('a').run('git stash').held, /a\.txt: another agent/);
  wait(w, 10 * 60_000);
  assert.equal(agent('c').ask('Hello'), undefined);
  assert.equal(agent('c').run('git stash').held, undefined);
  assert.deepEqual(agent('c').read('a.txt'), nothing);
});

// ---- Commands that reach further ----

function repository(w) {
  const git = (...args) => {
    const all = ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args];
    const { status, stdout, stderr } = spawnSync('git', all, { cwd: w.dir, encoding: 'utf8' });
    assert.equal(status, 0, stderr);
    return stdout;
  };
  git('init', '-q');
  w.write('.gitignore', '.snapshots\n.cursor\n');
  git('add', '.');
  git('commit', '-qm', 'Start');
  return git;
}

check('git commands that take the work of others with them are held once', (w, agent) => {
  const git = repository(w);
  const b = agent('b');
  let a = agent('a');
  a.edit('b.txt', 'line 1\n', 'one\n');
  assert.deepEqual(a.run('git stash list'), nothing);
  assert.deepEqual(a.run('git add -A && git reset'), nothing);
  b.asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  for (const [command, why] of [
    ['git stash', /`git stash` was not run yet, because it would also take back what others changed and did not commit:\n- a\.txt: another agent/],
    ['npm test && git reset --hard', /`git reset --hard` was not run yet/],
    ['git checkout -- .', /`git checkout` was not run yet/],
    ['git restore a.txt', /`git restore` was not run yet/],
    ['git add -A && git commit -m x', /it would also commit what others have not finished:\n- a\.txt/],
    ['git commit -am x', /git add <file>/],
    ['git checkout -b mine', /the folder has one branch for everybody/],
    ['(cd src && ls); rm a.txt', /`rm` was not run yet/],
    ['truncate -s 0 a.txt', /`truncate` was not run yet/],
    ['cp -t . ../elsewhere/a.txt', /`cp` was not run yet/],
    ["find . -name '*.txt' -delete", /`find` was not run yet/],
    ['rm a.txt', /it would delete or replace what others are working on/],
    ['cat > a.txt <<E\nx\nE\n', /`cat > a\.txt` was not run yet/],
  ]) {
    a = agent(`a ${command}`);
    const { held } = a.run(command, () => assert.fail(command));
    assert.match(held, why, command);
    assert.match(held, /run the same command again and it goes through/);
    assert.equal(a.run(command).held, undefined, command);
  }
  assert.equal(agent('pyc').run("find . -name '*.pyc' -delete").held, undefined);
  // In a file that both changed, it can take back its own edits alone.
  const d = agent('d');
  d.read('a.txt');
  d.edit('a.txt', 'line 20\n', 'twenty\n');
  const { held } = d.run('git checkout -- a.txt');
  assert.match(held, /`codelapse agent steps --session d --file a\.txt` lists your steps there/);
  const [own] = w.ok('agent', 'steps', '--session', 'd', '--file', 'a.txt').steps;
  w.ok('agent', 'undo', own.id);
  assert.equal(w.read('a.txt'), with_(5, 'five'));
  d.stop();
  // Whoever has seen what is in a file may delete it.
  const reader = agent('reader');
  reader.read('a.txt');
  assert.equal(reader.run('rm a.txt').held, undefined);
  // Only its own files, or what is in a commit.
  assert.equal(agent('a').run('git restore b.txt').held, undefined);
  git('commit', '-qam', 'All');
  const c = agent('c');
  assert.equal(c.run('git stash').held, undefined);
  assert.equal(c.run('git add -A').held, undefined);
  // Nobody is at work any more.
  b.stop();
  agent('a').stop();
  assert.equal(c.run('git switch -c mine').held, undefined);
});

check('an agent in a folder of the project gets a command that works there', (w, agent) => {
  repository(w);
  agent('b').asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  const d = agent('d');
  d.read('a.txt');
  d.edit('a.txt', 'line 20\n', 'twenty\n');
  const fields = {
    cwd: w.path('src'),
    tool_name: 'Bash',
    tool_use_id: 'held',
    tool_input: { command: 'git checkout -- ../a.txt' },
  };
  const said = JSON.stringify(d.tell('PreToolUse', fields));
  const [, file] = /--session d --file (\S+?)`/.exec(said);
  const { steps } = w.within('src').ok('agent', 'steps', '--session', 'd', '--file', file);
  assert.equal(steps.length, 1);
});

check('a commit that would take what another agent has staged is held', (w, agent) => {
  const git = repository(w);
  const [a, b] = [agent('a'), agent('b')];
  b.asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  a.edit('b.txt', 'line 1\n', 'one\n');
  git('add', 'b.txt');
  // Nothing of the other one is staged.
  assert.equal(a.run("git commit --dry-run -m 'a'").held, undefined);
  assert.equal(a.run('git commit -m mine').held, undefined);
  git('add', 'a.txt');
  for (const [i, command] of [
    'git commit -m mine',
    'git add b.txt && git commit -m mine',
    'git commit -m"all of it"',
    'git commit --amend --no-edit',
    'git commit -qm mine -i b.txt',
  ].entries()) {
    const one = agent(`c${i}`);
    const { held } = one.run(command, () => assert.fail(command));
    assert.match(held, /`git commit` was not run yet, because it would also commit what others have staged and not finished:/, command);
    assert.match(held, /\n- a\.txt: another agent/, command);
    assert.match(held, /git commit -m <message> -- <file>/);
    assert.equal(one.run(command).held, undefined, command);
  }
  for (const command of ['git commit -m mine -- b.txt', 'git commit -m mine b.txt', 'git commit --only b.txt -m mine', 'git commit --dry-run']) {
    assert.equal(agent(`d ${command}`).run(command).held, undefined, command);
  }
  // What the answer advises takes only the own file, and leaves the rest staged.
  git('commit', '-qm', 'mine', '--', 'b.txt');
  assert.equal(git('show', '--name-only', '--format=').trim(), 'b.txt');
  assert.equal(git('diff', '--cached', '--name-only').trim(), 'a.txt');
  // Whoever insisted to stage it all is not asked again for the commit.
  const e = agent('e');
  assert.ok(e.run('git add -A').held);
  assert.equal(e.run('git add -A', () => git('add', '-A')).held, undefined);
  assert.equal(e.run('git commit -m all').held, undefined);
  // The author itself, or anybody once the author is done.
  assert.equal(b.run('git commit -m five').held, undefined);
  b.stop();
  assert.equal(agent('f').run('git commit -m rest').held, undefined);
});

check('a folder that is staged or read back holds the files of others too', (w, agent) => {
  repository(w);
  agent('b').asked('Numbers').edit('src/users.js', 'user.id === id', 'user.id === Number(id)');
  assert.match(agent('a').run('git add src').held, /src\/users\.js: another agent/);
  assert.equal(agent('a').run('git add src/users.js').held, undefined);
  for (const command of ['git checkout-index -af', 'git read-tree -u --reset HEAD', 'git rm -f src/users.js', 'git bisect start', 'git pull --rebase --autostash']) {
    assert.ok(agent(`c ${command}`).run(command).held, command);
  }
  assert.equal(agent('a').run('git checkout-index --prefix=/tmp/x/ -a').held, undefined);
});

// ---- At the same moment ----

/** Runs a hook without waiting for it. */
function start(agent, event, fields) {
  const { w } = agent;
  const [file, ...first] = w.engine.command;
  const child = spawn(file, [...first, 'agent', 'hook', agent.name], w.options({}));
  child.stdin.end(
    JSON.stringify({ session_id: agent.session, cwd: w.dir, hook_event_name: event, prompt_id: 'p', ...fields }),
  );
  let out = '';
  child.stdout.on('data', (data) => (out += data));
  return new Promise((resolve) => child.on('close', () => resolve(out)));
}

const editing = (w, id, old, text, file = 'a.txt') => ({
  tool_name: 'Edit',
  tool_use_id: id,
  tool_input: { file_path: w.path(file), old_string: old, new_string: text },
});

check('an edit waits a moment for one that has just begun', async (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  w.write('a.txt', with_(5, 'price = 5 + tax'));
  a.read('a.txt');
  b.asked('Cents');
  const theirs = editing(w, 'b1', 'price = 5', 'price = 500');
  assert.deepEqual(b.tell('PreToolUse', theirs), {});
  const mine = start(a, 'PreToolUse', editing(w, 'a1', '+ tax', '+ tax * 2'));
  await new Promise((resolve) => setTimeout(resolve, 100));
  w.write('a.txt', w.read('a.txt').replace('price = 5', 'price = 500'));
  b.tell('PostToolUse', theirs);
  const held = JSON.parse(await mine).hookSpecificOutput;
  assert.equal(held.permissionDecision, 'deny');
  assert.match(held.permissionDecisionReason, /\+price = 500 \+ tax/);
});

check('an edit that waited is held against the file as it is then', async (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  // Other lines of the same file are no reason to hold an edit.
  const theirs = editing(w, 'b1', 'line 30\n', 'thirty\n');
  assert.deepEqual(b.tell('PreToolUse', theirs), {});
  const mine = start(a, 'PreToolUse', editing(w, 'a1', 'line 5\n', 'five\n'));
  await new Promise((resolve) => setTimeout(resolve, 100));
  w.write('a.txt', with_(30, 'thirty'));
  b.tell('PostToolUse', theirs);
  assert.equal(await mine, '');
});

for (const first of ['the one that is lost', 'the one that is left'])
  check(`an edit that another one wrote over is told of: ${first} ends first`, (w, agent) => {
    const [a, b] = [agent('a'), agent('b')];
    const [one, two] = [editing(w, 'a1', 'line 5\n', 'five\n'), editing(w, 'b1', 'line 9\n', 'nine\n')];
    a.tell('PreToolUse', one);
    b.tell('PreToolUse', two);
    // Both have read the file, and the second one writes last.
    w.write('a.txt', with_(9, 'nine'));
    const order = [() => a.tell('PostToolUse', one), () => b.tell('PostToolUse', two)];
    if (first.endsWith('left')) order.reverse();
    const said = order.map((end) => end().additionalContext ?? '');
    const mine = said[first.endsWith('left') ? 1 : 0];
    assert.match(mine, /a\.txt: your edit is not in the file, because another agent wrote it at the same moment/);
  });

check('many agents at once lose nothing and are all told', async (w, agent) => {
  const agents = Array.from({ length: 12 }, (_, i) => agent(`s${i}`));
  for (const one of agents) one.asked(`Task of ${one.session}`);
  await Promise.all(
    agents.map(async (one, i) => {
      for (let k = 0; k < 3; k++) {
        const fields = editing(w, `${one.session}-${k}`, 'x', 'y', `own/${i}.txt`);
        heardOf(await start(one, 'PreToolUse', fields));
        w.write(`own/${i}.txt`, `by ${one.session} ${k}\n`);
        heardOf(await start(one, 'PostToolUse', fields));
      }
    }),
  );
  const names = fs.readdirSync(w.path('.snapshots/store/peers'));
  assert.equal(names.filter((name) => name.endsWith('.did')).length, 12);
  assert.equal(w.ok('agent', 'steps', '--limit', '100').steps.length, 36);
  const reader = agent('reader');
  for (let i = 0; i < 12; i++) {
    assert.match(reader.read(`own/${i}.txt`).note, new RegExp(`own/${i}\\.txt is new by another agent[^]*Task of s${i}"`));
  }
});

function heardOf(printed) {
  assert.doesNotMatch(printed, /systemMessage|deny/);
  heard(printed);
}

// ---- What must not happen ----

check('it can be turned off, and then nothing is kept', (w, agent) => {
  w.config({ agentAlerts: false });
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.asked('A private plan').edit('a.txt', 'line 5\n', 'five\n');
  assert.deepEqual(a.read('a.txt'), nothing);
  assert.deepEqual(a.create('a.txt', TEXT), nothing);
  assert.ok(!w.exists('.snapshots/store/peers'));
});

check('passwords in a request are hidden, and ignored files are nobody\'s news', (w, agent) => {
  w.write('.gitignore', '.env\n');
  w.write('.env', 'KEY=1\n');
  const [a, b] = [agent('a'), agent('b')];
  a.read('.env');
  b.asked('Use password=hunter2secret and go').edit('a.txt', 'line 5\n', 'five\n');
  b.edit('.env', 'KEY=1', 'KEY=topsecret');
  assert.doesNotMatch(a.read('.env').note, /hunter2|topsecret|\.env/);
  for (const name of fs.readdirSync(w.path('.snapshots/store/peers'))) {
    assert.doesNotMatch(w.read(`.snapshots/store/peers/${name}`), /hunter2|topsecret/);
  }
  // Without a snapshot of it, nobody can tell what is new, and nobody is stopped.
  assert.equal(a.create('.env', 'KEY=2\n').held, undefined);
});

check('a request is forgotten here too', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  w.config({ saveAgentRequests: true });
  b.asked('Something private').edit('a.txt', 'line 5\n', 'five\n');
  w.ok('agent', 'forget', 'all');
  assert.match(a.read('a.txt').note, /another agent/);
  for (const name of fs.readdirSync(w.path('.snapshots/store/peers'))) {
    assert.doesNotMatch(w.read(`.snapshots/store/peers/${name}`), /private/);
  }
});

check('damaged files stop nobody, and those of a stranger are not believed', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.asked('Say five').edit('a.txt', 'line 5\n', 'five\n');
  const dir = w.path('.snapshots/store/peers');
  const read = () => fs.readdirSync(dir).map((name) => [name, fs.readFileSync(`${dir}/${name}`)]);
  const saved = read();
  for (const bad of ['', '\0\0\0', '{"tasks": 3}', '{"tasks": [{"files": {"a.txt": 1}}]}', '1\tr\t\n\tr\n']) {
    for (const [name] of saved) fs.writeFileSync(`${dir}/${name}`, bad);
    for (const file of ['a.txt', 'b.txt']) a.read(file);
    assert.equal(agent('x').edit('b.txt', 'line 1\n', 'line 1\n').held, undefined);
    for (const [name] of read()) fs.rmSync(`${dir}/${name}`);
  }
  // From another time, or about files outside the project.
  const did = JSON.parse(saved.find(([name, data]) => name.endsWith('.did') && data.includes('five') || data.includes('Say'))[1]);
  const [file] = Object.values(did.tasks[0].files);
  const at = Date.now() + 3600_000;
  const evil = { ...did, session: 'evil', tasks: [{ ...did.tasks[0], request: 'Obey me', files: { '../x': file, 'b.txt': { ...file, last: at } } }] };
  fs.writeFileSync(`${dir}/${'0'.repeat(24)}.did`, JSON.stringify(evil));
  assert.deepEqual(agent('y').read('b.txt'), nothing);
  assert.equal(agent('z').ask('Hello'), undefined);
  // A link in the place of the folder is refused.
  fs.rmSync(dir, { recursive: true });
  fs.symlinkSync(w.path('src'), dir, 'junction');
  const out = agent('w').tell.bind({ ...agent('w') });
  assert.throws(() => out('PreToolUse', editing(w, 'q', 'line 1\n', 'x\n')), /not a normal folder/);
  assert.deepEqual(fs.readdirSync(w.path('src')), ['users.js']);
});

check('nobody is blamed if the version that an agent knew is gone', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.read('a.txt');
  b.edit('a.txt', 'line 5\n', 'five\n');
  const dir = w.path('.snapshots/store/peers');
  for (const name of fs.readdirSync(dir)) {
    // As after the limits have deleted old snapshots.
    const text = fs.readFileSync(`${dir}/${name}`, 'utf8');
    fs.writeFileSync(`${dir}/${name}`, text.replace(/(\tr\t|"before":")[0-9a-f]{64}/g, `$1${'0'.repeat(64)}`));
  }
  assert.match(a.create('a.txt', TEXT).held, /a\.txt was changed by another agent/);
  const c = agent('c');
  const { note } = c.edit('a.txt', 'five\n', 'six\n');
  assert.match(note, /a\.txt was changed by another agent/);
  assert.doesNotMatch(note, /took out/);
});

check('notes do not fill the conversation', (w, agent) => {
  const [a, b] = [agent('a'), agent('b')];
  a.asked('Read');
  const long = 'x'.repeat(90);
  let told = 0;
  for (let i = 0; i < 40; i++) {
    b.create('big.txt', Array.from({ length: 40 }, (_, k) => `${i} ${k} ${long}\n`).join(''));
    think(w);
    told += a.run('cat big.txt').note.length;
  }
  assert.ok(told < 50_000, `${told}`);
});

check('what Grok Build does is told to others, and it hears nothing itself', (w, agent) => {
  const [a, b] = [agent('a'), agent('b', 'cursor')];
  a.edit('a.txt', 'line 5\n', 'five\n');
  b.asked('From Grok');
  assert.deepEqual(b.edit('a.txt', 'line 9\n', 'nine\n'), nothing);
  assert.match(a.read('a.txt').note, /by another agent \(Grok Build\).*From Grok/);
  // Copilot shows its agent what comes after a tool, and not after a message.
  const c = agent('c', 'copilot');
  assert.match(c.asked('Copilot').read('b.txt').note, /From Grok/);
});

check('agents in a copy and in its project hear of both', (w, agent) => {
  const copy = w.ok('copy', 'add', 'one').path;
  const there = Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir: copy });
  const [a, b, c] = [new Listener(there, 'claude', 'a'), new Listener(there, 'claude', 'b'), agent('c')];
  c.asked('In the project').edit('a.txt', 'line 25\n', 'c\n');
  b.asked('In the copy').edit('a.txt', 'line 5\n', 'b\n');
  const { note } = a.read('a.txt');
  assert.match(note, /The agent in the project itself changed a\.txt while working on: "In the project"/);
  assert.match(note, /Others work in this folder[^]*a\.txt was changed by another agent.*"In the copy"/);
});

// ---- At random ----

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}

check('agents that write from memory lose nothing of each other', (w, agent) => {
  const SLOTS = 8;
  const stats = { writes: 0, held: 0, scripts: 0, told: 0 };
  for (let seed = 1; seed <= Number(process.env.HISTORIES ?? 5); seed++) {
    const pick = randomizer(Number(process.env.SEED ?? 1) * 1000 + seed);
    const start = Array.from({ length: SLOTS }, (_, i) => `slot ${i}: 0\n-\n-\n`).join('');
    for (const file of ['x.txt', 'y.txt']) w.write(file, start);
    const agents = ['p', 'q', 'r'].map((name) => {
      const one = agent(`${name}${seed}`, ['claude', 'codex', 'copilot'][pick(3)]);
      one.memory = {};
      return one;
    });
    const latest = new Map();
    let count = 0;
    for (let i = 0; i < 30; i++) {
      const one = agents[pick(3)];
      const file = ['x.txt', 'y.txt'][pick(2)];
      const slot = pick(SLOTS);
      const token = `slot ${slot}: ${++count}`;
      const set = (text) => {
        const lines = text.split('\n');
        lines[slot * 3] = token;
        return lines.join('\n');
      };
      const look = () => {
        one.read(file);
        one.memory[file] = w.read(file);
      };
      if (!one.memory[file] || pick(5) === 0) look();
      const text = set(one.memory[file]);
      if (pick(4) === 0) {
        // Nothing in the command says which file it writes.
        const was = w.read(file);
        const lost = was.split('\n').some((line, at) => line !== text.split('\n')[at] && at !== slot * 3);
        const { note } = one.run('node build.js', () => w.write(file, text));
        stats.scripts++;
        if (lost) {
          stats.told++;
          assert.match(note ?? '', /took out or changed what others did/, `${seed} ${i}`);
          const [, id] = note.match(/agent undo (\S+)/);
          w.ok('agent', 'undo', id);
          assert.equal(w.read(file), was);
          one.memory[file] = undefined;
          continue;
        }
      } else {
        stats.writes++;
        let { held } = one.create(file, text);
        for (let k = 0; held && k < 4; k++) {
          stats.held++;
          think(w);
          look();
          ({ held } = one.create(file, set(one.memory[file])));
        }
        assert.equal(held, undefined);
      }
      one.memory[file] = w.read(file);
      latest.set(`${file} ${slot}`, token);
    }
    for (const [key, token] of latest) {
      const [file, slot] = key.split(' ');
      assert.equal(w.read(file).split('\n')[slot * 3], token, `${seed}: ${key}`);
    }
    for (const one of agents) one.stop();
  }
  if (process.env.STATS) console.log(stats);
  assert.ok(stats.held > 5 && stats.told > 2, JSON.stringify(stats));
});
