// Installed packages in new worktrees and copies. Each has its own, they are the ones it
// asks for, and nothing is installed twice.
//
// npm here is a small program that does the same with made-up packages, and needs no
// network. How it writes down what is installed was taken from npm 10.

import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { describe, test } from 'node:test';
import { root, whileBlocked, windows } from './engine.mjs';
import { put, repository, tree } from './repository.mjs';

const testBin = process.env.CODELAPSE_TEST_BIN;
/** The folder for tests is on Btrfs, XFS, APFS or a Dev Drive. */
const sharing = process.env.CODELAPSE_TEST_SHARING === '1';
const STOP = { skip: !testBin && 'CODELAPSE_TEST_BIN is not set' };

// ---- A project ----

const NPM = `
const fs = require('fs'), path = require('path');
const words = process.argv.slice(2);
const log = (what) => fs.appendFileSync(process.env.NPM_LOG, what + '\\n');
log(words.join(' ') + ' in ' + path.basename(process.cwd()));
if (process.env.NPM_FAILS === words[0]) process.exit(4);
const read = (file) => { try { return JSON.parse(fs.readFileSync(file)); } catch { return {}; } };
const list = 'node_modules/.package-lock.json';
if (words[0] === 'ci') fs.rmSync('node_modules', { recursive: true, force: true });
const lock = read('package-lock.json').packages;
const had = read(list).packages || {};
if (words[0] === 'ci' && read('package.json').version !== lock[''].version) process.exit(5);
const packages = Object.fromEntries(Object.entries(lock).filter(([at, one]) => at && !one.os));
for (const at of Object.keys(had)) if (!packages[at]) fs.rmSync(at, { recursive: true, force: true });
for (const [at, one] of Object.entries(packages)) {
  if (!at.includes('node_modules') || JSON.stringify(had[at]) === JSON.stringify(one)) continue;
  log('got ' + at + '@' + one.version);
  for (const file of one.link || !had[at] ? ['.'] : ['lib', 'package.json']) {
    fs.rmSync(path.join(at, file), { recursive: true, force: true });
  }
  if (one.link) {
    const full = path.resolve(one.resolved);
    fs.mkdirSync(path.dirname(at), { recursive: true });
    fs.symlinkSync(path.sep === '/' ? path.relative(path.dirname(at), full) : full, at, 'junction');
    continue;
  }
  fs.mkdirSync(path.join(at, 'lib'), { recursive: true });
  fs.writeFileSync(path.join(at, 'package.json'), JSON.stringify({ version: one.version }));
  fs.writeFileSync(path.join(at, 'lib/index.js'), one.version.repeat(50));
}
fs.mkdirSync('node_modules', { recursive: true });
if (process.env.NPM_LIES !== words[0]) fs.writeFileSync(list, JSON.stringify({ packages }));
`;

const one = (version, more = {}) => ({
  version,
  resolved: `https://example.com/${version}.tgz`,
  integrity: `sha512-${version}`,
  ...more,
});

/** Writes package.json and the lock file. The names are paths in node_modules. */
function wants(w, names, { dir = w.dir, scripts, version = '1.0.0' } = {}) {
  const dependencies = Object.fromEntries(
    Object.keys(names)
      .filter((name) => !name.includes('/node_modules/'))
      .map((name) => [name, '*']),
  );
  const about = { version, dependencies };
  const packages = { '': about };
  for (const [name, what] of Object.entries(names)) {
    packages[`node_modules/${name}`] = typeof what === 'string' ? one(what) : what;
  }
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ ...about, scripts }));
  fs.writeFileSync(
    path.join(dir, 'package-lock.json'),
    JSON.stringify({ lockfileVersion: 3, packages }),
  );
}

const BASIC = {
  a: '1.0.0',
  b: '1.0.0',
  '@s/c': '1.0.0',
  'a/node_modules/b': '2.0.0',
};

/** A repository with packages that are installed. */
function project(t, engine) {
  const w = repository(t, engine);
  // Fewer files, so that all of this is quick.
  w.git('rm', '-rq', 'many', 'src', 'big.bin', 'empty');
  if (!windows) w.git('rm', '-q', 'link');
  const bin = w.at('bin');
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(bin, 'npm.cjs'), NPM);
  const script = windows
    ? ['npm.cmd', `@"${process.execPath}" "%~dp0npm.cjs" %*\r\n`]
    : ['npm', `#!/bin/sh\nexec '${process.execPath}' '${bin}/npm.cjs' "$@"\n`];
  fs.writeFileSync(path.join(bin, script[0]), script[1], { mode: 0o755 });
  const key = Object.keys(process.env).find((name) => name.toUpperCase() === 'PATH');
  w.env[key] = `${bin}${path.delimiter}${process.env[key]}`;
  w.env.NPM_LOG = w.at('npm.log');
  w.env.CODELAPSE_COMPRESS_PACKAGES = process.env.CODELAPSE_COMPRESS_PACKAGES ?? '';
  w.npm = (dir, ...args) =>
    execFileSync(process.execPath, [path.join(bin, 'npm.cjs'), ...args], {
      cwd: dir,
      env: { ...process.env, ...w.env },
    });
  w.gitTry = (...args) => {
    try {
      w.git(...args);
    } catch {
      // It was not there.
    }
  };
  w.commit = (text = 'more') => {
    w.git('add', '-A');
    w.git('commit', '-qm', text);
  };
  wants(w, BASIC);
  w.commit();
  w.npm(w.dir, 'install');
  put(w, 'main', 'node_modules/.bin/tool', '#!/bin/sh\n');
  if (!windows) {
    fs.chmodSync(w.path('node_modules/.bin/tool'), 0o755);
    fs.symlinkSync('../b/lib/index.js', w.path('node_modules/.bin/b'));
  }
  said(w);
  return w;
}

const check = (name, body, options = {}) =>
  test(name, options, (t) => {
    const w = project(t);
    return body(w, t);
  });

/** What npm was asked to do since the last time. */
function said(w) {
  const file = w.env.NPM_LOG;
  const text = fs.existsSync(file) ? fs.readFileSync(file, 'utf8') : '';
  fs.rmSync(file, { force: true });
  return text.split('\n').filter(Boolean);
}
const packages = (dir) =>
  tree(path.join(dir, 'node_modules')).map((line) =>
    line.replaceAll(dir, '').replaceAll(dir.replaceAll('\\', '/'), ''),
  );
const versionIn = (dir, name) =>
  JSON.parse(fs.readFileSync(path.join(dir, 'node_modules', name, 'package.json'))).version;

/** A worktree and a copy, each made at once and of one that was kept ready. */
function* ways(w, ...more) {
  for (const kind of ['worktree', 'copy']) {
    for (const spare of [false, true]) {
      if (spare) w.ok(kind, 'prepare', ...more);
      const name = `${kind}-${spare}`;
      const target = kind === 'copy' ? name : `../${name}`;
      yield {
        name,
        kind,
        spare,
        add: (...args) => {
          const made = w.ok(kind, 'add', target, ...args);
          assert.equal(made.fromSpare, spare, name);
          return made;
        },
      };
      w.ok(kind, 'prepare', '--count', '0');
    }
  }
}

// ---- They come along ----

check('they come along by themselves, and Git shows nothing', (w) => {
  const before = packages(w.dir);
  for (const { name, kind, add } of ways(w)) {
    const made = add();
    assert.deepEqual(made.packages, { copied: ['node_modules'], upToDate: true }, name);
    assert.deepEqual([made.included, made.warnings], [[], undefined]);
    assert.deepEqual(packages(made.path), before, name);
    if (kind === 'worktree') {
      assert.equal(w.gitIn(made.path, 'status', '--porcelain'), '');
    } else {
      assert.deepEqual(w.ok('copy', 'list').copies.at(-1).changed, []);
      assert.ok(!fs.existsSync(path.join(made.path, '.snapshots/included')));
    }
    // What is done in one reaches no other: not by writing into a file, and not by npm.
    fs.appendFileSync(path.join(made.path, 'node_modules/a/lib/index.js'), 'mine');
    wants(w, { a: '3.0.0' }, { dir: made.path });
    w.npm(made.path, 'install');
    assert.deepEqual(packages(w.dir), before, name);
  }
});

check('caches stay where they are, and change nothing for a spare', (w) => {
  w.wt('prepare');
  for (const cache of ['.cache', '.vite', '.vite-temp']) {
    put(w, 'main', `node_modules/${cache}/x`);
  }
  put(w, 'main', 'node_modules/a/.cache/x', 'part of the package');
  put(w, 'main', '.cache/node_modules/x');
  for (const name of ['new', 'next']) {
    const made = w.wt('add', `../${name}`);
    assert.deepEqual(made.packages.copied, ['node_modules']);
    assert.deepEqual(
      fs.readdirSync(w.at(name, 'node_modules')).sort(),
      ['.bin', '.package-lock.json', '@s', 'a', 'b'],
    );
    assert.ok(fs.existsSync(w.at(name, 'node_modules/a/.cache/x')));
  }
});

check('they can be left out', (w) => {
  const none = { copied: [], upToDate: null };
  const without = (made) => {
    assert.deepEqual(made.packages, none);
    assert.ok(!fs.existsSync(path.join(made.path, 'node_modules')));
  };
  for (const { add } of ways(w)) without(add('--no-packages'));
  for (const kind of ['worktree', 'copy']) {
    const spares = w.ok(kind, 'prepare', '--no-packages').spares;
    assert.equal(spares.packages, false);
    without(w.ok(kind, 'add', kind === 'copy' ? 'no' : '../no'));
    w.ok(kind, 'prepare', '--count', '0');
  }
  assert.equal(w.ok('config', 'get', 'copyPackages').config, true);
  w.ok('config', 'set', 'copyPackages', 'false');
  without(w.wt('add', '../off'));
  without(w.ok('copy', 'add', 'off'));
  w.wt('prepare');
  without(w.wt('add', '../off2'));
});

check('without packages in the project there is nothing to copy', (w) => {
  w.remove('node_modules');
  for (const kind of ['nothing', 'empty', 'link', 'file']) {
    if (kind === 'empty') fs.mkdirSync(w.path('node_modules'));
    if (kind === 'link') {
      w.remove('node_modules');
      put(w, 'elsewhere', 'a/package.json', '{}');
      fs.symlinkSync(w.at('elsewhere'), w.path('node_modules'), 'junction');
    }
    if (kind === 'file') {
      fs.rmSync(w.path('node_modules'));
      w.write('node_modules', 'x');
    }
    const made = w.wt('add', `../${kind}`);
    assert.deepEqual(made.packages, { copied: [], upToDate: null }, kind);
    assert.equal(made.warnings, undefined);
    assert.ok(!fs.existsSync(path.join(made.path, 'node_modules')));
  }
  // The saved command installs all of them, as before.
  w.ok('setup', 'npm ci');
  const made = w.wt('add', '../installs');
  assert.equal(made.setup.ok, true);
  assert.equal(made.setup.installed, undefined);
  assert.equal(versionIn(made.path, 'a'), '1.0.0');
});

check('folders that belong to the project, or that Git would show, are left alone', (w) => {
  w.write('.gitignore', '');
  assert.deepEqual(w.wt('add', '../new').packages.copied, []);
  // Now some of them are part of it.
  w.git('add', '-f', 'node_modules/a');
  w.write('.gitignore', 'node_modules\n');
  w.commit();
  const made = w.wt('add', '../tracked');
  assert.deepEqual(made.packages.copied, []);
  assert.deepEqual(fs.readdirSync(w.at('tracked/node_modules')), ['a']);
  assert.equal(w.gitIn(w.at('tracked'), 'status', '--porcelain'), '');
});

check('what is named with --include is copied as before', (w) => {
  put(w, 'main', 'node_modules/.cache/x');
  const made = w.wt('add', '../new', '--include', 'node_modules');
  assert.deepEqual(made.included, ['node_modules']);
  assert.deepEqual(made.packages.copied, []);
  assert.ok(fs.existsSync(w.at('new/node_modules/.cache/x')));
  // Not even then is anything installed twice.
  w.ok('setup', 'npm ci');
  said(w);
  for (const { add } of ways(w, '--include', 'node_modules')) {
    const { included, packages, setup } = add('--include', 'node_modules');
    assert.deepEqual(included, ['node_modules']);
    assert.deepEqual(packages, { copied: [], upToDate: true });
    assert.equal(setup.installed, 'none');
  }
  assert.deepEqual(said(w), []);
  w.ok('setup', '--off');
  w.write('.worktreeinclude', 'node_modules\n');
  assert.deepEqual(w.wt('add', '../listed').included, ['node_modules']);
  assert.deepEqual(w.ok('copy', 'add', 'listed').included, ['node_modules']);
});

check('packages that a spare lacks or has too much of are put right', (w) => {
  for (const kind of ['worktree', 'copy']) {
    w.ok(kind, 'prepare');
    wants(w, { ...BASIC, late: '1.0.0', b: '4.0.0' });
    w.npm(w.dir, 'install');
    w.commit();
    const made = w.ok(kind, 'add', kind === 'copy' ? 'new' : '../new');
    assert.equal(made.fromSpare, true);
    assert.deepEqual(packages(made.path), packages(w.dir));
    assert.equal(made.packages.upToDate, true);
    // The next one has them already.
    assert.equal(w.ok(kind, 'tidy').spares.ready, 1);
    wants(w, BASIC);
    w.npm(w.dir, 'install');
    w.commit();
  }
});

// ---- Several parts ----

/** Each part has a package.json, and the last one packages of its own. */
function workspaces(w) {
  const part = (name) => ({ version: '1.0.0', name });
  for (const name of ['x', 'y']) {
    w.write(`apps/${name}/package.json`, JSON.stringify(part(name)));
  }
  const link = (name) => ({ resolved: `apps/${name}`, link: true });
  wants(w, { ...BASIC, x: link('x'), y: link('y') });
  const lock = JSON.parse(w.read('package-lock.json'));
  for (const name of ['x', 'y']) lock.packages[`apps/${name}`] = part(name);
  lock.packages['apps/y/node_modules/b'] = one('5.0.0');
  w.write('package-lock.json', JSON.stringify(lock));
  w.npm(w.dir, 'install');
  w.commit();
}

check('links between parts lead to the parts of the new folder', (w) => {
  workspaces(w);
  // Some tools write full paths.
  fs.symlinkSync(w.path('apps/x'), w.path('node_modules/full'), 'junction');
  for (const { name, add } of ways(w)) {
    const made = add();
    const copied = ['node_modules', 'apps/y/node_modules'];
    assert.deepEqual(made.packages, { copied, upToDate: true }, name);
    for (const link of ['x', 'y', 'full']) {
      const full = path.join(made.path, 'node_modules', link);
      const part = path.join(made.path, 'apps', link === 'full' ? 'x' : link);
      assert.equal(fs.realpathSync(full), part, name);
    }
    fs.writeFileSync(path.join(made.path, 'node_modules/x/new.txt'), '');
    assert.ok(!w.exists('apps/x/new.txt'));
  }
});

check('a worktree inside the project has links to itself', (w) => {
  workspaces(w);
  fs.symlinkSync(w.path('apps/x'), w.path('node_modules/full'), 'junction');
  w.write('.gitignore', 'node_modules\ntrees\n');
  w.commit();
  for (const spare of [false, true]) {
    if (spare) w.wt('prepare');
    const made = w.wt('add', `trees/${spare}`);
    assert.equal(made.fromSpare, spare);
    const link = path.join(made.path, 'node_modules/full');
    assert.equal(fs.realpathSync(link), path.join(made.path, 'apps/x'));
  }
});

check('a part that the commit does not have leaves nothing behind', (w) => {
  w.git('branch', 'before');
  workspaces(w);
  for (const spare of [false, true]) {
    if (spare) w.wt('prepare');
    const name = `../old${spare}`;
    const made = w.wt('add', name, `old${spare}`, '--from', 'before');
    assert.equal(made.fromSpare, spare);
    assert.deepEqual(made.packages, { copied: ['node_modules'], upToDate: false });
    assert.ok(!fs.existsSync(path.join(made.path, 'apps')));
    assert.match(made.warnings[0], /asks for other packages.*npm install/);
  }
});

check('parts with their own lock file are judged one by one', (w) => {
  fs.mkdirSync(w.path('web'));
  wants(w, { d: '1.0.0' }, { dir: w.path('web') });
  w.commit();
  w.npm(w.path('web'), 'install');
  w.git('branch', 'before');
  wants(w, { d: '2.0.0' }, { dir: w.path('web') });
  w.commit();
  const made = w.wt('add', '../new');
  assert.deepEqual(made.packages.copied, ['node_modules', 'web/node_modules']);
  assert.equal(made.packages.upToDate, false);
  assert.match(made.warnings[0], /^web\/node_modules was copied.*"npm install" in web/);
  assert.equal(w.wt('add', '../old', 'before').packages.upToDate, true);
});

// ---- Other packages, or another tool ----

check('packages for something else are not copied', (w) => {
  const left = (made, reason) => {
    assert.deepEqual(made.packages, { copied: [], upToDate: null }, reason);
    assert.ok(!fs.existsSync(path.join(made.path, 'node_modules')), reason);
  };
  w.write('.nvmrc', '20\n');
  w.commit();
  w.git('branch', 'node20');
  w.write('.nvmrc', '22\r\n');
  w.commit();
  w.git('branch', 'node22');
  w.git('rm', '-q', 'package-lock.json');
  w.write('pnpm-lock.yaml', 'x');
  w.commit();
  w.git('branch', 'pnpm');
  w.git('rm', '-q', 'pnpm-lock.yaml', 'package.json');
  w.commit();
  w.git('branch', 'none');
  w.git('checkout', '-q', '-f', 'node22');
  for (const spare of [false, true]) {
    const add = (from) => {
      if (spare) w.wt('prepare');
      const made = w.wt('add', `../${from}${spare}`, `${from}${spare}`, '--from', from);
      assert.equal(made.fromSpare, spare);
      return made;
    };
    const node = add('node20');
    left(node, 'node');
    assert.match(node.warnings[0], /\.nvmrc is different there/);
    const pnpm = add('pnpm');
    left(pnpm, 'pnpm');
    assert.match(pnpm.warnings[0], /pnpm-lock\.yaml there/);
    const none = add('none');
    left(none, 'none');
    assert.equal(none.warnings, undefined);
    assert.equal(add('node22').packages.upToDate, true);
  }
});

check('pnpm and Yarn are told apart, and compared by their lock files', (w) => {
  const as = (mark, lock) => {
    for (const file of ['node_modules/.package-lock.json', 'package-lock.json']) {
      if (w.exists(file)) w.remove(file);
    }
    put(w, 'main', mark, 'one\n');
    w.write(lock, 'one\r\n');
    w.commit();
  };
  let count = 0;
  const add = () => w.wt('add', `../n${count++}`);
  as('node_modules/.pnpm/lock.yaml', 'pnpm-lock.yaml');
  put(w, 'main', 'node_modules/.modules.yaml', '');
  assert.equal(add().packages.upToDate, true);
  w.write('pnpm-lock.yaml', 'two\n');
  w.commit();
  const other = add();
  assert.equal(other.packages.upToDate, false);
  assert.match(other.warnings[0], /codelapse setup "pnpm install"/);

  w.remove('node_modules/.pnpm');
  w.remove('node_modules/.modules.yaml');
  w.git('rm', '-q', 'pnpm-lock.yaml');
  as('node_modules/.yarn-integrity', 'yarn.lock');
  // Yarn does not say what it has installed.
  assert.deepEqual(add().packages, { copied: ['node_modules'], upToDate: null });
  w.git('branch', 'before');
  w.write('yarn.lock', 'two\n');
  w.commit();
  const from = w.wt('add', '../yarn', 'before');
  assert.equal(from.packages.upToDate, false);
  assert.match(from.warnings[0], /yarn install/);
});

check('packages for other systems are not missed', (w) => {
  const wanted = {
    ...BASIC,
    tool: one('1.0.0', { optionalDependencies: { other: '*' } }),
    other: one('1.0.0', { optional: true, os: ['plan9'], dependencies: { inner: '*' } }),
    inner: one('1.0.0', { optional: true }),
  };
  wants(w, wanted);
  w.npm(w.dir, 'install');
  // What npm could not install for another reason is as missing here as there.
  const list = JSON.parse(w.read('node_modules/.package-lock.json'));
  delete list.packages['node_modules/inner'];
  fs.rmSync(w.path('node_modules/inner'), { recursive: true });
  w.write('node_modules/.package-lock.json', JSON.stringify(list));
  w.commit();
  assert.equal(w.wt('add', '../new').packages.upToDate, true);
  // One that is needed is.
  delete list.packages['node_modules/b'];
  fs.rmSync(w.path('node_modules/b'), { recursive: true });
  w.write('node_modules/.package-lock.json', JSON.stringify(list));
  assert.equal(w.wt('add', '../next').packages.upToDate, false);
});

check('anything that npm goes by counts', (w) => {
  const differs = (name, change) => {
    w.git('checkout', '-q', '-b', name);
    change();
    w.commit();
    w.git('checkout', '-q', 'main');
    assert.equal(w.wt('add', `../${name}`, name).packages.upToDate, false, name);
  };
  const edit = (file, change) => {
    const data = JSON.parse(w.read(file));
    change(data);
    w.write(file, JSON.stringify(data));
  };
  differs('version', () => wants(w, { ...BASIC, a: '1.0.1' }));
  differs('added', () => wants(w, { ...BASIC, d: '1.0.0' }));
  differs('gone', () => wants(w, { a: '1.0.0' }));
  differs('only-package', () => edit('package.json', (it) => (it.dependencies.z = '*')));
  differs('overrides', () => edit('package.json', (it) => (it.overrides = { b: '1' })));
  differs('npmrc', () => w.write('.npmrc', 'legacy-peer-deps=true\n'));
  differs('hash', () =>
    edit('package-lock.json', (it) => (it.packages['node_modules/b'].integrity = 'x')),
  );
  w.write('readme.md', 'nothing about packages');
  edit('package.json', (it) => (it.description = 'x'));
  w.commit();
  assert.equal(w.wt('add', '../same').packages.upToDate, true);
  // A package that somebody deleted by hand.
  w.remove('node_modules/b');
  const { packages: found, warnings } = w.wt('add', '../deleted');
  assert.equal(found.upToDate, false);
  assert.match(warnings[0], /some packages were missing in it already/);
});

check('what a lock file has left over from a part that is gone is not missed', (w) => {
  // As in a real one: npm lists it as installed too, and does not install it.
  const old = one('5.0.0', { extraneous: true });
  for (const file of ['package-lock.json', 'node_modules/.package-lock.json']) {
    const data = JSON.parse(w.read(file));
    data.packages['gone/node_modules/x'] = old;
    w.write(file, JSON.stringify(data));
  }
  w.commit();
  w.ok('setup', 'npm ci');
  for (const { name, add } of ways(w)) {
    const { packages, setup, warnings } = add();
    assert.equal(packages.upToDate, true, name);
    assert.deepEqual([setup.installed, warnings], ['none', undefined]);
  }
  // Nor if npm has stopped listing it.
  const list = JSON.parse(w.read('node_modules/.package-lock.json'));
  delete list.packages['gone/node_modules/x'];
  w.write('node_modules/.package-lock.json', JSON.stringify(list));
  assert.equal(w.wt('add', '../next').packages.upToDate, true);
});

// ---- Installing at the same time ----

check('half of an installation is not copied', (w) => {
  const left = (what, reason = /npm is installing there, or was stopped/) => {
    for (const kind of ['worktree', 'copy']) {
      const made = w.ok(kind, 'add', kind === 'copy' ? what : `../${what}`);
      assert.deepEqual(made.packages.copied, [], what);
      assert.ok(!fs.existsSync(path.join(made.path, 'node_modules')), what);
      assert.match(made.warnings[0], reason, what);
      // One that is made in advance is of use without them as well.
      w.ok(kind, 'prepare');
      const next = w.ok(kind, 'add', kind === 'copy' ? `${what}2` : `../${what}2`);
      assert.equal(next.fromSpare, true);
      assert.deepEqual([next.packages, next.warnings], [made.packages, made.warnings]);
      assert.ok(!fs.existsSync(path.join(next.path, 'node_modules')), what);
      w.ok(kind, 'prepare', '--count', '0');
    }
  };
  // npm makes a folder first, and fills it when it has the package.
  fs.mkdirSync(w.path('node_modules/new'));
  left('empty');
  put(w, 'main', 'node_modules/new/package.json', '{}');
  left('begun');
  w.remove('node_modules/new');
  // The old version of a package is beside it until the new one is complete.
  put(w, 'main', 'node_modules/@s/.c-Ab12Cd34/package.json', '{}');
  left('replaced');
  w.remove('node_modules/@s/.c-Ab12Cd34');
  put(w, 'main', 'node_modules/a/node_modules/d/package.json', '{}');
  left('deeper');
  w.remove('node_modules/a/node_modules/d');
  fs.renameSync(w.path('node_modules/.package-lock.json'), w.path('list'));
  left('no-list', /not known what is installed/);
  fs.renameSync(w.path('list'), w.path('node_modules/.package-lock.json'));
  // Tools make folders there that are no packages.
  put(w, 'main', 'node_modules/generated/x.js');
  put(w, 'main', 'node_modules/.prisma/client/package.json', '{}');
  assert.equal(w.wt('add', '../whole').packages.upToDate, true);
});

test('an installation that goes on meanwhile is never mixed with the old one', async (t) => {
  const w = project(t);
  const many = (version) =>
    Object.fromEntries(Array.from({ length: 60 }, (_, i) => [`p${i}`, version]));
  wants(w, many('1.0.0'));
  w.commit();
  w.npm(w.dir, 'install');
  const file = w.at('install.cjs');
  // All versions are the same number, and the list is written last.
  fs.writeFileSync(
    file,
    `const fs = require('fs');
     const list = 'node_modules/.package-lock.json';
     for (let n = 2; ; n++) {
       const all = JSON.parse(fs.readFileSync(list));
       for (const [at, one] of Object.entries(all.packages)) {
         const old = at.replace(/([^/]+)$/, '.$1-Ab12Cd34');
         for (let i = 0; ; i++) {
           try { fs.renameSync(at, old); break; }
           catch (err) { if (i === 20) throw err; Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20); }
         }
         one.version = n + '.0.0';
         fs.mkdirSync(at + '/lib', { recursive: true });
         fs.writeFileSync(at + '/package.json', JSON.stringify({ version: one.version }));
         fs.writeFileSync(at + '/lib/index.js', one.version.repeat(50));
       }
       for (const at of Object.keys(all.packages))
         fs.rmSync(at.replace(/([^/]+)$/, '.$1-Ab12Cd34'), { recursive: true });
       fs.writeFileSync(list, JSON.stringify(all));
       Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Math.random() * 500);
     }`,
  );
  const child = spawn(process.execPath, [file], { cwd: w.dir, stdio: 'ignore' });
  w.children.push(child);
  const counts = { copied: 0, left: 0 };
  for (let i = 0; i < 24; i++) {
    const kind = i % 2 ? 'copy' : 'worktree';
    const { out } = await w.start([kind, 'add', i % 2 ? `n${i}` : `../n${i}`]);
    assert.equal(out.success, true, JSON.stringify(out));
    if (out.packages.copied.length === 0) {
      counts.left += 1;
      assert.ok(!fs.existsSync(path.join(out.path, 'node_modules')));
      assert.match(out.warnings[0], /was not copied/);
      continue;
    }
    counts.copied += 1;
    const names = fs.readdirSync(path.join(out.path, 'node_modules'));
    const seen = new Set();
    for (const name of names.filter((name) => name.startsWith('p'))) {
      seen.add(versionIn(out.path, name));
      const code = path.join(out.path, 'node_modules', name, 'lib/index.js');
      assert.equal(fs.readFileSync(code, 'utf8'), versionIn(out.path, name).repeat(50));
    }
    assert.equal(seen.size, 1, `${[...seen]}`);
  }
  assert.equal(child.exitCode, null);
  t.diagnostic(JSON.stringify(counts));
});

check(
  'packages that cannot all be read are left out',
  (w) => {
    whileBlocked(w.path('node_modules/a/lib/index.js'), 'read', () => {
      for (const kind of ['worktree', 'copy']) {
        const made = w.ok(kind, 'add', kind === 'copy' ? 'new' : '../new');
        assert.deepEqual(made.packages.copied, []);
        assert.ok(!fs.existsSync(path.join(made.path, 'node_modules')));
        assert.match(made.warnings[0], /node_modules was not copied.*index\.js/);
      }
    });
  },
  { skip: root && 'the administrator can read everything' },
);

// ---- The setup command ----

check('nothing is installed twice', (w) => {
  for (const line of ['npm ci', 'npm install', 'npm ci --no-audit && echo built> built']) {
    w.ok('setup', line);
    for (const { name, add } of ways(w)) {
      said(w);
      const made = add();
      assert.deepEqual([made.setup.ok, made.setup.installed], [true, 'none'], name);
      assert.equal(made.setup.command, line);
      assert.deepEqual(said(w), [], name);
      assert.equal(made.packages.upToDate, true);
      assert.equal(fs.existsSync(path.join(made.path, 'built')), line.includes('built'));
    }
    for (const kind of ['worktree', 'copy']) {
      for (const spare of [false, true]) {
        const name = `${kind}-${spare}`;
        w.ok(kind, 'remove', kind === 'copy' ? name : `../${name}`, '--force');
        if (kind === 'worktree') w.git('branch', '-D', name);
      }
    }
  }
  // Whoever runs it again gets all of it.
  const main = w.dir;
  w.dir = w.wt('add', '../again').path;
  assert.equal(w.ok('setup', '--run').setup.ok, true);
  assert.equal(said(w)[0], 'ci --no-audit in again');
  w.dir = main;
});

check('only the difference is installed for another lock file', (w) => {
  w.git('checkout', '-q', '-b', 'other');
  wants(w, { ...BASIC, a: '1.5.0', d: '1.0.0', b: '1.0.0' });
  w.commit();
  w.git('checkout', '-q', 'main');
  const before = packages(w.dir);
  w.ok('setup', 'npm ci --no-fund && echo built> built');
  for (const [i, spare] of [false, true].entries()) {
    if (spare) w.wt('prepare');
    const made = w.wt('add', `../o${i}`, `o${i}`, '--from', 'other');
    assert.equal(made.fromSpare, spare);
    assert.deepEqual([made.setup.ok, made.setup.installed], [true, 'difference']);
    assert.deepEqual(said(w), [
      `install --no-save --no-fund in o${i}`,
      'got node_modules/a@1.5.0',
      'got node_modules/d@1.0.0',
    ]);
    assert.deepEqual(made.packages, { copied: ['node_modules'], upToDate: true });
    assert.equal(made.warnings, undefined);
    assert.ok(fs.existsSync(path.join(made.path, 'built')));
    assert.equal(w.gitIn(made.path, 'status', '--porcelain', 'package-lock.json'), '');
    assert.deepEqual(packages(w.dir), before);
  }
});

check('the command runs as it is where that could go wrong', (w) => {
  const add = (name, env = {}) => {
    Object.assign(w.env, { NPM_FAILS: '', NPM_LIES: '' }, env);
    return w.wt('add', `../${name}`, name);
  };
  const branch = (name, change) => {
    w.git('checkout', '-q', '-b', name, 'main');
    change();
    w.commit();
    w.git('checkout', '-q', '-f', 'main');
  };
  w.ok('setup', 'npm ci');
  branch('one', () => wants(w, { a: '9.0.0' }));
  branch('two', () => wants(w, { a: '9.0.0' }));
  branch('scripts', () => wants(w, BASIC, { scripts: { prepare: 'x' } }));
  branch('scripts2', () => wants(w, BASIC, { scripts: { prepare: 'x' } }));
  branch('torn', () => {
    const about = JSON.parse(w.read('package.json'));
    about.dependencies.z = '*';
    w.write('package.json', JSON.stringify(about));
  });
    // The short way fails, or does not do what it should.
    for (const [name, env] of [
      ['one', { NPM_FAILS: 'install' }],
      ['two', { NPM_LIES: 'install' }],
    ]) {
      said(w);
      const made = add(name, env);
      assert.deepEqual([made.setup.ok, made.setup.installed], [true, 'all'], name);
      const asked = said(w).filter((line) => line.includes(' in '));
      assert.deepEqual(asked, [`install --no-save in ${name}`, `ci in ${name}`]);
      assert.equal(made.packages.upToDate, true);
      assert.equal(versionIn(made.path, 'a'), '9.0.0');
      assert.ok(!fs.existsSync(path.join(made.path, 'node_modules/b')));
    }
    // What the project itself does after an installation still happens.
    const made = add('scripts');
    assert.equal(made.setup.installed, 'difference');
    assert.deepEqual(said(w), ['install --no-save in scripts']);
    w.ok('setup', 'npm install');
    assert.equal(add('scripts2').setup.installed, 'all');
    assert.deepEqual(said(w), ['install in scripts2']);
    // "npm ci" is right to refuse a lock file that does not fit.
    w.ok('setup', 'npm ci');
    assert.equal(add('torn').setup.installed, 'all');
    assert.deepEqual(said(w).slice(0, 1), ['ci in torn']);
});

check('other commands run as they are', (w) => {
  for (const [i, line] of [
    'npm ci --omit=dev',
    'npm ci --ignore-scripts=false && echo 1',
    'echo 1 && npm ci',
  ].entries()) {
    w.ok('setup', line);
    const made = w.wt('add', `../n${i}`);
    assert.equal(made.setup.ok, true);
    assert.equal(made.setup.installed, undefined, line);
    assert.equal(said(w).filter((said) => said.startsWith('ci')).length, 1);
    assert.equal(versionIn(made.path, 'a'), '1.0.0');
  }
  w.ok('setup', 'npm ci && exit 3');
  const made = w.wt('add', '../fails');
  assert.deepEqual([made.setup.ok, made.setup.exitCode], [false, 3]);
  assert.match(made.warnings[0], /ended with code 3/);
});

// ---- Bringing back ----

check('all parts of a project have them again', (w) => {
  workspaces(w);
  for (const kind of ['worktree', 'copy']) {
    const name = kind === 'copy' ? 'new' : '../new';
    const { path: dir } = w.ok(kind, 'add', name);
    const before = tree(dir).filter((file) => !file.startsWith('.snapshots'));
    for (const tidy of [false, true]) {
      fs.writeFileSync(path.join(dir, '.env'), 'mine');
      w.ok(kind, 'remove', name, '--force');
      if (tidy) w.ok(kind, 'tidy');
      const back = w.ok(kind, 'restore');
      assert.deepEqual([back.missing, back.warnings], [[], undefined], `${kind} ${tidy}`);
      fs.rmSync(path.join(dir, '.env'));
      const now = tree(dir).filter((file) => !file.startsWith('.snapshots'));
      assert.deepEqual(now, before, `${kind} ${tidy}`);
    }
  }
});

check('they are there again in what was removed and comes back', (w) => {
  const before = packages(w.dir);
  for (const kind of ['worktree', 'copy']) {
    const made = w.ok(kind, 'add', kind === 'copy' ? 'new' : '../new');
    const mine = kind === 'copy' ? 'main-copies/new' : 'new';
    put(w, mine, '.env', 'mine');
    w.ok(kind, 'remove', kind === 'copy' ? 'new' : '../new', '--force');
    w.ok(kind, 'tidy');
    const back = w.ok(kind, 'restore');
    assert.deepEqual(back.missing, [], kind);
    assert.deepEqual(packages(made.path), before, kind);
    assert.equal(fs.readFileSync(w.at(mine, '.env'), 'utf8'), 'mine');
    // An edit in a package is kept, and the rest of it is there as well.
    const edited = path.join(made.path, 'node_modules/a/lib/index.js');
    const later = path.join(made.path, 'node_modules/@s/mine/x.js');
    // The system tells times apart only roughly.
    execFileSync(process.execPath, ['-e', 'setTimeout(() => 0, 50)']);
    fs.writeFileSync(edited, 'edited');
    put(w, mine, 'node_modules/@s/mine/x.js', 'more');
    const now = packages(made.path);
    const { kept } = w.ok(kind, 'remove', kind === 'copy' ? 'new' : '../new', '--force');
    assert.ok(kept.onlyHere.includes('node_modules/@s/mine/x.js'), `${kept.onlyHere}`);
    w.ok(kind, 'tidy');
    assert.deepEqual(w.ok(kind, 'restore').missing, []);
    assert.equal(fs.readFileSync(edited, 'utf8'), 'edited');
    assert.equal(fs.readFileSync(later, 'utf8'), 'more');
    assert.deepEqual(packages(made.path), now);
  }
  w.ok('config', 'set', 'copyPackages', 'false');
  w.ok('copy', 'remove', 'new', '--force');
  assert.deepEqual(w.ok('copy', 'restore').missing, ['node_modules']);
});

// ---- Many, and stopped ----

test('many at once', async (t) => {
  const w = project(t);
  const before = packages(w.dir);
  w.ok('setup', 'npm ci');
  w.wt('prepare', '--count', '2');
  w.ok('copy', 'prepare', '--count', '2');
  const add = (_, i) =>
    w.start([i % 2 ? 'copy' : 'worktree', 'add', i % 2 ? `n${i}` : `../n${i}`]);
  for (const { out } of await Promise.all(Array.from({ length: 12 }, add))) {
    assert.equal(out.packages?.upToDate, true, JSON.stringify(out));
    assert.equal(out.setup.installed, 'none');
    assert.deepEqual(packages(out.path), before);
  }
  assert.deepEqual(packages(w.dir), before);
});

/** Every one of the first moments, and then fewer. */
function* moments() {
  for (let at = 1; at < 5000; at = at < 25 ? at + 1 : Math.ceil(at * 1.3)) yield at;
}

describe('stopped anywhere', { concurrency: true }, () => {
test('stopped at any moment, no folder has half of them', STOP, (t) => {
  const w = project(t, { command: [path.resolve(testBin)] });
  workspaces(w);
  // A link with a full path, as all of them have on Windows, never leads to another folder.
  fs.symlinkSync(w.path('apps/x'), w.path('node_modules/full'), 'junction');
  const before = packages(w.dir);
  const isWhole = (dir) => {
    assert.deepEqual(packages(dir), before);
    const inner = path.join(dir, 'apps/y/node_modules/b/package.json');
    assert.equal(JSON.parse(fs.readFileSync(inner)).version, '5.0.0');
  };
  const stops = {};
  for (const kind of ['worktree', 'copy']) {
    for (const spare of [false, true]) {
      const way = `${kind} ${spare}`;
      stops[way] = 0;
      for (const at of moments()) {
        w.ok(kind, 'prepare', '--count', spare ? '1' : '0');
        const args = [kind, 'add', kind === 'copy' ? 'new' : '../new'];
        const { code } = w.run(args, { CODELAPSE_CRASH_AT: String(at) });
        stops[way] += code === 0 ? 0 : 1;
        assert.deepEqual(packages(w.dir), before, `${way} ${at}`);
        const list = w.ok(kind, 'list');
        const found = (kind === 'copy' ? list.copies : list.worktrees.slice(1))[0];
        if (found && !found.unfinished) {
          const folder = path.join(found.path, 'node_modules');
          // Without the one at the top, any tool sees that they are missing.
          if (fs.existsSync(folder)) isWhole(found.path);
        }
        if (found) w.ok(kind, 'remove', args[2], '--force', '--no-backup');
        if (kind === 'worktree') w.run(['worktree', 'tidy']);
        w.gitTry('branch', '-D', 'new');
        isWhole(w.ok(...args).path);
        w.ok(kind, 'remove', args[2], '--force', '--no-backup');
        w.gitTry('branch', '-D', 'new');
        if (code === 0) break;
      }
    }
  }
  assert.ok(Object.values(stops).every((count) => count > 5), JSON.stringify(stops));
  t.diagnostic(JSON.stringify(stops));
});

test('stopped while they are brought back, they are whole the next time', STOP, (t) => {
  const w = project(t, { command: [path.resolve(testBin)] });
  const before = packages(w.dir);
  for (const kind of ['worktree', 'copy']) {
    const name = kind === 'copy' ? 'new' : '../new';
    const { path: dir } = w.ok(kind, 'add', name);
    let stopped = 0;
    for (const at of moments()) {
      fs.writeFileSync(path.join(dir, '.env'), 'mine');
      w.ok(kind, 'remove', name, '--force');
      w.ok(kind, 'tidy');
      const { code } = w.run([kind, 'restore'], { CODELAPSE_CRASH_AT: String(at) });
      stopped += code === 0 ? 0 : 1;
      // If it only lacked the last step, there is nothing to bring back any more.
      if (w.ok(kind, 'list').removed.length > 0) w.run([kind, 'restore']);
      assert.deepEqual(w.ok(kind, 'list').removed, []);
      const folder = path.join(dir, 'node_modules');
      // npm writes this last, and sees by it that packages are missing.
      if (kind === 'worktree' || fs.existsSync(path.join(folder, '.package-lock.json'))) {
        assert.deepEqual(packages(dir), before, `${kind} ${at}`);
      } else {
        w.npm(dir, 'install');
        fs.cpSync(w.path('node_modules/.bin'), path.join(folder, '.bin'), {
          recursive: true,
          verbatimSymlinks: true,
          force: true,
        });
      }
      assert.equal(fs.readFileSync(path.join(dir, '.env'), 'utf8'), 'mine');
      if (code === 0) break;
    }
    assert.ok(stopped > 5, `${kind} ${stopped}`);
  }
});
});

// ---- By chance ----

test('whatever is installed where, each folder has what it asks for', (t) => {
  const w = project(t);
  let seed = Number(process.env.CODELAPSE_SEED ?? Date.now() % 1e6);
  t.diagnostic(`CODELAPSE_SEED=${seed}`);
  const random = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return Math.floor((seed / 2147483648) * n);
  };
  const some = () =>
    Object.fromEntries(
      ['a', 'b', 'c', '@s/d', '@s/e', 'a/node_modules/b', 'f']
        .filter((name) => name === 'a' || random(3))
        .map((name) => [name, `${1 + random(3)}.0.0`]),
    );
  const wanted = (dir) =>
    Object.entries(JSON.parse(fs.readFileSync(path.join(dir, 'package-lock.json'))).packages)
      .filter(([at]) => at)
      .map(([at, { version }]) => `${at.slice('node_modules/'.length)}@${version}`)
      .sort();
  const has = (dir) => {
    const list = JSON.parse(fs.readFileSync(path.join(dir, 'node_modules/.package-lock.json')));
    const names = Object.keys(list.packages).map((at) => at.slice('node_modules/'.length));
    return names.map((name) => `${name}@${versionIn(dir, name)}`).sort();
  };
  w.ok('setup', 'npm ci');
  for (let i = 0; i < Number(process.env.CODELAPSE_ROUNDS ?? 25); i++) {
    const kind = random(2) ? 'worktree' : 'copy';
    if (random(3) === 0) w.ok(kind, 'prepare', '--count', String(random(3)));
    if (random(2)) {
      wants(w, some());
      w.commit(`${i}`);
      // Not everybody installs right away.
      if (random(2)) w.npm(w.dir, random(2) ? 'ci' : 'install');
    }
    const before = packages(w.dir);
    const target = kind === 'copy' ? `n${i}` : `../n${i}`;
    const commits = w.git('rev-list', 'main').trim().split('\n').slice(0, -1);
    const from = kind === 'worktree' && random(2) ? commits[random(commits.length)] : null;
    const made = w.ok(kind, 'add', target, ...(from ? ['--from', from] : []));
    assert.equal(made.setup.ok, true, JSON.stringify(made));
    assert.notEqual(made.setup.installed, 'all');
    assert.equal(made.packages.upToDate, true);
    assert.deepEqual(has(made.path), wanted(made.path), `${i}`);
    assert.deepEqual(packages(w.dir), before, `${i}`);
  }
});

// ---- Windows ----

check(
  'NTFS compresses them if that is asked for',
  (w) => {
    w.write('node_modules/a/lib/large.js', 'the same words again\n'.repeat(20_000));
    const isCompressed = (file) => {
      const line = `[int](Get-Item -Force -LiteralPath '${file}').Attributes -band 0x800`;
      const answer = execFileSync('powershell', ['-NoProfile', '-Command', line]);
      return answer.toString().trim() !== '0';
    };
    const file = 'node_modules/a/lib/large.js';
    assert.equal(isCompressed(path.join(w.wt('add', '../plain').path, file)), false);
    w.env.CODELAPSE_COMPRESS_PACKAGES = '1';
    for (const { name, add } of ways(w)) {
      const made = add();
      assert.equal(isCompressed(path.join(made.path, file)), true, name);
      assert.equal(isCompressed(path.join(made.path, 'package.json')), false, name);
      assert.deepEqual(packages(made.path), packages(w.dir), name);
    }
  },
  { skip: (!windows || sharing) && 'only for NTFS' },
);

check(
  'the drive keeps them only once',
  (w) => {
    const large = w.path('node_modules/a/lib/large.js');
    fs.writeFileSync(large, randomBytes(64 << 20), { flush: true });
    const free = () => {
      const { bavail, bsize } = fs.statfsSync(w.base);
      return bavail * bsize;
    };
    const before = free();
    for (const { add } of ways(w)) {
      assert.deepEqual(add().packages.copied, ['node_modules']);
    }
    const used = (before - free()) / (1 << 20);
    assert.ok(used < 32, `${used} MB`);
  },
  { skip: !sharing && 'needs a drive that can, and CODELAPSE_TEST_SHARING=1' },
);
