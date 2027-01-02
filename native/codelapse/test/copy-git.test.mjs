// Copies of a project in which git goes back: work that was merged and that git took out
// again is not lost in the copy, and what somebody deleted on purpose stays deleted.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const TEN = Array.from({ length: 10 }, (_, i) => `line ${i}\n`).join('');
const line = (text, i, to) =>
  text.replace(new RegExp(`^.*${i}$`, 'm'), `${to} ${i}`);

const at = (w, dir) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir });

function git(w, ...args) {
  const who = ['-c', 'user.name=t', '-c', 'user.email=t@example.com'];
  const quiet = ['-c', 'commit.gpgsign=false', '-c', 'core.autocrlf=false'];
  const { status, stdout, stderr } = spawnSync(
    'git',
    [...who, ...quiet, ...args],
    { cwd: w.dir, encoding: 'utf8' },
  );
  assert.equal(status, 0, `git ${args.join(' ')}: ${stdout}${stderr}`);
  return stdout.trim();
}

function commit(w, text = 'work') {
  git(w, 'add', '-A');
  git(w, 'commit', '-q', '--allow-empty', '-m', text);
}

/** A project with two commits and a copy called "one". */
function start(t, folder = 'app') {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  const w = at(outer, outer.path(folder));
  w.write('a.txt', TEN);
  w.write('b.txt', 'b\n');
  const top = at(w, outer.path('app'));
  git(top, 'init', '-q', '-b', 'main');
  commit(top, 'first');
  w.write('c.txt', 'c\n');
  commit(top, 'second');
  return { w, one: copy(w, 'one') };
}

const copy = (w, name) => at(w, w.ok('copy', 'add', name).path);
const check = (name, body) => test(name, (t) => body(start(t), t));
const changed = (w, i = 0) => w.ok('copy', 'list').copies[i].changed;
const merge = (w, name = 'one') => w.ok('copy', 'merge', name);
const update = (w, name = 'one') => w.ok('copy', 'update', name);

/** The agent in the copy makes a file and changes one. */
function work(one) {
  one.write('made.txt', 'by the agent\n');
  one.write('a.txt', line(TEN, 3, 'agent'));
}

const WAYS = {
  'reset --hard': (w) => git(w, 'reset', '-q', '--hard', 'HEAD~1'),
  'reset in steps': (w) => {
    git(w, 'reset', '-q', '--soft', 'HEAD~1');
    git(w, 'stash', '-q', '-u');
  },
  'checkout of an old commit': (w) => git(w, 'checkout', '-q', 'HEAD~1'),
  revert: (w) => git(w, 'revert', '--no-edit', 'HEAD'),
  'rebase without it': (w) => {
    w.write('later.txt', 'later\n');
    commit(w, 'later');
    git(w, 'rebase', '-q', '--onto', 'HEAD~2', 'HEAD~1');
  },
};
for (const [name, goBack] of Object.entries(WAYS)) {
  check(`merged work that git took back is merged again: ${name}`, ({ w, one }) => {
    work(one);
    merge(w);
    commit(w);
    const merged = [w.read('a.txt'), w.read('made.txt')];
    goBack(w);
    assert.ok(!w.exists('made.txt'));
    assert.deepEqual(changed(w), ['a.txt', 'made.txt']);
    const { code, out } = w.run(['copy', 'remove', 'one']);
    assert.equal(code, 1);
    assert.match(out.error, /a\.txt, made\.txt/);

    const updated = update(w);
    assert.deepEqual(updated.takenBackByGit, ['a.txt', 'made.txt']);
    assert.equal(one.read('made.txt'), 'by the agent\n');
    assert.equal(one.read('a.txt'), merged[0]);

    const again = merge(w);
    assert.deepEqual(again.changes.added, ['made.txt']);
    assert.deepEqual(again.changes.modified, ['a.txt']);
    assert.deepEqual([w.read('a.txt'), w.read('made.txt')], merged);
    assert.deepEqual(changed(w), []);
    w.ok('copy', 'remove', 'one');
  });
}

check('work that was never committed comes back after a reset or a stash', ({ w, one }) => {
  work(one);
  merge(w);
  git(w, 'stash', '-q', '-u');
  assert.deepEqual(changed(w), ['a.txt', 'made.txt']);
  merge(w);
  assert.equal(w.read('made.txt'), 'by the agent\n');
  git(w, 'reset', '-q', '--hard');
  // Git leaves a file alone that it does not track.
  assert.deepEqual(changed(w), ['a.txt']);
  assert.deepEqual(merge(w).changes.modified, ['a.txt']);
});

check('the same without a branch, where git logs no such reset', ({ w, one }) => {
  git(w, 'checkout', '-q', '--detach');
  work(one);
  merge(w);
  git(w, 'reset', '-q', '--hard');
  assert.deepEqual(changed(w), ['a.txt']);
  merge(w);
  git(w, 'stash', '-q', '-u');
  assert.deepEqual(changed(w), ['a.txt', 'made.txt']);
});

check('what somebody deletes after a merge is deleted in the copy', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  git(w, 'checkout', '-q', '-b', 'other');
  git(w, 'checkout', '-q', 'main');
  w.remove('made.txt');
  w.write('a.txt', TEN);
  assert.deepEqual(changed(w), []);
  commit(w, 'without it');
  git(w, 'checkout', '-q', 'other');
  git(w, 'checkout', '-q', 'main');
  const done = update(w);
  assert.equal(done.takenBackByGit, undefined);
  assert.deepEqual(done.changes.deleted, ['made.txt']);
  assert.equal(one.read('a.txt'), TEN);
});

check('later work on top stays, and only what git took back is new', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  one.write('a.txt', line(one.read('a.txt'), 8, 'again'));
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  w.write('a.txt', line(w.read('a.txt'), 0, 'user'));
  assert.deepEqual(changed(w), ['a.txt']);
  merge(w);
  let all = TEN;
  for (const [i, who] of [[0, 'user'], [3, 'agent'], [8, 'again']]) {
    all = line(all, i, who);
  }
  assert.equal(w.read('a.txt'), all);
});

check('the same lines changed after git went back are a conflict', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  w.write('a.txt', line(TEN, 3, 'user'));
  const { code, out } = w.run(['copy', 'merge', 'one']);
  assert.equal(code, 1);
  assert.deepEqual(out.conflicts.map(({ path }) => path), ['a.txt']);
  assert.equal(w.read('a.txt'), line(TEN, 3, 'user'));
});

check('edits over merged lines are no conflict if git only changed the branch', ({ w, one }) => {
  work(one);
  merge(w);
  git(w, 'checkout', '-q', '-b', 'mine');
  commit(w);
  w.write('a.txt', line(TEN, 3, 'user'));
  assert.deepEqual(merge(w).changes, { added: [], modified: [], deleted: [] });
  update(w);
  assert.equal(one.read('a.txt'), line(TEN, 3, 'user'));
});

check('going back and forward again is as if nothing had happened', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  git(w, 'checkout', '-q', 'HEAD~1');
  // Noted for good by this.
  update(w);
  assert.deepEqual(changed(w), ['a.txt', 'made.txt']);
  git(w, 'checkout', '-q', 'main');
  assert.deepEqual(changed(w), []);
  // So a file that the copy deletes now is deleted in the project.
  one.remove('made.txt');
  assert.deepEqual(merge(w).changes.deleted, ['made.txt']);
  assert.ok(!w.exists('made.txt'));
});

check('the work of two copies: only what git took back comes again', ({ w, one }) => {
  const two = copy(w, 'two');
  work(one);
  merge(w);
  commit(w);
  two.write('two.txt', 'by the second agent\n');
  merge(w, 'two');
  commit(w);
  git(w, 'revert', '--no-edit', 'HEAD~1');
  assert.deepEqual([changed(w, 0), changed(w, 1)], [['a.txt', 'made.txt'], []]);
  git(w, 'reset', '-q', '--hard', 'HEAD~3');
  assert.deepEqual([changed(w, 0), changed(w, 1)], [['a.txt', 'made.txt'], ['two.txt']]);
  merge(w, 'two');
  merge(w);
  assert.equal(w.read('two.txt'), 'by the second agent\n');
  assert.equal(w.read('made.txt'), 'by the agent\n');
});

check('looking and a dry run write nothing down', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  const current = () => w.read('.snapshots/store/current');
  const before = current();
  changed(w);
  const shown = w.ok('copy', 'merge', 'one', '--dry-run');
  assert.deepEqual(shown.changes.added, ['made.txt']);
  w.ok('copy', 'compare', 'one');
  assert.equal(current(), before);
});

check('a copy with merged work that the project lacks is kept for a while', ({ w, one }) => {
  work(one);
  merge(w);
  // Git notes nothing of these.
  w.remove('made.txt');
  git(w, 'checkout', '-q', '--', 'a.txt');
  w.ok('copy', 'remove', 'one');
  assert.ok(!one.exists('made.txt'));
  w.ok('copy', 'restore', 'one');
  assert.equal(one.read('made.txt'), 'by the agent\n');
  assert.equal(one.read('a.txt'), line(TEN, 3, 'agent'));
});

check('old commits that git has deleted do not stop it', ({ w, one }) => {
  work(one);
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  const log = w.read('.git/logs/HEAD');
  git(w, 'reflog', 'expire', '--expire=now', '--all');
  git(w, 'update-ref', '-d', 'ORIG_HEAD');
  git(w, 'gc', '-q', '--prune=now');
  w.write('.git/logs/HEAD', log);
  assert.deepEqual(changed(w), ['a.txt', 'made.txt']);
});

test('a project in a folder of a repository, with a strange name', (t) => {
  const { w, one } = start(t, 'app/some folder');
  one.write('näme x.txt', 'by the agent\n');
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  assert.deepEqual(changed(w), ['näme x.txt']);
});

check('files that are not text', ({ w, one }) => {
  const picture = Buffer.from([0, 1, 2, 255, 0]);
  w.write('p.png', picture);
  commit(w, 'picture');
  update(w);
  one.write('p.png', Buffer.from([0, 9, 9]));
  merge(w);
  commit(w);
  git(w, 'reset', '-q', '--hard', 'HEAD~1');
  assert.deepEqual(changed(w), ['p.png']);
  merge(w);
  assert.deepEqual(w.read('p.png', null), Buffer.from([0, 9, 9]));
});

for (const first of ['one', 'two']) {
  for (const how of ['git', 'undo']) {
    check(`work that went on to another copy is brought by either (${first}, ${how})`, ({ w, one }) => {
      const two = copy(w, 'two');
      work(one);
      const { snapshot } = merge(w);
      commit(w);
      update(w, 'two');
      assert.ok(two.exists('made.txt'));
      if (how === 'git') git(w, 'reset', '-q', '--hard', 'HEAD~1');
      else w.ok('agent', 'undo', snapshot.id);
      merge(w, first);
      assert.equal(w.read('made.txt'), 'by the agent\n');
      assert.equal(w.read('a.txt'), line(TEN, 3, 'agent'));
      const other = first === 'one' ? 'two' : 'one';
      assert.deepEqual(merge(w, other).changes.deleted, []);
      assert.deepEqual(w.files(), one.files());
    });
  }
}

/** Numbers that are the same in every run. */
function randomizer(state) {
  return (below) => {
    state = (Math.imul(state, 1103515245) + 12345) >>> 0;
    return (state >>> 8) % below;
  };
}

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 6);
const SEED = Number(process.env.CODELAPSE_SEED ?? 5);

// Nobody deletes or takes anything back here but git. So whatever an agent made, and
// nobody wrote over, has to stay in its copy or count as work that is to be merged.
check('git takes nothing from a copy in histories made by chance', ({ w }) => {
  const pick = randomizer(SEED);
  w.ok('copy', 'remove', 'one');
  for (let history = 0; history < HISTORIES; history++) {
    git(w, 'checkout', '-q', '-f', 'main');
    const first = git(w, 'rev-parse', 'HEAD');
    const names = [`x${history}`, `y${history}`];
    const copies = names.map((name) => copy(w, name));
    /** Files that each agent made. Nobody else ever writes them. */
    const made = [[], []];
    const done = [];
    for (let i = 0; i < 14; i++) {
      const who = pick(2);
      const what = pick(10);
      if (what < 3) {
        const file = `${history}-${i}.txt`;
        copies[who].write(file, `${file}\n`);
        made[who].push(file);
        // Git puts this one back also without a commit.
        const shared = copies[who].read('a.txt');
        copies[who].write('a.txt', line(shared, 2 + who * 5, file));
        done.push(`${names[who]} writes ${file}`);
      } else if (what < 5) {
        merge(w, names[who]);
        if (pick(3)) commit(w);
        done.push(`merge ${names[who]}`);
      } else if (what === 5) {
        update(w, names[who]);
        done.push(`update ${names[who]}`);
      } else if (what === 6) {
        w.write(`user-${history}-${i}.txt`, 'user\n');
        commit(w);
        done.push('commit');
      } else {
        const since = git(w, 'rev-list', `${first}..HEAD`);
        const commits = since ? since.split('\n').length : 0;
        const back = pick(Math.min(commits, 3) + 1);
        const target = pick(4) ? `HEAD~${back}` : 'main';
        const way = pick(3)
          ? ['reset', '-q', '--hard', target]
          : ['checkout', '-q', '-B', 'side', target];
        // Git notes nothing of what "checkout -f" throws away.
        git(w, 'reset', '-q', '--hard');
        git(w, ...way);
        done.push(`git ${way.join(' ')}`);
      }
      const listed = w.ok('copy', 'list').copies;
      for (const [who, one] of copies.entries()) {
        const { changed: work } = listed.find(({ name }) => name === names[who]);
        for (const file of made[who]) {
          assert.ok(one.exists(file), `${file} is gone: ${done.join('; ')}`);
          // It can also have come to the project with the other copy.
          assert.ok(
            work.includes(file) || w.exists(file),
            `${file} is not listed: ${done.join('; ')}`,
          );
        }
      }
    }
    for (const name of names) {
      merge(w, name);
    }
    for (const file of made.flat()) {
      assert.ok(w.exists(file), `${file} did not come: ${done.join('; ')}`);
    }
    commit(w);
    git(w, 'branch', '-f', `end${history}`);
    git(w, 'checkout', '-q', '-B', 'main');
    names.forEach((name) => w.ok('copy', 'remove', name));
  }
});
