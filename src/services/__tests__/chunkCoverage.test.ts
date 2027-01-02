import {
  ContextAwareChunkingStrategy,
  HierarchicalChunkingStrategy,
  SemanticChunkingStrategy,
} from '../chunkingStrategies';

const SCRIPT = `import fs from 'fs';
import { join } from 'path';

const LIMIT = 3;

export function read(name) {
  if (name) {
    return fs.readFileSync(name);
  }
  const found = search(name);
  return found;
}

for (const name of process.argv) {
  console.log(read(join('.', name)));
}

export class Store {
  get(key) {
    if (!key) {
      return undefined;
    }
    return this.all[key];
  }
}

process.exitCode = LIMIT;
`;

const PYTHON = `import os

LIMIT = 3

def first(name):
    return name

async def second(name):
    return await first(name)

print(first(os.getcwd()), LIMIT)
`;

const C = `#include <stdio.h>

/*
 * Adds.
 */
int add(int a, int b) {
  return a + b;
}
`;

describe.each([
  ['semantic', new SemanticChunkingStrategy()],
  ['hierarchical', new HierarchicalChunkingStrategy()],
  ['context-aware', new ContextAwareChunkingStrategy()],
])('the %s strategy', (_name, strategy) => {
  it.each([
    ['a.js', SCRIPT],
    ['a.py', PYTHON],
    ['a.c', C],
  ])('has every line of code of %s in a part', async (file, code) => {
    const chunks = await strategy.chunk(code, file, 'snapshot-1');
    const all = chunks.map(({ content }) => content).join('\n');
    // Comments alone can be left out.
    const missing = code
      .split('\n')
      .filter((line) => /^\s*[^\s/*]/.test(line) && !all.includes(line));
    expect(missing).toEqual([]);
    expect(chunks.every(({ content }) => content.trim())).toBe(true);
  });
});
