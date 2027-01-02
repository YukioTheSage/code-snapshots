// Measures how good search is, on projects with questions whose answers are known.
//
//   node search.mjs --dir /tmp/search old=path/to/codelapse new=path/to/another
//
// For each project, --dir has a folder with its files and a list of questions:
//
//   /tmp/search/flask/...
//   /tmp/search/flask.json
//     [{ "query": "how are cookies signed", "relevant": ["src/flask/sessions.py"] }]
//
// The projects are not changed: each gets a copy with one snapshot in
// --dir/.snapshots-of. --only <a,b> takes only these projects.
//
// NDCG@10 is 1 when all files that answer the question come first, and "first
// is right" says how often the first result is one of them. Times are medians.

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { parseArgs } from 'node:util';

const SHOWN = 10;
const AT_ONCE = 2;

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { dir: { type: 'string' }, only: { type: 'string' } },
});
if (!values.dir || !positionals.length) {
  throw new Error('--dir and at least one name=program are needed');
}
const dir = path.resolve(values.dir);
const only = values.only?.split(',');
const projects = fs
  .readdirSync(dir)
  .filter((file) => file.endsWith('.json'))
  .map((file) => path.basename(file, '.json'))
  .filter((name) => !only || only.includes(name));

const table = {};
for (const text of positionals) {
  const [name, program] = text.split('=');
  table[name] = await measure(path.resolve(program));
}
console.table(table);

async function measure(program) {
  const answers = [];
  const left = [...projects];
  const work = async () => {
    while (left.length) {
      answers.push(...(await ask(program, left.shift())));
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));
  const average = (key) =>
    answers.reduce((sum, answer) => sum + answer[key], 0) / answers.length;
  const times = answers.map(({ time }) => time).sort((a, b) => a - b);
  return {
    questions: answers.length,
    'NDCG@10': Number(average('quality').toFixed(4)),
    'first is right': Number(average('first').toFixed(3)),
    ms: Number(times[times.length >> 1].toFixed(1)),
  };
}

/** A package can have its files in another folder than its repository. */
function isSame(a, b) {
  return a === b || a.endsWith(`/${b}`) || b.endsWith(`/${a}`);
}

async function ask(program, project) {
  const copy = path.join(dir, '.snapshots-of', project);
  if (!fs.existsSync(copy)) {
    fs.cpSync(path.join(dir, project), copy, { recursive: true });
    fs.mkdirSync(path.join(copy, '.vscode'), { recursive: true });
    spawnSync(program, ['snapshot', 'create', project], { cwd: copy });
  }
  // Each program makes its own index.
  fs.rmSync(path.join(copy, '.snapshots/store/search'), {
    recursive: true,
    force: true,
  });
  const child = spawn(program, ['serve', '--workspace', copy], { cwd: copy });
  const lines = readline
    .createInterface({ input: child.stdout })
    [Symbol.asyncIterator]();
  const call = async (method, data) => {
    child.stdin.write(`${JSON.stringify({ id: 1, method, data })}\n`);
    const { success, result, error } = JSON.parse((await lines.next()).value);
    if (!success) {
      throw new Error(`${project}: ${error}`);
    }
    return result;
  };
  await call('prepareSearch', {});
  const questions = JSON.parse(
    fs.readFileSync(path.join(dir, `${project}.json`), 'utf8'),
  );
  const answers = [];
  for (const { query, relevant } of questions) {
    const start = performance.now();
    const { results } = await call('searchCode', { query, limit: SHOWN });
    const time = performance.now() - start;
    const files = results.map(({ filePath }) => filePath);
    const places = [...new Set(relevant)].map((file) =>
      files.findIndex((found) => isSame(found, file)),
    );
    const gain = (place) => (place < 0 ? 0 : 1 / Math.log2(place + 2));
    const sum = (list) => list.reduce((total, place) => total + gain(place), 0);
    const best = Array.from(
      { length: Math.min(SHOWN, places.length) },
      (_, i) => i,
    );
    answers.push({
      quality: sum(places) / sum(best),
      first: Number(places.includes(0)),
      time,
    });
  }
  child.stdin.end();
  return answers;
}
