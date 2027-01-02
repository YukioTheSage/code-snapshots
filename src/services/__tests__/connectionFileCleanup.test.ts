/* eslint-disable @typescript-eslint/no-explicit-any */
import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { initializeLogger, log } from '../../logger';
import { CliConnectorService } from '../cliConnectorService';

jest.mock('vscode');

describe('closing the window', () => {
  let root: string;
  let file: string;
  let service: CliConnectorService;

  beforeEach(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-close-'));
    file = path.join(root, '.vscode', 'codelapse-connection.json');
    (vscode.workspace as any).workspaceFolders = [{ uri: { fsPath: root } }];
    service = new CliConnectorService(
      {} as never,
      {
        extension: { packageJSON: { version: '0.10.0' } },
        subscriptions: [],
      } as never,
      undefined,
      null,
    );
    (service as any).authToken = 'mine';
    (service as any).socketPath = path.join(root, 'pipe');
    (service as any).createConnectionFile();
  });

  afterEach(() => {
    // The first test stops the clean-up half way, before the server closes.
    (service as any).chunkerConfigSubscription = undefined;
    service.dispose();
    fs.rmSync(root, { recursive: true, force: true });
  });

  it('removes the connection file even when nothing else can be cleaned up', () => {
    expect(fs.existsSync(file)).toBe(true);
    (service as any).chunkerConfigSubscription = {
      dispose: () => {
        throw new Error('Canceled');
      },
    };
    (vscode.workspace as any).workspaceFolders = undefined;
    expect(() => service.dispose()).toThrow('Canceled');
    expect(fs.existsSync(file)).toBe(false);
  });

  it('keeps the file of a window that opened the folder since', () => {
    fs.writeFileSync(file, JSON.stringify({ authToken: 'theirs' }));
    service.dispose();
    expect(fs.existsSync(file)).toBe(true);
  });

  it('writes the file again when the other window has closed', () => {
    fs.writeFileSync(file, JSON.stringify({ authToken: 'theirs' }));
    (service as any).restoreConnectionFile(false);
    const token = () => JSON.parse(fs.readFileSync(file, 'utf8')).authToken;
    expect(token()).toBe('theirs');
    fs.unlinkSync(file);
    (service as any).restoreConnectionFile(false);
    expect(token()).toBe('mine');
  });

  it('takes the file over when this window is the one in use', () => {
    fs.writeFileSync(file, JSON.stringify({ authToken: 'theirs' }));
    (service as any).restoreConnectionFile(true);
    expect(JSON.parse(fs.readFileSync(file, 'utf8')).authToken).toBe('mine');
  });

  it('does not bring back a folder that was deleted', () => {
    fs.rmSync(root, { recursive: true });
    (service as any).restoreConnectionFile(false);
    expect(fs.existsSync(root)).toBe(false);
  });

  it('is not shown by Git, also in a folder of the repository', async () => {
    const git = (...args: string[]) =>
      execFileSync('git', args, { cwd: root, encoding: 'utf8' });
    git('init', '-q');
    const inner = path.join(root, 'a folder', '.vscode', path.basename(file));
    fs.mkdirSync(path.dirname(inner), { recursive: true });
    fs.writeFileSync(inner, '{}');
    await (service as any).hideFromGit(inner);
    await (service as any).hideFromGit(file);
    expect(git('status', '--porcelain')).toBe('');
    const list = path.join(root, '.git', 'info', 'exclude');
    const lines = fs.readFileSync(list, 'utf8').split('\n');
    expect(lines.filter((line) => /codelapse/.test(line))).toHaveLength(1);
  });

  it('can log after the output channel is closed', () => {
    const nodeEnv = process.env.NODE_ENV;
    const closed = jest.spyOn(console, 'log').mockImplementation(() => {
      throw new Error('Canceled');
    });
    initializeLogger({ subscriptions: [] } as never);
    process.env.NODE_ENV = 'production';
    try {
      expect(() => log('closing')).not.toThrow();
      expect(closed).toHaveBeenCalled();
    } finally {
      process.env.NODE_ENV = nodeEnv;
      closed.mockRestore();
    }
  });
});
