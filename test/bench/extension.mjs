// Times the TypeScript side of the extension, without VS Code around it.
//
//   node test/bench/extension.mjs --dir /tmp/commands old=/path/to/checkout new=.
//
// --dir is a folder made by native/codelapse/bench/commands.mjs, and
// CODELAPSE_BIN can name the program. Every checkout is bundled and measured in
// a process of its own. The AI service and the vector store are replaced with
// ones that answer after --latency ms, and are only measured with --index <how
// many snapshots>. Times are medians in ms.

import { execFileSync, spawnSync } from 'node:child_process';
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
    index: { type: 'string', default: '0' },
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
      'services/codeChunker',
      'services/semanticSearchService',
      // The panel took the place of a tree.
      fs.existsSync(path.join(src, 'ui/snapshotList.ts'))
        ? 'ui/snapshotList'
        : 'ui/snapshotTree',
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
    // Built by the script of the checkout itself, for how it splits the files.
    execFileSync(process.execPath, ['esbuild.js', '--production'], {
      cwd: checkout,
      stdio: 'ignore',
    });
    fs.cpSync(path.join(checkout, 'dist'), out, { recursive: true });
    fs.mkdirSync(path.join(out, 'node_modules/vscode'), { recursive: true });
    fs.copyFileSync(
      path.join(here, 'vscode.cjs'),
      path.join(out, 'node_modules/vscode/index.js'),
    );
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
  const { SnapshotManager, SnapshotTree, SnapshotList } = parts;
  const program =
    process.env.CODELAPSE_BIN ??
    path.join(root, 'native/codelapse/target/release/codelapse');
  const engine = (folder = dir) =>
    new parts.ProgramEngine(
      folder,
      () => ({}),
      () => program,
    );
  // The first time the list is shown.
  const ready = (manager) =>
    new Promise((resolve) => manager.onDidChangeSnapshots(resolve));

  await time('first list', async () => {
    const manager = new SnapshotManager(engine());
    await ready(manager);
    manager.dispose();
  });

  const manager = new SnapshotManager(engine());
  await manager.refresh();
  await time('read the list again', () => manager.refresh());
  const showOnlyChangedFiles = false;
  if (SnapshotList) {
    const list = new SnapshotList(manager);
    await time('show all snapshots', () => list.getGroups());
    const [{ snapshots }] = await list.getGroups();
    await list.getDetails(snapshots[0].id);
    global.benchSettings = { showOnlyChangedFiles };
    await time('show all files of a snapshot', () =>
      list.getDetails(snapshots[0].id),
    );
    global.benchSettings = {};
    list.setFilter({ file: '**/file1*.ts' });
    await list.getGroups();
    await time('filter by file', () => list.getGroups());
  } else {
    const tree = new SnapshotTree(manager);
    await time('show all snapshots', async () => {
      for (const group of await tree.getChildren()) {
        await tree.getChildren(group);
      }
    });
    const [group] = await tree.getChildren();
    const [snapshot] = await tree.getChildren(group);
    await tree.getChildren(snapshot);
    global.benchSettings = { showOnlyChangedFiles };
    await time('show all files of a snapshot', () =>
      tree.getChildren(snapshot),
    );
    global.benchSettings = {};
    tree.setFilter({ file: '**/file1*.ts' });
    await tree.getChildren();
    await time('filter by file', () => tree.getChildren());
  }

  // An editor with a file that changed since the last snapshot.
  const line = (i, seed) => `  const v${i} = work(${(i * seed) % 7919});`;
  const text = (count, seed) =>
    Array.from({ length: count }, (_, i) => line(i, i % 10 ? 7 : seed));
  const long = text(5000, 7);
  const other = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-marks-'));
  fs.writeFileSync(path.join(other, 'a.ts'), long.join('\n'));
  fs.mkdirSync(path.join(other, '.git'));
  global.benchFolder = other;
  const marked = new SnapshotManager(engine(other));
  await marked.takeSnapshot('first');
  const marks = async (what, lines) => {
    let shown = 0;
    global.benchEditor = {
      setDecorations: (_, ranges) => (shown += ranges.length),
      document: {
        version: 1,
        uri: {
          scheme: 'file',
          path: path.join(other, 'a.ts'),
          fsPath: path.join(other, 'a.ts'),
        },
        getText: () => lines.join('\n'),
        lineAt: (i) => ({ range: { i, isEqual: (range) => range.i === i } }),
      },
    };
    const decorator = new parts.EditorDecorator(marked);
    await time(what, () => decorator.update(), 3);
    decorator.dispose();
    if (shown === 0) {
      throw new Error(`${what}: nothing was marked`);
    }
  };
  await marks('marks, 5,000 lines, 1 changed', [...long, 'x']);
  await marks('marks, 5,000 lines, 500 changed', text(5000, 11));
  await marks(
    'marks, 5,000 lines, all changed',
    long.map((_, i) => line(i + 9999, 5)),
  );
  marked.dispose();
  fs.rmSync(other, { recursive: true, force: true });
  global.benchFolder = dir;

  if (values.index !== '0') {
    await measureSearch();
  }
  global.gc();
  note('memory in use, MB', process.memoryUsage().heapUsed / 1e6);
  manager.dispose();
  process.stdout.write(`${JSON.stringify(results)}\n`);
  process.exit(0);

  async function measureSearch() {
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
  }
}
