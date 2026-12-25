// Times the TypeScript side of the extension, without VS Code around it.
//
//   node test/bench/extension.mjs --dir /tmp/commands old=/path/to/checkout new=.
//
// --dir is a folder made by native/codelapse/bench/commands.mjs, and
// CODELAPSE_BIN can name the program. Every checkout is bundled and measured in
// a process of its own. The AI service and the vector store are replaced with
// ones that answer after --latency ms. Times are medians in ms.

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '../..');
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    dir: { type: 'string' },
    rounds: { type: 'string', default: '9' },
    latency: { type: 'string', default: '50' },
    index: { type: 'string', default: '3' },
    measure: { type: 'string' },
  },
});

if (values.measure) {
  await measure(values.measure);
} else {
  await compare();
}

async function compare() {
  const { build } = createRequire(import.meta.url)('esbuild');
  const results = {};
  for (const text of positionals) {
    const [name, checkout] = text.split('=');
    const out = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-bench-'));
    const options = {
      bundle: true,
      minify: true,
      platform: 'node',
      logLevel: 'error',
      nodePaths: [path.join(root, 'node_modules')],
      alias: { vscode: path.join(here, 'vscode.cjs') },
    };
    const src = path.join(path.resolve(checkout), 'src');
    const parts = [
      'extension',
      'engine',
      'snapshotManager',
      'editorDecorator',
      'ui/treeView',
      'services/codeChunker',
      'services/semanticSearchService',
    ];
    await build({
      ...options,
      stdin: {
        contents: parts.map((part) => `export * from './${part}';`).join('\n'),
        resolveDir: src,
        loader: 'ts',
      },
      outfile: path.join(out, 'parts.js'),
    });
    await build({
      ...options,
      entryPoints: [path.join(src, 'extension.ts')],
      outfile: path.join(out, 'extension.js'),
    });
    const { stdout, status } = spawnSync(
      process.execPath,
      [
        '--expose-gc',
        fileURLToPath(import.meta.url),
        ...process.argv.slice(2).filter((arg) => !positionals.includes(arg)),
        '--measure',
        out,
      ],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] },
    );
    fs.rmSync(out, { recursive: true, force: true });
    if (status !== 0) {
      throw new Error(`${name}: ended with ${status}`);
    }
    for (const [what, value] of JSON.parse(stdout.split('\n').at(-2))) {
      (results[what] ??= {})[name] = Number(value.toFixed(1));
    }
  }
  console.table(results);
}

async function measure(out) {
  const dir = path.resolve(values.dir);
  const rounds = Number(values.rounds);
  const latency = Number(values.latency);
  const results = [];
  const note = (what, value) => {
    results.push([what, value]);
    process.stderr.write(`${what}: ${value.toFixed(1)}\n`);
  };
  const median = (times) => times.sort((a, b) => a - b)[times.length >> 1];
  const time = async (what, run, count = rounds) => {
    const times = [];
    for (let i = 0; i < count; i += 1) {
      const start = performance.now();
      await run(i);
      times.push(performance.now() - start);
    }
    note(what, median(times));
  };
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  // A new process each time, because a module loads once.
  const load = [];
  for (let i = 0; i < rounds; i += 1) {
    const { stdout } = spawnSync(
      process.execPath,
      [
        '-e',
        `const start = performance.now();
         require(${JSON.stringify(path.join(out, 'extension.js'))});
         console.log(performance.now() - start);`,
      ],
      { encoding: 'utf8' },
    );
    load.push(Number(stdout));
  }
  note('load the extension', median(load));

  global.benchFolder = dir;
  console.log = () => {};
  const parts = createRequire(import.meta.url)(path.join(out, 'parts.js'));
  const { SnapshotManager, SnapshotTreeDataProvider } = parts;
  const program =
    process.env.CODELAPSE_BIN ??
    path.join(root, 'native/codelapse/target/release/codelapse');
  const engine = () =>
    new parts.ProgramEngine(
      dir,
      () => ({}),
      () => program,
    );
  const ready = (manager) =>
    new Promise((resolve) => manager.onDidChangeSnapshots(resolve));

  await time('read the list', async () => {
    const manager = new SnapshotManager(engine());
    await ready(manager);
    manager.dispose();
  });

  const manager = new SnapshotManager(engine());
  await ready(manager);
  await time('read the list again', () => manager.refresh());
  const tree = new SnapshotTreeDataProvider(manager, 'manual');
  await time('show the groups', () => tree.getChildren());
  await time('show all snapshots', async () => {
    for (const group of await tree.getChildren()) {
      await tree.getChildren(group);
    }
  });
  const [group] = await tree.getChildren();
  const [snapshot] = await tree.getChildren(group);
  await tree.getChildren(snapshot);
  tree.showOnlyChangedFiles = false;
  await time('show all files of a snapshot', () => tree.getChildren(snapshot));
  tree.setFilter({ filePattern: '**/file1*.ts' });
  await tree.getChildren();
  await time('filter by file', () => tree.getChildren());

  // An editor with a file that changed since the last snapshot.
  const id = manager.getSnapshots().at(-1).id;
  const files = Object.keys(await manager.getSnapshotFiles(id));
  const line = (i, seed) => `  const v${i} = work(${(i * seed) % 7919});`;
  const text = (count, seed) =>
    Array.from({ length: count }, (_, i) => line(i, i % 10 ? 7 : seed));
  const editor = (lines) => ({
    setDecorations() {},
    document: {
      uri: { scheme: 'file', path: path.join(dir, files[0]) },
      getText: () => lines.join('\n'),
      lineAt: (i) => ({ range: { i, isEqual: (other) => other.i === i } }),
    },
  });
  const decorator = new parts.EditorDecorator(manager);
  const ask = manager.getSnapshotFileContentPublic;
  const marks = async (what, before, after) => {
    manager.getSnapshotFileContentPublic = async () => before.join('\n');
    decorator.activeEditor = editor(after);
    await time(what, () => decorator.updateDecorations(), 3);
  };
  await marks('marks, 5,000 lines, 1 changed', text(5000, 7), [
    ...text(5000, 7),
    'x',
  ]);
  await marks('marks, 5,000 lines, 500 changed', text(5000, 7), text(5000, 11));
  await marks(
    'marks, 5,000 lines, all changed',
    Array.from({ length: 5000 }, (_, i) => line(i, 3)),
    Array.from({ length: 5000 }, (_, i) => line(i + 9999, 5)),
  );
  manager.getSnapshotFileContentPublic = ask;
  const content = await manager.getSnapshotFileContentPublic(id, files[0]);
  decorator.activeEditor = editor([...content.split('\n'), 'x']);
  await time('marks, small file', () => decorator.updateDecorations());

  const chunker = new parts.CodeChunker();
  await time('split a file of 5,000 lines', () =>
    chunker.chunkFile('a.ts', text(5000, 7).join('\n'), 'id'),
  );
  await time(
    'split a minified file of 20 KB',
    () => chunker.chunkFile('a.min.js', 'var a=b+1;'.repeat(2000), 'id'),
    1,
  );

  // Search, with stand-ins for the two services.
  const service = new parts.SemanticSearchService(
    manager,
    { hasCredentials: async () => true },
    { workspaceState: { get: (_, fallback) => fallback, update: wait } },
  );
  let asked = 0;
  let texts = 0;
  let stored = [];
  const vector = Array.from({ length: 3072 }, (_, i) => Math.sin(i));
  service.embeddingService.aiClient = {
    models: {
      embedContent: async ({ contents }) => {
        asked += 1;
        texts += contents.length;
        await wait(latency);
        return { embeddings: contents.map(() => ({ values: [...vector] })) };
      },
    },
  };
  service.vectorDatabaseService.pineconeClient = {};
  service.vectorDatabaseService.index = {
    upsert: async (batch) => {
      stored.push(...batch.map(({ id, metadata }) => ({ id, metadata })));
      await wait(latency);
    },
    deleteMany: () => wait(latency),
    query: async ({ topK }) => {
      await wait(latency);
      const step = Math.max(1, Math.floor(stored.length / topK));
      return {
        matches: stored
          .filter((_, i) => i % step === 0)
          .slice(0, topK)
          .map((match, i) => ({ ...match, score: 0.99 - i / 1000 })),
      };
    },
  };
  const snapshotIds = manager
    .getSnapshots()
    .slice(-Number(values.index))
    .map((entry) => entry.id);
  await time(
    `index ${snapshotIds.length} snapshots`,
    () => service.indexAllSnapshots({ snapshotIds }),
    1,
  );
  note('  requests to the AI service', asked);
  note('  texts sent to it', texts);
  await time('search', (i) =>
    service.searchCode({ query: `find the code ${i}`, limit: 20 }),
  );
  await time('search with ranking', (i) =>
    service.searchCodeEnhanced({ query: `find the code ${i}`, limit: 20 }),
  );
  global.gc();
  note('memory in use, MB', process.memoryUsage().heapUsed / 1e6);
  manager.dispose();
  process.stdout.write(`${JSON.stringify(results)}\n`);
  process.exit(0);
}
