// What codelapse-core got wrong, numbered as in the core review.
// This program must pass each test, and today's core must still fail it: a
// test that both pass would not be testing the problem. Those marked onlyNew
// look into the new store or at a setting today's core does not have.
//
// Not here: 28 (default settings) is in settings.test.mjs, 31, 32 and 33 (git
// commands) are in git.test.mjs, and 26 is about the extension's own index.
// 22 (paths from Windows) needs Windows, and a restore that is cut short or
// fails in the middle (5 and 7) is in crash.test.mjs too.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import {
  program,
  root,
  today,
  whileBlocked,
  windows,
  workspace,
} from './engine.mjs';

const BINARY = Buffer.from([1, 0, 2, 3, 0xff, 0xfe, 0]);

function correct(number, name, body, { skip = false, onlyNew = false } = {}) {
  test(`new: ${number}. ${name}`, { skip }, (t) =>
    body(workspace(t, program), t),
  );
  if (today && !onlyNew) {
    test(`today still fails: ${number}. ${name}`, { skip }, (t) =>
      assert.rejects(
        async () => body(workspace(t, today), t),
        (err) => {
          t.diagnostic(err.message.slice(0, 200).replaceAll('\n', ' '));
          return true;
        },
      ),
    );
  }
}

const noRoot = { skip: root && 'root can read and write everything' };
const noWindows = { skip: windows && 'not on Windows' };

correct(1, 'restoring the oldest snapshot at the limit', (w) => {
  w.config({ maxSnapshots: 3 });
  for (let i = 0; i < 300; i++) {
    w.write(`f${i}.txt`, `first ${i}`);
  }
  const first = w.create();
  const before = w.files();
  for (const round of [2, 3]) {
    for (let i = 50; i < 300; i++) {
      w.write(`f${i}.txt`, `round ${round} ${i}`);
    }
    w.create();
  }
  w.write('f0.txt', 'not saved anywhere');
  w.restore(first, '--backup');
  assert.deepEqual(w.files(), before);
  assert.ok(w.list().includes(first));
});

correct(2, 'binary files come back exactly', (w) => {
  w.write('logo.png', BINARY);
  const id = w.create();
  w.write('logo.png', Buffer.from([9, 0, 9]));
  w.restore(id);
  assert.deepEqual(w.read('logo.png', null), BINARY);
});

correct(2, 'a binary file that a restore deletes is in the backup', (w) => {
  w.write('a.txt', 'a');
  const id = w.create();
  w.write('logo.png', BINARY);
  w.restore(id, '--backup');
  const backup = w.list().at(-1);
  assert.notEqual(backup, id);
  w.restore(backup);
  assert.deepEqual(w.read('logo.png', null), BINARY);
  w.restore(id);
  assert.equal(w.exists('logo.png'), false);
});

correct(
  3,
  'a folder that cannot be read is not recorded as deleted',
  (w, t) => {
    w.write('a.txt', 'a');
    w.write('src/b.txt', 'b');
    w.create();
    w.write('a.txt', 'a2');
    const created = whileBlocked(w.path('src'), 'read', () => {
      try {
        fs.readdirSync(w.path('src'));
        // Administrators keep the right to list a folder after a deny.
        t.skip('this user can still read a folder that was denied');
        return null;
      } catch {
        return w.ok('snapshot', 'create', 'locked');
      }
    });
    if (!created) return;
    const { snapshot, skipped } = created;
    w.restore(snapshot.id);
    assert.equal(w.read('src/b.txt'), 'b');
    w.remove('src');
    w.restore(snapshot.id);
    assert.equal(w.read('src/b.txt'), 'b');
    assert.deepEqual(
      skipped.map((s) => [s.path, s.keptLastVersion]),
      [['src', true]],
    );
  },
  noRoot,
);

correct(4, 'several programs saving at once', async (w) => {
  w.write('a.txt', 'a');
  w.create();
  const runs = [1, 2, 3, 4, 5, 6].map((i) =>
    w.start(['snapshot', 'create', `p${i}`, '--json']),
  );
  const results = await Promise.all(runs);
  assert.deepEqual(new Set(results.map((r) => r.code)), new Set([0]));
  const listed = w.list();
  assert.equal(listed.length, 7);
  for (const { out } of results) {
    assert.ok(listed.includes(out.snapshot.id));
  }
});

correct(5, 'a cut-off file in the store does not empty the history', (w) => {
  w.write('a.txt', 'a');
  const ids = [w.create(), w.create(), w.create()];
  if (w.engine === today) {
    fs.truncateSync(w.path('.snapshots/index.json'), 40);
    assert.deepEqual(w.list(), ids);
    return;
  }
  const record = w.path(`.snapshots/store/snapshots/${ids[1]}.json`);
  fs.truncateSync(record, 40);
  fs.truncateSync(w.path('.snapshots/store/current'), 5);
  assert.deepEqual(w.list(), [ids[0], ids[2]]);
  const ids2 = w.create();
  assert.deepEqual(w.list(), [ids[0], ids[2], ids2]);
  assert.ok(fs.existsSync(record), 'the damaged record is left for repair');
  assert.equal(w.run(['store', 'cleanup']).code, 1);
  w.restore(ids[0]);
});

correct(
  6,
  'a snapshot that cannot be read for a moment is not set aside',
  (w) => {
    w.write('a.txt', 'a');
    const ids = [w.create(), w.create()];
    const record = w.path(`.snapshots/store/snapshots/${ids[0]}.json`);
    whileBlocked(record, 'read', () => assert.deepEqual(w.list(), [ids[1]]));
    assert.deepEqual(w.list(), ids);
  },
  { ...noRoot, onlyNew: true },
);

correct(
  7,
  'a restore that cannot finish changes nothing',
  (w) => {
    for (let i = 0; i < 100; i++) {
      w.write(`f${i}.txt`, 'old');
    }
    w.write('locked/gone.txt', 'old');
    w.write('locked/stays.txt', 'old');
    const id = w.create();
    for (let i = 0; i < 100; i++) {
      w.write(`f${i}.txt`, 'new');
    }
    w.remove('locked/gone.txt');
    w.create();
    const before = w.files();
    const { code, out } = whileBlocked(w.path('locked'), 'add', () =>
      w.run(['snapshot', 'restore', id, '--json']),
    );
    assert.equal(code, 1);
    assert.deepEqual(w.files(), before);
    assert.match(out.error, /undone.*locked\/gone\.txt/);
    w.restore(id);
    assert.equal(w.read('locked/gone.txt'), 'old');
  },
  noRoot,
);

correct(8, 'old line endings are kept', (w) => {
  const texts = ['a\rb\rc', 'a\r\nb\rc\n', '\r', 'x\r\n\r\ny', 'end\r'];
  texts.forEach((text, i) => w.write(`${i}.txt`, 'start\r\nline\r'));
  w.create();
  texts.forEach((text, i) => w.write(`${i}.txt`, text));
  const id = w.create();
  texts.forEach((text, i) => w.write(`${i}.txt`, 'other'));
  w.restore(id);
  assert.deepEqual(
    texts.map((_, i) => w.read(`${i}.txt`)),
    texts,
  );
});

correct(9, 'text that is not UTF-8 is kept', (w) => {
  const latin = Buffer.from('caf\xe9 \xfcber\n', 'latin1');
  w.write('a.txt', latin);
  const id = w.create();
  w.write('a.txt', 'other');
  w.restore(id);
  assert.deepEqual(w.read('a.txt', null), latin);
});

correct(10, 'missing content stops the restore before it starts', (w) => {
  w.write('a.txt', 'a');
  w.write('b.txt', 'b');
  const first = w.create();
  const second = w.create();
  if (w.engine === today) {
    fs.rmSync(w.path(`.snapshots/${first}`), { recursive: true });
  } else {
    for (const pack of fs.readdirSync(w.path('.snapshots/store/packs'))) {
      fs.rmSync(w.path(`.snapshots/store/packs/${pack}`));
    }
  }
  w.write('a.txt', 'changed');
  const { code } = w.run(['snapshot', 'restore', second, '--json']);
  assert.equal(code, 1);
  assert.equal(w.read('a.txt'), 'changed');
});

correct(11, 'files over 10 MB are saved', (w) => {
  const big = Buffer.alloc(10 * 1024 * 1024 + 1, 'abc\n');
  w.write('big.csv', big);
  const id = w.create();
  w.remove('big.csv');
  w.restore(id);
  assert.ok(w.read('big.csv', null).equals(big));
});

correct(
  11,
  'a file over the size limit is named and never deleted',
  (w) => {
    w.config({ maxFileBytes: 1000 });
    w.write('a.txt', 'a');
    const empty = w.create();
    w.write('big.csv', 'x'.repeat(2000));
    const { snapshot, skipped } = w.ok('snapshot', 'create', 'big');
    assert.deepEqual(
      skipped.map((s) => s.path),
      ['big.csv'],
    );
    w.restore(snapshot.id);
    assert.ok(w.exists('big.csv'));
    w.run(['snapshot', 'restore', empty, '--json']);
    assert.ok(w.exists('big.csv'), 'its content is saved nowhere');
  },
  { onlyNew: true },
);

correct(
  12,
  'restore never writes through a link',
  (w) => {
    w.write('proj/package.json', '{}');
    w.write('proj/a.txt', 'secret');
    w.write('proj/dir/b.txt', 'secret');
    fs.mkdirSync(w.path('outside'));
    const outer = w.dir;
    w.dir = path.join(outer, 'proj');
    const id = w.create();
    w.remove('a.txt');
    w.remove('dir');
    fs.symlinkSync('../outside/a.txt', w.path('a.txt'));
    fs.symlinkSync('../outside', w.path('dir'));
    w.run(['snapshot', 'restore', id, '--json']);
    assert.deepEqual(fs.readdirSync(path.join(outer, 'outside')), []);
    assert.equal(fs.lstatSync(w.path('a.txt')).isSymbolicLink(), false);
    assert.equal(w.read('a.txt'), 'secret');
    assert.equal(w.read('dir/b.txt'), 'secret');
  },
  noWindows,
);

// Today's core only fails this after some of the snapshots have been removed.
correct(
  13,
  'files unchanged for many snapshots stay readable',
  (w) => {
    w.config({ maxSnapshots: 100 });
    w.write('old.txt', 'old');
    let id;
    for (let i = 0; i < 72; i++) {
      w.write('new.txt', `${i}`);
      id = w.create();
    }
    for (const other of w.list().slice(0, -1)) {
      w.ok('snapshot', 'delete', other);
    }
    w.remove('old.txt');
    w.restore(id);
    assert.equal(w.read('old.txt'), 'old');
  },
  { onlyNew: true },
);

correct(14, 'more than 10 MB of text in one project', (w) => {
  for (let i = 0; i < 4; i++) {
    w.write(`${i}.txt`, `${i}`.repeat(4_000_000));
  }
  const id = w.create();
  w.remove('3.txt');
  w.restore(id);
  assert.equal(w.read('3.txt'), '3'.repeat(4_000_000));
});

correct(15, 'cleanup keeps favorites', (w) => {
  w.config({ maxSnapshots: 2 });
  w.write('a.txt', 'a');
  const favorite = w.create('good', '--favorite');
  w.create();
  w.create();
  const last = w.create();
  assert.deepEqual(w.list(), [favorite, last]);
});

correct(16, 'files added later go, after a backup if needed', (w) => {
  w.write('a.txt', 'a');
  const id = w.create();
  w.write('new/n.txt', 'only copy');
  const { backupSnapshot } = w.restore(id);
  assert.equal(w.exists('new'), false);
  w.restore(backupSnapshot);
  assert.equal(w.read('new/n.txt'), 'only copy');
});

correct(
  16,
  'a backup also has what is only saved under another name',
  (w) => {
    w.write('a.txt', 'a');
    w.write('empty.txt', '');
    const id = w.create();
    for (const [name, text] of [['b.txt', 'a'], ['new.txt', '']]) {
      w.write(name, text);
      const { backupSnapshot } = w.restore(id);
      assert.equal(w.exists(name), false);
      w.restore(backupSnapshot);
      assert.equal(w.read(name), text);
      assert.equal(w.restore(id).backupSnapshot, undefined, 'it is saved now');
    }
  },
  { onlyNew: true },
);

correct(
  16,
  'a link or a file takes the place of a folder, and the other way round',
  (w) => {
    const make = {
      link: () => fs.symlinkSync('a.txt', w.path('b')),
      'link to a folder': () => fs.symlinkSync('src', w.path('b')),
      'link to itself': () => fs.symlinkSync('b', w.path('b')),
      file: () => w.write('b', 'file'),
      folder: () => w.write('b/c.txt', 'c'),
      'deep folder': () => w.write('b/d/e.txt', 'e'),
    };
    w.write('a.txt', 'a');
    w.write('src/s.txt', 's');
    const saved = [];
    for (const kind of Object.keys(make)) {
      fs.rmSync(w.path('b'), { recursive: true, force: true });
      make[kind]();
      saved.push([kind, w.create(), w.files()]);
    }
    for (const [from, first] of saved) {
      for (const [to, id, files] of saved) {
        w.restore(first);
        w.restore(id);
        assert.deepEqual(w.files(), files, `${from} to ${to}`);
      }
    }
  },
  { onlyNew: true, skip: process.platform === 'win32' },
);

correct(
  7,
  'a restore over a file that cannot be read changes nothing',
  (w) => {
    w.write('a.txt', 'old');
    w.write('src/locked.txt', 'old');
    const id = w.create();
    w.write('a.txt', 'not saved');
    const { code, out } = whileBlocked(w.path('src/locked.txt'), 'read', () =>
      w.run(['snapshot', 'restore', id, '--json']),
    );
    // The saved version of it is no reason to think it is still the same.
    assert.equal(code, 1);
    assert.match(out.error, /Nothing was changed\. src\/locked\.txt/);
    assert.equal(w.read('a.txt'), 'not saved');
    assert.deepEqual(w.list(), [id]);
    assert.deepEqual(fs.readdirSync(w.path('.snapshots/store/tmp')), []);
  },
  { ...noRoot, onlyNew: true },
);

correct(
  7,
  'the backup has edited, added and ignored files as they were',
  (w) => {
    w.write('edited.txt', 'old');
    w.write('removed.txt', 'old');
    w.write('secret.env', 'old');
    const id = w.create();
    w.write('.gitignore', '*.env\n');
    w.write('secret.env', 'ignored, but about to be replaced');
    w.write('edited.txt', 'new');
    w.write('added/b.txt', 'new');
    w.remove('removed.txt');
    const before = w.files();
    const { backupSnapshot } = w.restore(id);
    assert.equal(w.read('secret.env'), 'old');
    assert.equal(w.exists('added'), false);
    w.restore(backupSnapshot);
    assert.deepEqual(w.files(), before);
  },
  { onlyNew: true },
);

correct(
  7,
  'going between snapshots stores nothing new',
  (w) => {
    const packs = w.path('.snapshots/store/packs');
    w.write('src/a.txt', 'one');
    const one = w.create();
    w.write('src/a.txt', 'two');
    const two = w.create();
    const stored = fs.readdirSync(packs);
    for (const id of [one, two, one]) {
      assert.equal(w.restore(id).backupSnapshot, undefined);
    }
    assert.deepEqual(fs.readdirSync(packs), stored);
    assert.deepEqual(fs.readdirSync(w.path('.snapshots/store/tmp')), []);
  },
  { onlyNew: true },
);

correct(
  16,
  'files the snapshot ignored are left alone',
  (w) => {
    w.write('.gitignore', '.env\n');
    w.write('.env', 'KEY=1');
    const id = w.create();
    w.write('.gitignore', '');
    w.create();
    w.restore(id);
    assert.equal(w.read('.env'), 'KEY=1');
  },
  { onlyNew: true },
);

correct(
  16,
  'how a running VS Code is reached is not saved',
  (w) => {
    w.write('a.txt', 'a');
    w.write('.vscode/settings.json', '{}');
    w.write('.vscode/codelapse-connection.json', 'old');
    const id = w.create();
    w.write('a.txt', 'b');
    w.write('.vscode/codelapse-connection.json', 'new');
    w.restore(id);
    assert.equal(w.read('a.txt'), 'a');
    assert.equal(w.read('.vscode/codelapse-connection.json'), 'new');
  },
  { onlyNew: true },
);

correct(17, 'every snapshot after a deletion knows about it', (w) => {
  w.write('a.txt', 'a');
  w.write('b.txt', 'b');
  w.create();
  w.remove('b.txt');
  for (const id of [w.create(), w.create(), w.create()]) {
    w.write('b.txt', 'back');
    w.restore(id);
    assert.equal(w.exists('b.txt'), false);
  }
});

correct(18, 'compare shows deleted files', (w) => {
  w.write('a.txt', 'a');
  w.write('b.txt', 'b');
  const a = w.create();
  w.remove('b.txt');
  const b = w.create();
  const { comparison, summary } = w.ok('snapshot', 'compare', a, b);
  assert.deepEqual(comparison.deletedFiles, ['b.txt']);
  assert.equal(summary.removedFiles, 1);
  assert.equal(w.run(['files', 'show', b, 'b.txt', '--json']).code, 1);
});

correct(19, 'compare shows changed binary files', (w) => {
  w.write('l.png', BINARY);
  const a = w.create();
  w.write('l.png', Buffer.from([7, 0, 7, 7]));
  const b = w.create();
  assert.deepEqual(w.ok('snapshot', 'compare', a, b).comparison.modifiedFiles, [
    'l.png',
  ]);
});

correct(20, 'a full snapshot after a partial one', (w) => {
  w.write('a.txt', 'a');
  w.write('c.txt', 'c');
  w.create();
  w.create('part', '--selective', '--files', 'a.txt');
  w.remove('c.txt');
  const id = w.create();
  w.write('c.txt', 'back');
  w.restore(id);
  assert.equal(w.exists('c.txt'), false);
});

correct(21, 'ignore rules in subfolders', (w) => {
  w.write('.gitignore', 'dist/\n');
  w.write('packages/x/dist/out.js', '1');
  w.write('packages/x/.gitignore', 'local.txt\n');
  w.write('packages/x/local.txt', '1');
  w.write('packages/x/kept.txt', '1');
  const { files } = w.ok('files', 'list', w.create(), '--json');
  const saved = files.map((f) => f.path.replaceAll('\\', '/'));
  assert.ok(saved.includes('packages/x/kept.txt'));
  assert.ok(!saved.includes('packages/x/dist/out.js'));
  assert.ok(!saved.includes('packages/x/local.txt'));
});

correct(
  23,
  'scripts can still be run after a restore',
  (w) => {
    w.write('run.sh', '#!/bin/sh\n');
    fs.chmodSync(w.path('run.sh'), 0o755);
    const id = w.create();
    w.remove('run.sh');
    w.restore(id);
    assert.equal(fs.statSync(w.path('run.sh')).mode & 0o111, 0o111);
    fs.chmodSync(w.path('run.sh'), 0o644);
    w.restore(id);
    assert.equal(fs.statSync(w.path('run.sh')).mode & 0o111, 0o111);
  },
  noWindows,
);

correct(24, 'the current snapshot follows a restore', (w) => {
  w.write('a.txt', 'a');
  const ids = [w.create(), w.create(), w.create(), w.create()];
  w.restore(ids[1]);
  assert.equal(w.ok('status', '--json').currentSnapshot, ids[1]);
  w.ok('snapshot', 'delete', ids[0]);
  assert.equal(w.ok('status', '--json').currentSnapshot, ids[1]);
  w.ok('snapshot', 'delete', ids[1]);
  const next = w.ok('snapshot', 'navigate', 'next').navigation.id;
  assert.equal(next, ids[2]);
});

correct(25, 'navigate moves from where it is', (w) => {
  w.write('a.txt', 'a');
  const ids = [w.create(), w.create(), w.create()];
  const go = (way) => w.ok('snapshot', 'navigate', way).navigation.id;
  assert.equal(go('previous'), ids[1]);
  assert.equal(go('previous'), ids[0]);
  assert.equal(go('next'), ids[1]);
  assert.equal(w.ok('status', '--json').currentSnapshot, ids[1]);
});

correct(
  27,
  'keys in the environment are never written down',
  (w) => {
    w.env = { GEMINI_API_KEY: 'SECRET123', CODELAPSE_MAX_SNAPSHOTS: '7' };
    w.config({ maxSnapshots: 5 });
    const before = w.read('.vscode/codelapse.json');
    w.write('a.txt', 'a');
    const id = w.create();
    w.ok('snapshot', 'edit', id, '--notes', 'n');
    w.restore(id);
    assert.equal(w.read('.vscode/codelapse.json'), before);
    const grep = spawnSync('grep', ['-r', 'SECRET123', w.dir]);
    assert.equal(grep.stdout.toString(), '');
  },
  { ...noWindows, onlyNew: true },
);

// Going on with defaults could delete snapshots a higher limit was keeping.
correct(29, 'an invalid setting stops the command and is named', (w) => {
  w.write('a.txt', 'a');
  w.config({ maxSnapshots: 'many', snapshotLocation: 'kept' });
  const before = w.read('.vscode/codelapse.json');
  const { code, out } = w.run(['snapshot', 'create', 'x', '--json']);
  assert.equal(code, 1);
  assert.match(out.error, /maxSnapshots/);
  assert.equal(w.read('.vscode/codelapse.json'), before);
});

correct(30, 'the snapshot folder must be inside the workspace', (w) => {
  w.write('proj/package.json', '{}');
  w.write('proj/a.txt', 'a');
  const outer = w.dir;
  w.dir = path.join(outer, 'proj');
  w.config({ snapshotLocation: '../elsewhere' });
  assert.equal(w.run(['snapshot', 'create', 'x', '--json']).code, 1);
  assert.equal(fs.existsSync(path.join(outer, 'elsewhere')), false);
});

correct(34, 'a workspace inside a larger git repository', (w) => {
  const git = (...args) => {
    const result = spawnSync(
      'git',
      ['-c', 'user.name=t', '-c', 'user.email=t@t', ...args],
      { cwd: w.dir, encoding: 'utf8' },
    );
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git('init', '-q', '-b', 'trunk');
  git('commit', '-q', '--allow-empty', '-m', 'x');
  const commit = git('rev-parse', 'HEAD');
  w.write('app/package.json', '{}');
  w.dir = path.join(w.dir, 'app');
  w.write('a.txt', 'a');
  const { snapshot } = w.ok('snapshot', 'create', 'x');
  assert.equal(snapshot.gitBranch, 'trunk');
  assert.equal(snapshot.gitCommitHash, commit);
});
