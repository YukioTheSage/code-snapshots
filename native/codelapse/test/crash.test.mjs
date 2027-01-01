// Stops the engine at every kind of moment and checks that nothing is lost.
//
// Needs a build made with --features crash-test, named by CODELAPSE_TEST_BIN.
// In it, CODELAPSE_CRASH_AT=n ends the program with exit code 99 at the nth
// crash point, and CODELAPSE_FAIL_AT=n makes the nth write or delete fail.
//
//   CODELAPSE_CRASH_ROUNDS   random restores to stop (default 60)

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { describe, test } from 'node:test';
import { isDeepStrictEqual } from 'node:util';
import { Agent } from './agent.mjs';
import { windows, workspace } from './engine.mjs';

const bin =
  process.env.CODELAPSE_TEST_BIN &&
  path.resolve(process.env.CODELAPSE_TEST_BIN);
const engine = { name: 'new', command: [bin] };
const rounds = Number(process.env.CODELAPSE_CRASH_ROUNDS ?? 60);

// These stop the program hundreds of times. On Windows that is most of the job,
// so they run beside each other. Each has a folder of its own.
describe('stopped anywhere', { concurrency: true }, () => {
const check = (name, body) =>
  test(name, { skip: !bin && 'CODELAPSE_TEST_BIN is not set' }, (t) =>
    body(workspace(t, engine), t),
  );

const crashAt = (w, n, ...args) =>
  w.run([...args, '--json'], { CODELAPSE_CRASH_AT: String(n) });
const failAt = (w, n, ...args) =>
  w.run([...args, '--json'], { CODELAPSE_FAIL_AT: String(n) });

/** Stops a restore at the first moment where ready() is true. */
function stopWhen(w, id, ready) {
  for (let n = 1; n < 200; n++) {
    const { code } = crashAt(w, n, 'snapshot', 'restore', id);
    assert.equal(code, 99, 'the restore finished before the wanted moment');
    if (ready()) {
      return;
    }
    w.ok('status');
  }
}

/** The same numbers every run, so a failure can be repeated. */
function random(seed) {
  let state = seed;
  return (n) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return (state >> 8) % n;
  };
}

function fill(w, folders = 12, files = 12) {
  for (let d = 0; d < folders; d++) {
    for (let f = 0; f < files; f++) {
      w.write(
        `p${d}/src/m${f % 3}/f${f}.ts`,
        `// ${d} ${f}\n`.repeat(d * f + 1),
      );
    }
  }
  if (!windows) {
    fs.chmodSync(w.path('p0/src/m0/f0.ts'), 0o755);
    fs.symlinkSync('../package.json', w.path('p1/link'));
  }
}

const sources = (w) => Object.keys(w.files()).filter((f) => f.endsWith('.ts'));

/** Changes the workspace in one of three ways. */
function disturb(w, kind) {
  if (kind === 0) {
    for (let d = 0; d < 12; d++) {
      if (w.exists(`p${d}`)) {
        w.remove(`p${d}`);
      }
    }
    return;
  }
  sources(w).forEach((file, i) => {
    const text = w.read(file);
    if (i % 4 === 0) {
      w.write(
        file,
        i % 8 ? 'x'.repeat(50 + i * 20) : text.replaceAll('/', '!'),
      );
    } else if (i % 4 === 2) {
      w.write(file, `${text}// more`);
    } else if (i % 4 === 1 && kind === 1) {
      w.remove(file);
    }
  });
  if (kind === 2) {
    w.remove('p2');
    w.write('p2', 'a file where a folder was');
    w.remove('p3/src/m1/f1.ts');
    w.write('p3/src/m1/f1.ts/inside.txt', 'a folder where a file was');
    for (let i = 0; i < 20; i++) {
      w.write(`extra/deep/n${i}`, `new ${i}`);
    }
  }
}

function verify(w) {
  w.ok('store', 'verify');
}

check('a restore stopped at any moment is undone', async (w, t) => {
  const pick = random(5);
  fill(w);
  // A favorite, so that no limit deletes it.
  const good = w.create('good', '--favorite');
  const wanted = w.files();
  const count = { stopped: 0, undone: 0, finished: 0 };
  for (let round = 0; round < rounds; round++) {
    disturb(w, round % 3);
    if (round % 2) {
      // Half the time the changes are not saved, so a backup comes first.
      w.create(`round ${round}`);
    }
    const before = w.files();
    if (round % 4 < 2) {
      const last = round % 3 === 0 ? 220 : 260;
      const { code } = crashAt(w, 1 + pick(last), 'snapshot', 'restore', good);
      count.stopped += code === 99;
    } else {
      await new Promise((resolve) => {
        const child = spawn(bin, ['snapshot', 'restore', good], {
          cwd: w.dir,
          stdio: 'ignore',
        });
        const timer = setTimeout(() => child.kill('SIGKILL'), 2 + pick(22));
        child.on('close', (_, signal) => {
          clearTimeout(timer);
          count.stopped += signal != null;
          resolve();
        });
      });
    }
    if (round % 5 === 1) {
      // Stop the undo as well.
      crashAt(w, 1 + pick(60), 'status');
    }
    w.ok('status');
    const now = w.files();
    if (w.exists('.snapshots/store/restore.journal')) {
      assert.fail(`round ${round}: the journal is still there`);
    }
    try {
      assert.deepEqual(now, before);
      count.undone += 1;
    } catch (err) {
      try {
        assert.deepEqual(now, wanted);
        count.finished += 1;
      } catch {
        throw new Error(`round ${round} left a mixture: ${err.message}`);
      }
    }
    w.restore(good);
    assert.deepEqual(w.files(), wanted, `round ${round}`);
  }
  verify(w);
  t.diagnostic(JSON.stringify(count));
  assert.ok(count.stopped > rounds / 3);
});

check('a failed write or delete undoes the restore', (w) => {
  fill(w, 6, 9);
  const good = w.create('good');
  const wanted = w.files();
  for (const kind of [1, 2, 0]) {
    disturb(w, kind);
    w.create(`kind ${kind}`);
    const before = w.files();
    for (const n of [1, 2, 7, 20, 30]) {
      const { code, out } = failAt(w, n, 'snapshot', 'restore', good);
      assert.equal(code, 1, `kind ${kind}, failure ${n}`);
      assert.match(out.error, /failed and was undone/);
      assert.deepEqual(w.files(), before);
    }
    w.restore(good);
    assert.deepEqual(w.files(), wanted);
  }
});

check('work done after a restore was stopped is kept', (w) => {
  fill(w, 2, 6);
  const good = w.create('good');
  for (const file of sources(w)) {
    w.write(file, 'changed');
  }
  w.create('changed');
  let restored;
  stopWhen(w, good, () => {
    restored = sources(w).filter((f) => w.read(f) !== 'changed');
    return restored.length >= 3;
  });
  w.write(restored[0], 'edited by hand');
  w.write('p0/unrelated.txt', 'new');
  const { err } = w.run(['status', '--json']);
  assert.match(err, /was edited after the restore stopped/);
  assert.equal(w.read(restored[0]), 'edited by hand');
  assert.equal(w.read('p0/unrelated.txt'), 'new');
  for (const file of sources(w)) {
    if (file !== restored[0]) {
      assert.equal(w.read(file), 'changed');
    }
  }
});

check('files added to a folder a stopped restore made are kept', (w) => {
  fill(w, 4, 6);
  const good = w.create('good');
  disturb(w, 0);
  w.create('empty');
  stopWhen(w, good, () => sources(w).length > 0);
  const [file] = sources(w);
  w.write(path.posix.join(path.posix.dirname(file), 'mine.txt'), 'mine');
  w.ok('status');
  const left = Object.keys(w.files());
  assert.deepEqual(
    left.filter((f) => f.startsWith('p')).sort(),
    [
      'package.json',
      path.posix.join(path.posix.dirname(file), 'mine.txt'),
    ].sort(),
  );
});

check('a file cut short by the stop is recognised', (w) => {
  const old = 'old line\n'.repeat(4000);
  const fresh = 'new and longer line\n'.repeat(4000);
  w.write('a.txt', fresh);
  w.write('b.txt', 'b');
  const good = w.create('good');
  w.write('a.txt', old);
  w.create('old');
  const journalFile = '.snapshots/store/restore.journal';
  stopWhen(w, good, () => w.exists(journalFile));
  // What an interrupted write in place leaves: new bytes, then old ones.
  for (const cut of [0, 1, 512, 5000, 20000, 36000, 50000]) {
    const mixed = fresh.slice(0, cut) + old.slice(cut);
    const journal = w.read(journalFile);
    w.write('a.txt', mixed);
    const { code, err } = w.run(['status', '--json']);
    assert.equal(code, 0);
    assert.doesNotMatch(err, /was edited/);
    assert.equal(w.read('a.txt'), old, `cut at ${cut}`);
    w.write(journalFile, journal);
  }
});

check('a hard-linked copy elsewhere is not changed by a restore', (w) => {
  w.write('a.txt', 'one');
  const good = w.create();
  w.write('a.txt', 'two');
  fs.linkSync(w.path('a.txt'), w.path('b.txt'));
  w.create();
  w.ok('snapshot', 'restore', good, '--files', 'a.txt');
  assert.equal(w.read('a.txt'), 'one');
  assert.equal(w.read('b.txt'), 'two');
});

check(
  'a restore that turns a link into a folder can be stopped anywhere',
  (w, t) => {
    if (windows) {
      t.skip('links need special rights on Windows');
      return;
    }
    w.write('a/b/c.txt', 'c');
    w.write('a/d.txt', 'd');
    const id = w.create();
    const after = w.files();
    w.remove('a');
    w.write('other/d.txt', 'not the same');
    fs.symlinkSync('other', w.path('a'));
    w.create();
    const before = w.files();
    let stopped = 0;
    for (let n = 1; ; n++) {
      const { code } = crashAt(w, n, 'snapshot', 'restore', id);
      if (code !== 99) {
        break;
      }
      stopped += 1;
      w.ok('status');
      assert.equal(w.exists('.snapshots/store/restore.journal'), false);
      const now = w.files();
      assert.deepEqual(now, 'other/d.txt' in now ? before : after);
      if (!('other/d.txt' in now)) {
        break;
      }
    }
    assert.ok(stopped > 3, `${stopped}`);
  },
);

check('saving, deleting and cleaning up can be stopped anywhere', (w) => {
  w.config({ maxSnapshots: 4 });
  fill(w, 3, 9);
  // What each listed snapshot must bring back.
  const states = new Map();
  let turn = 0;
  const save = (...how) => {
    turn += 1;
    w.write(`p${turn % 3}/src/m0/turn.ts`, `turn ${turn}`.repeat(3000));
    if (how.length) {
      crashAt(w, how[0], 'snapshot', 'create', `turn ${turn}`);
    } else {
      w.create(`turn ${turn}`);
    }
    for (const id of w.list()) {
      if (!states.has(id)) {
        states.set(id, w.files());
      }
    }
  };
  save();
  save();
  let stopped = 0;
  for (let n = 1; n <= 12; n++) {
    save(n);
    const ids = w.list();
    assert.ok(ids.length >= 1 && ids.length <= 5, `${ids.length} listed`);
    verify(w);
    save();
    const [oldest, ...others] = w.list();
    const { code } = crashAt(w, n, 'snapshot', 'delete', oldest);
    stopped += code === 99;
    for (const id of others) {
      assert.ok(w.list().includes(id));
    }
    verify(w);
    stopped += crashAt(w, n, 'store', 'cleanup').code === 99;
    verify(w);
  }
  assert.ok(stopped > 0);
  for (const id of w.list()) {
    w.restore(id);
    assert.deepEqual(w.files(), states.get(id));
  }
});

check('putting packs together can be stopped anywhere', (w, t) => {
  w.config({ maxSnapshots: 1000 });
  const states = new Map();
  const save = () => {
    w.write('a.txt', `version ${states.size}`);
    states.set(w.create(`${states.size}`), w.files());
  };
  const packs = () => fs.readdirSync(w.path('.snapshots/store/packs')).length;
  do {
    save();
  } while (packs() < 50);
  const store = w.path('.snapshots');
  const copy = `${w.dir}-copy`;
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  fs.renameSync(store, copy);
  w.write('a.txt', 'the one that makes it too many');
  let stopped = 0;
  for (let n = 1, code = 99; code === 99; n++) {
    fs.rmSync(store, { recursive: true, force: true });
    fs.cpSync(copy, store, { recursive: true });
    ({ code } = crashAt(w, n, 'snapshot', 'create', 'last'));
    stopped += code === 99;
    verify(w);
    const listed = w.list();
    assert.ok([...states.keys()].every((id) => listed.includes(id)));
  }
  // Each of the packs that go is one moment to stop at.
  assert.ok(stopped > 50, `${stopped} stops`);
  assert.equal(packs(), 1);
  for (const [id, files] of [...states].slice(0, 3)) {
    w.restore(id);
    assert.deepEqual(w.files(), files);
  }
});

check('an undo of a step stopped at any moment is undone or complete', (w) => {
  w.followAgents();
  const hook = (event) => {
    const input = JSON.stringify({
      session_id: 's',
      cwd: w.dir,
      hook_event_name: event,
      tool_name: 'Bash',
      tool_input: { command: 'make' },
      tool_use_id: '1',
    });
    const { status } = spawnSync(bin, ['agent', 'hook', 'claude'], {
      ...w.options({}),
      input,
    });
    assert.equal(status, 0);
  };
  const lines = Array.from({ length: 20 }, (_, i) => `line ${i}\n`);
  for (let i = 0; i < 6; i++) {
    w.write(`edited${i}`, lines.join(''));
    w.write(`gone/g${i}`, `gone ${i}`);
  }
  hook('PreToolUse');
  for (let i = 0; i < 6; i++) {
    w.write(`edited${i}`, lines.with(2, 'agent\n').join(''));
    w.remove(`gone/g${i}`);
    w.write(`new/n${i}`, `new ${i}`);
  }
  hook('PostToolUse');
  const [step] = w.ok('agent', 'steps').steps;
  // In no snapshot when the undo begins.
  for (let i = 0; i < 6; i++) {
    w.write(
      `edited${i}`,
      lines.with(2, 'agent\n').with(15, `u${i}\n`).join(''),
    );
  }
  const before = w.files();
  const work = (files) => files.edited3;
  let after;
  for (const at of [crashAt, failAt]) {
    let undone = 0;
    for (let n = 1; ; n++) {
      assert.ok(n < 400);
      const { code } = at(w, n, 'agent', 'undo', step.id);
      w.ok('status');
      const now = w.files();
      if (work(now) === work(before)) {
        assert.deepEqual(now, before, `${at.name} ${n}`);
        undone++;
        continue;
      }
      after ??= now;
      assert.deepEqual(now, after, `${at.name} ${n}`);
      for (let i = 0; i < 6; i++) {
        assert.equal(w.read(`edited${i}`), lines.with(15, `u${i}\n`).join(''));
        assert.equal(w.read(`gone/g${i}`), `gone ${i}`);
      }
      assert.equal(w.exists('new'), false);
      verify(w);
      // Back to where it began, for the next moment.
      // How many moments there are differs from run to run, so one before this can have
      // come further. Then the last step is what took that back.
      const last = w.ok('agent', 'steps').steps.at(-1);
      if (last.undoes?.includes(step.id)) {
        w.ok('agent', 'undo', last.id);
      } else {
        // Stopped after the files were done and before the snapshot of that.
        const { snapshots } = w.ok('snapshot', 'list');
        w.restore(
          snapshots.findLast((s) => s.description.startsWith('Before undoing'))
            .id,
        );
      }
      assert.deepEqual(w.files(), before);
      if (code === 0) {
        break;
      }
    }
    assert.ok(undone > 5, `${at.name} never came at the right moment`);
  }
});

/** A project with a copy, in both of which there is something to bring over. */
function withCopy(w, number, ready = () => {}) {
  const inside = (dir) =>
    Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });
  const project = inside(w.path(`p${number}/app`));
  const text = (changes) =>
    Array.from({ length: 12 }, (_, i) => `${changes[i] ?? i}\n`).join('');
  project.write('package.json', '{}\n');
  for (let i = 0; i < 3; i++) {
    project.write(`both${i}`, text({}));
    project.write(`gone/g${i}`, `gone ${i}`);
  }
  ready(project);
  const copy = inside(w.path(`p${number}/app-copies/one`));
  const change = () => {
    for (let i = 0; i < 3; i++) {
      project.write(`both${i}`, text({ 9: 'project' }));
      project.write(`from-project/n${i}`, `${i}`);
      copy.write(`both${i}`, text({ 2: 'copy' }));
      copy.write(`from-copy/n${i}`, `${i}`);
      copy.remove(`gone/g${i}`);
    }
  };
  return { project, copy, change, text };
}

const settled = ({ project, copy }) =>
  [project, copy].forEach((one) => {
    one.ok('store', 'verify');
    assert.deepEqual(fs.readdirSync(one.path('.snapshots/store/tmp')), []);
    assert.ok(!one.exists('.snapshots/store/restore.journal'));
  });

for (const at of [crashAt, failAt]) {
  check(`a merge or update of a copy survives ${at.name}`, (w) => {
    const ends = { merge: false, update: false };
    for (let n = 1; !(ends.merge && ends.update); n++) {
      assert.ok(n < 300);
      for (const what of ['merge', 'update'].filter((what) => !ends[what])) {
        const set = withCopy(w, `${what}${n}`);
        const { project, copy, change, text } = set;
        project.ok('copy', 'add', 'one');
        change();
        const { code } = at(project, n, 'copy', what, 'one');
        ends[what] = code === 0;
        // Never half of it, once any command has run.
        const target = what === 'merge' ? project : copy;
        target.ok('status');
        const done = [0, 1, 2].map((i) => target.read(`both${i}`));
        assert.equal(new Set(done).size, 1, `${what} ${n}`);
        // Doing the rest gives the same as if nothing had happened.
        project.ok('copy', 'merge', 'one');
        project.ok('copy', 'update', 'one');
        assert.deepEqual(copy.files(), project.files(), `${what} ${n}`);
        assert.equal(copy.read('both1'), text({ 2: 'copy', 9: 'project' }));
        assert.ok(!project.exists('gone/g1') && copy.exists('from-project/n2'));
        settled(set);
        project.ok('copy', 'remove', 'one');
      }
    }
  });
}

for (const at of [crashAt, failAt]) {
  check(`taking the work of another copy survives ${at.name}`, (w) => {
    for (let n = 1, code = 99; code !== 0; n++) {
      assert.ok(n < 300);
      const set = withCopy(w, n);
      const { project, copy: one, text } = set;
      for (const name of ['one', 'two']) project.ok('copy', 'add', name);
      const two = Object.assign(Object.create(Object.getPrototypeOf(one)), one, {
        dir: path.join(path.dirname(one.dir), 'two'),
      });
      for (let i = 0; i < 3; i++) {
        one.write(`both${i}`, text({ 2: 'one' }));
        two.write(`both${i}`, text({ 9: 'two' }));
        two.write(`from-two/n${i}`, `${i}`);
        two.remove(`gone/g${i}`);
      }
      const theirs = two.files();
      ({ code } = at(one, n, 'copy', 'take', 'two'));
      one.ok('status');
      assert.deepEqual(two.files(), theirs);
      // Never half of it, and doing the rest gives the same as without a stop.
      const done = [0, 1, 2].map((i) => one.read(`both${i}`));
      assert.equal(new Set(done).size, 1, `${n}`);
      assert.equal(one.ok('copy', 'take', 'two').conflicts, undefined);
      assert.equal(one.read('both1'), text({ 2: 'one', 9: 'two' }));
      assert.ok(one.exists('from-two/n2') && !one.exists('gone/g1'));
      for (const name of ['one', 'two']) project.ok('copy', 'merge', name);
      assert.deepEqual(project.files(), one.files());
      settled({ project, copy: one });
      settled({ project, copy: two });
    }
  });
}

check('two versions never pass for a finished file after a stop', (w) => {
  for (let n = 1, code = 99; code !== 0; n++) {
    assert.ok(n < 300);
    const { project, copy, text } = withCopy(w, n);
    project.ok('copy', 'add', 'one');
    project.write('both0', text({ 2: 'project' }));
    copy.write('both0', text({ 2: 'copy' }));
    ({ code } = crashAt(project, n, 'copy', 'update', 'one'));
    const merged = project.run(['copy', 'merge', 'one']);
    assert.equal(merged.code, 1);
    assert.equal(merged.out.conflicts[0].path, 'both0');
    assert.equal(project.read('both0'), text({ 2: 'project' }));
    if (copy.read('both0') === text({ 2: 'copy' })) {
      project.ok('copy', 'update', 'one');
    }
    copy.write('both0', text({ 2: 'chosen' }));
    // A stop before it was written down can make it ask once more.
    if (project.run(['copy', 'merge', 'one']).code !== 0) {
      project.ok('copy', 'update', 'one');
      copy.write('both0', text({ 2: 'chosen' }));
      project.ok('copy', 'merge', 'one');
    }
    assert.equal(project.read('both0'), text({ 2: 'chosen' }));
  }
});

check('making and removing a copy can be stopped at any moment', (w) => {
  const ends = { add: false, remove: false };
  for (let n = 1; !(ends.add && ends.remove); n++) {
    assert.ok(n < 400);
    for (const what of ['add', 'remove'].filter((what) => !ends[what])) {
      const set = withCopy(w, `${what}${n}`);
      const { project, copy } = set;
      const wanted = project.files();
      if (what === 'remove') {
        project.ok('copy', 'add', 'one');
      }
      const { code } = crashAt(project, n, 'copy', what, 'one');
      ends[what] = code === 0;
      const { copies } = project.ok('copy', 'list');
      const beside = fs.existsSync(path.dirname(copy.dir))
        ? fs.readdirSync(path.dirname(copy.dir))
        : [];
      // It is there as a whole, or there is nothing left of it.
      assert.deepEqual(
        beside,
        copies.map(({ name }) => name),
        `${what} ${n}`,
      );
      if (copies.length === 0) {
        project.ok('copy', 'add', 'one');
      }
      assert.deepEqual(copy.files(), wanted);
      settled(set);
      project.ok('copy', 'remove', 'one');
      assert.deepEqual(project.files(), wanted);
    }
  }
});

check(
  'a restore of a few files, stopped or failed anywhere, is undone',
  (w) => {
    // A few files are each sent to the drive on their own.
    const change = () => {
      w.write('a/one.txt', '1\n');
      w.write('a/two.txt', '2\n');
      w.write('gone/deep/file.txt', 'deleted by the restore of old\n');
      w.write('b.txt', 'long '.repeat(1000));
    };
    change();
    w.create('new', '--favorite');
    const now = w.files();
    w.remove('gone');
    w.write('a/one.txt', 'old\n');
    w.write('b.txt', 'old '.repeat(1000));
    const old = w.create('old', '--favorite');
    const before = w.files();
    for (const at of [crashAt, failAt]) {
      let stopped = 0;
      for (let n = 1; ; n++) {
        assert.ok(n < 300);
        change();
        const { code } = at(w, n, 'snapshot', 'restore', old);
        if (code === 0) break;
        stopped++;
        w.ok('status');
        const found = w.files();
        const is = (files) => isDeepStrictEqual(found, files);
        assert.ok(is(now) || is(before), `stopped at ${n}`);
      }
      assert.ok(stopped > 2);
      assert.deepEqual(w.files(), before);
    }
    verify(w);
  },
);

check('a step that is stopped leaves no half of a request', (w) => {
  w.followAgents();
  w.config({ saveAgentRequests: true, maxSnapshots: 3 });
  const a = new Agent(w);
  const stopAt = (n, event, fields) => {
    const env = { CODELAPSE_CRASH_AT: String(n) };
    return a.tell(event, fields, env);
  };
  // Each step also makes the limit delete an older one, which notes its lines.
  for (let n = 1; n < 40; n++) {
    a.turn = `turn ${n}`;
    a.tell('UserPromptSubmit', { prompt: `Change ${n}` });
    a.edit('a.txt', `first ${n}\n`);
    const input = { file_path: w.path('b.txt') };
    const step = { tool_name: 'Edit', tool_input: input, tool_use_id: `x${n}` };
    a.tell('PreToolUse', step);
    w.write('b.txt', `second ${n}\n`);
    stopAt(n, 'PostToolUse', step);
    stopAt(n, 'Stop', { last_assistant_message: `Done ${n}` });
    assert.equal(w.read('b.txt'), `second ${n}\n`);
    const { requests } = w.ok('agent', 'requests', '--limit', '100');
    assert.ok(requests.some((one) => one.request === `Change ${n}`));
    const { parts } = w.ok('why', 'a.txt:1');
    const { request } = requests.find((one) => one.id === parts[0].requestId);
    assert.equal(request, `Change ${n}`);
    const saved = fs.readdirSync(w.path('.snapshots/store/requests'));
    assert.equal(saved.length, requests.length);
  }
});
});
