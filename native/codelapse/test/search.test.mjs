// Search without VS Code.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { workspace } from './engine.mjs';

const CART = `import { Item } from './item';

export class Cart {
  private items: Item[] = [];

  add(item: Item) {
    this.items.push(item);
  }

  /** What the customer has to pay. */
  computeTotal(): number {
    return this.items.reduce((sum, item) => sum + item.price, 0);
  }
}
`;
const LOGIN = `def check_password(user, password):
    """Compares the hash of a password with the stored one."""
    return hash_of(password) == user.password_hash
`;

function shop(t) {
  const w = workspace(t);
  w.write('src/cart.ts', CART);
  w.write('auth/login.py', LOGIN);
  w.write('README.md', '# Shop\n\nSells things.\n');
  w.save = (description) => w.ok('snapshot', 'create', description).snapshot;
  w.find = (query, ...options) =>
    w.ok('search', 'query', query, ...options).results;
  w.index = w.path('.snapshots/store/search');
  return w;
}
const api = (w, method, data) =>
  w.ok('api', method, '-d', JSON.stringify(data)).result;

test('finds code by its words, its names and its language', (t) => {
  const w = shop(t);
  const { id } = w.save('first');
  const [best] = w.find('how is the total of the cart computed');
  assert.equal(best.filePath, 'src/cart.ts');
  assert.equal(best.snapshotId, id);
  assert.equal(best.language, 'typescript');
  assert.equal(best.isGone, false);
  const lines = CART.split('\n').slice(best.startLine - 1, best.endLine);
  assert.equal(best.content.trimEnd(), lines.join('\n').trimEnd());
  assert.ok(best.score > 0 && best.score <= 1);

  assert.equal(w.find('checkPassword')[0].filePath, 'auth/login.py');
  assert.equal(w.find('comparing passwords')[0].filePath, 'auth/login.py');
  assert.deepEqual(w.find('password', '--languages', 'typescript'), []);
  assert.deepEqual(w.find('zebra'), []);
  assert.equal(w.find('cart password', '--limit', '1').length, 1);
  assert.match(w.run(['search', 'query', 'x', '-t', '7']).out.error, /0 to 1/);
  assert.equal(w.run(['search', 'query', ' ']).code, 1);
});

test('code in many snapshots is found once, in its newest version', (t) => {
  const w = shop(t);
  const old = w.save('first');
  w.write('src/cart.ts', CART.replace('sum + item.price', 'sum + item.cost'));
  w.save('second');
  fs.rmSync(w.path('auth/login.py'));
  const newest = w.save('third');

  const totals = w.find('computeTotal');
  assert.equal(totals.filter((r) => r.filePath === 'src/cart.ts').length, 1);
  assert.equal(totals[0].snapshotId, newest.id);
  assert.match(totals[0].content, /item\.cost/);

  const [gone] = w.find('check_password');
  assert.equal(gone.isGone, true);
  assert.equal(gone.snapshotDescription, 'second');

  const [first] = w.find('computeTotal', '--snapshots', old.id);
  assert.match(first.content, /item\.price/);
  assert.equal(w.run(['search', 'query', 'x', '--snapshots', 'no']).code, 1);
});

test('a missing or damaged index is made again', (t) => {
  const w = shop(t);
  w.save('first');
  assert.equal(w.ok('search', 'index').indexing.filesAdded, 4);
  assert.equal(w.ok('search', 'index').indexing.filesAdded, 0);
  const expected = w.find('password');
  for (const name of fs.readdirSync(w.index)) {
    fs.writeFileSync(path.join(w.index, name), 'broken');
    assert.deepEqual(w.find('password'), expected, name);
  }
  fs.rmSync(w.index, { recursive: true });
  assert.deepEqual(w.find('password'), expected);
  assert.equal(w.ok('diagnostics', 'run').success, true);
});

test('every way to search works without VS Code', (t) => {
  const w = shop(t);
  w.save('first');
  const file = (results) => results[0].filePath;
  const behavior = w.ok('search', 'behavioral', 'compares a password hash');
  assert.equal(file(behavior.results), 'auth/login.py');
  const pattern = w.ok('search-enhanced', 'pattern', 'cart');
  assert.equal(file(pattern.results.results), 'src/cart.ts');
  assert.equal(
    file(api(w, 'searchSnapshots', { query: 'cart' })),
    'src/cart.ts',
  );

  w.write('q.json', '[{"query":"password"},{"query":""}]');
  const batch = w.ok('search', 'batch', 'q.json');
  assert.equal(batch.summary.successfulQueries, 1);
  assert.equal(batch.summary.failedQueries, 1);
  assert.equal(
    file(batch.batchResults.results[0].result.results),
    'auth/login.py',
  );

  const judged = w.run(['search', 'query', 'cart', '--quality-min', '50']);
  assert.match(judged.out.error, /VS Code/);
});

test('vectors of an AI model are kept once and change the order', (t) => {
  const w = shop(t);
  w.save('first');
  const model = 'test/model 1';
  const unread = api(w, 'getPiecesWithoutVector', { model });
  assert.equal(unread.total, 4);
  const encode = (numbers) =>
    Buffer.from(new Float32Array(numbers).buffer).toString('base64');
  const vector = ({ path }) =>
    encode(path.endsWith('.md') ? [0, 1, 0.1] : [1, 0, 0]);
  api(w, 'saveVectors', {
    model,
    keys: unread.pieces.map(({ key }) => key),
    vectors: unread.pieces.map(vector),
  });
  assert.equal(api(w, 'getPiecesWithoutVector', { model }).total, 0);
  assert.equal(api(w, 'getPiecesWithoutVector', { model: 'b' }).total, 4);

  const ask = { query: 'zebra', model, vector: encode([0, 2, 0]) };
  const { results, metadata } = api(w, 'searchCode', ask);
  assert.equal(metadata.byMeaning, true);
  assert.ok(metadata.languages.includes('markdown'));
  assert.equal(results[0].filePath, 'README.md');
  assert.ok(results[0].score > 0.9);

  // Only what is new has to be read by the model.
  w.write('new.ts', 'export const answer = 42;\n');
  w.save('second');
  assert.equal(api(w, 'getPiecesWithoutVector', { model }).total, 1);
  for (const wrong of ['AAA', encode([0, 0, 0])]) {
    const data = JSON.stringify({
      model,
      keys: ['0'.repeat(32)],
      vectors: [wrong],
    });
    assert.equal(w.run(['api', 'saveVectors', '-d', data]).code, 1);
  }
});
