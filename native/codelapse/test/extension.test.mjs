// What only the extension can answer, with a stand-in for it.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { windows, workspace } from './engine.mjs';

/** Listens like the extension. answer(method, data) gives the reply. */
async function extension(t, answer) {
  const w = workspace(t);
  const name = `codelapse-test-${process.pid}-${Math.random()
    .toString(36)
    .slice(2)}`;
  const address = windows
    ? `\\\\.\\pipe\\${name}`
    : path.join(os.tmpdir(), name);
  w.asked = [];
  const server = net.createServer((socket) => {
    let known = false;
    socket.on('error', () => {});
    createInterface({ input: socket }).on('line', (line) => {
      const { id, method, data } = JSON.parse(line);
      const send = (value) => socket.write(`${JSON.stringify(value)}\n`);
      if (method === 'authenticate') {
        known = data.token === 'key';
        send(
          known
            ? { id, success: true, result: { authenticated: true } }
            : { id, success: false, error: 'Bad token' },
        );
        return;
      }
      assert.ok(known);
      w.asked.push({ method, data });
      // Events may come at any time.
      send({ type: 'event', event: { type: 'other' } });
      const reply = answer(method, data, send, socket);
      if (reply !== undefined) {
        send({ id, ...reply });
      }
    });
  });
  await new Promise((resolve) => server.listen(address, resolve));
  t.after(() => {
    server.close();
    if (!windows) {
      fs.rmSync(address, { force: true });
    }
  });
  w.connect = (token = 'key') =>
    w.write(
      '.vscode/codelapse-connection.json',
      JSON.stringify({ socketPath: address, authToken: token }),
    );
  w.connect();
  w.ask = (...args) => w.askIn('.', ...args);
  w.askIn = async (folder, ...args) => {
    w.asked = [];
    // Not in one process with a blocked event loop.
    const [file] = w.engine.command;
    const child = spawn(file, args, { cwd: w.path(folder) });
    let text = '';
    child.stdout.on('data', (part) => (text += part));
    const code = await new Promise((resolve) => child.on('close', resolve));
    return { code, out: JSON.parse(text) };
  };
  return w;
}

const ok = (result) => ({ success: true, result });

test('search query: every option reaches the extension', async (t) => {
  const results = [{ snapshotId: 's', score: 0.9 }];
  const w = await extension(t, () => ok({ results, metadata: { n: 1 } }));
  const { code, out } = await w.ask(
    ...['search', 'query', 'find it', '-l', '3', '-t', '0.5'],
    ...['--languages', 'ts, js', '--no-quality', '--complexity-min', '10'],
    ...['--patterns', 'Factory', '--max-per-file', '2'],
  );
  assert.equal(code, 0);
  assert.deepEqual(w.asked, [
    {
      method: 'enhancedSearch',
      data: {
        query: 'find it',
        limit: 3,
        scoreThreshold: 0.5,
        languages: ['ts', 'js'],
        searchMode: 'semantic',
        includeExplanations: true,
        includeRelationships: true,
        includeQualityMetrics: false,
        contextRadius: 5,
        rankingStrategy: 'relevance',
        maxResultsPerFile: 2,
        enableDiversification: true,
        filterCriteria: {
          complexityRange: [10, 100],
          designPatterns: ['Factory'],
        },
      },
    },
  ]);
  assert.deepEqual(out, {
    success: true,
    query: 'find it',
    results,
    metadata: { n: 1 },
    suggestions: [],
    relatedQueries: [],
    enhanced: true,
  });
  const bad = await w.ask('search', 'query', 'x', '--limit', 'many');
  assert.match(bad.out.error, /many/);
});

test('analyze, chunk and index', async (t) => {
  const answers = {
    analyzeChunk: {
      analysis: {
        qualityMetrics: { overallScore: 0.8 },
        relationships: [1, 2],
      },
    },
    getChunkDependencies: {
      dependencies: { direct: [{ strength: 0.1 }, { strength: 0.7 }] },
      dependents: [{ strength: 0.3 }],
    },
    listChunks: { chunks: [], pagination: { page: 2 } },
    indexSnapshots: { indexed: 3 },
    batchSearch: { totalQueries: 2, successfulQueries: 2, failedQueries: 0 },
  };
  const w = await extension(t, (method) => ok(answers[method]));
  const chunk = await w.ask('analyze', 'chunk', 'c1');
  assert.deepEqual(chunk.out.summary, {
    qualityScore: 0.8,
    complexityScore: 0,
    relationshipCount: 2,
    securityConcerns: 0,
  });
  const links = await w.ask('an', 'relationships', 'c1', '--types', 'calls');
  assert.deepEqual(links.out.summary, {
    directDependencies: 2,
    transitiveDependencies: 0,
    dependents: 1,
    strongestRelationship: { strength: 0.7 },
  });
  assert.deepEqual(w.asked[0].data.relationshipTypes, ['calls']);
  const list = await w.ask('chunk', 'list', 's1', '--page', '2');
  assert.deepEqual(list.out.pagination, { page: 2 });
  assert.equal(w.asked[0].data.sortBy, 'startLine');
  const index = await w.ask('search', 'index', '--force');
  assert.deepEqual(w.asked[0].data, { force: true, purgeFirst: false });
  assert.deepEqual(index.out.indexing, { indexed: 3 });
  const both = await w.ask('search', 'index', '--all', '--snapshots', 'a');
  assert.equal(both.code, 1);
  const file = await w.ask('analyze', 'file', 'a.ts');
  assert.match(file.out.error, /Snapshot ID is required/);
  w.write('q.json', '[{"query":"a"},{"id":"mine","query":"b","limit":1}]');
  const batch = await w.ask('search', 'batch', 'q.json');
  assert.deepEqual(
    w.asked[0].data.queries.map((q) => [q.id, q.query, q.limit]),
    [
      ['query-0', 'a', 20],
      ['mine', 'b', 1],
    ],
  );
  assert.equal(batch.out.summary.totalQueries, 2);
});

test('an api method of the extension is passed on', async (t) => {
  const w = await extension(t, (method) =>
    method === 'listChunks'
      ? { success: false, error: 'no index' }
      : ok({ success: false, error: { message: 'half' } }),
  );
  const refused = await w.ask('api', 'listChunks', '-d', '{"snapshotId":"s"}');
  assert.deepEqual([refused.code, refused.out.error], [1, 'no index']);
  assert.deepEqual(w.asked[0].data, { snapshotId: 's' });
  w.write('b.json', '[{"method":"batchSearch","data":{"queries":[]}}]');
  const batch = await w.ask('batch', 'b.json');
  assert.equal(batch.out.results[0].error, 'half');
});

test('logs: read, cleared and followed', async (t) => {
  const w = await extension(t, (method, data, send, socket) => {
    if (method === 'streamLogs') {
      setTimeout(() => {
        const log = (message) =>
          send({ type: 'event', event: { type: 'log', data: { message } } });
        log('one');
        log('two');
        socket.end();
      }, 50);
      return ok({ streaming: true });
    }
    return ok(
      method === 'getLogs'
        ? { logs: [{ message: 'm' }], totalEntries: 1 }
        : { clearedEntries: 4 },
    );
  });
  const logs = await w.ask('diagnostics', 'logs', '--lines', '5');
  assert.equal(w.asked[0].data.lines, 5);
  assert.deepEqual(logs.out.logs, [{ message: 'm' }]);
  const cleared = await w.ask('diagnostics', 'clear-logs');
  assert.equal(cleared.out.clearedEntries, 4);
  const [file] = w.engine.command;
  const child = spawn(file, ['diag', 'logs', '-f'], { cwd: w.dir });
  let text = '';
  child.stdout.on('data', (part) => (text += part));
  assert.equal(await new Promise((r) => child.on('close', r)), 0);
  assert.equal(text, '{"message":"one"}\n{"message":"two"}\n');
});

test('an extension that is gone, silent or not ours', async (t) => {
  const w = await extension(t, () => undefined);
  const silent = await w.ask('ws', 'state', '--timeout', '300');
  assert.match(silent.out.error, /in time/);
  w.connect('wrong');
  assert.match((await w.ask('ws', 'state')).out.error, /Bad token/);
  w.write(
    '.vscode/codelapse-connection.json',
    '{"socketPath":"/nope/nope","authToken":"key"}',
  );
  assert.match((await w.ask('ws', 'state')).out.error, /does not listen/);
});

test('a file is named from the folder that the command runs in', async (t) => {
  const w = await extension(t, () => ok({ chunks: [] }));
  // So far down that the connection file is only found through the project.
  const deep = 'a/b/c/d/e/f/g';
  w.write(`${deep}/x.ts`, 'x');
  for (const command of [
    ['analyze', 'file', 'x.ts', '-s', 's1'],
    ['chunk', 'file', 'x.ts', '-s', 's1'],
    ['chunk', 'list', 's1', '--file', 'x.ts'],
  ]) {
    await w.askIn(deep, ...command);
    assert.equal(w.asked[0]?.data.filePath, `${deep}/x.ts`, command.join(' '));
  }
});
