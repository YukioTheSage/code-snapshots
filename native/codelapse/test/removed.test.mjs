// What is removed can come back, and what is deleted for good is nothing that
// exists only there.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { root, windows } from './engine.mjs';
import { env, looks, put, repository, tree } from './repository.mjs';

const CACHE = 'Signature: 8a477f597d28d172789f06886806bc55\n# made by a test\n';
const DAY = 24 * 60 * 60 * 1000;

const check = (name, body, options = {}) =>
  test(name, options, (t) => body(repository(t), t));
const fails = (w, ...args) => {
  const { code, out } = w.run(['worktree', ...args]);
  assert.equal(code, 1, JSON.stringify(out));
  return out.error;
};

/** Files that are written at once can get the same time. */
const later = (ms = 20) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

/** What npm writes when it is done, with the packages that it made. */
const npmList = (...packages) =>
  JSON.stringify({
    lockfileVersion: 3,
    packages: Object.fromEntries(
      packages.map((name) => [
        name.includes('node_modules') ? name : `node_modules/${name}`,
        { version: '1.0.0' },
      ]),
    ),
  });

/** Writes files as an installer does, without a pause, also on a busy computer. */
const install = (w, files) => {
  for (let i = 0; i < 20; i++) {
    for (const file of Object.keys(files)) fs.rmSync(w.at('new', file), { force: true });
    const start = Date.now();
    for (const [file, text] of Object.entries(files)) put(w, 'new', file, text);
    if (Date.now() - start < 60) return;
  }
};

const kept = (w) => w.wt('list').removed;
const keptFiles = (w, i = 0) =>
  tree(w.path(`.git/codelapse/kept/${kept(w)[i].id}/files`)).filter(
    (line) => !line.endsWith('/'),
  );
const names = (lines) => lines.map((line) => line.split(' ')[0]);

check('ignored files come back as they were', (w) => {
  w.write('.env', 'KEY=main\n');
  w.wt('add', '../new', '--include', '.env');
  put(w, 'new', '.env', 'KEY=mine\n');
  put(w, 'new', 'deep.log', 'x');
  fs.mkdirSync(w.at('new', 'node_modules/empty'), { recursive: true });
  put(w, 'new', 'node_modules/mine/out.json', '{}');
  const old = new Date('2024-02-03T04:05:06Z');
  fs.utimesSync(w.at('new', 'deep.log'), old, old);
  if (!windows) fs.chmodSync(w.at('new', '.env'), 0o600);
  const before = looks(w, 'new');

  const gone = w.wt('remove', '../new');
  assert.ok(!fs.existsSync(w.at('new')));
  const only = ['.env', 'deep.log', 'node_modules/mine/out.json'];
  assert.deepEqual(gone.kept.onlyHere, only);
  assert.equal(gone.kept.onlyHereCount, 3);
  assert.match(gone.message, /3 files .* until 20\d\d-\d\d-\d\d\. Undo with/);
  assert.ok(gone.kept.keptUntil - gone.kept.removedAt === 30 * DAY);
  w.wt('tidy');
  assert.equal(w.wt('list').worktrees.length, 1);
  assert.deepEqual(names(keptFiles(w)), only);

  const back = w.wt('restore');
  assert.deepEqual([back.path, back.branch], [w.at('new'), 'new']);
  assert.deepEqual(looks(w, 'new'), before);
  assert.equal(+fs.statSync(w.at('new', 'deep.log')).mtime, +old);
  assert.deepEqual(kept(w), []);
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
  assert.deepEqual(w.wt('list').worktrees.map((one) => one.locked), [
    undefined,
    undefined,
  ]);
});

check('nothing is kept if nothing is only there', (w) => {
  w.write('.env', 'KEY=main\n');
  w.write('node_modules/a/index.js', 'a\n');
  w.write('node_modules/.package-lock.json', '{}');
  w.wt('add', '../new', '--include', 'node_modules,.env');
  if (!windows) fs.symlinkSync('/nowhere', w.at('new', 'link.log'));
  const gone = w.wt('remove', '../new');
  assert.equal(gone.kept, undefined);
  assert.equal(gone.message, undefined);
  assert.deepEqual(kept(w), []);
  assert.match(fails(w, 'restore'), /No removed worktree is kept/);
});

check('only what surely comes back is deleted from what is kept', (w) => {
  w.write('.gitignore', '*.log\n.env\nnode_modules\ntarget\nout\ndist\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  put(w, 'new', 'target/CACHEDIR.TAG', CACHE);
  put(w, 'new', 'target/debug/app', 'x'.repeat(100_000));
  put(w, 'new', 'dist/app.js');
  put(w, 'new', 'out/ai.json', '{"paid": true}');
  // One that only looks like a cache.
  put(w, 'new', 'out/data/CACHEDIR.TAG', 'not the signature');
  put(w, 'new', 'out/data/x');
  put(w, 'new', 'node_modules/a/package.json', '{}');
  put(w, 'new', 'node_modules/a/index.js');
  put(w, 'new', 'node_modules/@s/b/index.js');
  put(w, 'new', 'packages/x/node_modules/d/index.js');
  put(
    w,
    'new',
    'node_modules/.package-lock.json',
    npmList('a', '@s/b', 'packages/x/node_modules/d'),
  );
  put(w, 'new', 'node_modules/.cache/babel/1.json');
  later();
  put(w, 'new', 'packages/x/node_modules/c/index.js');
  put(w, 'new', '__pycache__.log/x.pyc');
  const removed = w.wt('remove', '../new').kept;
  assert.deepEqual(removed.notKept, [
    'node_modules',
    'packages/x/node_modules',
    'target',
  ]);
  w.wt('tidy');
  const left = ['__pycache__.log/x.pyc', 'dist/app.js', 'out/ai.json'];
  left.push('out/data/CACHEDIR.TAG', 'out/data/x');
  // It came after the installation, so it could be anybody's.
  left.push('packages/x/node_modules/c/index.js');
  assert.deepEqual(names(keptFiles(w)), left);
  const back = w.wt('restore');
  // One of them is there, but only with the file that somebody added.
  const missing = ['node_modules', 'packages/x/node_modules', 'target'];
  assert.deepEqual(back.missing, missing);
  assert.match(back.message, /changed are back in packages\/x\/node_modules, so copy/);
  assert.match(back.message, /Install or build again/);
  assert.equal(w.gitIn(w.at('new'), 'status', '--porcelain'), '');
});

check('an edited package is kept, whatever its time says', (w) => {
  w.write('node_modules/a/index.js', 'a\n');
  w.write('node_modules/a/other.js', 'a\n');
  w.write('node_modules/b/index.js', 'b\n');
  w.write('node_modules/.package-lock.json', '{}');
  w.wt('add', '../new', '--include', 'node_modules');
  const old = new Date('2020-01-01T00:00:00Z');
  const file = put(w, 'new', 'node_modules/a/index.js', 'debugging\n');
  fs.utimesSync(file, old, old);
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, ['node_modules/a/index.js']);
  w.wt('tidy');
  assert.deepEqual(names(keptFiles(w)), ['node_modules/a/index.js']);
  w.wt('restore');
  assert.equal(fs.readFileSync(file, 'utf8'), 'debugging\n');
});

check('a package that was moved in after the installation is kept', (w) => {
  w.wt('add', '../new');
  put(w, 'new', 'node_modules/a/index.js');
  put(w, 'new', 'mine.log/index.js', 'my own\n');
  put(w, 'new', 'node_modules/.yarn-integrity', '{}');
  later(300);
  fs.renameSync(w.at('new', 'mine.log'), w.at('new', 'node_modules/mine'));
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, ['node_modules/mine/index.js']);
});

check('an edit is kept, also if something is installed right after it', (w) => {
  w.write('.gitignore', 'node_modules\n');
  w.git('commit', '-qam', 'two');
  const files = ['index.js', 'lib/one.js', 'lib/two.js', 'package.json'];
  for (const file of files) w.write(`node_modules/a/${file}`, `${file}\n`);
  w.write('node_modules/single/package.json', '{}');
  w.write('node_modules/.package-lock.json', npmList('a', 'single'));
  const list = 'node_modules/.package-lock.json';
  // The packages come from the main folder, or are installed there.
  for (const include of [['--include', 'node_modules'], []]) {
    w.wt('add', '../new', ...include);
    if (include.length === 0) {
      const packages = files.map((file) => [`node_modules/a/${file}`, `${file}\n`]);
      install(w, {
        ...Object.fromEntries(packages),
        'node_modules/single/package.json': '{}',
        [list]: npmList('a', 'single'),
      });
    }
    later(150);
    // In place, so nothing but the file itself shows it.
    fs.appendFileSync(w.at('new', 'node_modules/a/lib/one.js'), 'debugging\n');
    fs.appendFileSync(w.at('new', 'node_modules/single/package.json'), '\n');
    later(150);
    install(w, {
      'node_modules/left-pad/index.js': 'x\n',
      'node_modules/other/index.js': 'x\n',
      [list]: npmList('a', 'single', 'left-pad', 'other'),
    });
    const edited = ['node_modules/a/lib/one.js', 'node_modules/single/package.json'];
    const { kept: info, message } = w.wt('remove', '../new');
    assert.deepEqual(info.onlyHere, edited);
    assert.match(message, /Not kept, as a tool makes them again: node_modules/);
    w.wt('tidy');
    // The main folder does not have these two, so nothing shows how they were.
    const unknown = ['node_modules/left-pad/index.js', 'node_modules/other/index.js'];
    assert.deepEqual(names(keptFiles(w)), [...edited, ...unknown].sort());
    assert.deepEqual(kept(w)[0].onlyHere, edited);
    const back = w.wt('restore');
    assert.deepEqual(back.missing, ['node_modules']);
    assert.match(back.message, /so copy those before you install/);
    assert.match(
      fs.readFileSync(w.at('new', 'node_modules/a/lib/one.js'), 'utf8'),
      /debugging/,
    );
    w.wt('remove', '../new', '--no-backup');
    w.git('branch', '-qD', 'new');
  }
});

check('files that came long before are kept if they are moved into packages', (w) => {
  // Older than the worktree, so only the move shows that they do not belong to it.
  put(w, 'elsewhere', 'lib/mine.js');
  put(w, 'elsewhere', 'own/index.js');
  w.write('node_modules/a/index.js', 'a\n');
  w.write('node_modules/.yarn-integrity', '{}');
  later(150);
  w.wt('add', '../new', '--include', 'node_modules');
  later(150);
  fs.renameSync(w.at('elsewhere', 'lib'), w.at('new', 'node_modules/a/lib'));
  fs.renameSync(w.at('elsewhere', 'own'), w.at('new', 'node_modules/own'));
  later(150);
  put(w, 'new', 'node_modules/b/index.js');
  put(w, 'new', 'node_modules/.yarn-integrity', '{"b": 1}');
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, [
    'node_modules/a/lib/mine.js',
    'node_modules/own/index.js',
  ]);
});

check('what was there before the last installation, but is not of it', (w) => {
  w.write('.gitignore', 'node_modules\n.venv\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  const site = '.venv/lib/python3.12/site-packages';
  // Python writes these within a few milliseconds of each other.
  for (let i = 0; i < 50; i++) {
    fs.rmSync(w.at('new', '.venv'), { recursive: true, force: true });
    const start = process.hrtime.bigint();
    put(w, 'new', '.venv/pyvenv.cfg', 'home = /usr/bin\n');
    put(w, 'new', '.venv/bin/activate', 'hash -r\n');
    if (process.hrtime.bigint() - start < 8_000_000n) break;
  }
  install(w, {
    'node_modules/a/index.js': 'a\n',
    'node_modules/a/other.js': 'a\n',
    'node_modules/a/test/node_modules/c/index.js': 'c\n',
    'node_modules/.package-lock.json': npmList('a'),
  });
  later(300);
  put(w, 'new', 'node_modules/a/index.js', 'debugging\n');
  // None of these was made by an installer.
  put(w, 'new', 'node_modules/a/test/node_modules/mine/index.js');
  put(w, 'new', 'node_modules/mine/index.js');
  put(w, 'new', 'node_modules/notes.txt');
  put(w, 'new', 'test/node_modules/mine/index.js');
  put(w, 'new', `${site}/mine.py`);
  put(w, 'new', `${site}/local/__init__.py`);
  // Then something is installed.
  later(300);
  install(w, {
    'node_modules/b/index.js': 'b\n',
    'node_modules/.package-lock.json': npmList('a', 'b'),
    [`${site}/pkg/__init__.py`]: 'one\n',
    [`${site}/pkg/with, comma.py`]: 'two\n',
    [`${site}/pkg-1.dist-info/RECORD`]:
      'pkg/__init__.py,,\n"pkg/with, comma.py",,\npkg-1.dist-info/RECORD,,\n',
  });
  const { kept: info } = w.wt('remove', '../new');
  const left = [
    `${site}/local/__init__.py`,
    `${site}/mine.py`,
    'node_modules/a/index.js',
    'node_modules/a/test/node_modules/mine/index.js',
    'node_modules/mine/index.js',
    'node_modules/notes.txt',
    'test/node_modules/mine/index.js',
  ];
  assert.deepEqual(info.onlyHere, left);
  w.wt('tidy');
  assert.deepEqual(names(keptFiles(w)), left);
});

check('packages without the mark of an installation are kept', (w) => {
  w.wt('add', '../new');
  put(w, 'new', 'node_modules/a/index.js');
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, ['node_modules/a/index.js']);
  assert.deepEqual(info.notKept, []);
});

check('a Python environment is compared with its records', (w) => {
  w.write('.gitignore', '.venv\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  const site = '.venv/lib/python3.12/site-packages';
  put(w, 'new', '.venv/pyvenv.cfg', 'home = /usr/bin\n');
  put(w, 'new', `${site}/pkg/__init__.py`, 'one\n');
  put(w, 'new', `${site}/pkg/__pycache__/x.pyc`);
  const real = spawnSync(process.execPath, [
    '-e',
    'process.stdout.write(require("crypto").createHash("sha256").update("late\\n").digest("base64url"))',
  ]).stdout.toString();
  const record = [
    'pkg/__init__.py,sha256=AAAA,4', // Not looked at, as it is old.
    `pkg/late.py,sha256=${real},5`,
    `"pkg/a, b.py",,`,
    'pkg-1.dist-info/RECORD,,',
    `../../../bin/tool,sha256=${real},5`,
  ];
  put(w, 'new', `${site}/pkg-1.dist-info/RECORD`, record.join('\n'));
  later();
  // These came later, and two of them are as recorded.
  put(w, 'new', `${site}/pkg/late.py`, 'late\n');
  put(w, 'new', '.venv/bin/tool', 'late\n');
  put(w, 'new', `${site}/pkg/mine.py`, 'mine\n');
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, [`${site}/pkg/mine.py`]);
  assert.deepEqual(info.notKept, ['.venv']);
});

check('what the main folder has too comes back, also if that changes', (w) => {
  w.write('.env', 'KEY=1\n');
  w.write('large.log', 'l'.repeat(3 * 1024 * 1024));
  w.wt('add', '../new', '--include', '.env,large.log');
  put(w, 'new', 'mine.log', 'mine\n');
  const before = looks(w, 'new');
  assert.deepEqual(w.wt('remove', '../new').kept.onlyHere, ['mine.log']);
  w.write('.env', 'KEY=2\n');
  w.remove('large.log');
  w.wt('tidy');
  w.wt('restore');
  assert.deepEqual(looks(w, 'new'), before);
});

check('a repository inside an ignored folder is kept whole', (w) => {
  w.write('.gitignore', 'vendor\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  const lib = w.at('new', 'vendor/lib');
  put(w, 'new', 'vendor/lib/z', 'z\n');
  w.gitIn(lib, 'init', '-q');
  w.gitIn(lib, 'add', '-A');
  w.gitIn(lib, 'commit', '-qm', 'only here');
  const commit = w.gitIn(lib, 'rev-parse', 'HEAD');
  assert.deepEqual(w.wt('remove', '../new').kept.onlyHere, ['vendor/lib/']);
  w.wt('tidy');
  w.wt('restore');
  assert.equal(w.gitIn(lib, 'rev-parse', 'HEAD'), commit);
  assert.equal(w.gitIn(lib, 'status', '--porcelain'), '');
});

check('a rebase that is not finished is not lost', (w) => {
  w.wt('add', '../new');
  const at = w.at('new');
  put(w, 'new', 'one', '1');
  w.gitIn(at, 'add', '-A');
  w.gitIn(at, 'commit', '-qm', 'one');
  const editor = windows
    ? (() => {
        const file = w.at('editor.cjs');
        fs.writeFileSync(
          file,
          "const f=process.argv[2],s=require('fs');s.writeFileSync(f,'break\\n'+s.readFileSync(f))\n",
        );
        return `"${process.execPath}" "${file}"`;
      })()
    : `${process.execPath} -e "const f=process.argv[1],s=require('fs');s.writeFileSync(f,'break\\n'+s.readFileSync(f))"`;
  spawnSync('git', ['rebase', '-i', 'HEAD~1'], {
    cwd: at,
    env: { ...process.env, ...env, GIT_SEQUENCE_EDITOR: editor },
  });
  assert.match(w.gitIn(at, 'status'), /rebase in progress/);
  assert.match(fails(w, 'remove', '../new'), /in the middle of a rebase/);
  assert.ok(fs.existsSync(at));
  const before = looks(w, 'new');
  w.wt('remove', '../new', '--force');
  w.wt('tidy');
  w.wt('restore');
  assert.deepEqual(looks(w, 'new'), before);
  w.gitIn(at, 'rebase', '--continue');
  assert.equal(w.gitIn(at, 'branch', '--show-current'), 'new\n');
  assert.equal(w.gitIn(at, 'log', '-1', '--format=%s'), 'one\n');

  w.gitIn(at, 'bisect', 'start');
  assert.match(fails(w, 'remove', '../new'), /in the middle of a bisect/);
});

check('what --force removes can come back too', (w) => {
  w.wt('add', '../new');
  const at = w.at('new');
  put(w, 'new', 'a.txt', 'staged\n');
  w.gitIn(at, 'add', 'a.txt');
  put(w, 'new', 'a.txt', 'later\n');
  put(w, 'new', 'new.txt', 'new\n');
  put(w, 'new', 'staged-only.txt', 'only staged\n');
  w.gitIn(at, 'add', 'staged-only.txt');
  fs.rmSync(path.join(at, 'staged-only.txt'));
  fs.rmSync(path.join(at, 'many/7.txt'));
  w.gitIn(at, 'rm', '-q', 'many/8.txt');
  const before = looks(w, 'new');
  assert.match(fails(w, 'remove', '../new'), /which you can undo for 30 days/);
  w.wt('remove', '../new', '--force');
  w.wt('tidy');
  assert.deepEqual(names(keptFiles(w)), ['a.txt', 'new.txt']);
  w.git('reflog', 'expire', '--expire=now', '--all');
  w.git('gc', '-q', '--prune=now');
  w.wt('restore');
  assert.deepEqual(looks(w, 'new'), before);
  assert.equal(w.gitIn(at, 'show', ':a.txt'), 'staged\n');
  assert.equal(w.gitIn(at, 'show', ':staged-only.txt'), 'only staged\n');
});

check('commits in no branch come back after git has cleaned up', (w) => {
  w.wt('add', '../new', '--detach');
  put(w, 'new', 'x', 'x');
  w.gitIn(w.at('new'), 'add', '-A');
  w.gitIn(w.at('new'), 'commit', '-qm', 'lone');
  assert.match(fails(w, 'remove', '../new'), /in no branch/);
  const before = looks(w, 'new');
  w.wt('remove', '../new', '--force');
  // What is kept does not count as a branch for others.
  w.wt('add', '../other', '--detach', '--from', kept(w)[0].commit);
  assert.match(fails(w, 'remove', '../other'), /in no branch/);
  w.wt('remove', '../other', '--force', '--no-backup');
  w.git('reflog', 'expire', '--expire=now', '--all');
  w.git('gc', '-q', '--prune=now');
  w.wt('restore');
  assert.deepEqual(looks(w, 'new'), before);
});

check('the branch may have changed meanwhile', (w) => {
  const remove = () => {
    put(w, 'new', '.env', 'mine\n');
    w.wt('remove', '../new');
    w.wt('tidy');
  };
  const at = w.at('new');
  w.wt('add', '../new');
  put(w, 'new', 'x', 'x');
  w.gitIn(at, 'add', '-A');
  w.gitIn(at, 'commit', '-qm', 'x');
  const commit = w.gitIn(at, 'rev-parse', 'HEAD').trim();

  // Deleted.
  remove();
  w.git('branch', '-qD', 'new');
  w.git('reflog', 'expire', '--expire=now', '--all');
  w.git('gc', '-q', '--prune=now');
  let back = w.wt('restore');
  assert.deepEqual([back.branch, back.commit], ['new', commit]);
  assert.equal(back.warnings, undefined);

  // Moved on.
  remove();
  w.git('branch', '-qf', 'new', 'main');
  back = w.wt('restore');
  assert.deepEqual([back.branch, back.commit], [null, commit]);
  assert.match(back.warnings[0], /has moved on/);
  assert.equal(w.gitIn(at, 'status', '--porcelain'), '');
  assert.equal(fs.readFileSync(path.join(at, '.env'), 'utf8'), 'mine\n');

  // Open somewhere else.
  w.gitIn(at, 'checkout', '-q', 'new');
  remove();
  w.wt('add', '../other', 'new');
  back = w.wt('restore');
  assert.equal(back.branch, null);
  assert.match(back.warnings[0], /open in another worktree/);
});

check('the old place may be taken, or the repository moved', (w) => {
  w.wt('add', '../new');
  put(w, 'new', '.env', 'first\n');
  w.wt('remove', '../new');
  put(w, 'new', 'something', 'else');
  assert.match(fails(w, 'restore'), /not empty. Name another folder/);
  assert.equal(kept(w).length, 1);
  assert.equal(w.wt('restore', '--path', '../there').path, w.at('there'));
  assert.equal(fs.readFileSync(w.at('there', '.env'), 'utf8'), 'first\n');
  assert.equal(fs.readFileSync(w.at('new', 'something'), 'utf8'), 'else');

  w.wt('remove', '../there');
  fs.renameSync(w.dir, w.at('moved'));
  w.dir = w.at('moved');
  w.wt('restore', '../there');
  assert.equal(fs.readFileSync(w.at('there', '.env'), 'utf8'), 'first\n');
  assert.equal(w.gitIn(w.at('there'), 'status', '--porcelain'), '');
});

check('several from the same place, and which one is meant', (w) => {
  for (const text of ['one', 'two']) {
    w.wt('add', '../new', text);
    put(w, 'new', '.env', text);
    w.wt('remove', '../new');
  }
  const [second, first] = kept(w);
  assert.deepEqual([second.branch, first.branch], ['two', 'one']);
  assert.match(fails(w, 'restore', 'nothing'), /There are: .*new/);
  w.wt('restore', 'one');
  assert.equal(fs.readFileSync(w.at('new', '.env'), 'utf8'), 'one');
  assert.match(fails(w, 'forget', '../else'), /No removed worktree/);
  w.wt('forget', second.id);
  assert.deepEqual(kept(w), []);
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
  w.wt('tidy');
  assert.deepEqual(fs.readdirSync(w.path('.git/codelapse/kept')), []);
});

check('--no-backup deletes for good', (w) => {
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  put(w, 'new', 'x', 'new');
  assert.match(fails(w, 'remove', '../new', '--no-backup'), /not committed/);
  const gone = w.wt('remove', '../new', '--force', '--no-backup');
  assert.equal(gone.kept, undefined);
  assert.deepEqual(kept(w), []);
});

check('they go after 30 days, and not earlier', (w) => {
  for (const days of [29.9, 30.1]) {
    w.wt('add', '../new', `b${days * 10}`);
    put(w, 'new', '.env', 'mine');
    const { id } = w.wt('remove', '../new').kept;
    const file = w.path(`.git/codelapse/kept/${id}/info.json`);
    const info = JSON.parse(fs.readFileSync(file, 'utf8'));
    info.removedAt -= days * DAY;
    fs.writeFileSync(file, JSON.stringify(info));
    w.wt('tidy');
    assert.equal(kept(w).length, 1);
  }
  assert.equal(kept(w)[0].branch, 'b299');
  assert.equal(w.git('for-each-ref', 'refs/codelapse').split('\n').length, 2);
});

check('a file that a filter changes is kept as it is', (w) => {
  // As tools do that leave the output of a notebook out of the commit.
  w.git('config', 'filter.strip.clean', `grep -v output || true`);
  w.git('config', 'filter.strip.smudge', 'cat');
  w.write('.gitattributes', '*.nb filter=strip\n');
  w.write('book.nb', 'code\n');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  w.wt('add', '../new');
  put(w, 'new', 'book.nb', 'code\noutput: 42\n');
  // Git looks again at files that are as new as its list.
  later(1100);
  w.gitIn(w.at('new'), 'add', 'book.nb');
  assert.equal(w.gitIn(w.at('new'), 'status', '--porcelain'), '');
  const { kept: info } = w.wt('remove', '../new');
  assert.deepEqual(info.onlyHere, ['book.nb']);
  w.wt('tidy');
  w.wt('restore');
  assert.equal(
    fs.readFileSync(w.at('new', 'book.nb'), 'utf8'),
    'code\noutput: 42\n',
  );
  // As it is in the commit, there is nothing to lose.
  put(w, 'new', 'book.nb', 'code\n');
  later(1100);
  w.gitIn(w.at('new'), 'add', 'book.nb');
  assert.equal(w.wt('remove', '../new').kept, undefined);
});

check('links stay links, and nothing behind them is touched', (w) => {
  fs.mkdirSync(w.at('outside'));
  fs.writeFileSync(w.at('outside', 'precious'), 'keep\n');
  w.wt('add', '../new');
  fs.symlinkSync(w.at('outside'), w.at('new', 'out.log'), 'junction');
  put(w, 'new', '.env', 'mine');
  w.wt('remove', '../new');
  w.wt('tidy');
  w.wt('restore');
  assert.ok(fs.lstatSync(w.at('new', 'out.log')).isSymbolicLink());
  w.wt('remove', '../new', '--no-backup');
  w.wt('tidy');
  assert.equal(fs.readFileSync(w.at('outside', 'precious'), 'utf8'), 'keep\n');
});

check(
  'what cannot be read is kept',
  (w) => {
    w.wt('add', '../new');
    const closed = put(w, 'new', 'node_modules/closed/x', 'x');
    const file = put(w, 'new', '.env', 'mine');
    fs.chmodSync(file, 0);
    fs.chmodSync(path.dirname(closed), 0);
    const { kept: info } = w.wt('remove', '../new');
    assert.deepEqual(info.onlyHere, ['.env', 'node_modules/closed/']);
    w.wt('tidy');
    w.wt('restore');
    fs.chmodSync(file, 0o600);
    fs.chmodSync(path.dirname(closed), 0o700);
    assert.equal(fs.readFileSync(file, 'utf8'), 'mine');
    assert.equal(fs.readFileSync(closed, 'utf8'), 'x');
  },
  { skip: root || windows },
);

check('if git cannot say what is there, all of it is kept', (w) => {
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  put(w, 'new', 'a.txt', 'changed');
  const index = w.path('.git/worktrees/new/index');
  const good = fs.readFileSync(index);
  fs.writeFileSync(index, 'broken');
  w.run(['worktree', 'remove', '../new']);
  assert.ok(fs.existsSync(w.at('new', '.env')));
  w.wt('remove', '../new', '--force');
  w.wt('tidy');
  assert.ok(names(keptFiles(w)).includes('many/1.txt'));
  w.wt('restore');
  assert.equal(fs.readFileSync(w.at('new', '.env'), 'utf8'), 'mine');
  assert.equal(fs.readFileSync(w.at('new', 'a.txt'), 'utf8'), 'changed');
  assert.equal(
    fs.readFileSync(w.path('.git/worktrees/new/index'), 'utf8'),
    'broken',
  );
  fs.writeFileSync(w.path('.git/worktrees/new/index'), good);
  assert.match(w.gitIn(w.at('new'), 'status', '--porcelain'), /M a.txt/);
});

check('submodules come back with their commits', (w) => {
  const lib = w.at('lib');
  fs.mkdirSync(lib);
  w.gitIn(lib, 'init', '-q');
  fs.writeFileSync(path.join(lib, 'z'), 'z\n');
  w.gitIn(lib, 'add', '-A');
  w.gitIn(lib, 'commit', '-qm', 'z');
  const allow = ['-c', 'protocol.file.allow=always'];
  w.git(...allow, 'submodule', '--quiet', 'add', lib, 'sub');
  w.git('commit', '-qm', 'with sub');
  w.wt('add', '../new');
  const sub = w.at('new', 'sub');
  w.gitIn(w.at('new'), ...allow, 'submodule', '--quiet', 'update', '--init');
  fs.writeFileSync(path.join(sub, 'y'), 'y\n');
  w.gitIn(sub, 'add', '-A');
  w.gitIn(sub, 'commit', '-qm', 'only here');
  const commit = w.gitIn(sub, 'rev-parse', 'HEAD');
  assert.match(fails(w, 'remove', '../new'), /not committed|submodules/);
  w.wt('remove', '../new', '--force');
  w.wt('tidy');
  w.wt('restore');
  assert.equal(w.gitIn(sub, 'rev-parse', 'HEAD'), commit);
  assert.equal(w.gitIn(sub, 'status', '--porcelain'), '');
});

check('snapshots in a worktree come back with it', (w) => {
  w.write('.gitignore', '.snapshots\n');
  w.git('commit', '-qam', 'two');
  w.wt('add', '../new');
  const inNew = (...args) => {
    const main = w.dir;
    w.dir = w.at('new');
    try {
      return w.ok(...args);
    } finally {
      w.dir = main;
    }
  };
  const { id } = inNew('snapshot', 'create', 'mine').snapshot;
  w.wt('remove', '../new', '--force');
  w.wt('tidy');
  w.wt('restore');
  const { snapshots } = inNew('snapshot', 'list');
  assert.deepEqual(snapshots.map((one) => one.id), [id]);
});

check('packages that new worktrees get come back too', (w) => {
  w.write('node_modules/a/index.js', 'a\n');
  w.write('node_modules/.package-lock.json', '{}');
  w.wt('prepare', '--include', 'node_modules');
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  w.wt('remove', '../new');
  w.wt('tidy');
  assert.deepEqual(names(keptFiles(w)), ['.env']);
  assert.deepEqual(w.wt('restore').missing, []);
  assert.ok(fs.existsSync(w.at('new', 'node_modules/a/index.js')));
});

check('the kept folder is private, and git does not see it', (w) => {
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  w.wt('remove', '../new');
  assert.equal(w.git('status', '--porcelain'), '');
  if (!windows) {
    const { mode } = fs.statSync(w.path('.git/codelapse/kept'));
    assert.equal(mode & 0o777, 0o700);
  }
});

const memory = '/dev/shm';
const hasOther =
  !windows &&
  fs.existsSync(memory) &&
  fs.statSync(memory).dev !== fs.statSync('/tmp').dev;
check(
  'one on another drive is kept there',
  (w, t) => {
    const other = fs.mkdtempSync(path.join(memory, 'codelapse-test-'));
    t.after(() => fs.rmSync(other, { recursive: true, force: true }));
    w.gitIn(other, 'init', '-q');
    const at = path.join(other, 'new');
    w.wt('add', at);
    fs.writeFileSync(path.join(at, '.env'), 'mine');
    w.wt('remove', at);
    w.wt('tidy');
    assert.deepEqual(fs.readdirSync(other).sort(), [
      '.codelapse-removed',
      '.git',
    ]);
    assert.equal(w.gitIn(other, 'status', '--porcelain'), '');
    const [{ id }] = kept(w);
    const files = path.join(other, '.codelapse-removed', id, 'files');
    const left = tree(files).filter((line) => !line.endsWith('/'));
    assert.deepEqual(names(left), ['.env']);
    const error = fails(w, 'restore', '--path', '../here');
    assert.match(error, /on another drive/);
    assert.ok(!fs.existsSync(w.at('here')) || fs.readdirSync(w.at('here')).length === 0);
    assert.equal(w.wt('list').worktrees.length, 1);
    w.wt('restore');
    assert.equal(fs.readFileSync(path.join(at, '.env'), 'utf8'), 'mine');
    assert.equal(w.gitIn(at, 'status', '--porcelain'), '');
    assert.deepEqual(fs.readdirSync(other).sort(), ['.git', 'new']);
  },
  { skip: !hasOther && 'needs a second drive' },
);

test('removing and bringing back at once', async (t) => {
  const w = repository(t);
  const all = ['a1', 'a2', 'a3', 'a4', 'a5'];
  for (const name of all) {
    w.wt('add', `../${name}`);
    put(w, name, '.env', name);
  }
  const start = (...args) =>
    w.start(['worktree', ...args]).catch((error) => ({ code: 1, error }));
  // Each twice: one of the two finds nothing to do.
  const twice = await Promise.all(
    [...all, ...all].map((name) => start('remove', `../${name}`)),
  );
  assert.equal(twice.filter(({ code }) => code === 0).length, all.length);
  assert.equal(kept(w).length, all.length);
  const back = await Promise.all([
    ...all.map((name) => start('restore', name)),
    start('tidy'),
    start('tidy'),
  ]);
  assert.ok(back.every(({ code }) => code === 0), JSON.stringify(back));
  for (const name of all) {
    assert.equal(fs.readFileSync(w.at(name, '.env'), 'utf8'), name);
    assert.equal(w.gitIn(w.at(name), 'status', '--porcelain'), '');
  }
  assert.deepEqual(kept(w), []);
});

check('through the API', (w) => {
  const call = (method, data) =>
    w.ok('api', method, '--data', JSON.stringify(data));
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  const gone = call('removeWorktree', { path: '../new' });
  assert.equal((gone.result ?? gone).kept.onlyHereCount, 1);
  const { id } = kept(w)[0];
  const back = call('restoreWorktree', { id });
  assert.equal((back.result ?? back).path, w.at('new'));
});

check('if nothing can be written down, nothing is moved', (w) => {
  w.wt('add', '../new');
  put(w, 'new', '.env', 'mine');
  const before = looks(w, 'new');
  fs.mkdirSync(w.path('.git/codelapse'), { recursive: true });
  fs.writeFileSync(w.path('.git/codelapse/kept'), 'in the way');
  assert.match(fails(w, 'remove', '../new'), /Cannot create/);
  assert.deepEqual(looks(w, 'new'), before);
  assert.equal(w.git('for-each-ref', 'refs/codelapse'), '');
});
