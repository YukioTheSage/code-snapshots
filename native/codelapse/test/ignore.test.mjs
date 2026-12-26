// Every file saved must be one git would keep, and the other way around.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

/** What git leaves out, by its own rules. */
function gitKeeps(w) {
  const git = (...args) =>
    spawnSync('git', args, {
      cwd: w.dir,
      encoding: 'utf8',
      maxBuffer: 1 << 28,
    });
  if (!w.exists('.git')) {
    assert.equal(git('init', '-q').status, 0);
  }
  const { stdout, status, stderr } = git(
    'ls-files',
    '-z',
    '--others',
    '--exclude-standard',
  );
  assert.equal(status, 0, stderr);
  return stdout.split('\0').filter((f) => f && !f.startsWith('.snapshots/'));
}

function saved(w) {
  const { files } = w.ok('files', 'list', w.create());
  // What an earlier rule let in is listed as deleted.
  return files.filter((f) => f.status !== 'deleted').map((f) => f.path);
}

function compare(w, about) {
  assert.deepEqual(saved(w).sort(), gitKeeps(w).sort(), about);
}

const PATHS = [
  'a.txt',
  'b.log',
  'keep.log',
  'build/out.js',
  'build/keep/x.js',
  'src/build/out.js',
  'src/a.txt',
  'src/deep/er/a.txt',
  'src/deep/b.log',
  'src/build.txt',
  'docs/a.md',
  'docs/api/a.md',
  'docs/api/v1/a.md',
  'tmp1/x',
  'tmpA/x',
  '#hash',
  '!bang',
  'with space.txt',
  'end ',
  'foo/bar/baz',
  'foo/x/bar/baz',
  'x/foo/bar/baz',
  '[abc]',
  'c',
  'caf\u00e9.txt',
  '.hidden/a',
  '.env',
  '.env.local',
  'Name.TXT',
].filter((p) => !windows || !p.endsWith(' '));

const RULES = [
  '*.log\n!keep.log',
  'build/',
  '/build',
  'build/*\n!build/keep',
  'build\n!build/keep/x.js',
  'src/**',
  '**/build',
  'src/**/a.txt',
  '/src/*/\n',
  'docs/*.md',
  'docs/**/*.md',
  'docs/**\n!docs/api/\n!docs/api/a.md',
  'tmp[0-9]',
  'tmp[!0-9]',
  'tmp[^0-9]/',
  'tmp[[:alpha:]]',
  '\\#hash\n# a comment',
  '\\!bang',
  'with space.txt   ',
  'end\\ ',
  'foo/bar',
  '**/foo/bar',
  'foo/**/bar',
  '/foo/**',
  '\\[abc\\]',
  '[abc]',
  '[a-c].txt',
  '?.txt',
  '*',
  '*\n!*.txt',
  '*\n!*/\n!*.txt',
  '/*\n!/src',
  '/*\n!/src/\n/src/*\n!/src/deep',
  '.*\n!.gitignore',
  '.env*\n!.env.local',
  'caf\u00e9.txt',
  'caf*',
  'a.txt\r\nb.log\r\n',
  '\ufeffa.txt',
  '\n\n   \n',
  '*.TXT',
  'src/',
  'src/deep/er',
  'deep/er',
  'er/',
  '**',
  '**/',
  '/**/a.txt',
  'a**',
  '**a.txt',
  'src/a**',
  '!',
  '/',
  '[',
  '[a',
  'tmp[]-]',
  'tmp\\1',
  '\\',
  'foo\\',
  '*/a.txt',
  '*a*',
  '*.t?t',
  'b*g',
];

test('single rule files match git', (t) => {
  const w = workspace(t);
  for (const path of PATHS) {
    w.write(path, path);
  }
  for (const rules of RULES) {
    w.write('.gitignore', rules);
    compare(w, `rules: ${JSON.stringify(rules)}`);
  }
});

test('rule files in subfolders match git', (t) => {
  const w = workspace(t);
  for (const path of PATHS) {
    w.write(path, path);
  }
  const nested = [
    ['*.log', 'src/.gitignore', '!b.log'],
    ['*.txt', 'src/.gitignore', '!a.txt\n/build.txt'],
    ['src/deep/', 'src/deep/.gitignore', '!b.log'],
    ['', 'src/.gitignore', '/a.txt'],
    ['', 'src/.gitignore', 'deep/*\n!deep/er'],
    ['/*\n!/docs', 'docs/.gitignore', '*\n!api\n!api/**'],
    ['a.md', 'docs/api/.gitignore', '!a.md\nv1'],
    ['', 'docs/.gitignore', '*'],
  ];
  for (const [top, file, rules] of nested) {
    w.write('.gitignore', top);
    w.write(file, rules);
    compare(w, JSON.stringify([top, file, rules]));
    w.remove(file);
  }
});

// Before 2.52, git read "a**/b" as "a" followed by "**/b", so that it also
// matched "ab". The engine does what git does now.
const [, major, minor] = spawnSync('git', ['--version'], { encoding: 'utf8' })
  .stdout.match(/(\d+)\.(\d+)/)
  .map(Number);
const oldGit = major < 2 || (major === 2 && minor < 52);
const readDifferently = (rule) => /^[^*?[]*[^*?[/!]\*\*/.test(rule);

test('a name followed by two stars', (t) => {
  const w = workspace(t);
  for (const path of ['ab', 'a/b', 'ax/b', 'a/x/b']) {
    w.write(path.replace(/^/, 'top/'), 'x');
  }
  w.write('.gitignore', 'top/a**/b');
  assert.deepEqual(saved(w), [
    '.gitignore',
    'package.json',
    'top/a/x/b',
    'top/ab',
  ]);
});

/** The same "random" choices in every run. */
function chooser() {
  let state = 7;
  return (list) => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return list[(state >> 8) % list.length];
  };
}

const PARTS = ['a', 'b', 'ab', 'a.b', 'ba', 'c'];

/** Makes files in random folders under base. */
function scatter(w, pick, base = '') {
  const made = new Set();
  for (let i = 0; i < 250; i++) {
    const depth = pick([1, 2, 3, 4]);
    const path = Array.from({ length: depth }, () => pick(PARTS)).join('/');
    const clash = [...made].some(
      (m) => m.startsWith(`${path}/`) || path.startsWith(`${m}/`),
    );
    if (!clash) {
      made.add(path);
      w.write(base + path, 'x');
    }
  }
  assert.ok(made.size > 40);
}

function randomRules(pick) {
  const pieces = ['a', 'b', '*', '?', '**', '/', '.', '[ab]', '[!a]', 'c', '/'];
  return Array.from({ length: pick([1, 1, 2, 3, 4]) }, () => {
    const length = pick([1, 2, 3, 4, 5, 6]);
    const text = Array.from({ length }, () => pick(pieces)).join('');
    return pick(['', '', '', '!', '/']) + text + pick(['', '', '/']);
  });
}

test('random rules match git', (t) => {
  const pick = chooser();
  const w = workspace(t);
  scatter(w, pick);
  for (let round = 0; round < 250; round++) {
    const lines = randomRules(pick);
    if (oldGit && lines.some(readDifferently)) {
      continue;
    }
    w.write('.gitignore', lines.join('\n'));
    compare(w, `round ${round}: ${JSON.stringify(lines)}`);
  }
});

test('random rules above the workspace match git', (t) => {
  const pick = chooser();
  const top = workspace(t);
  const git = (...args) =>
    spawnSync('git', args, { cwd: top.dir, encoding: 'utf8' });
  assert.equal(git('init', '-q').status, 0);
  scatter(top, pick, 'a/b/');
  top.write('a/b/package.json', '{}');
  const w = Object.create(top, { dir: { value: top.path('a/b') } });
  let compared = 0;
  for (let round = 0; round < 250; round++) {
    const places = [
      '.git/info/exclude',
      '.gitignore',
      'a/.gitignore',
      'a/b/.gitignore',
    ];
    const rules = places.map((place) => [
      place,
      pick([true, false]) ? randomRules(pick) : [],
    ]);
    for (const [place, lines] of rules) {
      top.write(place, lines.join('\n'));
    }
    const isDifferent =
      oldGit && rules.some(([, lines]) => lines.some(readDifferently));
    // Git then has nothing to say about what is in the workspace.
    const isIgnored = git('check-ignore', '-q', 'a/b/').status === 0;
    if (!isDifferent && !isIgnored) {
      const kept = git('ls-files', '-z', '-o', '--exclude-standard', 'a/b');
      const expected = kept.stdout
        .split('\0')
        .filter((f) => f && !f.includes('.snapshots/'))
        .map((f) => f.slice('a/b/'.length));
      assert.deepEqual(saved(w).sort(), expected.sort(), JSON.stringify(rules));
      compared += 1;
    }
  }
  assert.ok(compared > 60, `${compared}`);
});

test('.snapshotignore replaces .gitignore', (t) => {
  const w = workspace(t);
  w.write('a.txt', 'a');
  w.write('b.txt', 'b');
  w.write('.gitignore', 'a.txt');
  w.write('.snapshotignore', 'b.txt');
  assert.deepEqual(saved(w), ['.gitignore', 'a.txt', 'package.json']);
});

test('changing the rules takes effect at once', (t) => {
  const w = workspace(t);
  w.write('src/a.txt', 'a');
  w.write('src/b.txt', 'b');
  assert.equal(saved(w).length, 3);
  w.write('src/.gitignore', 'a.txt');
  assert.deepEqual(saved(w), ['package.json', 'src/.gitignore', 'src/b.txt']);
  fs.rmSync(w.path('src/.gitignore'));
  assert.equal(saved(w).length, 3);
});
