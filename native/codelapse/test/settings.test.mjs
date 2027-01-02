// The config commands.

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { today, windows, workspace } from './engine.mjs';

const check = (name, body) => test(name, (t) => body(workspace(t), t));
const FILE = '.vscode/codelapse.json';
const file = (w) => JSON.parse(w.read(FILE));
const fails = (w, ...args) => {
  const { code, out } = w.run(args);
  assert.equal(code, 1);
  assert.equal(out.success, false);
  return out.error;
};

check('the default limit is the one the extension shows', (w) => {
  const manifest = new URL('../../../package.json', import.meta.url);
  const { configuration } = JSON.parse(fs.readFileSync(manifest)).contributes;
  const name = 'vscode-snapshots.maxSnapshots';
  const shown = configuration.find((group) => name in group.properties)
    .properties[name];
  const limit = () => w.ok('config', 'get', 'maxSnapshots').config;
  assert.equal(limit(), shown.default);
  // One that somebody set stays.
  w.config({ maxSnapshots: 50 });
  assert.equal(limit(), 50);
});

check('set changes one key and nothing else in the file', (w) => {
  const text =
    '{\n  "theirs": {"b": 1.50, "a": []},\n  "maxSnapshots": 9,\n  "git": {"x": 1}\n}';
  w.write(FILE, text);
  const answer = w.ok('config', 'set', 'git.addCommitInfo', 'false');
  assert.deepEqual(answer, {
    success: true,
    key: 'git.addCommitInfo',
    value: false,
    message: 'Configuration updated successfully',
  });
  assert.equal(
    w.read(FILE),
    `{
  "theirs": {
    "b": 1.50,
    "a": []
  },
  "maxSnapshots": 9,
  "git": {
    "x": 1,
    "addCommitInfo": false
  }
}
`,
  );
  assert.deepEqual(w.ok('config', 'get', 'maxSnapshots'), {
    success: true,
    config: 9,
    key: 'maxSnapshots',
  });
});

check('nothing from the environment is written to the file', (w) => {
  w.env = { GEMINI_API_KEY: 'key-1', CODELAPSE_MAX_SNAPSHOTS: '3' };
  const settings = w.ok('config', 'get').config;
  assert.equal(settings.semanticSearch.apiKey, 'key-1');
  assert.equal(settings.maxSnapshots, 3);
  const { warning } = w.ok('config', 'set', 'maxSnapshots', '8');
  assert.match(warning, /CODELAPSE_MAX_SNAPSHOTS/);
  assert.deepEqual(file(w), { maxSnapshots: 8 });
  w.ok('config', 'reset', 'maxSnapshots');
  assert.deepEqual(file(w), {});
  w.ok('config', 'reset');
  w.ok('config', 'export', 'out.json');
  assert.doesNotMatch(w.read('out.json') + w.read(FILE), /key-1/);
});

check('wrong values are refused and nothing is written', (w) => {
  const set = (...args) => fails(w, 'config', 'set', ...args);
  assert.equal(
    set('maxSnapshots', 'abc'),
    'Configuration key "maxSnapshots" expects number, received string',
  );
  assert.match(set('maxSnapshots', '0'), /maxSnapshots must be at least 1/);
  assert.match(set('maxSnapshots', '1.5'), /whole number/);
  assert.match(set('snapshotLocation', '../x'), /inside the workspace/);
  assert.match(set('snapshotLocation', '.git/x'), /inside Git's own folder/);
  assert.match(set('snapshotLocation', ''), /must not be empty/);
  assert.match(set('git', '{"addCommitInfo":1}'), /expects boolean/);
  assert.match(set('git', '{"addCommitInfo":'), /Invalid JSON value/);
  assert.match(
    set('autoSnapshot.rules', '[{"pattern":"a","intervalMinutes":0}]'),
    /autoSnapshot.rules\[0\].intervalMinutes must be at least 1/,
  );
  assert.equal(
    set('nope', '1'),
    'Invalid configuration key path "nope". Use "codelapse config list" to view valid keys.',
  );
  assert.equal(w.exists(FILE), false);
});

check('text stays text, also when it looks like a number', (w) => {
  assert.equal(
    w.ok('config', 'set', 'semanticSearch.provider', '123').value,
    '123',
  );
  assert.deepEqual(file(w), { semanticSearch: { provider: '123' } });
});

check('a wrong setting stops other commands and can be put right', (w) => {
  w.config({ maxSnapshots: 0, git: { addCommitInfo: 'yes' } });
  assert.match(fails(w, 'snapshot', 'create'), /maxSnapshots must be at least/);
  const { isValid, errors } = w.ok('config', 'validate');
  assert.equal(isValid, false);
  assert.equal(errors.length, 2);
  w.ok('config', 'set', 'maxSnapshots', '5');
  w.ok('config', 'reset', 'git');
  assert.equal(w.ok('config', 'validate').isValid, true);
  w.create();
});

check('a file that is not JSON is never replaced', (w) => {
  w.write(FILE, '{\n  "maxSnapshots": 5,\n}');
  assert.match(fails(w, 'config', 'set', 'maxSnapshots', '6'), /line 3/);
  assert.match(fails(w, 'config', 'reset'), /not valid JSON/);
  assert.equal(w.ok('config', 'validate').isValid, false);
  assert.equal(w.read(FILE), '{\n  "maxSnapshots": 5,\n}');
});

check('unknown keys are kept, and named by validate', (w) => {
  w.config({ maxSnapshot: 5, git: { addInfo: true } });
  const { isValid, warnings } = w.ok('config', 'validate');
  assert.equal(isValid, true);
  assert.deepEqual(warnings, [
    'Unknown configuration key "maxSnapshot"',
    'Unknown configuration key "git.addInfo"',
  ]);
  w.ok('config', 'reset');
  assert.deepEqual(file(w), { maxSnapshot: 5, git: { addInfo: true } });
});

check('export and import', (w) => {
  w.config({
    maxSnapshots: 5,
    git: { addCommitInfo: false },
    semanticSearch: { apiKey: 'key-1' },
    deploy: { accessToken: 't-1' },
  });
  w.ok('config', 'export', 'saved/out.json');
  const saved = JSON.parse(w.read('saved/out.json'));
  assert.equal(saved.semanticSearch.apiKey, undefined);
  assert.equal(saved.deploy.accessToken, '[REDACTED]');

  w.write('part.json', '{"git":{"addCommitInfo":true},"other":1}');
  const merged = w.ok('config', 'import', 'part.json', '--merge');
  assert.deepEqual(merged.importedKeys, ['git.addCommitInfo']);
  assert.match(merged.warning, /other/);
  assert.equal(file(w).maxSnapshots, 5);
  assert.equal(file(w).git.addCommitInfo, true);

  w.ok('config', 'import', 'part.json');
  assert.equal(file(w).maxSnapshots, undefined);
  assert.equal(file(w).deploy.accessToken, 't-1');

  const before = w.read(FILE);
  w.write('bad.json', '{"maxSnapshots":-1}');
  fails(w, 'config', 'import', 'bad.json');
  fails(w, 'config', 'import', '../bad.json');
  fails(w, 'config', 'export', '../bad.json');
  assert.equal(w.read(FILE), before);
});

test('the file keeps its permissions', { skip: windows }, (t) => {
  const w = workspace(t);
  w.config({});
  fs.chmodSync(w.path(FILE), 0o600);
  w.ok('config', 'set', 'semanticSearch.apiKey', 'k');
  assert.equal(fs.statSync(w.path(FILE)).mode & 0o777, 0o600);
});

test(
  "the answers have the shape of today's",
  { skip: !today && 'CODELAPSE_CLI is not set' },
  (t) => {
    const mine = workspace(t);
    const theirs = workspace(t, today);
    const same = (...args) => {
      const [a, b] = [mine, theirs].map((w) => w.run([...args, '--json']).out);
      // This key is new.
      if (a.schema) {
        delete a.schema.maxFileBytes;
        a.availableKeys = a.availableKeys.filter((k) => k !== 'maxFileBytes');
      }
      delete a.config?.maxFileBytes;
      delete a.resetValues?.maxFileBytes;
      delete b.filePath;
      delete a.filePath;
      assert.deepEqual(a, b, args.join(' '));
    };
    same('config', 'list');
    same('config', 'get');
    same('config', 'get', 'git');
    same('config', 'get', 'nope');
    same('config', 'set', 'maxSnapshots', '7');
    same('config', 'get', 'maxSnapshots');
    same('config', 'set', 'git', '{"addCommitInfo":false}');
    same('config', 'validate');
    same('config', 'export', 'out.json');
    same('config', 'reset', 'maxSnapshots');
    same('config', 'reset');
  },
);
