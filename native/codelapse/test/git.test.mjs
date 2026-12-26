// The git commands. Uses the git in PATH.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { today, windows, workspace } from './engine.mjs';

const testBin = process.env.CODELAPSE_TEST_BIN;

// Names that git quotes or reads as patterns. Windows allows fewer of them.
const PATTERN = windows ? 'new dir/n [1].txt' : 'new dir/n [1]*.txt';
const QUOTED = windows ? "new 'nämé'.txt" : 'new "name".txt';

const env = {
  GIT_AUTHOR_NAME: 'A',
  GIT_AUTHOR_EMAIL: 'a@example.com',
  GIT_COMMITTER_NAME: 'A',
  GIT_COMMITTER_EMAIL: 'a@example.com',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: windows ? 'NUL' : '/dev/null',
};

/** A workspace in a repository with one commit. */
function repository(t, engine, sub = '') {
  const w = workspace(t, engine);
  const top = w.dir;
  w.env = env;
  w.git = (...args) =>
    execFileSync('git', args, {
      cwd: w.dir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, ...env },
    });
  w.git('init', '-q', '-b', 'main');
  w.git('config', 'core.autocrlf', 'false');
  if (sub) {
    fs.mkdirSync(path.join(top, sub), { recursive: true });
    w.dir = path.join(top, sub);
    w.top = top;
    w.write('package.json', '{}\n');
  }
  w.write('a.txt', 'one\ntwo\n');
  w.write('d/b.txt', 'b\n');
  w.write('.gitignore', '*.log\n.snapshots/\n');
  w.git('add', '-A');
  w.git('commit', '-q', '-m', 'first');
  return w;
}

const check = (name, body) => test(name, (t) => body(repository(t), t));
const fails = (w, ...args) => {
  const { code, out } = w.run(args);
  assert.equal(code, 1, JSON.stringify(out));
  return out.error;
};
const head = (w) => w.git('rev-parse', 'HEAD').trim();
const clean = (w) => assert.equal(w.git('status', '--porcelain'), '');

/** A snapshot with one file changed, one deleted and one added. */
function changed(w, ...more) {
  w.write('a.txt', 'one\n2\nthree\n');
  w.remove('d/b.txt');
  w.write(PATTERN, 'new\n');
  const id = w.create('my changes', ...more);
  w.git('checkout', '-q', '.');
  w.git('clean', '-fdq');
  return id;
}

check('info, branches and switching', (w) => {
  assert.deepEqual(w.ok('git', 'info'), {
    success: true,
    currentBranch: 'main',
    commitHash: head(w),
    hasChanges: false,
    branches: ['main'],
  });
  w.git('remote', 'add', 'origin', 'https://example.com/x.git');
  w.write('a.txt', 'x');
  const info = w.ok('g', 'info');
  assert.equal(info.remoteUrl, 'https://example.com/x.git');
  assert.equal(info.hasChanges, true);
  assert.deepEqual(w.ok('git', 'branch', 'f/one'), {
    success: true,
    branch: 'f/one',
    checkout: false,
  });
  w.ok('git', 'branch', 'a.txt', '--checkout');
  w.ok('git', 'checkout', 'main');
  assert.equal(w.read('a.txt'), 'x');
  assert.deepEqual(w.ok('git', 'branches'), {
    success: true,
    currentBranch: 'main',
    branches: ['a.txt', 'f/one', 'main'],
  });
  assert.equal(w.ok('git', 'delete-branch', 'f/one').deleted, true);
  assert.match(fails(w, 'git', 'checkout', 'nope'), /git checkout failed: .+/);
  assert.match(fails(w, 'git', 'branch', '--', '-x'), /Invalid branch name/);
  assert.match(fails(w, 'git', 'branch', 'a b'), /Invalid branch name/);
  w.git('checkout', '-q', '--detach');
  assert.equal(w.ok('git', 'info').currentBranch, 'HEAD');
});

test('without a repository', (t) => {
  const w = workspace(t);
  w.env = { ...env, GIT_CEILING_DIRECTORIES: path.dirname(w.dir) };
  assert.equal(fails(w, 'git', 'info'), 'Not a Git repository');
  assert.match(
    w.ok('git', 'auto-commit', 'merge').message,
    /Auto-snapshot created before merge/,
  );
});

test('a git in the workspace is never started', { skip: windows }, (t) => {
  const w = repository(t);
  w.write('git', '#!/bin/sh\ntouch started\n');
  fs.chmodSync(w.path('git'), 0o755);
  w.env = { ...env, PATH: `.:${process.env.PATH}` };
  w.ok('git', 'info');
  assert.equal(w.exists('started'), false);
  w.env = { ...env, PATH: '.' };
  assert.match(fails(w, 'git', 'info'), /git is not available/);
});

check('changes lists every kind with its real name', (w) => {
  w.write('old name.txt', 'a long enough text to be found again\n');
  w.git('add', '-A');
  w.git('commit', '-q', '-m', 'second');
  w.git('mv', 'old name.txt', QUOTED);
  w.write('a.txt', 'changed');
  w.remove('d/b.txt');
  w.write('ü/ x.txt', '');
  const { changes, total } = w.ok('git', 'changes');
  assert.equal(total, 4);
  assert.deepEqual(
    changes.sort((a, b) => (a.file < b.file ? -1 : 1)),
    [
      { file: 'a.txt', status: 'modified', staged: false },
      { file: 'd/b.txt', status: 'deleted', staged: false },
      {
        file: QUOTED,
        status: 'renamed',
        from: 'old name.txt',
        staged: true,
      },
      { file: 'ü/ x.txt', status: 'untracked', staged: false },
    ],
  );
});

check('log keeps messages with separators whole', (w) => {
  w.git('commit', '-q', '--allow-empty', '-m', 'a | b | c');
  w.git('commit', '-q', '--allow-empty', '--allow-empty-message', '-m', '');
  const { commits, total } = w.ok('git', 'log');
  assert.equal(total, 3);
  assert.deepEqual(
    commits.map((c) => c.message),
    ['', 'a | b | c', 'first'],
  );
  assert.equal(commits[0].hash, head(w));
  assert.equal(commits[0].author, 'A');
  assert.equal(w.ok('git', 'log', '--limit', '1').total, 1);
});

check('auto-commit takes a snapshot', (w) => {
  const answer = w.ok('git', 'auto-commit', 'rebase');
  const [snapshot] = w.ok('snapshot', 'list').snapshots;
  assert.deepEqual(answer, {
    success: true,
    operation: 'rebase',
    snapshot: {
      id: snapshot.id,
      description: 'Auto-snapshot before rebase',
    },
    message: 'Auto-snapshot created before rebase',
  });
  assert.deepEqual(snapshot.tags, ['auto', 'git']);
  assert.equal(
    snapshot.notes,
    'Created automatically before the git operation "rebase" (includeUntracked: false).',
  );
});

check('commit holds what the snapshot holds', (w) => {
  const id = changed(w);
  const answer = w.ok('git', 'commit', id);
  assert.deepEqual(answer, {
    success: true,
    snapshotId: id,
    commitHash: head(w),
    branch: 'main',
    message: `Snapshot ${id}: my changes`,
    skipped: [
      {
        path: PATTERN,
        reason: 'git does not track this file; use -u to include it',
      },
    ],
  });
  clean(w);
  assert.equal(w.read('a.txt'), 'one\n2\nthree\n');
  assert.equal(w.exists('d'), false);
  assert.equal(w.exists('new dir'), false);
  assert.deepEqual(w.list(), [id], 'no backup is needed');
  assert.ok(
    fails(w, 'git', 'commit', id).includes(
      `only adds files git has not tracked (${PATTERN})`,
    ),
  );
  w.ok('git', 'commit', id, '-u', '-b', 'side', '-m', '-x "quoted"\n\nbody');
  clean(w);
  assert.equal(w.git('log', '-1', '--format=%B').trim(), '-x "quoted"\n\nbody');
  assert.equal(w.read(PATTERN), 'new\n');
  assert.equal(w.ok('git', 'info').currentBranch, 'side');
  assert.match(fails(w, 'git', 'commit', id), /there is nothing to commit/);
});

check('commit leaves files alone that git ignores', (w) => {
  w.write('.snapshotignore', 'nothing\n');
  w.write('x.log', 'old');
  w.git('add', '.snapshotignore');
  w.git('commit', '-q', '-m', 'second');
  w.write('a.txt', 'a');
  const id = w.create();
  w.git('checkout', '-q', '.');
  w.write('x.log', 'now');
  w.write('y.log', 'now');
  w.ok('git', 'commit', id, '-u');
  assert.equal(w.read('x.log'), 'now');
  assert.equal(w.read('y.log'), 'now');
  assert.equal(w.read('a.txt'), 'a');
});

check('commit refuses to touch unsaved work', (w) => {
  const id = changed(w);
  w.write('mine.txt', 'mine');
  assert.match(fails(w, 'git', 'commit', id), /dirty working tree/);
  w.remove('mine.txt');
  w.write('a.txt', 'mine');
  assert.match(fails(w, 'git', 'commit', id), /dirty working tree/);
  assert.equal(w.read('a.txt'), 'mine');
});

check('a snapshot folder git does not ignore is no unsaved work', (w) => {
  w.write('.gitignore', '');
  w.git('add', '-A');
  w.git('commit', '-q', '-m', 'second');
  w.write('a.txt', 'a');
  const id = w.create();
  w.git('checkout', '-q', '.');
  w.ok('git', 'commit', id);
  assert.equal(w.git('show', '--name-only', '--format=').trim(), 'a.txt');
});

test('a commit that fails leaves everything as it was', (t) => {
  const w = repository(t);
  const id = changed(w);
  const files = w.files();
  const before = head(w);
  w.write(
    '.git/hooks/pre-commit',
    '#!/bin/sh\necho "lint says no" >&2\nexit 1\n',
  );
  fs.chmodSync(w.path('.git/hooks/pre-commit'), 0o755);
  for (const more of [[], ['-u'], ['-u', '-b', 'side']]) {
    const error = fails(w, 'git', 'commit', id, ...more);
    assert.match(error, /Nothing was committed .* lint says no/);
    clean(w);
    assert.deepEqual(w.files(), files);
    assert.equal(head(w), before);
    assert.deepEqual(w.ok('git', 'branches').branches, ['main']);
    assert.equal(w.ok('git', 'info').currentBranch, 'main');
  }
  w.git('checkout', '-q', '--detach');
  fails(w, 'git', 'commit', id, '-b', 'side');
  assert.equal(w.ok('git', 'info').currentBranch, 'HEAD');
  assert.deepEqual(w.ok('git', 'branches').branches, ['main']);
  assert.match(fails(w, 'git', 'commit', id, '-b', 'main'), /main/);
  clean(w);
});

test('a hook that takes a snapshot does not wait for the commit', (t) => {
  const w = repository(t);
  const id = changed(w);
  const bin = w.engine.command[0].replaceAll('\\', '/');
  w.write(
    '.git/hooks/pre-commit',
    `#!/bin/sh\nexec "${bin}" --timeout 500 git auto-commit commit\n`,
  );
  fs.chmodSync(w.path('.git/hooks/pre-commit'), 0o755);
  w.ok('git', 'commit', id);
  clean(w);
});

check('commit in a new repository and in a folder of a larger one', (w, t) => {
  const fresh = workspace(t);
  fresh.env = env;
  fresh.git = w.git;
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: fresh.dir });
  fresh.write('.gitignore', '.snapshots/\npackage.json\n.gitignore\n');
  fresh.write('x.txt', 'x');
  const first = fresh.create();
  fresh.remove('x.txt');
  fresh.ok('git', 'commit', first, '-u');
  assert.equal(fresh.ok('git', 'log').total, 1);
  assert.equal(fresh.read('x.txt'), 'x');

  const sub = repository(t, undefined, 'packages/p');
  const id = changed(sub);
  fs.writeFileSync(path.join(sub.top, 'note.txt'), 'not part of this');
  sub.ok('git', 'commit', id, '-u');
  assert.equal(
    sub.git('show', '-z', '--name-only', '--format=').split('\0').length - 1,
    3,
  );
  assert.deepEqual(sub.ok('git', 'compare', id, head(sub)).differences, []);
  sub.write('a.txt', 'more');
  assert.deepEqual(
    sub.ok('git', 'changes').changes.map((c) => c.file),
    ['a.txt'],
  );
});

check('commit --push', (w, t) => {
  const remote = workspace(t);
  execFileSync('git', ['init', '-q', '--bare', '.'], { cwd: remote.dir });
  const id = changed(w);
  assert.match(
    fails(w, 'git', 'commit', id, '-p'),
    /Commit [0-9a-f]{40} was made, but not pushed/,
  );
  w.git('remote', 'add', 'origin', remote.dir);
  w.ok('git', 'commit', id, '-u', '-p', '-b', 'side');
  assert.equal(w.git('rev-parse', 'origin/side').trim(), head(w));
});

check('compare names added, modified and deleted files', (w) => {
  const id = changed(w);
  assert.deepEqual(w.ok('git', 'compare', id, head(w)), {
    success: true,
    snapshotId: id,
    commitHash: head(w),
    differences: [
      { file: 'a.txt', changeType: 'modified' },
      { file: 'd/b.txt', changeType: 'deleted' },
      { file: PATTERN, changeType: 'added' },
    ],
  });
  const full = w.ok('git', 'compare', id, head(w).slice(0, 8), '-f');
  assert.deepEqual(full.differences[0], {
    file: 'a.txt',
    changeType: 'modified',
    linesAdded: 2,
    linesRemoved: 1,
  });
  assert.equal(full.differences[1].linesRemoved, 1);
  assert.deepEqual(full.fileChanges, {
    added: [PATTERN],
    modified: ['a.txt'],
    deleted: ['d/b.txt'],
  });
  assert.match(fails(w, 'git', 'compare', id, 'main'), /Invalid commit hash/);
  assert.match(
    fails(w, 'git', 'compare', id, '00000000'),
    /git ls-tree failed/,
  );
});

check('branches are found wherever git keeps them', (w) => {
  const branches = () => w.ok('git', 'branches').branches;
  for (const name of ['a/b', 'a-b', 'old']) {
    w.git('branch', name);
  }
  w.git('pack-refs', '--all');
  assert.deepEqual(branches(), ['a-b', 'a/b', 'main', 'old']);
  w.git('branch', '-D', 'old');
  w.git('branch', 'new');
  assert.deepEqual(branches(), ['a-b', 'a/b', 'main', 'new']);
});

check('compare sees what is really different', (w) => {
  const big = Buffer.alloc(3 << 20, 'line of text\n');
  w.write('big.txt', big);
  w.write('photo.bin', Buffer.from([0, 1, 2, 255]));
  w.write('lines.txt', 'a\nb\n');
  w.write('returns.txt', 'a\r\nb\r\n');
  w.write('build.log', 'kept in git by force');
  w.write('large.dat', 'the real file');
  w.git('add', '-A');
  w.git('add', '-f', 'build.log');
  // What git keeps for a file that is in LFS.
  const hash = createHash('sha256').update('the real file').digest('hex');
  const note = execFileSync('git', ['hash-object', '-w', '--stdin'], {
    cwd: w.dir,
    input: `version https://git-lfs.github.com/spec/v1\noid sha256:${hash}\nsize 13\n`,
    encoding: 'utf8',
  }).trim();
  w.git('update-index', '--cacheinfo', `100644,${note},large.dat`);
  w.git('commit', '-q', '-m', 'second');
  w.write('lines.txt', 'a\r\nb\r\n');
  const id = w.create();
  assert.deepEqual(w.ok('git', 'compare', id, head(w)).differences, []);
  w.write('photo.bin', Buffer.from([0, 1, 2, 254]));
  w.write('large.dat', 'another file');
  const { differences } = w.ok('git', 'compare', w.create(), head(w), '-f');
  assert.deepEqual(
    differences.map((d) => d.file),
    ['large.dat', 'photo.bin'],
  );
  assert.equal(differences[1].linesAdded, undefined);
});

test(
  'a commit that is stopped is undone or complete',
  { skip: !testBin && 'CODELAPSE_TEST_BIN is not set' },
  (t) => {
    const command = [path.resolve(testBin)];
    let undone = 0;
    let complete = 0;
    for (let n = 1; n < 60; n++) {
      const w = repository(t, { name: 'new', command });
      const id = changed(w);
      const files = w.files();
      const before = head(w);
      const { code } = w.run(['git', 'commit', id, '-u', '-b', 'side'], {
        CODELAPSE_CRASH_AT: String(n),
      });
      w.ok('status');
      clean(w);
      if (head(w) === before) {
        assert.deepEqual(w.files(), files);
        undone++;
      } else {
        assert.deepEqual(w.ok('git', 'compare', id, head(w)).differences, []);
        complete++;
      }
      if (code === 0) {
        break;
      }
      assert.equal(code, 99);
    }
    assert.ok(undone > 5 && complete > 1, `${undone} ${complete}`);
  },
);

test(
  "the answers have the shape of today's",
  { skip: !today && 'CODELAPSE_CLI is not set' },
  (t) => {
    const [mine, theirs] = [repository(t), repository(t, today)];
    const ids = [mine, theirs].map((w) => {
      w.git('remote', 'add', 'origin', 'https://example.com/x.git');
      return changed(w);
    });
    const hide = (out, i) =>
      JSON.parse(
        JSON.stringify(out)
          .replaceAll(ids[i], 'ID')
          .replace(/[0-9a-f]{40}/g, 'HASH')
          .replace(/snapshot-\d+-[0-9a-f]+/g, 'NEW'),
      );
    const same = (...args) => {
      const [a, b] = [mine, theirs].map((w, i) =>
        hide(
          w.run([...args.map((x) => (x === 'ID' ? ids[i] : x)), '--json']).out,
          i,
        ),
      );
      // This list is new.
      delete a.skipped;
      assert.deepEqual(a, b, args.join(' '));
    };
    same('git', 'info');
    same('git', 'branches');
    same('git', 'branch', 'one');
    same('git', 'delete-branch', 'one');
    same('git', 'auto-commit', 'merge');
    same('git', 'commit', 'ID', '-b', 'side', '-m', 'x');
    same('git', 'checkout', 'main');
    same('git', 'branch', 'a..b;');
  },
);

/** Only what the last commit holds, sorted. */
const committed = (w) =>
  w
    .git('show', '-z', '--name-only', '--format=')
    .split('\0')
    .filter(Boolean)
    .sort();

check('commit after a restore holds the snapshot and no other work', (w) => {
  const id = changed(w);
  w.write('other.log', 'mine');
  w.git('add', '-f', 'other.log');
  w.ok('snapshot', 'restore', id, '--files', `a.txt,${PATTERN}`);
  w.remove('d/b.txt');
  w.write('d/late.txt', 'late');
  const answer = w.ok('git', 'commit', id, '-m', 'after');
  assert.deepEqual(committed(w), ['a.txt', 'd/b.txt']);
  assert.deepEqual(
    answer.skipped.map(({ path }) => path),
    [PATTERN],
  );
  assert.equal(w.git('diff', '--cached', '--name-only').trim(), 'other.log');
  assert.equal(w.read('other.log'), 'mine');
  w.ok('git', 'commit', id, '-u', '-b', 'side', '-m', 'new too');
  assert.deepEqual(committed(w), [PATTERN]);
  assert.equal(w.git('diff', '--cached', '--name-only').trim(), 'other.log');
  assert.match(fails(w, 'git', 'commit', id, '-u'), /nothing to commit/);
});

check('a failed commit after a restore leaves git as it was', (w) => {
  const id = changed(w);
  w.ok('snapshot', 'restore', id);
  w.write(
    '.git/hooks/pre-commit',
    '#!/bin/sh\necho "lint says no" >&2\nexit 1\n',
  );
  fs.chmodSync(w.path('.git/hooks/pre-commit'), 0o755);
  const before = [head(w), w.git('status', '--porcelain'), w.files()];
  const error = fails(w, 'git', 'commit', id, '-u', '-b', 'side');
  assert.match(error, /Nothing was committed .* lint says no/);
  const after = [head(w), w.git('status', '--porcelain'), w.files()];
  assert.deepEqual(after, before);
  assert.deepEqual(w.ok('git', 'branches').branches, ['main']);
});

check('commit after a restore stays in its folder', (_, t) => {
  const w = repository(t, undefined, 'packages/p');
  fs.writeFileSync(path.join(w.top, 'top.txt'), 'one');
  w.git('add', path.join(w.top, 'top.txt'));
  w.git('commit', '-q', '-m', 'top');
  const id = changed(w);
  w.ok('snapshot', 'restore', id);
  fs.writeFileSync(path.join(w.top, 'top.txt'), 'two');
  w.ok('git', 'commit', id);
  assert.deepEqual(committed(w), ['packages/p/a.txt', 'packages/p/d/b.txt']);
});

test('compare sees what became a program', { skip: windows }, (t) => {
  const w = repository(t);
  fs.chmodSync(w.path('a.txt'), 0o755);
  const id = w.create();
  const compare = () => w.ok('git', 'compare', id, head(w)).differences;
  assert.deepEqual(
    compare().map(({ file, changeType }) => [file, changeType]),
    [['a.txt', 'modified']],
  );
  // As on a disk that shows every file as a program.
  w.git('config', 'core.fileMode', 'false');
  assert.deepEqual(compare(), []);
});

check('auto-commit makes no second snapshot of the same files', (w) => {
  const first = w.ok('git', 'auto-commit', 'rebase').snapshot;
  const again = w.ok('git', 'auto-commit', 'push');
  assert.deepEqual(again.snapshot, first);
  assert.match(again.message, /the last snapshot has everything/);
  assert.equal(w.list().length, 1);
});

check('hooks are for the project they were installed in', (_, t) => {
  const w = repository(t, undefined, "packages/it's p");
  const other = path.join(w.top, 'other');
  fs.mkdirSync(other);
  const inside = (dir, body) => {
    const before = w.dir;
    w.dir = dir;
    try {
      return body();
    } finally {
      w.dir = before;
    }
  };
  const actions = (command) =>
    w.ok('git', command).results.map(({ action }) => action);
  assert.deepEqual(actions('install-hooks'), Array(3).fill('installed'));
  inside(other, () => {
    fs.writeFileSync(path.join(other, 'package.json'), '{}');
    assert.deepEqual(actions('install-hooks'), Array(3).fill('upgraded'));
  });
  w.write('a.txt', 'more');
  w.git('commit', '-qam', 'second');
  w.git('rebase', '-q', '--force-rebase', 'HEAD~1');
  assert.equal(w.list().length, 1);
  assert.equal(inside(other, () => w.list()).length, 1);
  assert.equal(fs.existsSync(path.join(w.top, '.snapshots')), false);

  assert.deepEqual(
    inside(other, () => actions('uninstall-hooks')),
    Array(3).fill('kept for other projects'),
  );
  const hook = path.join(w.top, '.git/hooks/pre-rebase');
  const text = fs.readFileSync(hook, 'utf8');
  assert.match(text, /packages\/it'\\''s p/);
  assert.doesNotMatch(text, /other'/);
  assert.deepEqual(actions('uninstall-hooks'), Array(3).fill('removed'));
  assert.equal(fs.existsSync(hook), false);
});

check('hooks are not put where other repositories use them', (w, t) => {
  const shared = workspace(t);
  w.git('config', 'core.hooksPath', shared.dir.replaceAll('\\', '/'));
  assert.match(fails(w, 'git', 'install-hooks'), /outside this repository/);
  assert.equal(shared.exists('pre-push'), false);
  w.git('config', 'core.hooksPath', '.husky');
  w.ok('git', 'install-hooks');
  assert.equal(w.exists('.husky/pre-push'), true);
  // Those of an earlier version can still be renewed and removed.
  fs.cpSync(w.path('.husky'), shared.dir, { recursive: true });
  w.git('config', 'core.hooksPath', shared.dir.replaceAll('\\', '/'));
  w.ok('git', 'install-hooks', '--upgrade');
  w.ok('git', 'uninstall-hooks');
  assert.equal(shared.exists('pre-push'), false);
});

check('diagnostics names files git has and snapshots do not', (w) => {
  const leftOut = () => w.ok('diagnostics', 'run').git.leftOut;
  w.write('.vscode/codelapse.json', '{}');
  w.git('add', '-A');
  assert.deepEqual(leftOut(), []);
  w.write('kept.log', 'x');
  w.write('node_modules/mine/index.js', 'x');
  w.write('gone.log', 'x');
  w.git('add', '-f', 'kept.log', 'node_modules', 'gone.log');
  w.remove('gone.log');
  assert.deepEqual(leftOut(), ['kept.log', 'node_modules/mine/index.js']);
  const { checks, summary, healthy } = w.ok('diagnostics', 'run');
  assert.match(
    checks.find(({ name }) => name === 'git').detail,
    /leave out 2 file\(s\) that git tracks.*kept\.log/,
  );
  assert.equal(summary.warnings, 1);
  assert.equal(healthy, true);
});
