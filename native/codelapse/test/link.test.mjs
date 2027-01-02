// Computers that are linked. Each is imitated by a folder with a home of its own, and all
// of them talk to a real server program over the network of this computer.

import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import path from 'node:path';
import { test } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { Listener } from './agent.mjs';
import { program, windows, workspace } from './engine.mjs';

const at = (w, dir, env) =>
  Object.assign(Object.create(Object.getPrototypeOf(w)), w, { dir, env });

const LINES = Array.from({ length: 9 }, (_, i) => `line ${i}\n`).join('');

/** A server, which ends with the test. */
async function serve(w, more = [], env = {}) {
  const [file, ...first] = program.command;
  const child = spawn(
    file,
    [...first, 'link', 'serve', '--bind', '127.0.0.1', '--data', w.path('server'), ...more],
    { ...w.options({ CODELAPSE_HOME: w.path('home-server'), ...env }), timeout: undefined },
  );
  w.children.push(child);
  let out = '';
  child.stdout.on('data', (data) => (out += data));
  while (!out.includes('\n')) {
    assert.equal(child.exitCode, null, out);
    await sleep(5);
  }
  const { address, error } = JSON.parse(out);
  assert.ok(address, error);
  return { child, address, port: new URL(address).port };
}

/** Folders that stand for computers. Nothing runs in the background there. */
async function computers(t, names, files = { 'a.txt': LINES }, server) {
  const outer = workspace(t);
  fs.rmSync(outer.path('package.json'));
  server ??= await serve(outer, ['--port', '0']);
  const all = names.map((name) => {
    const w = at(outer, outer.path(`${name}/app`), {
      CODELAPSE_HOME: outer.path(`home-${name}`),
      CODELAPSE_NO_BACKGROUND: '1',
    });
    w.name = name;
    w.write('package.json', '{}\n');
    for (const [file, content] of Object.entries(files)) {
      w.write(file, content);
    }
    w.followAgents();
    return w;
  });
  return { outer, server, all };
}

function link(all, server) {
  const [first, ...others] = all;
  const { code } = first.ok('link', 'create', server.address, '--name', first.name);
  for (const other of others) {
    other.ok('link', 'join', code, '--name', other.name);
  }
  sync(all);
  return code;
}

const sync = (all) => {
  for (let i = 0; i < 2; i += 1) {
    all.forEach((w) => w.ok('link', 'sync'));
  }
};

const linked = (name, names, files, body) =>
  test(name, async (t) => {
    const { all, server, outer } = await computers(t, names, files);
    link(all, server);
    await body(all, { server, outer, t });
  });

const two = ['ann', 'bob'];
const changed = (w, i = 0) => w.ok('link', 'status').computers[i].changed;

linked('an agent hears of the work on another computer, and takes it', two, undefined, ([ann, bob]) => {
  const [one, other] = [new Listener(ann), new Listener(bob)];
  other.asked('Shout  the\nsecond line');
  other.edit('a.txt', 'line 1\n', 'LINE 1\n');
  sync([ann, bob]);
  const { note } = one.read('a.txt');
  assert.match(note, /in this project on another computer/);
  assert.match(note, /The agent on computer bob changed a\.txt while working on: "Shout the second line"/);
  assert.match(note, /-line 1\n\+LINE 1/);
  assert.match(note, /Run "codelapse link take bob" now: it brings everything that is new there into this folder/);
  assert.equal(one.read('a.txt').note, undefined);

  const { held } = one.edit('a.txt', 'line 1\n', 'first line\n');
  assert.match(held, /a\.txt is as it was: your edit was not made yet/);
  assert.equal(ann.read('a.txt'), LINES);
  const { note: none } = one.run('codelapse link take bob', () => {
    const out = ann.ok('link', 'take', 'bob');
    assert.deepEqual(out.changes.modified, ['a.txt']);
  });
  assert.equal(none, undefined);
  assert.equal(ann.read('a.txt'), LINES.replace('line 1', 'LINE 1'));
  assert.deepEqual(one.edit('a.txt', 'LINE 1\n', 'LINE ONE\n'), { note: undefined });
  sync([ann, bob]);
  // It was built on the work of bob, so it fits.
  assert.deepEqual(bob.ok('link', 'take').conflicts, undefined);
  assert.equal(bob.read('a.txt'), LINES.replace('line 1', 'LINE ONE'));
  sync([ann, bob]);
  assert.deepEqual([changed(ann), changed(bob)], [[], []]);
});

linked('requests are only sent if that is wanted', two, undefined, ([ann, bob], { outer }) => {
  ann.ok('link', 'leave');
  const { code } = bob.ok('link', 'code');
  ann.ok('link', 'join', code, '--name', 'ann', '--no-requests');
  const agent = new Listener(ann);
  agent.asked('my private question');
  agent.edit('a.txt', 'line 1\n', 'LINE 1\n');
  sync([ann, bob]);
  assert.equal(bob.ok('link', 'status').computers[0].request, undefined);
  const { note } = new Listener(bob).read('a.txt');
  assert.match(note, /The agent on computer ann changed a\.txt\./);
  assert.doesNotMatch(note, /private/);
  void outer;
});

linked('both keep their own changes, and a conflict keeps both versions', two, undefined, ([ann, bob]) => {
  ann.write('a.txt', LINES.replace('line 1', 'ann 1').replace('line 5', 'ann 5'));
  bob.write('a.txt', LINES.replace('line 1', 'bob 1').replace('line 8', 'bob 8'));
  bob.write('new/b.txt', 'b\n');
  [ann, bob].forEach((w) => w.create());
  sync([ann, bob]);
  const plan = ann.ok('link', 'take', '--dry-run');
  assert.deepEqual(plan.changes, { added: ['new/b.txt'], modified: ['a.txt'], deleted: [] });
  assert.ok(!ann.exists('new/b.txt'));
  const out = ann.ok('link', 'take');
  assert.equal(out.conflicts[0].path, 'a.txt');
  assert.equal(
    ann.read('a.txt'),
    LINES.replace('line 1\n', '<<<<<<< this computer\nann 1\n=======\nbob 1\n>>>>>>> computer bob\n')
      .replace('line 5', 'ann 5').replace('line 8', 'bob 8'),
  );
  // Nobody else gets a file with two versions, and nothing is taken on top of it.
  ann.write('other.txt', 'x\n');
  ann.create();
  sync([ann, bob]);
  assert.deepEqual(changed(bob), ['a.txt']);
  assert.deepEqual(ann.ok('link', 'status').twoVersionsIn, ['a.txt']);
  const again = ann.run(['link', 'take']);
  assert.equal(again.code, 1);
  assert.deepEqual(again.out.twoVersionsIn, [{ path: 'a.txt' }]);

  const settled = LINES.replace('line 1', 'ann and bob 1').replace('line 5', 'ann 5').replace('line 8', 'bob 8');
  ann.write('a.txt', settled);
  ann.create();
  sync([ann, bob]);
  assert.deepEqual(changed(ann), []);
  assert.equal(bob.ok('link', 'take').conflicts, undefined);
  assert.equal(bob.read('a.txt'), settled);
  assert.equal(bob.read('other.txt'), 'x\n');
});

linked('what was taken can be undone, and comes again', two, undefined, ([ann, bob]) => {
  bob.write('a.txt', LINES.replace('line 1', 'bob 1'));
  bob.write('b.txt', 'b\n');
  bob.create();
  sync([ann, bob]);
  const step = ann.ok('link', 'take').snapshot.id;
  ann.write('a.txt', ann.read('a.txt').replace('line 7', 'ann 7'));
  ann.create();
  sync([ann, bob]);
  ann.ok('agent', 'undo', step);
  assert.equal(ann.read('a.txt'), LINES.replace('line 7', 'ann 7'));
  sync([ann, bob]);
  // It was not deleted here, so bob does not lose it.
  assert.deepEqual(changed(ann), ['a.txt', 'b.txt']);
  bob.ok('link', 'take');
  assert.equal(bob.read('a.txt'), LINES.replace('line 1', 'bob 1').replace('line 7', 'ann 7'));
  assert.equal(bob.read('b.txt'), 'b\n');
  sync([ann, bob]);
  ann.ok('link', 'take');
  assert.deepEqual(ann.files(), bob.files());
});

linked('deleted and renamed files', two, { 'a.txt': LINES, 'b.txt': 'b\n', 'c.txt': 'c\n' }, ([ann, bob]) => {
  bob.remove('b.txt');
  bob.write('sub/moved.txt', bob.read('a.txt').replace('line 8', 'bob 8'));
  bob.remove('a.txt');
  bob.remove('c.txt');
  bob.create();
  ann.write('a.txt', LINES.replace('line 1', 'ann 1'));
  ann.write('c.txt', 'changed\n');
  ann.create();
  sync([ann, bob]);
  const out = ann.ok('link', 'take');
  assert.deepEqual(out.followedRenames, [{ from: 'a.txt', to: 'sub/moved.txt' }]);
  assert.deepEqual(out.conflicts.map((one) => [one.path, one.reason]), [
    ['c.txt', 'the other computer deleted it and the project changed it'],
  ]);
  assert.ok(!ann.exists('a.txt') && !ann.exists('b.txt') && ann.exists('c.txt'));
  assert.equal(ann.read('sub/moved.txt'), LINES.replace('line 1', 'ann 1').replace('line 8', 'bob 8'));
});

linked('files with other ends of lines are the same', two, undefined, ([ann, bob]) => {
  // As git on Windows writes them.
  const crlf = (text) => text.replaceAll('\n', '\r\n');
  bob.write('a.txt', crlf(LINES));
  bob.create();
  sync([ann, bob]);
  assert.deepEqual([changed(ann), changed(bob)], [[], []]);
  const agent = new Listener(bob);
  agent.edit('a.txt', 'line 1\r\n', 'LINE 1\r\n');
  ann.write('a.txt', LINES.replace('line 7', 'ann 7'));
  ann.write('n.txt', '1\n2\n');
  ann.create();
  sync([ann, bob]);
  assert.match(new Listener(ann).read('a.txt').note, /-line 1\n\+LINE 1/);
  assert.match(agent.read('a.txt').note, /-line 7\n\+ann 7/);
  ann.ok('link', 'take');
  bob.ok('link', 'take');
  const both = LINES.replace('line 1', 'LINE 1').replace('line 7', 'ann 7');
  assert.equal(ann.read('a.txt'), both);
  assert.equal(bob.read('a.txt'), crlf(both));
  assert.equal(bob.read('n.txt'), '1\n2\n');
  sync([ann, bob]);
  assert.deepEqual([changed(ann), changed(bob)], [[], []]);
});

// Three letters such as "bob" are now and then in what is encrypted, by chance.
const longNames = ['ann-at-home', 'bob-at-work'];
linked('secrets are not sent, and nothing can be read on the server', longNames, undefined, ([ann, bob], { outer }) => {
  ann.write('.env', 'KEY=hunter2hunter2\n');
  ann.write('server.pem', 'hunter2hunter2\n');
  ann.write('src/plainly-named.txt', 'some very plain text\n');
  ann.create();
  sync([ann, bob]);
  assert.deepEqual(changed(bob), ['src/plainly-named.txt']);
  bob.ok('link', 'take');
  assert.ok(!bob.exists('.env') && !bob.exists('server.pem'));
  const all = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else all.push(entry.name, fs.readFileSync(full, 'latin1'));
    }
  };
  walk(outer.path('server/rooms'));
  assert.ok(all.length > 6);
  const text = all.join('\n');
  const { code } = ann.ok('link', 'code');
  const secret = JSON.parse(Buffer.from(code.split('-').slice(1).join('-'), 'base64url').subarray(0, -4)).s;
  for (const word of ['plain', 'hunter2', 'a.txt', ...longNames, secret]) {
    assert.ok(!text.includes(word), word);
  }
  // Only this user can look into the folder with the secret.
  if (!windows) {
    assert.equal(fs.statSync(outer.path(`home-${ann.name}`)).mode & 0o777, 0o700);
  }
  // A project that somebody passes on brings no link with it.
  const found = Object.keys(ann.files());
  assert.ok(found.every((file) => !file.includes('link')));
});

test('git tells what both had if they differ from the start', async (t) => {
  const { all, server, outer } = await computers(t, two);
  const [ann, bob] = all;
  const git = (dir, ...args) =>
    execFileSync('git', ['-c', 'user.name=x', '-c', 'user.email=x@x', '-c', 'commit.gpgsign=false', ...args], { cwd: dir, encoding: 'utf8', stdio: 'pipe' });
  git(ann.dir, 'init', '-b', 'main');
  git(ann.dir, 'config', 'core.autocrlf', 'false');
  git(ann.dir, 'add', '.');
  git(ann.dir, 'commit', '-m', 'one');
  fs.rmSync(bob.dir, { recursive: true });
  git(outer.dir, 'clone', '-c', 'core.autocrlf=false', ann.dir, bob.dir);
  git(bob.dir, 'config', 'core.autocrlf', 'false');
  ann.write('a.txt', LINES.replace('line 1', 'ann 1'));
  git(ann.dir, 'commit', '-am', 'two');
  bob.write('a.txt', LINES.replace('line 7', 'bob 7'));
  bob.write('b.txt', 'b\n');
  link(all, server);
  assert.deepEqual([changed(ann), changed(bob)], [['a.txt', 'b.txt'], ['a.txt']]);
  assert.equal(ann.ok('link', 'status').computers[0].unknownWhoChanged, undefined);
  assert.equal(ann.ok('link', 'take').conflicts, undefined);
  const both = LINES.replace('line 1', 'ann 1').replace('line 7', 'bob 7');
  assert.equal(ann.read('a.txt'), both);

  // Work that came by git is no news, also if it went on there.
  git(ann.dir, 'add', '.');
  git(ann.dir, 'commit', '-m', 'three');
  git(bob.dir, 'add', '.');
  git(bob.dir, 'stash');
  git(bob.dir, 'pull', '--ff-only');
  bob.create();
  ann.write('a.txt', both.replace('ann 1', 'ann 1 again'));
  ann.create();
  sync(all);
  assert.deepEqual([changed(ann), changed(bob)], [[], ['a.txt']]);
  bob.ok('link', 'take');
  assert.equal(bob.read('a.txt'), both.replace('ann 1', 'ann 1 again'));
});

test('without git, files that differ from the start keep both versions', async (t) => {
  const { all, server } = await computers(t, two);
  const [ann, bob] = all;
  bob.write('a.txt', LINES.replace('line 1', 'bob 1'));
  link(all, server);
  assert.deepEqual(ann.ok('link', 'status').computers[0].unknownWhoChanged, ['a.txt']);
  const out = ann.ok('link', 'take');
  assert.equal(out.conflicts.length, 1);
  assert.match(ann.read('a.txt'), /line 1\n/);
  assert.match(ann.read('a.txt'), /bob 1\n/);
});

test('only who has the code gets in', async (t) => {
  const { all, server, outer } = await computers(t, ['ann', 'bob', 'eve']);
  const [ann, bob, eve] = all;
  const code = link([ann, bob], server);
  const fail = (w, ...args) => {
    const { code: status, out } = w.run(['link', ...args]);
    assert.equal(status, 1);
    assert.equal(w.ok('link', 'status').linked, false);
    return out.error;
  };
  assert.match(fail(eve, 'join', code.slice(0, -3)), /not a whole code/);
  assert.match(fail(eve, 'join', code, '--name', 'Ann'), /is called/);
  const [address] = server.address.split('/#');
  assert.match(fail(eve, 'create', address), /has no key/);
  assert.match(fail(eve, 'create', `${address}#${'0'.repeat(32)}`), /This server is not for this link/);
  // Her own link on the same server shows her nothing of the other one.
  eve.ok('link', 'create', server.address);
  assert.deepEqual(eve.ok('link', 'status').computers, []);

  const rooms = fs.readdirSync(outer.path('server/rooms'));
  assert.equal(rooms.length, 2);
  const room = rooms.find((name) => fs.readdirSync(outer.path(`server/rooms/${name}/states`)).length > 2);
  const ask = (method, place, headers = {}, body) =>
    new Promise((resolve, reject) => {
      const request = http.request(`${address}/${place}`, { method, headers }, (answer) => {
        answer.resume();
        answer.on('end', () => resolve(answer.statusCode));
      });
      request.on('error', reject);
      request.end(body);
    });
  assert.equal(await ask('GET', ''), 200);
  assert.equal(await ask('GET', 'v1/states'), 403);
  const headers = { 'x-codelapse-room': room, 'x-codelapse-device': 'a'.repeat(32) };
  assert.equal(await ask('GET', 'v1/states', headers), 403);
  assert.equal(await ask('PUT', 'v1/state?number=99', headers, 'x'.repeat(1000)), 403);
  // With the right permit, but without the key to sign.
  const permit = JSON.parse(Buffer.from(code.split('-').slice(1).join('-'), 'base64url').subarray(0, -4)).p;
  headers['x-codelapse-permit'] = permit;
  headers['x-codelapse-sign'] = '0'.repeat(128);
  assert.equal(await ask('GET', 'v1/states', headers), 403);
  assert.equal(await ask('DELETE', 'v1/state?number=999', headers), 403);
  assert.equal(await ask('GET', 'v1/../../key', headers), 403);
  sync([ann, bob]);
});

linked('what is still on its way when a computer leaves does not bring it back', two, undefined, async ([ann, bob], { server, outer }) => {
  // The program in the background, which has not heard of it yet.
  fs.cpSync(outer.path('home-ann'), outer.path('home-late'), { recursive: true });
  const late = at(ann, ann.dir, { ...ann.env, CODELAPSE_HOME: outer.path('home-late') });
  ann.ok('link', 'leave');
  ann.write('a.txt', LINES.replace('line 1', 'late 1'));
  ann.create();
  const comes = () => {
    const { code, out } = late.run(['link', 'sync']);
    assert.equal(code, 1);
    assert.match(out.error, /This computer has left the link/);
    assert.deepEqual(bob.ok('link', 'sync').computers ?? [], []);
    assert.deepEqual(bob.ok('link', 'status').computers, []);
  };
  comes();
  // The server still knows after a restart.
  server.child.kill('SIGKILL');
  await new Promise((resolve) => server.child.once('exit', resolve));
  await serve(outer, ['--port', server.port]);
  comes();
  // Leaving once more, as after a stop in the middle, works.
  assert.equal(late.ok('link', 'leave').warning, undefined);
  // It can join again, as a new one.
  const { code } = bob.ok('link', 'code');
  ann.ok('link', 'join', code, '--name', 'ann');
  sync([ann, bob]);
  assert.deepEqual(changed(bob), ['a.txt']);
});

test('a server that is gone, or lost everything, costs nothing', async (t) => {
  const { all, server, outer } = await computers(t, two);
  const [ann, bob] = all;
  link(all, server);
  const stop = async (child) => {
    child.kill('SIGKILL');
    await new Promise((resolve) => child.once('exit', resolve));
  };
  await stop(server.child);
  const agent = new Listener(ann);
  assert.deepEqual(agent.edit('a.txt', 'line 1\n', 'ann 1\n'), { note: undefined });
  const { code, out } = ann.run(['link', 'sync']);
  assert.equal(code, 1);
  assert.match(out.error, /Cannot reach/);
  assert.match(ann.ok('link', 'status').problems[0], /Cannot reach/);

  let again = await serve(outer, ['--port', server.port]);
  assert.equal(again.address, server.address);
  sync(all);
  assert.equal(ann.ok('link', 'status').problems, undefined);
  assert.deepEqual(changed(bob), ['a.txt']);

  // As after a new installation, but with the same key.
  await stop(again.child);
  fs.rmSync(outer.path('server/rooms'), { recursive: true });
  again = await serve(outer, ['--port', server.port]);
  bob.write('b.txt', 'b\n');
  bob.create();
  sync(all);
  sync(all);
  assert.deepEqual([changed(ann), changed(bob)], [['b.txt'], ['a.txt']]);
  ann.ok('link', 'take');
  bob.ok('link', 'take');
  assert.deepEqual(ann.files(), bob.files());
});

test('a server behind a proxy with a certificate of its own', async (t) => {
  const { outer, server, all } = await computers(t, two);
  const [ann, bob] = all;
  // A config file, because LibreSSL adds basicConstraints itself and then
  // writes the extension twice when -addext names it as well.
  fs.writeFileSync(
    outer.path('openssl.cnf'),
    '[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=test\n[ext]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\n',
  );
  const made = spawnSync('openssl', [
    ...['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2'],
    ...['-config', 'openssl.cnf', '-keyout', 'key.pem', '-out', 'cert.pem'],
  ], { cwd: outer.dir });
  if (made.status !== 0) {
    t.skip('There is no openssl here');
    return;
  }
  const options = { key: outer.read('key.pem'), cert: outer.read('cert.pem') };
  const proxy = https.createServer(options, (request, response) => {
    const { method, url: place, headers } = request;
    const to = http.request({ port: server.port, host: '127.0.0.1', method, path: place, headers });
    to.on('response', (from) => {
      response.writeHead(from.statusCode, from.headers);
      from.pipe(response);
    });
    to.on('error', () => response.destroy());
    request.pipe(to);
  });
  await new Promise((resolve) => proxy.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    proxy.closeAllConnections();
    proxy.close();
  });
  const address = `https://127.0.0.1:${proxy.address().port}/#${server.address.split('#')[1]}`;
  // The proxy answers from this process, so nothing here may wait for a program.
  const run = async (w, ...args) => (await w.start(['link', ...args])).out;
  const { error } = await run(ann, 'create', address, '--name', 'ann');
  assert.match(error, /certificate/i);
  all.forEach((w) => (w.env.SSL_CERT_FILE = outer.path('cert.pem')));
  const { code, error: none } = await run(ann, 'create', address, '--name', 'ann');
  assert.equal(none, undefined);
  const joined = await run(bob, 'join', code, '--name', 'bob');
  assert.equal(joined.success, true, joined.error);
  ann.write('a.txt', LINES.replace('line 1', 'ann 1'));
  ann.create();
  await run(ann, 'sync');
  await run(bob, 'sync');
  assert.deepEqual(changed(bob), ['a.txt']);
});

/**
 * Stands between the computers and the server, and can change what is said. Whoever goes
 * through it must not be waited for with `ok`, as it runs in this program.
 */
async function between(t, server, change = (answer) => answer) {
  const asked = [];
  const proxy = http.createServer((request, response) => {
    const { method, url: place, headers } = request;
    asked.push(`${method} ${place.split('?')[0]}`);
    const to = http.request({ port: server.port, host: '127.0.0.1', method, path: place, headers });
    to.on('response', async (answer) => {
      const parts = [];
      for await (const part of answer) parts.push(part);
      let data = Buffer.concat(parts);
      if (place.startsWith('/v1/states') && answer.statusCode === 200) {
        data = Buffer.from(JSON.stringify(change(JSON.parse(data))));
      }
      response.writeHead(answer.statusCode, { ...answer.headers, 'content-length': data.length });
      response.end(data);
    });
    to.on('error', () => response.destroy());
    request.pipe(to);
  });
  await new Promise((resolve) => proxy.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    proxy.closeAllConnections();
    proxy.close();
  });
  const address = server.address.replace(`:${server.port}`, `:${proxy.address().port}`);
  return { asked, address };
}

const run = async (w, ...args) => (await w.start(['link', ...args])).out;

async function linkThrough(address, [ann, bob]) {
  const { code, error } = await run(ann, 'create', address, '--name', 'ann');
  assert.equal(error, undefined);
  assert.equal((await run(bob, 'join', code, '--name', 'bob')).error, undefined);
  for (const w of [ann, bob, ann]) await run(w, 'sync');
}

function runInBackground(w) {
  const [file, ...first] = program.command;
  const options = { ...w.options({}), timeout: undefined, stdio: 'ignore' };
  const child = spawn(file, [...first, 'link', 'run'], options);
  w.children.push(child);
  return child;
}

test('a server cannot make a computer write somewhere else', async (t) => {
  const { all, server, outer } = await computers(t, two);
  let more = [];
  const { address } = await between(t, server, (answer) => {
    answer.devices?.push(...more);
    return answer;
  });
  await linkThrough(address, all);
  const [ann, bob] = all;
  const names = ['../../../../victim', '../link', '', '.', 'x'.repeat(32), outer.path('victim')];
  more = names.map((device) => ({ device, number: 1, state: 'AAAA' }));
  bob.write('a.txt', LINES.replace('line 1', 'bob 1'));
  bob.create();
  await run(bob, 'sync');
  await run(ann, 'sync');
  assert.ok(!outer.exists('victim'));
  // Whatever else it says, the rest goes on.
  assert.deepEqual(changed(ann), ['a.txt']);
  more = [{ device: 'a'.repeat(32), number: 1, quiet: 2 ** 62, state: 'AAAA' }];
  await run(ann, 'sync');
  assert.deepEqual(changed(ann), ['a.txt']);
});

test('a computer that waits does not ask all the time', async (t) => {
  const { all, server, outer } = await computers(t, two);
  const { asked, address } = await between(t, server);
  await linkThrough(address, all);
  const [ann, bob] = all;
  for (let i = 0; i < 3; i += 1) {
    bob.write('bob.txt', `${i}\n`);
    bob.create();
    await run(bob, 'sync');
  }
  const states = async (during) => {
    await sleep(700);
    asked.length = 0;
    await during?.();
    await sleep(3000);
    return asked.filter((one) => one === 'GET /v1/states').length;
  };
  const child = runInBackground(ann);
  assert.ok((await states()) <= 2, asked.join());
  // An agent works here. That is no news for this computer.
  const steps = await states(() => {
    for (let i = 0; i < 3; i += 1) {
      new Listener(ann).edit('a.txt', `line ${i}\n`, `ann ${i}\n`);
    }
  });
  assert.ok(steps <= 2, asked.join());

  // The server forgets the state of bob, who is not there to send it again.
  const { device } = JSON.parse(fs.readFileSync(findSettings(outer, 'bob')));
  server.child.kill('SIGKILL');
  await new Promise((resolve) => server.child.once('exit', resolve));
  const rooms = outer.path('server/rooms');
  const folder = path.join(rooms, fs.readdirSync(rooms)[0], 'states');
  const record = path.join(folder, `${device}.json`);
  const old = JSON.parse(fs.readFileSync(record));
  assert.ok(old.number > 2);
  fs.renameSync(path.join(folder, `${device}-${old.number}`), path.join(folder, `${device}-1`));
  fs.writeFileSync(record, JSON.stringify({ ...old, number: 1 }));
  const again = await serve(at(ann, outer.dir, {}), ['--port', server.port]);
  await sleep(2500);
  assert.ok((await states()) <= 2, asked.join());

  // Without the server there is no hurry either, also if there is something to send.
  again.child.kill('SIGKILL');
  new Listener(ann).edit('a.txt', 'line 7\n', 'ann 7\n');
  await sleep(4000);
  asked.length = 0;
  await sleep(6000);
  assert.ok(asked.filter((one) => one.startsWith('PUT')).length <= 2, asked.join());
  child.kill('SIGKILL');
});

const findSettings = (outer, name) => {
  const links = outer.path(`home-${name}/links`);
  return path.join(links, fs.readdirSync(links)[0], 'link');
};

test('a server has only so much room', async (t) => {
  const outer = workspace(t);
  const server = await serve(outer, ['--port', '0', '--max-mb', '1']);
  const { all } = await computers(t, two, undefined, server);
  const [ann, bob] = all;
  link(all, server);
  const noise = () => Buffer.from(Array.from({ length: 600_000 }, () => Math.random() * 256));
  // Each replaces the one before, so there is room for all of them, one at a time.
  for (let i = 0; i < 3; i += 1) {
    ann.write('big.bin', noise());
    ann.create();
    const { code, out } = ann.run(['link', 'sync']);
    if (i === 0) assert.equal(code, 0, JSON.stringify(out));
  }
  ann.write('big2.bin', noise());
  ann.create();
  const { code, out } = ann.run(['link', 'sync']);
  assert.equal(code, 1);
  assert.match(out.error, /no room left/);
  ann.remove('big.bin');
  ann.remove('big2.bin');
  ann.create();
  sync(all);
  assert.deepEqual(changed(bob), []);
});

test('the program in the background brings news by itself', async (t) => {
  const { all, server } = await computers(t, two);
  const [ann, bob] = all;
  link(all, server);
  const run = (w) => {
    const [file, ...first] = program.command;
    const child = spawn(file, [...first, 'link', 'run'], { ...w.options({}), timeout: undefined, stdio: 'ignore' });
    w.children.push(child);
    return child;
  };
  const until = async (what, check) => {
    const started = Date.now();
    while (!check()) {
      assert.ok(Date.now() - started < 10_000, what);
      await sleep(20);
    }
  };
  let child = run(ann);
  run(bob);
  await until('both run', () => all.every((w) => w.ok('link', 'status').running));
  assert.match(ann.run(['link', 'run']).out.error, /It runs already/);
  new Listener(bob).edit('a.txt', 'line 1\n', 'bob 1\n');
  await until('ann hears it', () => changed(ann).length === 1);
  // Its content is there as well.
  await until('ann gets it', () => ann.ok('link', 'take').changes.modified.length === 1);
  assert.equal(ann.read('a.txt'), LINES.replace('line 1', 'bob 1'));

  // Stopped at any time, the next one goes on.
  child.kill('SIGKILL');
  await new Promise((resolve) => child.once('exit', resolve));
  new Listener(bob).edit('a.txt', 'line 2\n', 'bob 2\n');
  child = run(ann);
  await until('ann hears more', () => changed(ann).length === 1);

  // The server is away for a while.
  server.child.kill('SIGKILL');
  await until('ann sees a problem', () => ann.ok('link', 'status').problems);
  new Listener(bob).edit('a.txt', 'line 3\n', 'bob 3\n');
  await serve(at(ann, path.dirname(path.dirname(ann.dir)), {}), ['--port', server.port]);
  await until('ann has all', () => {
    const { changes } = ann.ok('link', 'take');
    return changes && ann.read('a.txt') === bob.read('a.txt');
  });
  // Whoever leaves is forgotten, and its program ends.
  ann.ok('link', 'leave');
  await until('it ends', () => child.exitCode !== null);
  await until('bob is alone', () => bob.ok('link', 'status').computers.length === 0);
});

const crashing = process.env.CODELAPSE_TEST_BIN;
test('a take that is stopped at any moment loses nothing', { skip: !crashing }, async (t) => {
  const { all, server, outer } = await computers(t, two, { 'a.txt': LINES, 'b.txt': 'b\n' });
  const [ann, bob] = all;
  link(all, server);
  bob.write('a.txt', LINES.replace('line 1', 'bob 1'));
  bob.write('c.txt', 'c\n');
  bob.remove('b.txt');
  bob.create();
  ann.write('a.txt', LINES.replace('line 7', 'ann 7'));
  ann.create();
  sync(all);
  const save = outer.path('saved');
  const copy = (from, to) => {
    fs.rmSync(to, { recursive: true, force: true });
    fs.cpSync(from, to, { recursive: true, preserveTimestamps: true });
  };
  const parts = [[path.dirname(ann.dir), 'app'], [outer.path('home-ann'), 'home']];
  parts.forEach(([from, name]) => copy(from, path.join(save, name)));
  const mine = LINES.replace('line 7', 'ann 7');
  const both = mine.replace('line 1', 'bob 1');
  let stopped = 0;
  for (let i = 1; ; i += i < 40 ? 1 : 7) {
    parts.forEach(([to, name]) => copy(path.join(save, name), to));
    const result = spawnSync(path.resolve(crashing), ['link', 'take'], ann.options({ CODELAPSE_CRASH_AT: String(i) }));
    if (result.status !== 99) {
      assert.equal(result.status, 0, result.stdout + result.stderr);
      break;
    }
    stopped += 1;
    ann.ok('link', 'sync');
    assert.ok([mine, both].includes(ann.read('a.txt')), `stopped at ${i}: ${ann.read('a.txt')}`);
    const { conflicts } = ann.ok('link', 'take');
    assert.equal(conflicts, undefined);
    assert.equal(ann.read('a.txt'), both);
    assert.ok(ann.exists('c.txt') && !ann.exists('b.txt'));
  }
  assert.ok(stopped > 20, `${stopped}`);
});

// ---- Random histories ----

function random(seed) {
  let state = seed + 1;
  const next = () => {
    state = (Math.imul(state, 1103515245) + 12345) & 0x7fffffff;
    return state >> 8;
  };
  return (count) => next() % count;
}

/**
 * Each computer changes only lines of its own, in a file that all of them have, so there
 * is never a conflict. In the end everybody has to have each line as its owner left it.
 */
async function history(t, seed, names, goesBack) {
  const pick = random(seed);
  const SLOTS = 3;
  const line = (i, slot, value) => `${names[i]} ${slot}: ${value}\n`;
  const start = names
    .flatMap((_, i) => Array.from({ length: SLOTS }, (_, slot) => `${line(i, slot, 0)}--- ${i}${slot}\n===\n`))
    .join('');
  const { all, server } = await computers(t, names, { 'a.txt': start });
  link(all, server);
  const trace = [];
  const slots = (w, i) => w.read('a.txt').split('\n').filter((text) => text.startsWith(`${names[i]} `)).join('|');
  const files = (w, i) => fs.readdirSync(w.dir).filter((name) => name.startsWith(`${names[i]}-`)).sort().join();
  const steps = all.map(() => []);
  let count = 0;
  const say = (text) => trace.push(text);
  try {
    for (let n = 0; n < 24; n += 1) {
      const i = pick(all.length);
      const w = all[i];
      const own = [slots(w, i), files(w, i)];
      const what = pick(goesBack ? 12 : 10);
      if (what < 4) {
        const slot = pick(SLOTS);
        count += 1;
        const text = w.read('a.txt').replace(new RegExp(`^${names[i]} ${slot}: .*\n`, 'm'), line(i, slot, count));
        w.write('a.txt', text);
        if (pick(3) === 0) {
          const name = `${names[i]}-${pick(2)}.txt`;
          if (w.exists(name)) w.remove(name);
          else w.write(name, `${count}\n`);
        }
        w.create();
        say(`${w.name} writes ${count} in ${slot}`);
      } else if (what < 6) {
        say(`${w.name} syncs`);
        w.ok('link', 'sync');
      } else if (what < 9) {
        const from = names[(i + 1 + pick(all.length - 1)) % all.length];
        const out = w.ok('link', 'take', from);
        say(`${w.name} takes from ${from}: ${JSON.stringify(out.changes)}`);
        assert.equal(out.conflicts, undefined);
        if (out.snapshot) steps[i].push(out.snapshot.id);
        // Nobody else decides about these.
        assert.deepEqual([slots(w, i), files(w, i)], own);
      } else if (what < 10) {
        const step = steps[i].splice(pick(steps[i].length || 1), 1)[0];
        if (step) {
          const { code, out } = w.run(['agent', 'undo', step]);
          say(`${w.name} undoes a take: ${code} ${out.error ?? ''}`);
          assert.deepEqual([slots(w, i), files(w, i)], own);
        }
      } else {
        const known = w.list();
        w.restore(known[pick(known.length)]);
        say(`${w.name} goes back`);
      }
    }
    const want = names.map((_, i) => [slots(all[i], i), files(all[i], i)]);
    for (let round = 0; round < names.length; round += 1) {
      sync(all);
      for (const w of all) {
        for (const other of names.filter((name) => name !== w.name)) {
          const out = w.ok('link', 'take', other);
          say(`${w.name} at last takes from ${other}: ${JSON.stringify(out.changes)}`);
          assert.equal(out.conflicts, undefined);
        }
      }
    }
    if (!goesBack) {
      for (const w of all) {
        assert.deepEqual(names.map((_, i) => [slots(w, i), files(w, i)]), want, w.name);
      }
    }
    sync(all);
    for (const w of all) {
      assert.deepEqual(w.files(), all[0].files());
      assert.deepEqual(w.ok('link', 'status').computers.flatMap((one) => one.changed), []);
    }
  } catch (err) {
    err.message += `\nseed ${seed}\n${trace.join('\n')}`;
    throw err;
  }
}

const HISTORIES = Number(process.env.CODELAPSE_HISTORIES ?? 6);
const FIRST = Number(process.env.CODELAPSE_FIRST ?? 0);
for (const [title, names, goesBack] of [
  ['two computers', two, false],
  ['two computers that also go back', two, true],
  ['three computers', ['ann', 'bob', 'cat'], false],
  ['three computers that also go back', ['ann', 'bob', 'cat'], true],
]) {
  test(`random work on ${title} ends the same everywhere`, async (t) => {
    for (let seed = FIRST; seed < FIRST + HISTORIES; seed += 1) {
      await history(t, seed, names, goesBack);
    }
  });
}
