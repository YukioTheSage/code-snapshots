// The commands around single files, filters, rules, checks and exports.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

const fails = (w, ...args) => {
  const { code, out } = w.run(args);
  assert.equal(code, 1, JSON.stringify(out));
  return out.error;
};

/** Two snapshots: a.txt changed, gone.txt deleted, new.txt added. */
function pair(t) {
  const w = workspace(t);
  w.write('a.txt', '1\n2\n3\n4\n5\n6\n7\n8\n9\n');
  w.write('gone.txt', 'gone\n');
  w.write('d/same.txt', 'same\n');
  w.first = w.create('first', '--tags', 'x,y', '--favorite');
  w.write('a.txt', '1\n2\n3\n4\nfive\n6\n7\n8\n9\n');
  w.write('new.txt', 'new\n');
  w.remove('gone.txt');
  w.second = w.create('second', '--tags', 'x');
  return w;
}

test('files list: states, contents, order and pattern', (t) => {
  const w = pair(t);
  const list = (...more) => w.ok('files', 'list', w.second, ...more);
  const states = Object.fromEntries(
    list().files.map((f) => [f.path, f.status]),
  );
  assert.deepEqual(states, {
    'a.txt': 'modified',
    'd/same.txt': 'unchanged',
    'gone.txt': 'deleted',
    'new.txt': 'added',
    'package.json': 'unchanged',
  });
  assert.equal(list().totalFiles, 4);
  assert.equal(list().changedFiles, 3);
  const changed = list('--changed-only', '--content', '--pattern', '.txt');
  assert.deepEqual(
    changed.files.map((f) => [f.path, f.content]),
    [
      ['a.txt', '1\n2\n3\n4\nfive\n6\n7\n8\n9\n'],
      ['gone.txt', undefined],
      ['new.txt', 'new\n'],
    ],
  );
  const sizes = list('--sort-by', 'size', '--sort-order', 'desc').files.map(
    (f) => f.size,
  );
  assert.deepEqual(
    sizes,
    [...sizes].sort((a, b) => b - a),
  );
  assert.match(fails(w, 'files', 'list', w.second, '--sort-by', 'x'), /x/);
});

test('files show: text, bytes and a file that is not there', (t) => {
  const w = workspace(t);
  const bytes = Buffer.from([0, 255, 1, 254]);
  w.write('b.bin', bytes);
  w.write('t.txt', 'text\n');
  const id = w.create();
  assert.equal(w.ok('files', 'show', id, 't.txt').content, 'text\n');
  const { content } = w.ok('files', 'show', id, 'b.bin');
  assert.deepEqual(Buffer.from(content, 'base64'), bytes);
  assert.equal(w.ok('files', 'show', id, 't.txt', '--no-content').content, '');
  assert.match(fails(w, 'files', 'show', id, 'no.txt'), /not found/);
});

test('files compare: hunks, context and spaces', (t) => {
  const w = pair(t);
  const compare = (...more) =>
    w.ok('files', 'compare', w.first, w.second, 'a.txt', ...more);
  const one = compare('--context', '1');
  assert.deepEqual(
    one.differences.map((d) => [d.type, d.content]),
    [
      ['header', '@@ -4,3 +4,3 @@'],
      ['context', '4'],
      ['delete', '5'],
      ['insert', 'five'],
      ['context', '6'],
    ],
  );
  assert.deepEqual(one.summary, {
    linesAdded: 1,
    linesRemoved: 1,
    linesUnchanged: 8,
  });
  assert.equal(compare().differences.length, 9);
  w.write('a.txt', ' 1\n2 \n3\n4\nfive\n6\n7\n8\n9\n');
  const third = w.create('spaces');
  const args = ['files', 'compare', w.second, third, 'a.txt'];
  assert.equal(w.ok(...args).summary.linesAdded, 2);
  assert.equal(w.ok(...args, '--ignore-whitespace').summary.linesAdded, 0);
});

test('files restore keeps what it replaces', (t) => {
  const w = pair(t);
  w.write('a.txt', 'not in any snapshot\n');
  const out = w.ok('files', 'restore', w.first, 'a.txt');
  assert.equal(w.read('a.txt'), '1\n2\n3\n4\n5\n6\n7\n8\n9\n');
  assert.equal(
    fs.readFileSync(out.backupPath, 'utf8'),
    'not in any snapshot\n',
  );
  w.ok('files', 'restore', w.first, 'gone.txt', '--to', 'x/y.txt');
  assert.equal(w.read('x/y.txt'), 'gone\n');
  assert.equal(w.exists('gone.txt'), false);
  fails(w, 'files', 'restore', w.first, 'gone.txt', '--to', '../out.txt');
  fails(
    w,
    'files',
    'restore',
    w.first,
    'gone.txt',
    '--to',
    '.snapshots/store/x',
  );
  if (!windows) {
    fs.symlinkSync(path.dirname(w.dir), w.path('link'));
    fails(w, 'files', 'restore', w.first, 'gone.txt', '--to', 'link/out.txt');
    assert.equal(fs.existsSync(path.join(w.dir, '../out.txt')), false);
  }
});

test('files history follows a file through its life', (t) => {
  const w = pair(t);
  w.write('gone.txt', 'back\n');
  w.create('third');
  const states = (...more) =>
    w
      .ok('files', 'history', 'gone.txt', ...more)
      .history.map((h) => h.file.status);
  assert.deepEqual(states(), ['added', 'deleted', 'added']);
  assert.deepEqual(states('--limit', '1'), ['added']);
  const old = w.ok(
    ...['files', 'history', 'a.txt', '--content', '--sort-order', 'asc'],
  );
  assert.match(JSON.stringify(old.history[0]), /1\\n2\\n3/);
});

test('files export and utility export write whole files', (t) => {
  const w = pair(t);
  w.write('b.bin', Buffer.from([0, 200, 10, 13]));
  const id = w.create('third');
  w.ok('files', 'export', id, 'b.bin', 'out/b.bin');
  assert.deepEqual(w.read('out/b.bin', null), Buffer.from([0, 200, 10, 13]));
  w.ok(...['files', 'export', id, 'a.txt', 'o.json', '--format', 'json']);
  assert.match(JSON.parse(w.read('o.json')).content, /five/);
  fails(w, 'files', 'export', id, 'a.txt', '../o.json');

  const { exportPath } = w.ok('utility', 'export', id).export;
  const all = JSON.parse(fs.readFileSync(exportPath, 'utf8'));
  assert.equal(all.id, id);
  assert.ok('b.bin' in all.files);
  w.ok('utility', 'export', id, '--format', 'zip', '--output', 'all.zip');
  if (!windows) {
    const python =
      'import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; sys.stdout.buffer.write(z.read("b.bin")); print(sorted(z.namelist()))';
    const out = execFileSync('python3', ['-c', python, w.path('all.zip')]);
    assert.deepEqual(out.subarray(0, 4), Buffer.from([0, 200, 10, 13]));
    assert.match(out.subarray(4).toString(), /a\.txt.*d\/same\.txt/);
  }
});

test('utility validate finds damaged content', (t) => {
  const w = pair(t);
  const check = (id) => w.run(['utility', 'validate', id]).out.validation;
  assert.equal(check(w.first).isValid, true);
  assert.deepEqual(
    [check('nope').isValid, check('nope').exists],
    [false, false],
  );
  const packs = w.path('.snapshots/store/packs');
  for (const name of fs.readdirSync(packs)) {
    const pack = path.join(packs, name);
    const data = fs.readFileSync(pack);
    data[12] ^= 255;
    fs.chmodSync(pack, 0o644);
    fs.writeFileSync(pack, data);
  }
  const found = check(w.first);
  assert.equal(found.isValid, false);
  assert.equal(found.hasIntegrityIssues, true);
  assert.equal(w.run(['diagnostics', 'health']).out.healthy, false);
});

test('filter: tags, dates, files, pages and details', (t) => {
  const w = pair(t);
  const ids = (...args) => w.ok('filter', ...args).snapshots.map((s) => s.id);
  const both = [w.first, w.second];
  assert.deepEqual(ids('favorites'), [w.first]);
  assert.deepEqual(ids('tags', 'x'), both);
  assert.deepEqual(ids('tags', 'x,y'), [w.first]);
  assert.deepEqual(ids('tags', 'x', '--limit', '1', '--offset', '1'), [
    w.second,
  ]);
  assert.deepEqual(ids('date', '1h'), both);
  assert.deepEqual(ids('date', 'today'), both);
  assert.deepEqual(ids('date', '2001-01-01..2002-01-01'), []);
  assert.match(fails(w, 'filter', 'date', 'someday'), /someday/);
  assert.deepEqual(ids('file', 'new.txt'), [w.second]);
  assert.deepEqual(ids('file', 'd'), both);

  w.ok('filter', 'edit-tags', w.first, 'p, q');
  w.ok('filter', 'edit-notes', w.first, 'note');
  w.ok('filter', 'edit-task', w.first, 'T-1');
  assert.equal(w.ok('filter', 'favorite', w.first).isFavorite, false);
  const { snapshot } = w.ok('snapshot', 'show', w.first);
  assert.deepEqual(
    [snapshot.tags, snapshot.notes, snapshot.taskReference],
    [['p', 'q'], 'note', 'T-1'],
  );
});

test('rules are kept in the settings, and nothing else changes there', (t) => {
  const w = workspace(t);
  w.config({ maxSnapshots: 9, somethingElse: { kept: true } });
  w.ok('rules', 'add', 'src/**', '5', '--tags', 'a,b', '--disabled');
  assert.match(fails(w, 'rules', 'add', 'src/**', '5'), /already exists/);
  assert.match(fails(w, 'rules', 'add', 'x', '0'), /interval/);
  assert.equal(w.ok('rules', 'toggle', 'src/**').enabled, true);
  w.ok('rules', 'update', 'src/**', '--interval', '7', '--pattern', 'lib/**');
  const settings = JSON.parse(w.read('.vscode/codelapse.json'));
  assert.deepEqual(settings.autoSnapshot.rules, [
    {
      pattern: 'lib/**',
      intervalMinutes: 7,
      enabled: true,
      tags: ['a', 'b'],
    },
  ]);
  assert.deepEqual(settings.somethingElse, { kept: true });
  assert.equal(settings.maxSnapshots, 9);
  assert.match(fails(w, 'rules', 'remove', 'src/**'), /src/);
  w.ok('rules', 'remove', 'lib/**');
  assert.equal(w.ok('rules', 'list').totalRules, 0);
});

test('rules test: patterns with choices', (t) => {
  const w = workspace(t);
  for (const name of ['src/a.ts', 'src/b.js', 'src/x/c.ts', 'd.ts']) {
    w.write(name, 'x');
  }
  const matches = (...args) => w.ok('rules', 'test', ...args).matches;
  assert.deepEqual(matches('src/**/*.{ts,js}'), [
    'src/a.ts',
    'src/b.js',
    'src/x/c.ts',
  ]);
  assert.deepEqual(matches('*.ts'), ['d.ts']);
  assert.deepEqual(matches('*.md', '--path', 'n.md'), ['n.md']);
  assert.deepEqual(matches('*.md', '--path', 'n.txt'), []);
});

test('diagnostics and workspace work without VS Code', (t) => {
  const w = pair(t);
  const run = w.ok('diagnostics', 'run');
  assert.equal(run.healthy, true);
  assert.equal(run.store.snapshotCount, 2);
  assert.equal(w.ok('diagnostics', 'health').score, 100);
  assert.equal(w.ok('diagnostics', 'system').systemInfo.totalSnapshots, 2);
  assert.deepEqual(w.ok('diagnostics', 'logs').logs, []);
  assert.match(fails(w, 'workspace', 'state'), /VS Code/);
  w.config({ semanticSearch: { apiKey: 'secret-key' } });
  assert.doesNotMatch(JSON.stringify(w.ok('workspace', 'info')), /secret-key/);
  // Settings that cannot be used are what these should tell about.
  w.write('.vscode/codelapse.json', '{"maxSnapshots": "many"}');
  const { out } = w.run(['diagnostics', 'run']);
  assert.equal(out.healthy, false);
  assert.match(out.config.errors[0], /maxSnapshots/);
});

test('help works for everything', (t) => {
  const w = workspace(t);
  const top = w.run(['--help']).out;
  const groups = [...top.matchAll(/^ {2}([a-z][a-z-]*)(?:, \w+)? {2,}/gm)]
    .map((m) => m[1])
    .filter((g) => !['status', 'serve', 'watch'].includes(g));
  assert.ok(groups.length >= 13, groups.join());
  assert.equal(w.run(['help']).out, top);
  for (const group of groups) {
    const { code, out } = w.run([group, '--help']);
    assert.equal(code, 0);
    const commands = [...out.matchAll(/^ {2}([a-z-]+ [a-z-]+)/gm)];
    assert.ok(commands.length > 0, group);
    for (const [, command] of commands) {
      assert.match(w.run([...command.split(' '), '--help']).out, /^Usage/);
    }
  }
});

test('git hooks take snapshots and leave other hooks alone', (t) => {
  const w = workspace(t);
  const git = (...args) =>
    execFileSync('git', args, {
      cwd: w.dir,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        GIT_AUTHOR_NAME: 'A',
        GIT_AUTHOR_EMAIL: 'a@example.com',
        GIT_COMMITTER_NAME: 'A',
        GIT_COMMITTER_EMAIL: 'a@example.com',
        GIT_CONFIG_NOSYSTEM: '1',
      },
    });
  git('init', '-q', '-b', 'main');
  w.write('.gitignore', '.snapshots\n');
  git('add', '-A');
  git('commit', '-qm', 'first');
  const own = '#!/bin/sh\necho ran >> own.log\n';
  w.write('.git/hooks/pre-merge-commit', own);
  fs.chmodSync(w.path('.git/hooks/pre-merge-commit'), 0o755);
  const actions = (...more) =>
    w.ok('git', 'install-hooks', ...more).results.map((x) => x.action);
  assert.deepEqual(actions('--upgrade'), Array(3).fill('unchanged'));
  assert.equal(w.read('.git/hooks/pre-merge-commit'), own);
  assert.deepEqual(actions(), ['installed', 'chained', 'installed']);
  assert.deepEqual(actions('--upgrade'), Array(3).fill('upgraded'));
  git('checkout', '-qb', 'side');
  w.write('side.txt', 's');
  git('add', 'side.txt');
  git('commit', '-qm', 'side');
  git('checkout', '-q', 'main');
  w.write('main.txt', 'm');
  git('add', 'main.txt');
  git('commit', '-qm', 'main');
  git('merge', '-q', '--no-edit', 'side');
  assert.equal(w.list().length, 1);
  assert.equal(w.read('own.log'), 'ran\n');
  w.ok('git', 'uninstall-hooks');
  assert.equal(w.read('.git/hooks/pre-merge-commit'), own);
  assert.equal(w.exists('.git/hooks/pre-push'), false);
});

test('file names count from the folder that a command runs in', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'top\n');
  w.write('s/a.txt', 'inner\n');
  const id = w.create('first');
  const s = w.within('s');
  const change = () => {
    w.write('a.txt', 'top, changed\n');
    w.write('s/a.txt', 'inner, changed\n');
  };
  const both = () => [w.read('a.txt'), w.read('s/a.txt')];
  for (const restore of [
    ['files', 'restore', id, 'a.txt'],
    ['files', 'restore', id, 'a.txt', '--no-backup'],
    ['snapshot', 'restore', id, '--files', 'a.txt'],
    ['snapshot', 'restore', id, '--files', './a.txt'],
    ['snapshot', 'restore', id, '--files', '../s/a.txt'],
    ['snapshot', 'restore', id, '--files', w.path('s/a.txt')],
  ]) {
    change();
    s.ok(...restore);
    assert.deepEqual(both(), ['top, changed\n', 'inner\n'], restore.join(' '));
  }
  change();
  s.ok('files', 'restore', id, '../a.txt', '--no-backup');
  assert.deepEqual(both(), ['top\n', 'inner, changed\n']);

  assert.equal(s.ok('files', 'show', id, 'a.txt').content, 'inner\n');
  assert.equal(s.ok('files', 'show', id, '../a.txt').content, 'top\n');
  assert.equal(s.ok('why', 'a.txt:1').file, 's/a.txt');
  const made = s.create('one file', '--files', 'a.txt');
  assert.equal(w.ok('files', 'show', made, 's/a.txt').content, 'inner, changed\n');
  const before = w.files();
  for (const wrong of ['../../a.txt', '../..', path.join(w.dir, '..', 'a.txt')]) {
    const { code, out } = s.run(['files', 'restore', id, wrong]);
    assert.equal(code, 1, wrong);
    assert.match(out.error, /is not inside the workspace/);
  }
  assert.deepEqual(w.files(), before);
});

test('a folder far down uses the snapshots of its project', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'a\n');
  const id = w.create('first');
  const deep = Array.from({ length: 14 }, (_, i) => `f${i}`).join('/');
  const inner = w.within(deep);
  assert.deepEqual(inner.list(), [id]);
  w.write(`${deep}/b.txt`, 'b\n');
  inner.create('second');
  assert.equal(w.list().length, 2);
  assert.equal(w.exists(`${deep}/.snapshots`), false);
});
