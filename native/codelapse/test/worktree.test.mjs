// Worktrees must be exactly what git would have made, and nothing may be lost.

import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { root, windows, workspace } from './engine.mjs';

const testBin = process.env.CODELAPSE_TEST_BIN;

const env = {
  GIT_AUTHOR_NAME: 'A',
  GIT_AUTHOR_EMAIL: 'a@example.com',
  GIT_COMMITTER_NAME: 'A',
  GIT_COMMITTER_EMAIL: 'a@example.com',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: windows ? 'NUL' : '/dev/null',
  // Tests say themselves when to tidy.
  CODELAPSE_NO_BACKGROUND: '1',
};

/** A repository in a folder of its own, with room for worktrees next to it. */
function repository(t, engine) {
  const w = workspace(t, engine);
  w.base = w.dir;
  w.dir = path.join(w.base, 'main');
  fs.mkdirSync(w.dir);
  w.env = env;
  w.at = (name, ...rest) => path.join(w.base, name, ...rest);
  w.gitIn = (dir, ...args) =>
    execFileSync('git', args, {
      cwd: dir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, ...env },
    });
  w.git = (...args) => w.gitIn(w.dir, ...args);
  w.wt = (...args) => w.ok('worktree', ...args);
  w.git('init', '-q', '-b', 'main');
  w.git('config', 'core.autocrlf', 'false');
  w.write('.gitignore', 'node_modules\n*.log\n.env\n');
  w.write('a.txt', 'a\n');
  w.write('empty', '');
  w.write('src/deep/er/b.ts', 'b\n'.repeat(5000));
  w.write('src/deep-sibling/c.ts', 'c');
  w.write('src/with space/naïve 文件.md', 'unicode\n');
  w.write('big.bin', Buffer.alloc(3 * 1024 * 1024 + 17, 'xyz'));
  for (let i = 0; i < 120; i++) {
    w.write(`many/${i}.txt`, `${i}\n`);
  }
  if (!windows) {
    w.write('run.sh', '#!/bin/sh\n');
    fs.chmodSync(w.path('run.sh'), 0o755);
    fs.symlinkSync('src/deep', w.path('link'));
  }
  w.git('add', '-A');
  w.git('commit', '-q', '-m', 'one');
  settle(w);
  return w;
}

/** Makes git's list newer than the files, as it is after a second of rest. */
function settle(w) {
  const old = Date.now() / 1000 - 100;
  const files = w.git('ls-files', '-z').split('\0').filter(Boolean);
  for (const file of files) {
    fs.lutimesSync(w.path(file), old, old);
  }
  w.git('update-index', '-q', '--refresh');
}

function tree(top, dir = '') {
  return fs
    .readdirSync(path.join(top, dir), { withFileTypes: true })
    .filter((entry) => entry.name !== '.git')
    .flatMap((entry) => {
      const rel = path.join(dir, entry.name);
      const full = path.join(top, rel);
      if (entry.isDirectory()) {
        return [`${rel}/`, ...tree(top, rel)];
      }
      if (entry.isSymbolicLink()) {
        return [`${rel} -> ${fs.readlinkSync(full)}`];
      }
      const mode = windows ? '' : fs.statSync(full).mode.toString(8);
      return [`${rel} ${mode} ${fs.readFileSync(full, 'base64')}`];
    })
    .sort();
}

/** Compares with what git makes itself. */
function sameAsGit(w, name, what = 'main') {
  const git = w.at(`git-${name}`);
  w.git('worktree', 'add', '-q', '--detach', git, what);
  const made = w.at(name);
  // This does not look at the files if their state is as the list says.
  if (!windows) {
    w.gitIn(made, 'diff-files', '--quiet');
  }
  assert.equal(w.gitIn(made, 'status', '--porcelain'), '');
  assert.deepEqual(tree(made), tree(git));
  assert.equal(w.gitIn(made, 'ls-files', '-s'), w.gitIn(git, 'ls-files', '-s'));
  w.gitIn(made, 'fsck', '--no-dangling');
  const { worktrees } = w.wt('list');
  const listed = worktrees.find((one) => one.path === made);
  assert.ok(listed && !listed.unfinished && !('locked' in listed));
}

const fails = (w, ...args) => {
  const { code, out } = w.run(['worktree', ...args]);
  assert.equal(code, 1, JSON.stringify(out));
  return out.error;
};
const check = (name, body, options = {}) =>
  test(name, options, (t) => body(repository(t), t));
/** Runs with files copied, and with a spare. */
const both = (name, body, options) => {
  for (const spare of [false, true]) {
    check(
      `${name}, ${spare ? 'from a spare' : 'copied'}`,
      (w) => {
        body(
          w,
          (...args) => {
            const added = w.wt('add', ...args);
            assert.equal(added.fromSpare, spare);
            return added;
          },
          (...args) => {
            if (spare) {
              assert.equal(w.wt('prepare', ...args).spares.ready, 1);
            }
          },
        );
      },
      options,
    );
  }
};

both('a new worktree is what git makes', (w, add, prepare) => {
  prepare();
  const added = add('../new');
  assert.equal(added.branch, 'new');
  assert.equal(added.path, w.at('new'));
  assert.equal(added.commit, w.git('rev-parse', 'HEAD').trim());
  assert.equal(added.warnings, undefined);
  assert.equal(w.gitIn(w.at('new'), 'branch', '--show-current'), 'new\n');
  sameAsGit(w, 'new');
  // The two do not share anything that can be changed.
  fs.writeFileSync(w.at('new', 'big.bin'), 'changed', { flag: 'r+' });
  assert.equal(w.read('big.bin').slice(0, 7), 'xyzxyzx');
  assert.equal(w.git('status', '--porcelain'), '');
  w.gitIn(w.at('new'), 'commit', '-qam', 'two');
});

both('edits in the old worktree stay there', (w, add, prepare) => {
  prepare();
  w.write('a.txt', 'A\n'); // As long as before.
  w.remove('src/deep/er/b.ts');
  w.write('staged.txt', 'staged\n');
  w.write('many/1.txt', 'staged too\n');
  w.write('loose.txt', 'not staged\n');
  w.git('add', 'staged.txt', 'many/1.txt');
  const before = w.git('status', '--porcelain');
  add('../new');
  sameAsGit(w, 'new');
  assert.equal(w.git('status', '--porcelain'), before);
});

both('another commit, branch or no branch', (w, add, prepare) => {
  prepare();
  w.git('checkout', '-q', '-b', 'other');
  w.write('a.txt', 'other\n');
  w.write('src', 'a file now\n', w.remove('src'));
  w.write('new dir/x', 'x\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  assert.equal(add('../b1', 'other-2', '--from', 'main').branch, 'other-2');
  sameAsGit(w, 'b1', 'main');
  w.git('checkout', '-q', '--detach');
  prepare();
  w.git('checkout', '-q', 'main');
  assert.equal(add('../b2', 'other').branch, 'other');
  sameAsGit(w, 'b2', 'other');
  prepare();
  const added = add('../b3', '--detach', '--from', 'other~1');
  assert.equal(added.branch, null);
  sameAsGit(w, 'b3', 'main');
});

check('an edit in the same moment as the list is not trusted', (w) => {
  w.write('a.txt', '1\n');
  w.git('commit', '-qam', 'two');
  w.write('a.txt', '2\n');
  w.wt('add', '../new');
  sameAsGit(w, 'new');
});

for (const [name, change] of [
  ['version 4', (w) => w.git('update-index', '--index-version', '4')],
  ['hidden', (w) => w.git('update-index', '--skip-worktree', 'a.txt')],
  ['trusted', (w) => w.git('update-index', '--assume-unchanged', 'a.txt')],
  ['split', (w) => w.git('update-index', '--split-index')],
  ['no', (w) => fs.rmSync(w.path('.git/index'))],
  ['a damaged', (w) => fs.truncateSync(w.path('.git/index'), 700)],
]) {
  check(`${name} list of files is left to git`, (w) => {
    change(w);
    w.write('a.txt', 'edit\n');
    w.wt('add', '../new');
    fs.rmSync(w.path('.git/index'), { force: true });
    sameAsGit(w, 'new');
  });
}

check('sparse worktrees have what git gives them', (w) => {
  w.git('sparse-checkout', 'set', 'many');
  w.wt('add', '../new');
  assert.equal(w.gitIn(w.at('new'), 'status', '--porcelain'), '');
  w.git('worktree', 'add', '-q', '--detach', w.at('git'));
  assert.deepEqual(tree(w.at('new')), tree(w.at('git')));
});

check('repositories with SHA-256', (w) => {
  w.remove('.git');
  const made = spawnSync('git', ['init', '-q', '--object-format=sha256'], {
    cwd: w.dir,
  });
  assert.equal(made.status, 0);
  w.git('add', '-A');
  w.git('commit', '-qm', 'one');
  w.wt('add', '../new');
  sameAsGit(w, 'new', 'HEAD');
});

check('line endings and filters', (w) => {
  w.write('.gitattributes', '*.crlf text eol=crlf\n*.up filter=up\n');
  w.git('config', 'filter.up.smudge', 'tr a-z A-Z');
  w.git('config', 'filter.up.clean', 'tr A-Z a-z');
  w.write('x.crlf', 'one\r\ntwo\r\n');
  w.write('x.up', 'TEXT\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  settle(w);
  w.wt('add', '../new');
  sameAsGit(w, 'new');
  assert.equal(
    fs.readFileSync(w.at('new', 'x.crlf'), 'utf8'),
    'one\r\ntwo\r\n',
  );
  // Other rules in the wanted commit.
  w.wt('add', '../old', '--from', 'main~1');
  sameAsGit(w, 'old', 'main~1');
});

check('from inside another worktree, and in a folder of the project', (w) => {
  w.wt('add', '../one');
  const main = w.dir;
  w.dir = w.at('one', 'src');
  const added = w.wt('add', '../../two', '--detach');
  assert.equal(added.path, w.at('two'));
  w.dir = main;
  sameAsGit(w, 'two');
});

check('a branch on the server is followed', (w) => {
  w.git('branch', 'theirs');
  w.git('clone', '-q', w.dir, w.at('clone'));
  w.dir = w.at('clone');
  assert.equal(w.wt('add', '../t', 'theirs').branch, 'theirs');
  const follows = (dir, name) =>
    w.gitIn(dir, 'for-each-ref', '--format=%(upstream:short)', name).trim();
  assert.equal(follows(w.dir, 'refs/heads/theirs'), 'origin/theirs');
  w.wt('add', '../u', 'mine');
  assert.equal(follows(w.dir, 'refs/heads/mine'), '');
});

check('hooks run as with git', (w) => {
  if (windows) {
    return;
  }
  w.write(
    '.git/hooks/post-checkout',
    '#!/bin/sh\necho "$1 $2 $3" > hooked.log\npwd >> hooked.log\n',
  );
  fs.chmodSync(w.path('.git/hooks/post-checkout'), 0o755);
  w.wt('add', '../new');
  w.git('worktree', 'add', '-q', '--detach', w.at('git'));
  const said = (name) =>
    fs.readFileSync(w.at(name, 'hooked.log'), 'utf8').replace(w.at(name), '');
  assert.equal(said('new'), said('git'));
  w.write('.git/hooks/post-checkout', '#!/bin/sh\necho no >&2\nexit 3\n');
  assert.match(w.wt('add', '../more').warnings[0], /hook failed.*no/);
});

check('what git sets for hooks does not lead elsewhere', (w) => {
  const elsewhere = {
    GIT_DIR: w.path('nowhere'),
    GIT_INDEX_FILE: w.path('nothing'),
    GIT_WORK_TREE: '/',
  };
  const { code, out } = w.run(['worktree', 'add', '../new'], elsewhere);
  assert.equal(code, 0, JSON.stringify(out));
  sameAsGit(w, 'new');
});

// ---- What git does not track ----

both('included files come along', (w, add, prepare) => {
  w.write('node_modules/pkg/index.js', 'one\n');
  w.write('.env', 'SECRET=1\n');
  w.write('node_modules/.snapshots/x', 'x');
  const old = new Date(Date.now() - 1e7);
  fs.utimesSync(w.path('node_modules/pkg/index.js'), old, old);
  if (!windows) {
    fs.chmodSync(w.path('.env'), 0o600);
    fs.mkdirSync(w.path('node_modules/.bin'));
    fs.symlinkSync('../pkg/index.js', w.path('node_modules/.bin/pkg'));
    fs.symlinkSync(w.path('node_modules/pkg'), w.path('node_modules/full'));
    w.write('node_modules/closed/file', 'x');
    fs.chmodSync(w.path('node_modules/closed'), 0o555);
  }
  prepare('--include', 'node_modules,.env');
  const added = add('../new', '--include', 'node_modules,.env');
  assert.deepEqual(added.included.sort(), ['.env', 'node_modules']);
  const at = (...parts) => w.at('new', ...parts);
  assert.equal(fs.readFileSync(at('.env'), 'utf8'), 'SECRET=1\n');
  const copied = fs.statSync(at('node_modules/pkg/index.js'));
  assert.equal(Math.round(copied.mtimeMs), Math.round(+old));
  assert.ok(!fs.existsSync(at('node_modules/.snapshots')));
  if (!windows) {
    assert.equal(fs.statSync(at('.env')).mode & 0o777, 0o600);
    assert.equal(
      fs.readlinkSync(at('node_modules/full')),
      at('node_modules/pkg'),
    );
    assert.equal(fs.statSync(at('node_modules/closed')).mode & 0o777, 0o555);
    fs.chmodSync(w.path('node_modules/closed'), 0o755);
  }
  assert.equal(w.gitIn(w.at('new'), 'status', '--porcelain'), '');
});

check('a spare with old packages is not used for them', (w) => {
  w.write('node_modules/a.js', 'one\n');
  w.write('node_modules/deep/b.js', 'one\n');
  w.wt('prepare', '--include', 'node_modules');
  w.write('node_modules/deep/b.js', 'two\n');
  w.remove('node_modules/a.js');
  const added = w.wt('add', '../new', '--include', 'node_modules');
  assert.equal(added.fromSpare, true);
  assert.deepEqual(
    tree(w.at('new', 'node_modules')),
    tree(w.path('node_modules')),
  );
  // Without the option, it is as the spares are.
  w.wt('prepare', '--include', 'node_modules');
  assert.deepEqual(w.wt('add', '../same').included, ['node_modules']);
  w.wt('tidy');
  assert.equal(w.wt('add', '../bare', '--include', '').fromSpare, true);
  assert.ok(!fs.existsSync(w.at('bare', 'node_modules')));
});

check('.worktreeinclude names ignored files to bring', (w) => {
  w.write('.worktreeinclude', 'node_modules\n.env\nnot-ignored\n');
  w.write('.env', 'x');
  w.write('sub/.env', 'y');
  w.write('some.log', 'z');
  w.write('not-ignored', 'z');
  w.write('node_modules/pkg/index.js', 'one\n');
  const added = w.wt('add', '../new');
  assert.deepEqual(added.included.sort(), ['.env', 'node_modules', 'sub/.env']);
  assert.equal(fs.readFileSync(w.at('new', 'sub/.env'), 'utf8'), 'y');
  assert.ok(fs.existsSync(w.at('new', 'node_modules/pkg/index.js')));
  assert.ok(!fs.existsSync(w.at('new', 'some.log')));
});

check('a Python environment is copied with a warning', (w) => {
  w.write('venv.log/pyvenv.cfg', 'home = /usr/bin\n');
  const { warnings } = w.wt('add', '../new', '--include', 'venv.log');
  assert.match(warnings[0], /Python environment/);
});

check('what cannot be included', (w) => {
  assert.match(fails(w, 'add', '../new', '--include', 'src'), /git tracks/);
  assert.match(fails(w, 'add', '../new', '--include', 'gone'), /not exist/);
  assert.match(fails(w, 'add', '../new', '--include', '../x'), /inside/);
  assert.match(
    fails(w, 'add', '../new', '--include', '.git'),
    /Cannot include/,
  );
  assert.ok(!fs.existsSync(w.at('new')));
});

// ---- Failures leave nothing behind ----

check('refusals change nothing', (w) => {
  w.git('branch', 'there');
  const before = w.git('for-each-ref');
  fs.mkdirSync(w.at('full'));
  fs.writeFileSync(w.at('full', 'x'), 'x');
  assert.match(fails(w, 'add', '../full'), /not empty/);
  assert.match(fails(w, 'add', '../new', 'main'), /main/);
  assert.match(fails(w, 'add', '../new', 'there', '--from', 'main'), /exists/);
  assert.match(fails(w, 'add', '../new', '--from', 'nope'), /no commit/);
  assert.match(fails(w, 'add', '../new', 'a..b'), /./);
  w.wt('prepare');
  assert.match(fails(w, 'add', '../new', 'main'), /main/);
  assert.equal(w.wt('list').spares.ready, 1);
  assert.equal(w.git('for-each-ref'), before);
  assert.equal(w.wt('list').worktrees.length, 1);
  assert.ok(!fs.existsSync(w.at('new')));
  fs.mkdirSync(w.at('empty'));
  w.wt('add', '../empty');
});

check('a repository without a commit', (w) => {
  w.remove('.git');
  w.git('init', '-q');
  assert.match(fails(w, 'add', '../new'), /needs a commit/);
  w.remove('.git');
  assert.match(fails(w, 'add', '../new'), /Not a Git repository/);
});

check('a missing object takes everything back', (w) => {
  w.git('checkout', '-q', '-b', 'broken');
  w.write('only-here.txt', 'broken content\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const hash = w.git('rev-parse', 'HEAD:only-here.txt').trim();
  w.git('checkout', '-q', 'main');
  fs.rmSync(w.path(`.git/objects/${hash.slice(0, 2)}/${hash.slice(2)}`), {
    force: true,
  });
  for (const spare of [false, true]) {
    if (spare) {
      w.wt('prepare');
    }
    assert.match(
      fails(w, 'add', '../new', 'fresh', '--from', 'broken'),
      /could not write/,
    );
    assert.ok(!fs.existsSync(w.at('new')));
    assert.equal(w.wt('list').worktrees.length, 1);
    assert.equal(w.git('branch', '--list', 'fresh'), '');
  }
});

test('many at once', async (t) => {
  const w = repository(t);
  w.wt('prepare', '--count', '3');
  const names = Array.from({ length: 12 }, (_, i) => `p${i}`);
  const all = await Promise.all(
    names.map((name) => w.start(['worktree', 'add', `../${name}`])),
  );
  assert.deepEqual(
    all.filter(({ out }) => !out.success),
    [],
  );
  assert.equal(all.filter(({ out }) => out.fromSpare).length, 3);
  for (const name of names) {
    assert.equal(w.gitIn(w.at(name), 'status', '--porcelain'), '');
    assert.equal(w.gitIn(w.at(name), 'branch', '--show-current').trim(), name);
  }
  sameAsGit(w, 'p5');
  // Two of the same name: one is made, and the other changes nothing.
  const two = await Promise.all(
    [0, 1].map(() => w.start(['worktree', 'add', '../same'])),
  );
  assert.equal(two.filter(({ out }) => out.success).length, 1);
  assert.equal(w.gitIn(w.at('same'), 'status', '--porcelain'), '');
});

test('making, removing and tidying at once', async (t) => {
  const w = repository(t);
  w.wt('prepare', '--count', '2');
  for (let round = 0; round < 3; round++) {
    const names = [0, 1, 2, 3].map((i) => `r${round}-${i}`);
    const done = await Promise.all([
      ...names.map((name) => w.start(['worktree', 'add', `../${name}`])),
      w.start(['worktree', 'tidy']),
    ]);
    assert.ok(
      done.every(({ out }) => out.success),
      JSON.stringify(done),
    );
    const gone = await Promise.all([
      ...names.map((name) => w.start(['worktree', 'remove', `../${name}`])),
      w.start(['worktree', 'tidy']),
    ]);
    assert.ok(
      gone.every(({ out }) => out.success),
      JSON.stringify(gone),
    );
  }
  w.wt('tidy');
  assert.equal(w.wt('list').worktrees.length, 1);
  assert.equal(w.wt('list').spares.ready, 2);
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse')).sort(), [
    'lock',
    'prepare.lock',
    'settings.json',
    'spares',
    'trash',
  ]);
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/trash')), []);
});

// ---- Spares ----

check('spares follow the project, and can be stopped', (w) => {
  assert.equal(w.wt('prepare', '--count', '2').spares.ready, 2);
  w.write('a.txt', 'newer\n');
  w.git('commit', '-qam', 'two');
  assert.equal(w.wt('tidy').spares.ready, 2);
  w.wt('add', '../new');
  sameAsGit(w, 'new');
  assert.equal(w.wt('list').spares.ready, 1);
  assert.equal(w.wt('tidy').spares.ready, 2);
  // They are nothing git or a snapshot sees.
  assert.equal(w.wt('list').worktrees.length, 3);
  assert.equal(w.git('status', '--porcelain'), '');
  w.wt('prepare', '--count', '0');
  assert.deepEqual(w.wt('list').spares, { ready: 0, wanted: 0, included: [] });
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/spares')), []);
  assert.match(fails(w, 'prepare', '--count', '1000'), /At most/);
});

check('the next spare is made in the background', (w) => {
  w.env = { ...env, CODELAPSE_NO_BACKGROUND: undefined };
  w.wt('prepare');
  w.wt('add', '../new');
  const end = Date.now() + 10_000;
  while (w.wt('list').spares.ready < 1) {
    assert.ok(Date.now() < end, 'no new spare');
  }
  w.wt('tidy');
});

// ---- Removing ----

check('removing keeps all work', (w) => {
  const at = w.at('new');
  w.wt('add', '../new');
  fs.writeFileSync(path.join(at, 'mine.txt'), 'mine');
  assert.match(fails(w, 'remove', '../new'), /not committed: mine.txt/);
  w.gitIn(at, 'config', 'status.showUntrackedFiles', 'no');
  assert.match(fails(w, 'remove', '../new'), /not committed: mine.txt/);
  fs.rmSync(path.join(at, 'mine.txt'));
  fs.writeFileSync(path.join(at, 'a.txt'), 'mine');
  assert.match(fails(w, 'remove', '../new'), /not committed: a.txt/);
  w.gitIn(at, 'checkout', '-q', '--detach');
  w.gitIn(at, 'commit', '-qam', 'only here');
  assert.match(fails(w, 'remove', '../new'), /in no branch/);
  w.gitIn(at, 'branch', 'kept');
  w.git('worktree', 'lock', '--reason', 'usb', at);
  assert.match(fails(w, 'remove', '../new', '--force'), /locked \(usb\)/);
  w.git('worktree', 'unlock', at);
  w.git('worktree', 'add', '-q', '--detach', path.join(at, 'x.log'));
  assert.match(fails(w, 'remove', '../new', '--force'), /inside this one/);
  w.wt('remove', path.join(at, 'x.log'));
  assert.match(fails(w, 'remove', '.'), /main worktree/);
  assert.match(fails(w, 'remove', '..'), /not a worktree/);
  const main = w.dir;
  w.dir = path.join(at, 'src');
  assert.match(fails(w, 'remove', '..'), /You are inside/);
  w.dir = main;
  assert.ok(fs.existsSync(path.join(at, 'a.txt')));
  w.wt('remove', '../new');
  assert.ok(!fs.existsSync(at));
  assert.equal(w.wt('list').worktrees.length, 1);
  assert.match(w.git('branch'), /kept/);
  assert.match(w.git('branch'), /new/);
  w.wt('tidy');
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/trash')), []);
});

check('snapshots in a worktree are not lost with it', (w) => {
  w.write('.gitignore', '.snapshots\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  const main = w.dir;
  w.dir = w.at('new');
  w.create();
  w.dir = main;
  assert.match(fails(w, 'remove', '../new'), /snapshots of its own/);
  w.wt('remove', '../new', '--force');
});

check('removing never deletes what links lead to', (w) => {
  w.write('node_modules/precious.js', 'keep\n');
  fs.mkdirSync(w.at('outside'));
  fs.writeFileSync(w.at('outside', 'precious'), 'keep\n');
  w.wt('add', '../new');
  // On Windows this is a junction, which git follows when it deletes.
  fs.symlinkSync(
    w.path('node_modules'),
    w.at('new', 'node_modules'),
    'junction',
  );
  fs.symlinkSync(w.at('outside'), w.at('new', 'out.log'), 'junction');
  w.wt('remove', '../new');
  w.wt('tidy');
  assert.equal(w.read('node_modules/precious.js'), 'keep\n');
  assert.ok(fs.existsSync(w.at('outside', 'precious')));
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/trash')), []);
});

check('one whose folder is gone can be removed', (w) => {
  w.wt('add', '../new');
  fs.rmSync(w.at('new'), { recursive: true });
  assert.equal(w.wt('list').worktrees[1].missing, true);
  w.wt('remove', '../new');
  assert.equal(w.wt('list').worktrees.length, 1);
});

// ---- Found in an audit ----

const text = (w, name, file) => fs.readFileSync(w.at(name, file), 'utf8');

both('new rules for line endings reach old files', (w, add, prepare) => {
  w.write('lines.txt', 'one\ntwo\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  settle(w);
  prepare();
  // Git leaves the files that are there as they are.
  w.write('.gitattributes', '*.txt text eol=crlf\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'three');
  w.wt('add', '../new', '--detach');
  assert.equal(text(w, 'new', 'lines.txt'), 'one\r\ntwo\r\n');
  sameAsGit(w, 'new');
});

for (const [name, change] of [
  ['core.autocrlf', (w) => w.git('config', 'core.autocrlf', 'true')],
  [
    'core.eol',
    (w) => {
      w.write('.gitattributes', '*.txt text\n');
      w.git('add', '-A');
      w.git('commit', '-qm', 'two');
      settle(w);
      w.git('config', 'core.eol', 'crlf');
    },
  ],
  [
    'info/attributes',
    (w) => w.write('.git/info/attributes', '*.txt text eol=crlf\n'),
  ],
]) {
  check(`a change of ${name} reaches old files`, (w) => {
    w.wt('prepare');
    change(w);
    w.wt('add', '../new');
    assert.equal(text(w, 'new', 'a.txt'), 'a\r\n');
    sameAsGit(w, 'new');
    w.wt('tidy');
    assert.equal(w.wt('add', '../spare').fromSpare, true);
    sameAsGit(w, 'spare');
  });
}

check('a spare is not used for other sparse settings', (w) => {
  w.wt('prepare');
  w.git('sparse-checkout', 'set', 'many');
  assert.equal(w.wt('add', '../few').fromSpare, false);
  sameAsGit(w, 'few');
  w.wt('tidy');
  assert.equal(w.wt('add', '../few2').fromSpare, true);
  sameAsGit(w, 'few2');
  w.wt('tidy');
  w.git('sparse-checkout', 'disable');
  assert.equal(w.wt('add', '../all').fromSpare, false);
  sameAsGit(w, 'all');
});

check('included paths are those of the project in a subfolder', (w) => {
  w.write('node_modules/top.js', 'top');
  w.write('app/package.json', '{}');
  w.write('app/node_modules/app.js', 'app');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const main = w.dir;
  w.dir = path.join(main, 'app');
  const include = ['--include', 'node_modules'];
  assert.deepEqual(w.wt('add', '../../new', ...include).included, [
    'app/node_modules',
  ]);
  assert.equal(text(w, 'new', 'app/node_modules/app.js'), 'app');
  assert.ok(!fs.existsSync(w.at('new', 'node_modules')));
  w.wt('prepare', '--include', 'node_modules,../node_modules');
  const { included, fromSpare } = w.wt('add', '../../both');
  assert.ok(fromSpare);
  assert.deepEqual(included, ['app/node_modules', 'node_modules']);
  assert.equal(text(w, 'both', 'node_modules/top.js'), 'top');
  // Also from a folder that is no project of its own.
  w.dir = path.join(main, 'src');
  w.write('build.log', 'x');
  assert.deepEqual(
    w.wt('add', '../../third', '--include', 'build.log').included,
    ['src/build.log'],
  );
  assert.match(fails(w, 'add', '../../no', '--include', '../../x'), /inside/);
});

check('a path that is named twice is copied once', (w) => {
  w.write('node_modules/x/one.js', '1');
  w.write('.worktreeinclude', 'node_modules/x\nnode_modules\n');
  const twice = ['--include', 'node_modules/x,node_modules'];
  const { included, warnings } = w.wt('add', '../new', ...twice);
  assert.deepEqual([included, warnings], [['node_modules'], undefined]);
  assert.equal(w.wt('prepare', ...twice).spares.ready, 1);
});

check('a prepared path that git tracks by now is left to git', (w) => {
  w.write('node_modules/x.js', 'x');
  w.wt('prepare', '--include', 'node_modules');
  w.git('add', '-f', 'node_modules');
  w.git('commit', '-qm', 'two');
  assert.deepEqual(w.wt('add', '../new').included, []);
  sameAsGit(w, 'new');
  assert.equal(w.wt('tidy').spares.ready, 1);
  assert.equal(w.wt('add', '../next').fromSpare, true);
  sameAsGit(w, 'next');
});

check('an included file that changed does not stop the tidying', (w) => {
  w.write('.env', '1');
  w.wt('prepare', '--include', '.env');
  w.write('.env', '22');
  w.wt('add', '../new');
  assert.equal(text(w, 'new', '.env'), '22');
  assert.equal(w.wt('tidy').spares.ready, 1);
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/trash')), []);
});

test(
  'folders that nobody may write to can be replaced and removed',
  { skip: windows },
  (t) => {
    const w = repository(t);
    const close = (mode) => fs.chmodSync(w.path('node_modules'), mode);
    w.write('node_modules/x.js', 'x');
    close(0o555);
    w.wt('prepare', '--include', 'node_modules');
    close(0o755);
    w.write('node_modules/y.js', 'y');
    close(0o555);
    assert.equal(w.wt('add', '../new').fromSpare, true);
    assert.equal(text(w, 'new', 'node_modules/y.js'), 'y');
    w.wt('remove', '../new');
    w.wt('tidy');
    assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/trash')), []);
    close(0o755);
  },
);

test(
  'a folder that was there keeps its permissions',
  { skip: windows },
  (t) => {
    const w = repository(t);
    w.wt('prepare');
    fs.mkdirSync(w.at('new'), { mode: 0o700 });
    assert.equal(w.wt('add', '../new').fromSpare, true);
    assert.equal(fs.statSync(w.at('new')).mode & 0o777, 0o700);
  },
);

test('those that come too late leave no branch', async (t) => {
  const w = repository(t);
  const all = await Promise.all(
    [0, 1, 2, 3].map((i) => w.start(['worktree', 'add', '../same', `b${i}`])),
  );
  assert.equal(all.filter(({ out }) => out.success).length, 1);
  assert.equal(w.git('branch', '--list', 'b*').trim().split('\n').length, 1);
});

check('a folder that is gone but still registered', (w) => {
  w.wt('add', '../new');
  fs.rmSync(w.at('new'), { recursive: true });
  assert.match(fails(w, 'add', '../new', 'other'), /worktree remove/);
  assert.equal(w.git('branch', '--list', 'other'), '');
  w.git('worktree', 'lock', w.at('new'));
  assert.equal(w.wt('list').worktrees[1].missing, true);
});

check('nothing of a branch from the server stays after a failure', (w) => {
  w.git('checkout', '-q', '-b', 'theirs');
  w.write('only-here.txt', 'broken content\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const hash = w.git('rev-parse', 'HEAD:only-here.txt').trim();
  w.git('checkout', '-q', 'main');
  w.git('update-ref', 'refs/remotes/origin/theirs', 'theirs');
  w.git('branch', '-qD', 'theirs');
  w.git('remote', 'add', 'origin', w.at('nowhere'));
  fs.rmSync(w.path(`.git/objects/${hash.slice(0, 2)}/${hash.slice(2)}`), {
    force: true,
  });
  const before = w.read('.git/config');
  assert.match(fails(w, 'add', '../new', 'theirs'), /could not write/);
  assert.equal(w.git('branch', '--list', 'theirs'), '');
  assert.equal(w.read('.git/config'), before);
});

check('hidden edits count as work', (w) => {
  w.wt('add', '../new');
  const at = w.at('new');
  const file = path.join(at, 'a.txt');
  for (const mark of ['skip-worktree', 'assume-unchanged']) {
    w.gitIn(at, 'update-index', `--${mark}`, 'a.txt');
    fs.writeFileSync(file, 'mine');
    assert.match(fails(w, 'remove', '../new'), /not committed: a.txt/);
    fs.writeFileSync(file, 'a\n');
    w.gitIn(at, 'update-index', `--no-${mark}`, 'a.txt');
  }
  w.gitIn(at, 'update-index', '--skip-worktree', 'a.txt');
  w.wt('remove', '../new');
});

check('snapshots are found wherever they are', (w) => {
  w.write('.gitignore', '.snapshots\nsaved\n.vscode\n');
  w.write('app/package.json', '{}');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const main = w.dir;
  const inside = (folder, prepare = () => {}) => {
    w.wt('add', '../new', '--detach');
    w.dir = w.at('new', folder);
    prepare();
    w.create();
    w.dir = main;
    assert.match(fails(w, 'remove', '../new'), /snapshots of its own/);
    w.wt('remove', '../new', '--force');
  };
  inside('app');
  inside('', () => w.ok('config', 'set', 'snapshotLocation', 'saved'));
  w.wt('add', '../new', '--detach');
  fs.mkdirSync(w.at('new', '.snapshots'));
  fs.writeFileSync(w.at('new', '.snapshots/index.json'), '{}');
  assert.match(fails(w, 'remove', '../new'), /snapshots of its own/);
});

check('another folder in the place of a worktree is never deleted', (w) => {
  w.wt('add', '../new');
  fs.renameSync(w.at('new'), w.at('moved'));
  fs.mkdirSync(w.at('new'));
  fs.writeFileSync(w.at('new', 'precious'), 'mine');
  assert.match(fails(w, 'remove', '../new', '--force'), /no longer/);
  // One of another repository is no better.
  w.gitIn(w.at('new'), 'init', '-q');
  assert.match(fails(w, 'remove', '../new', '--force'), /no longer/);
  assert.equal(text(w, 'new', 'precious'), 'mine');
  fs.rmSync(w.at('new'), { recursive: true });
  w.wt('remove', '../new');
  assert.equal(w.wt('list').worktrees.length, 1);
});

test('hooks are not told a git folder', { skip: windows }, (t) => {
  const w = repository(t);
  fs.mkdirSync(w.path('.git/hooks'), { recursive: true });
  for (const [folder, name] of [
    ['.git/hooks', 'one'],
    ['shared', 'two'],
  ]) {
    // Without a first line that names the shell, as git allows.
    w.write(
      `${folder}/post-checkout`,
      'cd src\n{ echo "[$GIT_DIR]"; git rev-parse --show-toplevel; } > ../hooked.log\nsleep 20 &\n',
    );
    fs.chmodSync(w.path(`${folder}/post-checkout`), 0o755);
    if (folder === 'shared') {
      w.git('config', 'core.hooksPath', w.path('shared'));
    }
    const started = Date.now();
    assert.equal(w.wt('add', `../${name}`).warnings, undefined);
    // It does not wait for what the hook leaves running.
    assert.ok(Date.now() - started < 10_000);
    assert.equal(text(w, name, 'hooked.log'), `[]\n${w.at(name)}\n`);
  }
});

// ---- Snapshots of the project around a worktree ----

check('a restore leaves a worktree inside the project alone', (w) => {
  const before = w.create('before');
  w.write('a.txt', 'changed\n');
  w.wt('add', 'trees/one');
  fs.writeFileSync(w.path('trees/one/precious'), 'mine');
  const saved = w.create('with');
  const { files } = w.ok('files', 'list', saved);
  assert.deepEqual(
    files.filter((file) => file.path.startsWith('trees')),
    [],
  );
  w.restore(before);
  assert.equal(w.read('trees/one/precious'), 'mine');
  assert.equal(w.read('trees/one/a.txt'), 'a\n');
  assert.equal(w.read('a.txt'), 'a\n');
});

// ---- Stopped in the middle ----

test(
  'stopped at any moment, nothing is lost and it works again',
  { skip: !testBin && 'needs a build with crash-test' },
  (t) => {
    const w = repository(t, { command: [path.resolve(testBin)] });
    w.write('node_modules/x.js', 'x\n');
    const want = tree(w.dir);
    const more = ['--include', 'node_modules'];
    const crash = (at, ...args) =>
      w.run(['worktree', ...args], { CODELAPSE_CRASH_AT: String(at) }).code;
    const sound = (name) => {
      assert.equal(w.gitIn(w.at(name), 'status', '--porcelain'), '');
      assert.deepEqual(
        tree(w.at(name)).filter((line) => !line.startsWith('node_modules')),
        want.filter((line) => !line.startsWith('node_modules')),
      );
    };
    let stops = 0;
    // One write in 700 bytes is a stop, so most are left out.
    const steps = (limit) => {
      const list = [];
      for (let i = 1; i < limit; i = i < 25 ? i + 1 : Math.ceil(i * 1.3)) {
        list.push(i);
      }
      return list;
    };
    for (const spare of [false, true]) {
      for (const at of steps(6000)) {
        if (spare) {
          w.wt('prepare', ...more);
        }
        const code = crash(at, 'add', '../c', ...more);
        assert.deepEqual(tree(w.dir), want);
        if (code === 0) {
          sound('c');
          w.wt('remove', '../c', '--force');
          w.git('branch', '-D', 'c');
          break;
        }
        assert.equal(code, 99);
        stops++;
        const found = w
          .wt('list')
          .worktrees.find((one) => one.path === w.at('c'));
        if (found) {
          // Never passed off as a finished one.
          assert.equal(found.unfinished, true);
          w.wt('remove', '../c', '--force');
        }
        w.wt('tidy');
        w.wt('add', '../c', ...more);
        sound('c');
        w.wt('remove', '../c', '--force');
        w.git('branch', '-D', 'c');
      }
    }
    for (const at of steps(6000)) {
      w.wt('prepare', '--count', '0');
      const code = crash(at, 'prepare', ...more);
      assert.deepEqual(tree(w.dir), want);
      stops += code === 99 ? 1 : 0;
      assert.equal(w.wt('tidy').spares.ready, w.wt('list').spares.wanted);
      if (code === 0) {
        break;
      }
    }
    for (const at of [1, 2, 3, 4]) {
      w.wt('add', '../c');
      const code = crash(at, 'remove', '../c');
      if (code === 99) {
        stops++;
        w.wt('remove', '../c', '--force');
      }
      w.wt('tidy');
      assert.equal(w.wt('list').worktrees.length, 1);
      w.git('branch', '-D', 'c');
    }
    assert.ok(stops > 40, `only ${stops} stops`);
  },
);

test(
  'an unreadable file is not a reason to fail',
  { skip: root || windows },
  (t) => {
    const w = repository(t);
    w.write('node_modules/closed.js', 'x');
    fs.chmodSync(w.path('node_modules/closed.js'), 0);
    const { warnings } = w.wt('add', '../new', '--include', 'node_modules');
    assert.match(warnings[0], /closed.js/);
  },
);
