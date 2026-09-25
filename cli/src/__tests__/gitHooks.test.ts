import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { installGitHooks, uninstallGitHooks } from '../hooks/gitHooks';
import { useRealFileSystem } from './realFs';

/**
 * Hook installation, driven against a REAL repository.
 *
 * The module's whole job is to inspect and rewrite files in git's own hooks
 * directory, so a fake filesystem would only prove the test's own bookkeeping.
 * `useRealFileSystem()` un-stubs the `fs` calls the shared jest setup replaces,
 * and the fixture builds a throwaway repository exactly the way the comparison
 * and commit suites do.
 */

const MARKER = '# codelapse-managed-hook';
const HOOKS = ['pre-rebase', 'pre-merge-commit', 'pre-push'] as const;

const NODE_PATH = '/usr/bin/node';
const CLI_ENTRY = '/opt/codelapse/cli.js';

/** Run git in the fixture repository, failing the test if it fails. */
function git(cwd: string, ...args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

let root: string;

/** The path of a hook inside the hooks directory git itself resolves. */
function hookPath(hook: string): string {
  const dir = path.resolve(root, git(root, 'rev-parse', '--git-path', 'hooks'));
  return path.join(dir, hook);
}

function originalPath(hook: string): string {
  return `${hookPath(hook)}.codelapse-original`;
}

function read(file: string): string {
  return fs.readFileSync(file, 'utf8');
}

describe('git hook installation', () => {
  beforeEach(() => {
    useRealFileSystem();
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-githooks-'));
    // Assigned before the first git command so a setup failure still leaves a
    // root for afterEach to clean up.
    git(root, 'init', '--quiet', '--initial-branch=main');
  });

  afterEach(() => {
    if (root) {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('installs all three hooks with the marker, the recorded paths and the executable bit', () => {
    const results = installGitHooks(root, NODE_PATH, CLI_ENTRY);

    expect(results).toEqual([
      { hook: 'pre-rebase', action: 'installed' },
      { hook: 'pre-merge-commit', action: 'installed' },
      { hook: 'pre-push', action: 'installed' },
    ]);

    for (const hook of HOOKS) {
      const content = read(hookPath(hook));
      expect(content.split(/\r?\n/)[1]).toBe(MARKER);
      expect(content).toContain(`"${NODE_PATH}" "${CLI_ENTRY}"`);
      expect(content).toContain('exit 0');

      // Windows has no executable bit: chmod there only toggles the read-only
      // attribute and stat reports the same mode for every file. Assert the
      // bit where the platform tracks it, and writability elsewhere.
      if (process.platform === 'win32') {
        expect(fs.statSync(hookPath(hook)).mode & 0o200).not.toBe(0);
      } else {
        expect(fs.statSync(hookPath(hook)).mode & 0o111).not.toBe(0);
      }
    }
  });

  it('chains a pre-existing hook and restores it byte-for-byte on uninstall', () => {
    const existing = '#!/bin/sh\necho original hook\n';
    fs.writeFileSync(hookPath('pre-rebase'), existing);

    const results = installGitHooks(root, NODE_PATH, CLI_ENTRY);
    expect(results[0]).toEqual({ hook: 'pre-rebase', action: 'chained' });
    expect(read(originalPath('pre-rebase'))).toBe(existing);
    expect(read(hookPath('pre-rebase'))).toContain(
      'pre-rebase.codelapse-original',
    );

    const removed = uninstallGitHooks(root);
    expect(removed).toContainEqual({ hook: 'pre-rebase', action: 'removed' });
    expect(removed).toContainEqual({ hook: 'pre-rebase', action: 'restored' });
    expect(fs.existsSync(originalPath('pre-rebase'))).toBe(false);
    expect(read(hookPath('pre-rebase'))).toBe(existing);
  });

  it('reports upgraded on a second install without duplicating the saved original', () => {
    const existing = '#!/bin/sh\necho original hook\n';
    fs.writeFileSync(hookPath('pre-rebase'), existing);

    installGitHooks(root, NODE_PATH, CLI_ENTRY);
    const second = installGitHooks(root, NODE_PATH, CLI_ENTRY);

    expect(second).toEqual([
      { hook: 'pre-rebase', action: 'upgraded' },
      { hook: 'pre-merge-commit', action: 'upgraded' },
      { hook: 'pre-push', action: 'upgraded' },
    ]);
    // The chained original is left exactly as the first install saved it.
    expect(read(originalPath('pre-rebase'))).toBe(existing);
    expect(fs.existsSync(originalPath('pre-merge-commit'))).toBe(false);
    expect(fs.existsSync(originalPath('pre-push'))).toBe(false);
  });

  it('refuses when a foreign hook and its codelapse original both exist, before writing anything', () => {
    const foreign = '#!/bin/sh\necho foreign hook\n';
    const saved = '#!/bin/sh\necho previously saved\n';
    fs.writeFileSync(hookPath('pre-rebase'), foreign);
    fs.writeFileSync(originalPath('pre-rebase'), saved);

    expect(() => installGitHooks(root, NODE_PATH, CLI_ENTRY)).toThrow(
      /pre-rebase\.codelapse-original/,
    );

    // Validation happens before the first mutation, so neither file moved and
    // no other hook was written either.
    expect(read(hookPath('pre-rebase'))).toBe(foreign);
    expect(read(originalPath('pre-rebase'))).toBe(saved);
    expect(fs.existsSync(hookPath('pre-merge-commit'))).toBe(false);
    expect(fs.existsSync(hookPath('pre-push'))).toBe(false);
  });

  it('refuses when a hook is missing but its codelapse original remains', () => {
    const saved = '#!/bin/sh\necho previously saved\n';
    fs.writeFileSync(originalPath('pre-push'), saved);

    expect(() => installGitHooks(root, NODE_PATH, CLI_ENTRY)).toThrow(
      /pre-push\.codelapse-original/,
    );

    expect(read(originalPath('pre-push'))).toBe(saved);
    expect(fs.existsSync(hookPath('pre-rebase'))).toBe(false);
  });

  it('reports every hook unchanged when nothing is installed and never removes a foreign hook', () => {
    const foreign = '#!/bin/sh\necho not ours\n';
    fs.writeFileSync(hookPath('pre-push'), foreign);

    const results = uninstallGitHooks(root);

    expect(results).toEqual([
      { hook: 'pre-rebase', action: 'unchanged' },
      { hook: 'pre-merge-commit', action: 'unchanged' },
      { hook: 'pre-push', action: 'unchanged' },
    ]);
    expect(read(hookPath('pre-push'))).toBe(foreign);
  });
});
