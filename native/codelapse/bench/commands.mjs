// Times what a program answers through "api", for one or more builds.
//
//   node commands.mjs --dir /tmp/commands --files 10000 --snapshots 200 \
//     old=path/to/codelapse new=path/to/another
//
// --only <regex> times only the methods that match. --dir is made the first
// time and used again after that, so delete it to start over. "cold" starts the
// program for every call, "warm" asks one that is already running ("serve").
// Times are medians in ms.

import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { parseArgs } from 'node:util';

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    dir: { type: 'string' },
    files: { type: 'string', default: '10000' },
    snapshots: { type: 'string', default: '200' },
    rounds: { type: 'string', default: '9' },
    only: { type: 'string', default: '' },
  },
});
if (!values.dir || !positionals.length) {
  throw new Error('--dir and at least one name=program are needed');
}
const dir = path.resolve(values.dir);
const [files, snapshots, rounds] = ['files', 'snapshots', 'rounds'].map((key) =>
  Number(values[key]),
);
const programs = positionals.map((text) => {
  const [name, bin] = text.split('=');
  return { name, bin: path.resolve(bin) };
});
const idsFile = path.join(dir, 'ids.json');

const fileName = (i) => `pkg${i % 20}/src/m${i % 7}/file${i}.ts`;
const fileText = (i) => {
  const line = (_, n) => {
    const hash = crypto.createHash('md5').update(`${i} ${n}`).digest('hex');
    return `export const v${n} = compute('${hash.slice(0, 8)}', ${n});\n`;
  };
  return Array.from({ length: 20 + (i % 160) }, line).join('');
};
const git = (...args) => {
  const user = ['-c', 'user.name=bench', '-c', 'user.email=bench@example.com'];
  const { status, stdout, stderr } = spawnSync('git', [...user, ...args], {
    cwd: dir,
  });
  if (status !== 0) {
    throw new Error(`git ${args[0]}: ${stderr}`);
  }
  return `${stdout}`.trim();
};

/** A running program that answers one call after another. */
function serve({ bin }) {
  const child = spawn(bin, ['serve'], { cwd: dir });
  const lines = readline
    .createInterface({ input: child.stdout })
    [Symbol.asyncIterator]();
  return {
    ask: async (method, data) => {
      child.stdin.write(`${JSON.stringify({ id: 1, method, data })}\n`);
      return (await lines.next()).value;
    },
    close: () => child.stdin.end(),
  };
}

async function build() {
  for (let i = 0; i < files; i += 1) {
    const file = path.join(dir, fileName(i));
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, fileText(i));
  }
  fs.mkdirSync(path.join(dir, '.vscode'));
  const settings = JSON.stringify({ maxSnapshots: 100000 });
  fs.writeFileSync(path.join(dir, '.vscode/codelapse.json'), settings);
  fs.writeFileSync(path.join(dir, '.gitignore'), 'ids.json\n');
  git('init', '-q');
  git('config', 'core.autocrlf', 'false');
  git('add', '-A');
  git('commit', '-qm', 'first');
  const program = serve(programs[0]);
  const ids = [];
  const start = performance.now();
  for (let s = 0; s < snapshots; s += 1) {
    for (let k = 0; k < 20; k += 1) {
      const file = path.join(dir, fileName((s * 97 + k * 13) % files));
      fs.appendFileSync(file, `// edit ${s} ${k}\n`);
    }
    const answer = await program.ask('takeSnapshot', {
      description: `change ${s}`,
    });
    ids.push(JSON.parse(answer).result.snapshot.id);
  }
  const each = (performance.now() - start) / snapshots;
  console.log(`${snapshots} saves with 20 edits, ms each: ${each.toFixed(1)}`);
  program.close();
  fs.writeFileSync(idsFile, JSON.stringify(ids));
}

if (!fs.existsSync(idsFile)) {
  if (fs.existsSync(dir)) {
    throw new Error(`${dir} exists, but is not from this script`);
  }
  fs.mkdirSync(dir, { recursive: true });
  await build();
}

const ids = JSON.parse(fs.readFileSync(idsFile, 'utf8'));
const [first, middle] = [ids[0], ids[ids.length >> 1]];
const [before, last] = ids.slice(-2);
const filePath = fileName(97 % files);
const commitHash = git('rev-parse', 'HEAD');
const pair = { snapshotId1: first, snapshotId2: last };
const calls = [
  ['getStatus'],
  ['getSnapshots'],
  ['getSnapshots', { filePath }],
  ['getSnapshot', { id: last }],
  ['getChangeCounts'],
  ['getFileChanges'],
  ['getSnapshotChanges', { id: last }],
  ['getSnapshotFileContent', { snapshotId: last, filePath }],
  ['listSnapshotFiles', { snapshotId: last }],
  ['compareSnapshots', { snapshotId1: before, snapshotId2: last }],
  ['compareSnapshots', pair],
  ['compareSnapshotFile', { ...pair, filePath }],
  ['getFileHistory', { filePath }],
  ['previewRestore', { id: last }],
  ['previewRestore', { id: first }],
  ['getStoreStats'],
  ['getWorkspaceInfo'],
  ['healthCheck'],
  ['runDiagnostics'],
  ['getPerformanceMetrics'],
  ['validateSnapshot', { id: last }],
  ['exportSnapshot', { id: last, format: 'zip', outputPath: 'ids.json.zip' }],
  ['compareSnapshotWithGitCommit', { commitHash, snapshotId: last }],
  ['getGitBranchInfo'],
  ['listBranches'],
  ['toggleFavoriteStatus', { id: middle }],
  ['takeSnapshot', { description: 'n', skipUnchanged: true }],
  ['getConfig'],
].filter(([method]) => new RegExp(values.only).test(method));

const median = (times) => times.sort((a, b) => a - b)[times.length >> 1];
const ms = (times) => median(times).toFixed(1).padStart(8);
const rows = calls.map(([method, data = {}]) => {
  const text = `${method} ${JSON.stringify(data)}`;
  return text
    .replace(/snapshot-\d+-/g, '')
    .slice(0, 58)
    .padEnd(58);
});
for (const program of programs) {
  const running = serve(program);
  await running.ask('getStatus', {});
  for (const [i, [method, data = {}]] of calls.entries()) {
    const [cold, warm] = [[], []];
    let failed = '';
    for (let round = 0; round < rounds; round += 1) {
      const start = performance.now();
      const args = ['api', method, '--data', JSON.stringify(data)];
      const options = { cwd: dir, encoding: 'utf8', maxBuffer: 2 ** 30 };
      const { status, stdout } = spawnSync(program.bin, args, options);
      cold.push(performance.now() - start);
      failed = status === 0 ? failed : ` FAILED ${stdout.slice(0, 200)}`;
    }
    for (let round = 0; round < rounds; round += 1) {
      const start = performance.now();
      await running.ask(method, data);
      warm.push(performance.now() - start);
    }
    rows[i] += ` |${ms(cold)}${ms(warm)}${failed}`;
  }
  running.close();
}
const names = programs.map(
  ({ name }) => ` |${`${name}: cold  warm`.padStart(16)}`,
);
console.log(`${' '.repeat(58)}${names.join('')}`);
console.log(rows.join('\n'));
