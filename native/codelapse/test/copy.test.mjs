// Copies of a project in which agents work at the same time: making them, bringing
// their work together, and losing nothing where two of them changed the same.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

const TWENTY = Array.from({ length: 20 }, (_, i) => `line ${i}\n`).join('');

/** The text with some of its lines replaced. */
const lines = (changes, text = TWENTY) =>
  text
    .split('\n')
    .map((line, i) => changes[i] ?? line)
    .join('\n');

/** A project in a folder of its own, so that its copies are cleaned up with it. */
function project(t) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path('app'));
  w.write('package.json', '{}\n');
  w.write('a.txt', TWENTY);
  w.write('src/deep/b.txt', 'b\n');
  return w;
}

/** The same program in another folder. */
const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

const check = (name, body, options = {}) =>
  test(name, options, (t) => body(project(t), t));

function copy(w, name, ...more) {
  return at(w, w.ok('copy', 'add', name, ...more).path);
}

function fails(w, pattern, ...args) {
  const { code, out } = w.run(args);
  assert.equal(code, 1, JSON.stringify(out));
  assert.match(out.error, pattern);
  return out;
}

const merge = (w, name, ...more) => w.ok('copy', 'merge', name, ...more);
const update = (w, name, ...more) => w.ok('copy', 'update', name, ...more);
const list = (w) => w.ok('copy', 'list');

// ---- Making one ----

check('a copy has the files as they are now and no others', (w) => {
  w.create('old');
  w.write('.gitignore', '.env\n');
  w.write('.env', 'SECRET=1\n');
  w.write('a.txt', 'not saved yet\n');
  if (!windows) {
    fs.chmodSync(w.path('src/deep/b.txt'), 0o755);
    fs.symlinkSync('a.txt', w.path('link'));
  }
  const a = copy(w, 'one');
  assert.equal(a.dir, path.join(path.dirname(w.dir), 'app-copies', 'one'));
  const { '.env': secret, ...rest } = w.files();
  assert.ok(secret);
  assert.deepEqual(a.files(), rest);
  assert.equal(a.list().length, 1);
  assert.deepEqual(a.ok('agent', 'steps').steps, []);
  a.ok('store', 'verify');
});

check('a copy can begin with an older snapshot, elsewhere', (w) => {
  const old = w.create('old');
  w.write('a.txt', 'new\n');
  const elsewhere = path.join(path.dirname(w.dir), 'x', 'here');
  const a = copy(w, 'one', '--from', old, '--path', '../x/here');
  assert.equal(a.dir, elsewhere);
  assert.equal(a.read('a.txt'), TWENTY);
  // The project went on, and the copy did nothing.
  assert.equal(list(w).copies[0].newInProject, 1);
  merge(w, 'one');
  assert.equal(w.read('a.txt'), 'new\n');
  update(w, 'one');
  assert.equal(a.read('a.txt'), 'new\n');
});

check('what snapshots leave out can come along', (w) => {
  w.write('.gitignore', 'node_modules\n.env\n');
  w.write('node_modules/m/index.js', 'x\n');
  w.write('.env', 'A=1\n');
  const a = copy(w, 'one', '--include', 'node_modules,.env');
  assert.equal(a.read('node_modules/m/index.js'), 'x\n');
  assert.equal(a.read('.env'), 'A=1\n');
  fails(w, /does not exist/, 'copy', 'add', 'two', '--include', 'nope');
  fails(w, /gets it anyway/, 'copy', 'add', 'two', '--include', 'src');
  fails(w, /not inside/, 'copy', 'add', 'two', '--include', '../x');
  assert.equal(list(w).copies.length, 1);
});

check('settings and hooks that git ignores come along', (w) => {
  w.write('.gitignore', '.vscode\n.cursor\n');
  w.followAgents();
  w.config({ maxSnapshots: 7 });
  const a = copy(w, 'one');
  assert.equal(a.read('.cursor/hooks.json'), w.read('.cursor/hooks.json'));
  const { stdout } = spawnSync(w.engine.command[0], ['agent', 'hook', 'cursor'], {
    ...a.options({}),
    input: JSON.stringify({
      hook_event_name: 'beforeSubmitPrompt',
      conversation_id: 's',
      cwd: a.dir,
    }),
  });
  assert.equal(stdout, '');
  assert.equal(a.ok('config', 'get', 'maxSnapshots').config, 7);
});

check('the rules that only git has in the project hold in the copy', (w) => {
  spawnSync('git', ['init', '-q'], { cwd: w.dir });
  w.write('.git/info/exclude', 'private\n');
  w.write('private', 'mine\n');
  const a = copy(w, 'one', '--include', 'private');
  a.write('private', 'changed\n');
  a.write('c.txt', 'c\n');
  assert.deepEqual(list(w).copies[0].changed, ['c.txt']);
  update(w, 'one');
  merge(w, 'one');
  assert.equal(w.read('private'), 'mine\n');
  assert.equal(a.read('private'), 'changed\n');
});

check('names and places that cannot be are refused', (w) => {
  for (const name of ['', '..', '.x', '-x', 'a/b', 'a b', 'é']) {
    assert.equal(w.run(['copy', 'add', name]).code, 1, name);
  }
  copy(w, 'one');
  fails(w, /already/, 'copy', 'add', 'ONE');
  fails(w, /inside the project/, 'copy', 'add', 'two', '--path', 'inner');
  fails(w, /inside the project/, 'copy', 'add', 'two', '--path', w.dir + '/x/y');
  assert.ok(!w.exists('x'));
  const taken = path.join(path.dirname(w.dir), 'taken');
  fs.mkdirSync(taken);
  fs.writeFileSync(path.join(taken, 'f'), 'mine');
  fails(w, /not empty/, 'copy', 'add', 'two', '--path', '../taken');
  assert.equal(fs.readFileSync(path.join(taken, 'f'), 'utf8'), 'mine');
  assert.equal(list(w).copies.length, 1);
});

check('a copy inside a larger repository is put beside that', (w) => {
  const outer = path.dirname(w.dir);
  spawnSync('git', ['init', '-q', outer]);
  const { path: made } = w.ok('copy', 'add', 'one');
  assert.equal(made, path.join(`${outer}-copies`, 'one'));
  w.ok('copy', 'remove', 'one');
  assert.ok(!fs.existsSync(`${outer}-copies`));
});

// ---- Merging ----

check('the work of two copies and the user comes together', (w) => {
  const a = copy(w, 'one');
  const b = copy(w, 'two');
  a.write('a.txt', lines({ 2: 'by one' }));
  a.write('one/new.txt', '1\n');
  b.write('a.txt', lines({ 10: 'by two' }));
  b.remove('src');
  w.write('a.txt', lines({ 18: 'by the user' }));
  const seen = list(w);
  assert.deepEqual(seen.changedInSeveral, [
    { path: 'a.txt', copies: ['one', 'two'] },
  ]);
  assert.deepEqual(seen.copies[1].changed, ['a.txt', 'src/deep/b.txt']);
  assert.equal(seen.copies[1].newInProject, 1);

  const first = merge(w, 'one');
  assert.deepEqual(first.changes, {
    added: ['one/new.txt'],
    modified: ['a.txt'],
    deleted: [],
  });
  assert.deepEqual(first.mergedByLine, ['a.txt']);
  // It can be run in the copy as well.
  assert.equal(b.ok('copy', 'merge').copy, 'two');
  assert.equal(
    w.read('a.txt'),
    lines({ 2: 'by one', 10: 'by two', 18: 'by the user' }),
  );
  assert.ok(w.exists('one/new.txt') && !w.exists('src'));
  // Nothing in the copies has changed.
  assert.equal(b.read('a.txt'), lines({ 10: 'by two' }));
  // And nothing is left to do.
  const again = merge(w, 'one');
  assert.match(again.message, /already has all/);
  assert.equal(again.snapshot, undefined);
  update(w, 'one');
  update(w, 'two');
  assert.deepEqual(a.files(), w.files());
  assert.deepEqual(b.files(), w.files());
});

check('a dry run changes nothing', (w) => {
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  w.write('mine', 'x');
  const before = [w.files(), a.files(), w.list(), a.list()];
  const planned = merge(w, 'one', '--dry-run');
  assert.deepEqual(planned.changes.modified, ['a.txt']);
  assert.deepEqual(update(w, 'one', '--dry-run').changes.added, ['mine']);
  assert.deepEqual([w.files(), a.files(), w.list(), a.list()], before);
  assert.deepEqual(merge(w, 'one').changes, planned.changes);
});

check('the same lines: nothing in the project, both versions in the copy', (w) => {
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one', 9: 'also one' }));
  a.write('other.txt', 'fine\n');
  w.write('a.txt', lines({ 2: 'by the user' }));
  const before = w.files();
  const { conflicts } = fails(w, /copy update one/, 'copy', 'merge', 'one');
  assert.deepEqual(
    conflicts.map(({ path }) => path),
    ['a.txt'],
  );
  assert.deepEqual(w.files(), before);

  const done = update(w, 'one');
  assert.equal(done.conflicts[0].path, 'a.txt');
  assert.equal(
    a.read('a.txt'),
    lines({
      2: '<<<<<<< this copy\nby one\n=======\nby the user\n>>>>>>> project',
      9: 'also one',
    }),
  );
  assert.deepEqual(list(w).copies[0].twoVersionsIn, ['a.txt']);
  // Not before somebody has chosen. Half of it is not enough.
  fails(w, /two versions/, 'copy', 'merge', 'one');
  fails(a, /two versions/, 'copy', 'update');
  a.write('a.txt', a.read('a.txt').replace('<<<<<<< this copy\n', ''));
  fails(w, /two versions/, 'copy', 'merge', 'one');
  a.write('a.txt', lines({ 2: 'by both', 9: 'also one' }));
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by both', 9: 'also one' }));
  assert.equal(w.read('other.txt'), 'fine\n');
});

check('files that are not text keep both versions side by side', (w) => {
  w.write('logo.png', 'a\0b');
  const a = copy(w, 'one');
  a.write('logo.png', 'a\0one');
  a.write('logo.from-project.png', 'taken');
  w.write('logo.png', 'a\0user');
  fails(w, /both changed/, 'copy', 'merge', 'one');
  const [conflict] = update(w, 'one').conflicts;
  assert.equal(conflict.projectVersion, 'logo.from-project-2.png');
  assert.equal(a.read('logo.png'), 'a\0one');
  assert.equal(a.read('logo.from-project-2.png'), 'a\0user');
  fails(w, /two versions/, 'copy', 'merge', 'one');
  a.remove('logo.from-project-2.png');
  merge(w, 'one');
  assert.equal(w.read('logo.png'), 'a\0one');
});

check('a file that one side deleted and the other changed is not lost', (w) => {
  w.write('c.txt', 'c\n');
  const a = copy(w, 'one');
  a.write('a.txt', 'by one\n');
  a.remove('c.txt');
  w.remove('a.txt');
  w.write('c.txt', 'by the user\n');
  const { conflicts } = fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.deepEqual(
    conflicts.map(({ reason }) => reason),
    [
      'the project deleted it and the copy changed it',
      'the copy deleted it and the project changed it',
    ],
  );
  assert.equal(update(w, 'one').conflicts.length, 2);
  assert.equal(a.read('a.txt'), 'by one\n');
  assert.equal(a.read('c.txt'), 'by the user\n');
  a.remove('c.txt');
  merge(w, 'one');
  assert.equal(w.read('a.txt'), 'by one\n');
  assert.ok(!w.exists('c.txt'));
});

check('a conflict can be settled with the version the copy had', (w) => {
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  w.write('a.txt', lines({ 2: 'by the user' }));
  update(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one' }));
});

check('a file where the other side has a folder', (w) => {
  const a = copy(w, 'one');
  const b = copy(w, 'two');
  a.write('thing', 'a file\n');
  b.write('thing/inside.txt', 'in a folder\n');
  // A folder that becomes a file, while somebody adds to it.
  a.remove('src');
  a.write('src', 'now a file\n');
  b.write('src/more.txt', 'more\n');
  merge(w, 'two');
  const before = w.files();
  const { conflicts } = fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.deepEqual(conflicts.map(({ path }) => path).sort(), ['src', 'thing']);
  assert.deepEqual(w.files(), before);
  update(w, 'one');
  assert.equal(a.read('thing'), 'a file\n');
  assert.equal(a.read('inside.from-project.txt'), 'in a folder\n');
  assert.equal(a.read('more.from-project.txt'), 'more\n');
  a.remove('inside.from-project.txt');
  a.remove('more.from-project.txt');
  merge(w, 'one');
  assert.equal(w.read('thing'), 'a file\n');
  assert.equal(w.read('src'), 'now a file\n');
});

check('both created the same file', (w) => {
  const a = copy(w, 'one');
  a.write('same.txt', 'x\n');
  a.write('new.txt', 'start\none\nend\n');
  w.write('same.txt', 'x\n');
  w.write('new.txt', 'start\nuser\nend\n');
  const { conflicts } = fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.equal(conflicts.length, 1);
  update(w, 'one');
  assert.equal(
    a.read('new.txt'),
    'start\n<<<<<<< this copy\none\n=======\nuser\n>>>>>>> project\nend\n',
  );
});

check('a file that the copy began to ignore stays in the project', (w) => {
  const a = copy(w, 'one');
  a.write('.gitignore', 'src\n');
  merge(w, 'one');
  assert.ok(w.exists('src/deep/b.txt'));
  w.write('src/deep/b.txt', 'newer\n');
  update(w, 'one');
  assert.ok(a.exists('src/deep/b.txt'));
});

check('an ignored file in the project is not replaced', (w) => {
  w.write('.git/info/exclude', '');
  const a = copy(w, 'one');
  a.write('notes', 'of one\n');
  w.write('.gitignore', 'notes\n');
  w.write('notes', 'secret\n');
  fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.equal(w.read('notes'), 'secret\n');
});

check('permissions of programs are merged', (w) => {
  const a = copy(w, 'one');
  fs.chmodSync(a.path('a.txt'), 0o755);
  w.write('a.txt', lines({ 3: 'user' }));
  merge(w, 'one');
  assert.equal(fs.statSync(w.path('a.txt')).mode & 0o111, 0o111);
  assert.equal(w.read('a.txt'), lines({ 3: 'user' }));
}, { skip: windows && 'Windows has no such permissions' });

// ---- Going back ----

check('an undone merge can be merged again, and later work stays', (w) => {
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  a.write('new.txt', 'n\n');
  const { snapshot } = merge(w, 'one');
  w.write('a.txt', lines({ 2: 'by one', 15: 'later' }));
  w.ok('agent', 'undo', snapshot.id);
  assert.equal(w.read('a.txt'), lines({ 15: 'later' }));
  assert.ok(!w.exists('new.txt'));
  // The copy keeps its work when it is updated.
  update(w, 'one');
  assert.equal(a.read('a.txt'), lines({ 2: 'by one', 15: 'later' }));
  assert.ok(a.exists('new.txt'));
  fails(w, /not in the project/, 'copy', 'remove', 'one');
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one', 15: 'later' }));
  assert.ok(w.exists('new.txt'));
});

for (const how of ['restore', 'restore --files', 'undo']) {
  check(`a copy that goes back (${how}) does not undo the work of others`, (w) => {
    const a = copy(w, 'one');
    a.write('a.txt', lines({ 2: 'by one' }));
    const early = a.create('early');
    w.write('a.txt', lines({ 15: 'by the user' }));
    w.write('user.txt', 'u\n');
    const { snapshot } = update(w, 'one');
    if (how === 'undo') {
      a.ok('agent', 'undo', snapshot.id);
    } else if (how === 'restore') {
      a.restore(early);
      // Work after it hides what the file was before.
      a.write('a.txt', lines({ 2: 'by one', 7: 'more' }));
    } else {
      a.restore(early, '--files', 'a.txt');
    }
    merge(w, 'one');
    const more = how === 'restore' ? { 7: 'more' } : {};
    assert.equal(
      w.read('a.txt'),
      lines({ 2: 'by one', 15: 'by the user', ...more }),
    );
    assert.ok(w.exists('user.txt'));
  });
}

check('a project that goes back gets the work again', (w) => {
  const before = w.create('before');
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  merge(w, 'one');
  a.write('b.txt', 'b\n');
  merge(w, 'one');
  w.restore(before);
  w.write('a.txt', lines({ 12: 'by the user' }));
  update(w, 'one');
  assert.equal(a.read('a.txt'), lines({ 2: 'by one', 12: 'by the user' }));
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one', 12: 'by the user' }));
  assert.ok(w.exists('b.txt'));
});

check('a limit and a cleanup do not delete what a merge needs', (w) => {
  w.config({ maxSnapshots: 2 });
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  for (let i = 0; i < 20; i++) {
    w.write('a.txt', lines({ 15: `user ${i}` }));
    w.create(`${i}`);
    a.write('other.txt', `${i}`);
    a.create(`${i}`);
  }
  w.ok('store', 'cleanup');
  a.ok('store', 'cleanup');
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one', 15: 'user 19' }));
  w.ok('store', 'cleanup');
  a.write('a.txt', lines({ 2: 'by one', 5: 'again' }));
  merge(w, 'one');
  assert.equal(w.read('a.txt'), lines({ 2: 'by one', 5: 'again', 15: 'user 19' }));
  w.ok('store', 'verify');
  a.ok('store', 'verify');
});

// ---- Deleting one ----

check('a copy with work in it is not removed', (w) => {
  const a = copy(w, 'one');
  a.write('new.txt', 'n\n');
  fails(w, /new\.txt/, 'copy', 'remove', 'one');
  assert.ok(a.exists('new.txt'));
  fails(a, /inside/, 'copy', 'remove', 'one', '--force');
  merge(w, 'one');
  w.ok('copy', 'remove', 'one');
  assert.deepEqual(fs.readdirSync(path.dirname(w.dir)), ['app']);
  assert.deepEqual(list(w).copies, []);

  const b = copy(w, 'one');
  b.write('new.txt', 'lost\n');
  w.ok('copy', 'remove', 'one', '--force');
  assert.ok(!fs.existsSync(b.dir));
});

check('files that no snapshot can hold keep a copy from being removed', (w) => {
  w.config({ maxFileBytes: 100000 });
  const a = copy(w, 'one');
  a.write('large.bin', 'x'.repeat(200000));
  fails(w, /large\.bin/, 'copy', 'remove', 'one');
  assert.equal(merge(w, 'one').skipped[0].path, 'large.bin');
});

check('a copy whose folder is gone can be taken off the list', (w) => {
  const a = copy(w, 'one');
  fs.rmSync(a.dir, { recursive: true });
  assert.match(list(w).copies[0].problem, /is gone/);
  fails(w, /is gone/, 'copy', 'merge', 'one');
  w.ok('copy', 'remove', 'one');
  assert.deepEqual(list(w).copies, []);
});

// ---- Strangers ----

check('a folder that is not the copy is never read or deleted', (w) => {
  const a = copy(w, 'one');
  const mine = path.join(path.dirname(w.dir), 'mine');
  fs.mkdirSync(mine);
  fs.writeFileSync(path.join(mine, 'f'), 'mine');
  const file = '.snapshots/store/copies';
  const text = w.read(file);
  w.write(file, text.replaceAll(JSON.stringify(a.dir.replaceAll('\\', '/')), JSON.stringify(mine.replaceAll('\\', '/'))));
  for (const what of ['merge', 'update', 'remove']) {
    const more = what === 'remove' ? ['--force'] : [];
    const out = w.run(['copy', what, 'one', ...more]).out;
    assert.equal(out.success, false);
  }
  assert.deepEqual(fs.readdirSync(mine), ['f']);
  // One that says it is a copy of a project that does not know it.
  w.write(file, '{"copies":[]}');
  fails(a, /does not know it/, 'copy', 'merge');
  // A name or ID that would lead somewhere else.
  w.write(file, text.replace('"one"', '"../x"'));
  fails(w, /damaged/, 'copy', 'list');
});

check('a damaged list stops the cleanup and not the snapshots', (w) => {
  copy(w, 'one');
  w.write('.snapshots/store/copies', '{');
  w.write('a.txt', 'x');
  const id = w.create();
  fails(w, /damaged/, 'store', 'cleanup');
  w.restore(id);
});

check('a project that was moved finds its copies', (w) => {
  const a = copy(w, 'one');
  a.write('new.txt', 'n\n');
  const moved = at(w, `${w.dir}-moved`);
  fs.renameSync(w.dir, moved.dir);
  assert.equal(a.run(['copy', 'merge']).code, 1);
  merge(moved, 'one');
  assert.equal(moved.read('new.txt'), 'n\n');
  assert.equal(a.ok('copy', 'merge').copy, 'one');
  // A second one, made by copying the folder, does not own them.
  const twin = at(w, `${w.dir}-twin`);
  fs.cpSync(moved.dir, twin.dir, { recursive: true });
  fails(twin, /is a copy of/, 'copy', 'remove', 'one', '--force');
});

check('a duplicate of a copy is not taken for the copy', (w) => {
  const a = copy(w, 'one');
  const twin = at(w, `${a.dir}-twin`);
  fs.cpSync(a.dir, twin.dir, { recursive: true });
  twin.write('new.txt', 'n\n');
  fails(twin, /does not know it/, 'copy', 'merge');
  assert.ok(!w.exists('new.txt'));
});

check('it works from a folder inside that looks like a project', (w) => {
  w.write('packages/x/package.json', '{}\n');
  const a = copy(w, 'one');
  a.write('packages/x/new.txt', 'n\n');
  const inside = at(a, a.path('packages/x'));
  assert.equal(inside.ok('copy', 'merge').copy, 'one');
  assert.ok(!inside.exists('.snapshots'));
  assert.ok(w.exists('packages/x/new.txt'));
  assert.equal(list(at(w, w.path('packages/x'))).copies.length, 1);
});

check('what a copy takes back of an update is taken back in the project', (w) => {
  const a = copy(w, 'one');
  w.write('new.txt', 'n\n');
  const old = w.read('a.txt');
  w.write('a.txt', 'changed\n');
  a.ok('copy', 'update');
  a.remove('new.txt');
  a.write('a.txt', old);
  assert.equal(list(w).copies[0].changedCount, 2);
  merge(w, 'one');
  assert.ok(!w.exists('new.txt'));
  assert.equal(w.read('a.txt'), old);
});

check('an empty folder is not in the way, but one with ignored files is', (w) => {
  w.write('.gitignore', '*.env\n');
  const a = copy(w, 'one');
  fs.mkdirSync(w.path('plan/empty'), { recursive: true });
  a.write('plan', 'text\n');
  merge(w, 'one');
  assert.equal(w.read('plan'), 'text\n');
  w.write('notes/x.env', 'mine\n');
  a.write('notes', 'text\n');
  fails(w, /snapshots leave out.*notes\. Move it away/, 'copy', 'merge', 'one');
  assert.equal(w.read('notes/x.env'), 'mine\n');
  fs.renameSync(w.path('notes'), w.path('other'));
  merge(w, 'one');
  assert.equal(w.read('notes'), 'text\n');
});

check('an empty project can have copies', (w) => {
  for (const file of ['package.json', 'a.txt', 'src']) {
    w.remove(file);
  }
  fs.mkdirSync(w.path('.git'));
  const a = copy(w, 'one', '--path', '../one');
  a.write('first.txt', '1\n');
  merge(w, 'one');
  assert.equal(w.read('first.txt'), '1\n');
});

// ---- Together ----

check('many copies can be made and merged at once', async (w) => {
  const names = ['p', 'q', 'r', 's', 't', 'u'];
  const made = await Promise.all(names.map((n) => w.start(['copy', 'add', n])));
  assert.deepEqual(made.map(({ code }) => code), names.map(() => 0));
  made.forEach(({ out }, i) => {
    const one = at(w, out.path);
    one.write('a.txt', lines({ [i * 3]: `by ${out.name}` }));
    one.write(`${out.name}.txt`, out.name);
  });
  const merged = await Promise.all(
    names.map((n) => w.start(['copy', 'merge', n])),
  );
  assert.deepEqual(merged.map(({ code }) => code), names.map(() => 0));
  const all = Object.fromEntries(names.map((n, i) => [i * 3, `by ${n}`]));
  assert.equal(w.read('a.txt'), lines(all));
  assert.ok(names.every((n) => w.exists(`${n}.txt`)));
});

check('a merge inside a step of an agent is a step of its own', (w) => {
  w.followAgents();
  const a = copy(w, 'one');
  a.write('new.txt', 'n\n');
  const hook = (event) =>
    spawnSync(w.engine.command[0], ['agent', 'hook', 'claude'], {
      ...w.options({}),
      input: JSON.stringify({
        session_id: 's',
        cwd: w.dir,
        hook_event_name: event,
        tool_name: 'Bash',
        tool_use_id: '1',
        tool_input: { command: 'codelapse copy merge one' },
      }),
    });
  hook('PreToolUse');
  merge(w, 'one');
  hook('PostToolUse');
  const { steps } = w.ok('agent', 'steps');
  assert.deepEqual(
    steps.map(({ agent, tool }) => [agent, tool]),
    [['copy', 'merge']],
  );
});

check('the API has the same', (w) => {
  const call = (method, data) =>
    w.ok('api', method, '--data', JSON.stringify(data)).result;
  const { path: dir } = call('addProjectCopy', { name: 'one' });
  at(w, dir).write('new.txt', 'n\n');
  assert.equal(call('listProjectCopies', {}).copies[0].changedCount, 1);
  assert.equal(call('mergeProjectCopy', { name: 'one', dryRun: true }).changes.added.length, 1);
  call('mergeProjectCopy', { name: 'one' });
  call('updateProjectCopy', { name: 'one' });
  assert.equal(call('removeProjectCopy', { name: 'one' }).removed, true);
});

// ---- Shortcuts that must not change the result ----

check('an edit right after a copy was made is seen, even if it hides', (w) => {
  for (let i = 0; i < 60; i++) w.write(`many/${i}.txt`, `file ${i} old\n`);
  for (let round = 0; round < 3; round++) {
    const name = `c${round}`;
    const a = copy(w, name);
    for (let i = 0; i < 60; i++) {
      // The same size, and the time it had.
      const file = a.path(`many/${i}.txt`);
      const { atime, mtime } = fs.statSync(file);
      fs.writeFileSync(file, `file ${i} n${round}w\n`);
      fs.utimesSync(file, atime, mtime);
    }
    assert.equal(list(w).copies.find((one) => one.name === name).changedCount, 60);
    assert.equal(merge(w, name).changes.modified.length, 60);
    assert.equal(w.read('many/7.txt'), `file 7 n${round}w\n`);
    a.write('many/7.txt', `file 7 m${round}w\n`);
    assert.deepEqual(merge(w, name).changes.modified, ['many/7.txt']);
    assert.equal(w.read('many/7.txt'), `file 7 m${round}w\n`);
    w.write('many/8.txt', `file 8 p${round}w\n`);
    update(w, name);
    assert.equal(a.read('many/8.txt'), `file 8 p${round}w\n`);
    a.ok('store', 'verify');
    w.ok('copy', 'remove', name);
  }
  w.ok('store', 'verify');
});

check('removing a copy deletes all of it and nothing a link leads to', (w) => {
  const a = copy(w, 'one');
  const outside = path.join(path.dirname(w.dir), 'outside');
  fs.mkdirSync(outside);
  fs.writeFileSync(path.join(outside, 'keep.txt'), 'keep\n');
  const deep = Array.from({ length: 150 }, () => 'd').join('/');
  a.write(`node_modules/${deep}/file.txt`, 'x');
  for (let i = 0; i < 300; i++) a.write(`node_modules/m${i % 30}/${i}.js`, 'x');
  if (!windows) {
    fs.symlinkSync(outside, a.path('node_modules/link'));
    fs.chmodSync(a.path('node_modules/m3'), 0o555);
  }
  w.ok('copy', 'remove', 'one', '--no-backup');
  const folder = path.dirname(a.dir);
  assert.deepEqual(fs.existsSync(folder) ? fs.readdirSync(folder) : [], []);
  assert.deepEqual(fs.readdirSync(outside), ['keep.txt']);
});

// ---- Undoing merges in another order, and long after ----

check('a merge still counts after an older one was undone', (w) => {
  for (const name of ['x', 'y', 'z']) w.write(name, 'old\n');
  const c = copy(w, 'one');
  c.write('x', 'one\n');
  const first = merge(w, 'one').snapshot.id;
  c.write('y', 'two\n');
  const second = merge(w, 'one').snapshot.id;
  w.ok('agent', 'undo', first);
  c.write('z', 'three\n');
  assert.deepEqual(merge(w, 'one').changes.modified, ['x', 'z']);
  w.ok('agent', 'undo', second);

  // Only the copy has it now, so nothing may take it for old.
  assert.equal(w.read('y'), 'old\n');
  assert.deepEqual(list(w).copies[0].changed, ['y']);
  assert.deepEqual(update(w, 'one', '--dry-run').changes.modified, []);
  fails(w, /not in the project: y/, 'copy', 'remove', 'one');
  assert.deepEqual(merge(w, 'one').changes.modified, ['y']);
  assert.equal(w.read('y'), 'two\n');
});

for (const side of ['merge', 'update']) {
  check(
    `an undone ${side} is known when the limit has deleted the undo`,
    (w) => {
      w.write('.vscode/codelapse.json', '{"maxSnapshots": 4}');
      w.write('x', 'old\n');
      const c = copy(w, 'one');
      const [from, to] = side === 'merge' ? [c, w] : [w, c];
      from.write('x', 'new\n');
      w.ok('copy', side, 'one');
      const undo = to.ok('agent', 'undo', 'last').snapshot.id;
      for (let i = 0; i < 8; i++) {
        to.write('other', `${i}\n`);
        to.ok('snapshot', 'create', `${i}`);
      }
      const left = to.ok('snapshot', 'list').snapshots.map((one) => one.id);
      assert.ok(!left.includes(undo));

      if (side === 'merge') {
        fails(w, /not in the project: .*x/, 'copy', 'remove', 'one');
      }
      assert.deepEqual(w.ok('copy', side, 'one').changes.modified, ['x']);
      assert.equal(to.read('x'), 'new\n');
    },
  );
}

check('a merge that was undone is not undone a second time', (w) => {
  const c = copy(w, 'one');
  c.write('src/deep/b.txt', 'new\n');
  const first = merge(w, 'one').snapshot.id;
  w.ok('agent', 'undo', first);
  merge(w, 'one');
  // The second merge brought it this time.
  fails(w, /undone already/, 'agent', 'undo', first);
  assert.equal(w.read('src/deep/b.txt'), 'new\n');
  const undo = w.ok('agent', 'undo', 'last').snapshot.id;
  assert.equal(w.read('src/deep/b.txt'), 'b\n');
  assert.deepEqual(list(w).copies[0].changed, ['src/deep/b.txt']);
  w.ok('agent', 'undo', undo);
  assert.deepEqual(list(w).copies[0].changed, []);
});

check('a restore to after an undo counts as that undo', (w) => {
  const c = copy(w, 'one');
  c.write('src/deep/b.txt', 'new\n');
  const first = merge(w, 'one').snapshot.id;
  const undo = w.ok('agent', 'undo', first).snapshot.id;
  w.ok('agent', 'undo', undo);
  assert.deepEqual(list(w).copies[0].changed, []);
  for (const files of [['--files', 'src/deep/b.txt'], []]) {
    w.ok('snapshot', 'restore', undo, ...files);
    assert.equal(w.read('src/deep/b.txt'), 'b\n');
    assert.deepEqual(list(w).copies[0].changed, ['src/deep/b.txt']);
    fails(w, /not in the project/, 'copy', 'remove', 'one');
  }
});

check('no work is taken for old in histories made by chance', (w) => {
  const files = ['a', 'b', 'c'];
  const pick = randomizer(11);
  for (let history = 0; history < 12; history++) {
    const name = `copy-${history}`;
    // What each text was written over, and on which side.
    const made = new Map();
    const write = (side, file) => {
      const text = `${history}-${made.size}\n`;
      made.set(text, {
        side,
        over: side.exists(file) ? side.read(file) : null,
      });
      side.write(file, text);
    };
    for (const file of files) write(w, file);
    const c = copy(w, name);
    const steps = [];
    const saved = new Map([
      [w, []],
      [c, []],
    ]);
    const done = [];
    for (let i = 0; i < 14; i++) {
      const side = [w, c][pick(2)];
      const what = pick(12);
      if (what < 4) {
        write(side, files[pick(3)]);
        done.push('write');
      } else if (what < 8) {
        const command = ['merge', 'update'][pick(2)];
        const { code, out } = w.run(['copy', command, name]);
        if (out.snapshot) {
          steps.push([command === 'merge' ? w : c, out.snapshot.id]);
        }
        if (code === 0)
          for (const { path } of out.conflicts ?? []) write(c, path);
        done.push(command);
      } else if (what < 10 && steps.length > 0) {
        const [where, id] = steps[pick(steps.length)];
        const { out } = where.run(['agent', 'undo', id]);
        if (out.snapshot) steps.push([where, out.snapshot.id]);
        done.push(`undo ${id}`);
      } else if (what === 10) {
        saved.get(side).push(side.create(`${i}`));
        done.push('save');
      } else if (saved.get(side).length > 0) {
        const ids = saved.get(side);
        side.ok('snapshot', 'restore', ids[pick(ids.length)]);
        done.push('restore');
      }
      const { changed } = list(w).copies.find((one) => one.name === name);
      for (const file of files) {
        const [mine, theirs] = [c.read(file), w.read(file)];
        const last = made.get(mine);
        if (last?.side === c && last.over === theirs) {
          assert.ok(changed.includes(file), `${file} is lost: ${done}`);
        }
      }
    }
    w.ok('copy', 'remove', name, '--force');
  }
});

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}

// ---- Files with a new name ----

/** Takes the version of one side. */
const settle = (w, name, file, keep) =>
  w.ok('copy', 'settle', file, '--keep', keep, '--copy', name);

for (const side of ['copy', 'project']) {
  for (const command of ['merge', 'update']) {
    check(`a file renamed in the ${side} gets the change of the other (${command})`, (w) => {
      const a = copy(w, 'one');
      const [renames, edits] = side === 'copy' ? [a, w] : [w, a];
      renames.remove('a.txt');
      renames.write('lib/renamed.txt', lines({ 2: 'by who renamed it' }));
      renames.write('unlike.txt', 'something else\n');
      edits.write('a.txt', lines({ 15: 'by the other' }));
      const both = lines({ 2: 'by who renamed it', 15: 'by the other' });

      const done = w.ok('copy', command, 'one');
      assert.deepEqual(done.followedRenames, [
        { from: 'a.txt', to: 'lib/renamed.txt' },
      ]);
      const changed = command === 'merge' ? w : a;
      assert.equal(changed.read('lib/renamed.txt'), both);
      assert.ok(!changed.exists('a.txt'));
      // The other way after it, both are the same and nothing is left.
      w.ok('copy', command === 'merge' ? 'update' : 'merge', 'one');
      assert.deepEqual(a.files(), w.files());
      assert.equal(w.read('lib/renamed.txt'), both);
      assert.deepEqual(list(w).copies[0].changed, []);
      w.ok('copy', 'remove', 'one');
    });

    check(`undoing that keeps the change for the next time (${side}, ${command})`, (w) => {
      const a = copy(w, 'one');
      const [renames, edits] = side === 'copy' ? [a, w] : [w, a];
      renames.remove('a.txt');
      renames.write('renamed.txt', TWENTY);
      edits.write('a.txt', lines({ 15: 'by the other' }));
      const changed = command === 'merge' ? w : a;
      const before = changed.files();
      const { snapshot } = w.ok('copy', command, 'one');
      const after = changed.files();
      const undo = changed.ok('agent', 'undo', snapshot.id);
      assert.deepEqual(changed.files(), before);
      w.ok('copy', command, 'one');
      assert.deepEqual(changed.files(), after);
      // Taken back and brought back.
      const again = changed.ok('agent', 'undo', 'last').snapshot.id;
      changed.restore(undo.snapshot.id);
      assert.ok(again);
      const other = command === 'merge' ? 'update' : 'merge';
      w.run(['copy', other, 'one']);
      const texts = [w, a].flatMap((one) =>
        ['a.txt', 'renamed.txt']
          .filter((file) => one.exists(file))
          .map((file) => one.read(file)),
      );
      assert.ok(texts.some((text) => text.includes('by the other')));
    });
  }
}

check('a renamed file that both changed in the same lines is a conflict', (w) => {
  const a = copy(w, 'one');
  a.remove('a.txt');
  a.write('renamed.txt', lines({ 2: 'by one' }));
  w.write('a.txt', lines({ 2: 'by the user' }));
  const before = w.files();
  const { conflicts } = fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.equal(conflicts[0].path, 'renamed.txt');
  assert.match(conflicts[0].reason, /the copy renamed a\.txt to this/);
  assert.deepEqual(w.files(), before);
  update(w, 'one');
  assert.deepEqual(list(w).copies[0].twoVersionsIn, ['renamed.txt']);
  assert.deepEqual(list(w).copies[0].conflicts, [{ path: 'renamed.txt' }]);
  assert.ok(!a.exists('a.txt'));
  assert.equal(settle(w, 'one', 'renamed.txt', 'project').conflictsLeft, 0);
  merge(w, 'one');
  assert.equal(w.read('renamed.txt'), lines({ 2: 'by the user' }));
  assert.ok(!w.exists('a.txt'));
});

check('a file that is not alike is not taken for the renamed one', (w) => {
  const a = copy(w, 'one');
  a.remove('a.txt');
  a.write('new.txt', lines({ 2: 'x' }).replaceAll('line 1', 'row'));
  w.write('a.txt', lines({ 15: 'by the user' }));
  const { conflicts } = fails(w, /both changed/, 'copy', 'merge', 'one');
  assert.equal(conflicts[0].path, 'a.txt');
  assert.equal(conflicts[0].deletedIn, 'copy');
});

// ---- Settling with one command ----

check('one side can be taken where a file has two versions', (w) => {
  for (const [keep, line] of [['copy', 'by one'], ['project', 'by the user']]) {
    w.write('a.txt', TWENTY);
    const a = copy(w, keep);
    a.write('a.txt', lines({ 2: 'by one', 9: 'also one' }));
    w.write('a.txt', lines({ 2: 'by the user', 16: 'also the user' }));
    update(w, keep);
    const marked = a.read('a.txt');
    const done = settle(w, keep, 'a.txt', keep);
    assert.equal(done.conflictsLeft, 0);
    const text = lines({ 2: line, 9: 'also one', 16: 'also the user' });
    assert.equal(a.read('a.txt'), text);
    // It can be undone, and then has to be settled again.
    a.ok('agent', 'undo', done.snapshot.id);
    assert.equal(a.read('a.txt'), marked);
    fails(w, /two versions/, 'copy', 'merge', keep);
    settle(w, keep, 'a.txt', keep);
    merge(w, keep);
    assert.equal(w.read('a.txt'), text);
    fails(w, /no conflict/, 'copy', 'settle', 'a.txt', '--keep', 'copy', '--copy', keep);
  }
});

check('half edited lines around two versions are left alone', (w) => {
  const a = copy(w, 'one');
  a.write('a.txt', lines({ 2: 'by one' }));
  w.write('a.txt', lines({ 2: 'by the user' }));
  update(w, 'one');
  const text = a.read('a.txt').replace('=======\n', '');
  a.write('a.txt', text);
  fails(a, /by hand/, 'copy', 'settle', 'a.txt', '--keep', 'copy');
  assert.equal(a.read('a.txt'), text);
  fails(a, /--keep/, 'copy', 'settle', 'a.txt');
});

check('one of two pictures can be taken', (w) => {
  w.write('logo.png', 'a\0b');
  for (const keep of ['copy', 'project']) {
    const a = copy(w, keep);
    a.write('logo.png', `a\0copy ${keep}`);
    w.write('logo.png', `a\0project ${keep}`);
    update(w, keep);
    settle(w, keep, 'logo.png', keep);
    assert.ok(!a.exists('logo.from-project.png'));
    assert.equal(a.read('logo.png'), `a\0${keep} ${keep}`);
    merge(w, keep);
    assert.equal(w.read('logo.png'), `a\0${keep} ${keep}`);
  }
});

check('whether a file that one side deleted stays can be decided', (w) => {
  for (const keep of ['copy', 'project']) {
    w.write('a.txt', TWENTY);
    w.write('c.txt', 'c\n');
    const a = copy(w, keep);
    a.write('a.txt', 'by one\n');
    a.remove('c.txt');
    w.remove('a.txt');
    w.write('c.txt', 'by the user\n');
    update(w, keep);
    const seen = list(w).copies.find(({ name }) => name === keep);
    assert.deepEqual(seen.conflicts, [
      { path: 'a.txt', deletedIn: 'project' },
      { path: 'c.txt', deletedIn: 'copy' },
    ]);
    assert.equal(settle(w, keep, 'a.txt', keep).conflictsLeft, 1);
    assert.equal(settle(w, keep, 'c.txt', keep).conflictsLeft, 0);
    assert.equal(a.exists('a.txt'), keep === 'copy');
    assert.equal(a.exists('c.txt'), keep === 'project');
    merge(w, keep);
    assert.equal(w.exists('a.txt'), keep === 'copy');
    assert.equal(w.exists('c.txt'), keep === 'project');
  }
});

// ---- What the list and the comparison tell ----

check('a comparison names the lines and the agent of each file', (w) => {
  w.followAgents();
  const a = copy(w, 'one');
  const hook = (event, file) =>
    spawnSync(w.engine.command[0], ['agent', 'hook', 'claude'], {
      ...a.options({}),
      input: JSON.stringify({
        session_id: 's',
        cwd: a.dir,
        hook_event_name: event,
        tool_name: 'Edit',
        tool_use_id: '1',
        tool_input: { file_path: a.path(file) },
      }),
    });
  hook('PreToolUse', 'a.txt');
  assert.match(list(w).copies[0].underWay[0], /Claude Code.*a\.txt/);
  a.write('a.txt', lines({ 2: 'x' }));
  hook('PostToolUse', 'a.txt');
  a.write('new.txt', '1\n2\n');
  a.write('bin', '\0');
  a.remove('src');
  w.write('mine.txt', 'not of the copy\n');
  const [seen] = list(w).copies;
  assert.equal(seen.underWay, undefined);
  assert.deepEqual(seen.agents, ['Claude Code']);
  assert.ok(Math.abs(seen.changedAt - Date.now()) < 60_000);
  const { files, total } = w.ok('copy', 'compare', 'one', '--content');
  assert.equal(total, 4);
  assert.deepEqual(files, [
    { path: 'a.txt', status: 'modified', linesAdded: 1, linesRemoved: 1, agents: ['Claude Code'], before: TWENTY },
    { path: 'bin', status: 'added', before: '' },
    { path: 'new.txt', status: 'added', linesAdded: 2, linesRemoved: 0, before: '' },
    { path: 'src/deep/b.txt', status: 'deleted', linesAdded: 0, linesRemoved: 1, before: 'b\n' },
  ]);
});

check('listing the copies of a project without snapshots leaves nothing there', (w) => {
  assert.deepEqual(list(w).copies, []);
  assert.ok(!w.exists('.snapshots'));
});

check('renames made by chance lose nobody their own edits', (w) => {
  const pick = randomizer(Number(process.env.SEED ?? 5));
  const start = Array.from({ length: 40 }, (_, i) => `line ${i}`);
  for (let history = 0; history < Number(process.env.HISTORIES ?? 10); history++) {
    const name = `copy-${history}`;
    fs.rmSync(w.path('docs'), { recursive: true, force: true });
    w.write('docs/first.txt', `${start.join('\n')}\n`);
    const c = copy(w, name);
    // Each side edits lines of its own, so that no two of them clash.
    const sides = [w, c].map((side, i) => ({ side, i, mine: new Set() }));
    const docs = (side) =>
      side.exists('docs') ? fs.readdirSync(side.path('docs')).sort() : [];
    const textOf = (side) =>
      docs(side).map((file) => side.read(`docs/${file}`)).join('');
    const steps = [];
    const done = [];
    let count = 0;
    const holds = () => {
      for (const { side, mine } of sides) {
        const text = textOf(side);
        for (const token of mine) {
          assert.ok(text.includes(token), `${token} is lost:\n${done.join('\n')}`);
        }
      }
    };
    for (let i = 0; i < 16; i++) {
      const { side, i: which, mine } = sides[pick(2)];
      const all = docs(side);
      const file = all[pick(all.length)];
      const what = pick(12);
      if (what < 4) {
        const at = pick(10) * 4 + which * 2;
        const token = `edit-${which}-${++count}.`;
        const lines = side.read(`docs/${file}`).split('\n');
        const old = lines[at];
        lines[at] = token;
        side.write(`docs/${file}`, lines.join('\n'));
        if (!textOf(side).includes(old)) mine.delete(old);
        mine.add(token);
        done.push(`${which} writes ${token} at ${at} in ${file}`);
      } else if (what < 6) {
        const to = `r${++count}.txt`;
        fs.renameSync(side.path(`docs/${file}`), side.path(`docs/${to}`));
        done.push(`${which} renames ${file} to ${to}`);
      } else if (what < 10) {
        const command = ['merge', 'update'][pick(2)];
        const { out } = w.run(['copy', command, name]);
        if (out.snapshot) {
          steps.push([command === 'merge' ? w : c, out.snapshot.id]);
        }
        done.push(`${command}: ${out.error ?? out.message} ${JSON.stringify(out.conflicts ?? '')}`);
        for (const { path } of (command === 'update' && out.conflicts) || []) {
          if (c.read(path).includes('<<<<<<<')) {
            // Both sides are in it.
            c.write(path, c.read(path).replace(/^(<<<<<<<|=======|>>>>>>>).*\n/gm, ''));
          }
        }
      } else if (steps.length > 0) {
        const [where, id] = steps[pick(steps.length)];
        const { out } = where.run(['agent', 'undo', id]);
        if (out.snapshot) steps.push([where, out.snapshot.id]);
        done.push(`undo ${id} ${out.error ?? ''}`);
      }
      holds();
    }
    w.ok('copy', 'remove', name, '--force');
  }
});
