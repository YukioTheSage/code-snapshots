// Times starting the program and small saves over many rounds, for differences
// of a few milliseconds that race.mjs cannot see.
//
//   node small.mjs old=path/to/codelapse new=path/to/another
//
// The first program is the one the others are compared with. It works in
// ./small-tmp, which must not exist yet and is removed at the end.

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
const base = path.resolve('small-tmp');
if (fs.existsSync(base)) throw new Error(base + ' exists');
const ROUNDS = 30;
const write = (file, text) => {
  const fd = fs.openSync(file, 'w');
  fs.writeSync(fd, text);
  return fd;
};
const racers = process.argv.slice(2).map((text) => {
  const [name, bin] = text.split('=');
  const dir = path.join(base, name);
  const files = [];
  for (let p = 0; p < 20; p++)
    for (const d of ['x', 'y']) {
      fs.mkdirSync(path.join(dir, `pkg${p}`, d), { recursive: true });
      for (let f = 0; f < 50; f++) {
        files.push(path.join(dir, `pkg${p}`, d, `${f}.ts`));
        fs.writeFileSync(files.at(-1), `// ${p} ${d} ${f}\n`.repeat(40));
      }
    }
  return { name, bin: path.resolve(bin), dir, files };
});
const run = (r, ...args) => {
  const t = performance.now();
  const { status, stderr } = spawnSync(r.bin, args, { cwd: r.dir });
  if (status !== 0) throw new Error(r.name + ' ' + stderr);
  return performance.now() - t;
};
const save = ['snapshot', 'create', 's'];
const settle = async () => {
  await new Promise((d) => setTimeout(d, 2500));
  for (const r of racers) run(r, ...save);
};
const times = { version: {}, 'nothing changed': {}, '100 changed': {} };
const time = (kind, round, args) => {
  for (let i = 0; i < racers.length; i++) {
    const r = racers[(i + round) % racers.length];
    (times[kind][r.name] ??= []).push(run(r, ...args));
  }
};
try {
  for (const r of racers) run(r, ...save);
  await settle();
  for (let round = 0; round < ROUNDS; round++) {
    time('version', round, ['--version']);
    time('nothing changed', round, save);
    for (const r of racers) {
      const open = [];
      for (let i = 0; i < 100; i++)
        open.push(
          write(
            r.files[(i * 19 + round) % r.files.length],
            `// round ${round} ${i}\n`.repeat(40),
          ),
        );
      for (const fd of open) {
        fs.fsyncSync(fd);
        fs.closeSync(fd);
      }
    }
    time('100 changed', round, save);
    await settle();
  }
} finally {
  fs.rmSync(base, { recursive: true, force: true });
}
const middle = (list) => {
  const s = [...list].sort((a, b) => a - b);
  const h = s.length >> 1;
  return s.length % 2 ? s[h] : (s[h - 1] + s[h]) / 2;
};
for (const [kind, all] of Object.entries(times)) {
  console.log(kind);
  const first = all[racers[0].name];
  for (const { name } of racers) {
    const list = all[name];
    const ratios = list.map((ms, i) => ms / first[i]);
    const tries = Array.from({ length: 4000 }, () =>
      middle(
        ratios.map(() => ratios[Math.floor(Math.random() * ratios.length)]),
      ),
    ).sort((a, b) => a - b);
    console.log(
      `  ${name.padEnd(10)} ${middle(list)
        .toFixed(1)
        .padStart(7)} ms   x${middle(ratios).toFixed(2)} [${tries[100].toFixed(
        2,
      )}-${tries[3899].toFixed(2)}]  faster in ${
        ratios.filter((x) => x < 1).length
      }/${list.length}`,
    );
  }
}
