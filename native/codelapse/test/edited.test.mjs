// Edits in installed packages stay, whatever was installed after them. The times of files
// do not always show them, so removed folders are compared with what was downloaded or
// with the main folder.

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';
import { put, repository, tree } from './repository.mjs';

const LIST = 'node_modules/.package-lock.json';
const LONG = `${'folder/'.repeat(12)}${'name'.repeat(20)}.js`;
const check = (name, body, options = {}) =>
  test(name, options, (t) => body(repository(t), t));
const later = (ms) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);

/** One entry of a tar archive. how says in which of three ways a long name is there. */
function entry(name, text, how) {
  const data = Buffer.from(text);
  const block = (name, size, type, prefix = '') => {
    const head = Buffer.alloc(512);
    head.write(name, 0, 100);
    head.write('0000644\0', 100);
    head.write(`${size.toString(8).padStart(11, '0')} `, 124);
    head.write(' '.repeat(8), 148);
    head.write(type, 156);
    head.write('ustar\x0000', 257);
    head.write(prefix, 345);
    const sum = head.reduce((all, byte) => all + byte, 0);
    head.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148);
    return head;
  };
  const filled = (data) =>
    Buffer.concat([data, Buffer.alloc((512 - (data.length % 512)) % 512)]);
  const plain = (prefix) => [
    block(name, data.length, '0', prefix),
    filled(data),
  ];
  if (name.length <= 100) return plain();
  if (how === 'prefix') {
    const at = name.lastIndexOf('/');
    const prefix = name.slice(0, at);
    name = name.slice(at + 1);
    return plain(prefix);
  }
  if (how === 'pax') {
    const rest = ` path=${name}\n`;
    let length = rest.length;
    while (`${length}${rest}`.length !== length) length++;
    const line = Buffer.from(`${length}${rest}`);
    return [block('PaxHeader/x', line.length, 'x'), filled(line), ...plain()];
  }
  const line = Buffer.from(`${name}\0`);
  return [block('././@LongLink', line.length, 'L'), filled(line), ...plain()];
}

/** Puts a package where npm keeps what it downloaded, and returns its hash. */
function download(w, files, { how = 'pax', spoil = (data) => data } = {}) {
  const entries = Object.entries(files);
  const blocks = entries.flatMap(([name, text]) =>
    entry(`package/${name}`, text, how),
  );
  const data = gzipSync(Buffer.concat([...blocks, Buffer.alloc(1024)]));
  const hash = createHash('sha512').update(data).digest();
  const hex = hash.toString('hex');
  const place = w.at(
    'npm-cache/_cacache/content-v2/sha512',
    hex.slice(0, 2),
    hex.slice(2, 4),
  );
  fs.mkdirSync(place, { recursive: true });
  fs.writeFileSync(path.join(place, hex.slice(4)), spoil(data));
  return `sha512-${hash.toString('base64')}`;
}

const some = (name) => ({
  'package.json': JSON.stringify({ name, version: '1.0.0' }),
  'index.js': `module.exports = '${name}';\n`,
  'lib/deep.js': `// ${name}\n`.repeat(300),
  [LONG]: name,
});

/** Installs packages in a folder as npm does, all at once. */
function install(w, folder, packages, { hashes = {}, more = {} } = {}) {
  const list = { lockfileVersion: 3, packages: {} };
  const old = w.at(folder, LIST);
  if (fs.existsSync(old))
    list.packages = JSON.parse(fs.readFileSync(old)).packages;
  for (const [name, files] of Object.entries(packages)) {
    const integrity = hashes[name];
    const about = {
      version: '1.0.0',
      ...(integrity && { integrity }),
      ...more[name],
    };
    list.packages[`node_modules/${name}`] = about;
    for (const [file, text] of Object.entries(files)) {
      put(w, folder, `node_modules/${name}/${file}`, text);
    }
  }
  put(w, folder, LIST, JSON.stringify(list));
}

const names = ['a', 'b', '@s/c', 'd', 'e'];
const packages = Object.fromEntries(names.map((name) => [name, some(name)]));
const read = (w, file) =>
  fs.readFileSync(w.at('new', 'node_modules', file), 'utf8');
/** Another file in its place, as most editors do it. */
function edit(w, file, text = 'mine\n') {
  const full = w.at('new', 'node_modules', file);
  fs.writeFileSync(`${full}~`, text);
  fs.renameSync(`${full}~`, full);
}
/** The files in packages that are left of a removed worktree. */
function left(w) {
  w.wt('tidy');
  const [{ id }] = w.wt('list').removed;
  const all = tree(w.path(`.git/codelapse/kept/${id}/files`));
  const files = all
    .map((line) => line.split(' ')[0].replaceAll('\\', '/'))
    .filter((line) => !line.endsWith('/'));
  return files
    .filter((file) => file.startsWith('node_modules/'))
    .map((file) => file.slice(13));
}
const installLater = (w) =>
  install(
    w,
    'new',
    { z: some('z') },
    { hashes: { z: download(w, some('z')) } },
  );

for (const how of ['prefix', 'pax', 'gnu']) {
  check(
    `edits are found by what npm downloaded, with long names as ${how}`,
    (w) => {
      const all = Object.entries(packages);
      const hashes = Object.fromEntries(
        all.map(([name, one]) => [name, download(w, one, { how })]),
      );
      w.wt('add', '../new');
      install(w, 'new', packages, { hashes });
      // Nothing of this shows by its time: it all comes while something is installed.
      const edited = [
        `a/${LONG}`,
        'a/index.js',
        'b/index.js',
        '@s/c/lib/deep.js',
      ];
      for (const file of edited) edit(w, file);
      fs.rmSync(w.at('new', 'node_modules/d'), { recursive: true });
      put(w, 'new', 'node_modules/d/own.js', 'mine\n');
      put(w, 'new', 'node_modules/d/package.json', '{"version":"1.0.0"}');
      installLater(w);

      const gone = w.wt('remove', '../new');
      assert.ok(gone.kept, 'it is kept until it was compared');
      const mine = [...edited, 'd/own.js', 'd/package.json'].sort();
      assert.deepEqual(left(w), mine);
      const [{ onlyHere, onlyHereCount }] = w.wt('list').removed;
      assert.deepEqual(
        onlyHere.sort(),
        mine.map((file) => `node_modules/${file}`),
      );
      assert.equal(onlyHereCount, mine.length);
      const back = w.wt('restore');
      assert.deepEqual(back.missing, ['node_modules']);
      for (const file of [...edited, 'd/own.js'])
        assert.equal(read(w, file), 'mine\n');
    },
  );
}

check('edits are found by comparing with the main folder', (w) => {
  w.write('package.json', '{}');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  install(w, 'main', packages);
  for (const count of [1, names.length]) {
    w.wt('add', '../new', `with-${count}`);
    // Everything is installed again, so nothing is as it was copied.
    install(w, 'new', packages);
    const edited = names.slice(0, count).map((name) => `${name}/index.js`);
    for (const file of edited) edit(w, file);
    install(w, 'new', { e: some('e') });
    w.wt('remove', '../new');
    const mine = edited.filter((file) => file !== 'e/index.js').sort();
    assert.deepEqual(left(w), mine);
    const named = mine.map((file) => `node_modules/${file}`);
    assert.deepEqual(w.wt('list').removed[0].onlyHere.sort(), named);
    const back = w.wt('restore');
    assert.deepEqual(back.missing, []);
    for (const name of names) {
      const isMine = mine.includes(`${name}/index.js`);
      assert.equal(
        read(w, `${name}/index.js`),
        isMine ? 'mine\n' : some(name)['index.js'],
      );
      assert.equal(read(w, `${name}/${LONG}`), name);
    }
    w.wt('remove', '../new', '--no-backup');
  }
});

check(
  'a package that somebody put there comes back without files of the old one',
  (w) => {
    w.write('package.json', '{}');
    w.git('add', '-A');
    w.git('commit', '-qm', 'two');
    install(w, 'main', packages);
    w.wt('add', '../new');
    fs.rmSync(w.at('new', 'node_modules/a'), { recursive: true });
    put(w, 'new', 'node_modules/a/package.json', '{"version":"1.0.0-mine"}');
    put(w, 'new', 'node_modules/a/own/index.js', 'mine\n');
    install(w, 'new', { z: some('z') });
    const before = tree(w.at('new', 'node_modules/a'));
    w.wt('remove', '../new');
    w.wt('tidy');
    assert.deepEqual(w.wt('restore').missing, []);
    assert.deepEqual(tree(w.at('new', 'node_modules/a')), before);
    assert.equal(read(w, 'b/index.js'), some('b')['index.js']);
  },
);

check('what is inside a package that somebody put there comes back', (w) => {
  w.write('package.json', '{}');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  const inner = { 'node_modules/inner/index.js': 'inner\n' };
  const a = { ...some('a'), ...inner };
  install(w, 'main', { ...packages, a, d: { ...some('d'), ...inner } });
  w.wt('add', '../new');
  // One keeps what is inside it, and the other has nothing there any more.
  for (const name of fs.readdirSync(w.at('new', 'node_modules/a'))) {
    if (name !== 'node_modules')
      fs.rmSync(w.at('new', 'node_modules/a', name), { recursive: true });
  }
  fs.rmSync(w.at('new', 'node_modules/d'), { recursive: true });
  for (const name of ['a', 'd'])
    put(w, 'new', `node_modules/${name}/own.js`, 'mine\n');
  const before = tree(w.at('new', 'node_modules'));
  w.wt('remove', '../new');
  assert.deepEqual(left(w), ['a/own.js', 'd/own.js']);
  assert.deepEqual(w.wt('restore').missing, []);
  assert.deepEqual(tree(w.at('new', 'node_modules')), before);
});

check('nothing is left if nobody edited anything', (w) => {
  const program = "#!/usr/bin/env node\r\nconsole.log('one');\r\n";
  const inside = 'node_modules/inner/index.js';
  const archives = {
    ...packages,
    // npm changes these two a little.
    program: { ...some('program'), 'cli.js': program },
    ignores: { ...some('ignores'), '.gitignore': 'lib\n' },
    // The other one comes in the archive of this one.
    outer: { ...some('outer'), [inside]: 'inner\n' },
    // These make files themselves.
    script: some('script'),
    built: { ...some('built'), 'binding.gyp': '{}' },
  };
  const all = Object.entries(archives);
  const hashes = Object.fromEntries(
    all.map(([name, one]) => [name, download(w, one)]),
  );
  const { '.gitignore': ignored, ...rest } = archives.ignores;
  const files = {
    ...archives,
    program: { ...archives.program, 'cli.js': program.replace('\r', '') },
    ignores: { ...rest, '.npmignore': ignored },
  };
  w.wt('add', '../new');
  install(w, 'new', files, {
    hashes,
    more: {
      script: { hasInstallScript: true },
      'outer/node_modules/inner': {},
    },
  });
  const list = JSON.parse(fs.readFileSync(w.at('new', LIST)));
  list.packages['node_modules/outer/node_modules/inner'] = {
    version: '1.0.0',
    inBundle: true,
  };
  put(w, 'new', LIST, JSON.stringify(list));
  installLater(w);
  const made = ['script/index.js', 'script/made.js', 'built/build/out.o'];
  for (const file of made) put(w, 'new', `node_modules/${file}`, 'made\n');
  install(w, 'new', {});
  assert.deepEqual(w.wt('remove', '../new').kept.onlyHere, []);
  // It is not known if somebody made these, so they stay, but nobody hears of them.
  assert.deepEqual(left(w), [...made].sort());
  assert.deepEqual(w.wt('list').removed[0].onlyHere, []);
});

check(
  'without the archive or with half of one, nothing unknown is deleted',
  (w) => {
    const half = (data) => data.subarray(0, data.length / 2);
    const zeros = (data) => Buffer.alloc(data.length);
    const huge = (data) =>
      Buffer.concat([data.subarray(0, -4), Buffer.alloc(4, 255)]);
    const ways = { a: half, b: zeros, d: huge };
    w.write('package.json', '{}');
    w.git('add', '-A');
    w.git('commit', '-qm', 'two');
    install(w, 'main', { other: some('other') });
    w.wt('add', '../new');
    const hashes = {};
    for (const [name, spoil] of Object.entries(ways)) {
      hashes[name] = download(w, packages[name], { spoil });
    }
    hashes.e = 'sha512-nothing';
    install(w, 'new', packages, { hashes });
    installLater(w);
    w.wt('remove', '../new');
    const files = Object.entries(packages).flatMap(([name, one]) =>
      Object.keys(one).map((file) => `${name}/${file}`),
    );
    assert.deepEqual(left(w), files.sort());
  },
);

check('edits are found by the files that pnpm downloaded', (w) => {
  const store = w.at('store/v10');
  const files = {};
  for (const name of ['a', 'b', 'c', 'd']) {
    for (const [file, text] of Object.entries(some(name))) {
      const hash = createHash('sha512').update(text).digest('hex');
      const place = path.join(store, 'files', hash.slice(0, 2), hash.slice(2));
      fs.mkdirSync(path.dirname(place), { recursive: true });
      const full = file === 'lib/deep.js' ? `${place}-exec` : place;
      fs.writeFileSync(full, text);
      files[`${name}/${file}`] = full;
    }
  }
  w.wt('add', '../new');
  const putAll = () => {
    for (const [file, from] of Object.entries(files)) {
      const [name] = file.split('/');
      const to = w.at(
        'new',
        `node_modules/.pnpm/${name}@1.0.0/node_modules`,
        file,
      );
      fs.mkdirSync(path.dirname(to), { recursive: true });
      if (!fs.existsSync(to)) fs.linkSync(from, to);
    }
    put(
      w,
      'new',
      'node_modules/.modules.yaml',
      `layoutVersion: 5\nstoreDir: ${store}\n`,
    );
  };
  putAll();
  const at = (name) => `.pnpm/${name}@1.0.0/node_modules/${name}`;
  edit(w, `${at('a')}/index.js`);
  // In place, so the one in the store is another one now too.
  fs.appendFileSync(w.at('new', 'node_modules', at('b'), 'index.js'), 'mine\n');
  putAll();
  // pnpm writes this one later, and another project uses the same files.
  put(w, 'new', 'node_modules/.pnpm-workspace-state-v1.json', '{}');
  later(150);
  for (const file of Object.values(files)) fs.linkSync(file, `${file}.other`);

  w.wt('remove', '../new');
  const mine = [`${at('a')}/index.js`, `${at('b')}/index.js`];
  assert.deepEqual(left(w), mine);
  const named = mine.map((file) => `node_modules/${file}`);
  assert.deepEqual(w.wt('list').removed[0].onlyHere.sort(), named);
});

check(
  'edits in a Python environment are found by the hashes of its packages',
  (w) => {
    w.write('.gitignore', '.venv\n');
    w.git('commit', '-qam', 'two');
    w.wt('add', '../new');
    const site = '.venv/lib/python3.12/site-packages';
    const give = (name, ...files) => {
      const lines = files.map((file) => {
        const text = `${file}\n`;
        put(w, 'new', `${site}/${name}/${file}`, text);
        const hash = createHash('sha256').update(text).digest('base64url');
        return `${name}/${file},sha256=${hash},${text.length}\n`;
      });
      const record = `${name}-1.dist-info/RECORD`;
      put(w, 'new', `${site}/${record}`, `${lines.join('')}${record},,\n`);
    };
    put(w, 'new', '.venv/pyvenv.cfg', 'home = /usr/bin\n');
    for (const name of ['a', 'b', 'c'])
      give(name, '__init__.py', 'deep/one.py');
    for (const name of ['a', 'b', 'c'])
      put(w, 'new', `${site}/${name}/deep/one.py`, 'mine\n');
    give('d', '__init__.py');
    w.wt('remove', '../new');
    w.wt('tidy');
    const [{ onlyHere }] = w.wt('list').removed;
    assert.deepEqual(
      onlyHere,
      ['a', 'b', 'c'].map((name) => `${site}/${name}/deep/one.py`),
    );
    w.wt('restore');
    for (const file of onlyHere)
      assert.equal(fs.readFileSync(w.at('new', file), 'utf8'), 'mine\n');
  },
);

check('copies keep edits too, and name them at once', (w) => {
  w.write('package.json', '{}');
  w.git('add', '-A');
  w.git('commit', '-qm', 'two');
  install(w, 'main', packages);
  const copy = (...args) => w.ok('copy', ...args);
  copy('add', 'one');
  const at = 'main-copies/one';
  install(w, at, packages);
  const mine = ['a', 'b', 'd'].map((name) => `node_modules/${name}/index.js`);
  for (const file of mine) put(w, at, file, 'mine\n');
  install(w, at, { e: some('e') });
  assert.deepEqual(copy('remove', 'one').kept.onlyHere, mine);
  assert.deepEqual(copy('restore').missing, []);
  for (const file of mine)
    assert.equal(fs.readFileSync(w.at(at, file), 'utf8'), 'mine\n');
  const other = fs.readFileSync(w.at(at, 'node_modules/@s/c/index.js'), 'utf8');
  assert.equal(other, some('@s/c')['index.js']);
});
