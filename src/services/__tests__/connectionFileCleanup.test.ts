/* eslint-disable @typescript-eslint/no-explicit-any */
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
