/* eslint-disable @typescript-eslint/no-explicit-any */
import { getProgramSettings } from '../config';
import { resolveSetting } from '../configSource';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-settings-'));
const file = path.join(root, '.vscode', 'codelapse.json');
fs.mkdirSync(path.dirname(file));

afterAll(() => fs.rmSync(root, { recursive: true, force: true }));

describe('resolveSetting', () => {
  beforeEach(() => {
    (vscode.workspace as any).workspaceFolders = [
      { uri: vscode.Uri.file(root) },
    ];
    fs.writeFileSync(
      file,
      '{"maxSnapshots": 7, "git": {"addCommitInfo": false}}',
    );
  });

  it('prefers a setting the user explicitly set in VS Code', () => {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      get: (_k: string, fallback: unknown) => fallback,
      inspect: () => ({ workspaceValue: 12, globalValue: undefined }),
    }));

    expect(resolveSetting('maxSnapshots', 50)).toEqual({
      value: 12,
      source: 'settings',
    });
  });

  it('falls back to codelapse.json when VS Code has no explicit value', () => {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      get: (_k: string, fallback: unknown) => fallback,
      inspect: () => ({ workspaceValue: undefined, globalValue: undefined }),
    }));

    expect(resolveSetting('maxSnapshots', 50)).toEqual({
      value: 7,
      source: 'codelapse.json',
    });
  });

  it('uses the caller fallback when neither store has the key', () => {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      get: (_k: string, fallback: unknown) => fallback,
      inspect: () => ({ workspaceValue: undefined, globalValue: undefined }),
    }));

    expect(resolveSetting('snapshotLocation', '.snapshots')).toEqual({
      value: '.snapshots',
      source: 'default',
    });
  });
  it('reads nested keys, and survives a malformed shared file', () => {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      inspect: () => ({}),
    }));

    expect(resolveSetting('git.addCommitInfo', true).value).toBe(false);
    expect(resolveSetting('git.constructor', 'none').source).toBe('default');
    fs.writeFileSync(file, '{"maxSnapshots": ');
    expect(resolveSetting('maxSnapshots', 50)).toEqual({
      value: 50,
      source: 'default',
    });
  });

  it('gives the program only what is set in VS Code', () => {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      inspect: (key: string) =>
        key === 'maxSnapshots' ? { globalValue: 0 } : {},
    }));

    // Also an invalid value: the program says what is wrong with it.
    expect(JSON.parse(JSON.stringify(getProgramSettings()))).toEqual({
      maxSnapshots: 0,
      git: {},
    });
  });
});
