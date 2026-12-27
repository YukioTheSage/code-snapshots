/* eslint-disable @typescript-eslint/no-explicit-any */
import { MAX_JSON_PAYLOAD_BYTES } from '../../security/limits';
import { CliConnectorService } from '../cliConnectorService';
import * as vscode from 'vscode';

jest.mock('vscode');
jest.mock('../terminalApiService');

describe('server message buffer limit', () => {
  it('destroys a peer that never sends a newline', () => {
    (vscode.workspace as any).workspaceFolders = [];
    const service = new CliConnectorService(
      {} as never,
      {
        extension: { packageJSON: { version: '0.9.5' } },
        subscriptions: [],
      } as never,
      undefined,
      null,
    );
    const destroy = jest.fn();
    const socket = { destroy } as never;
    (service as any).socketBuffers = new Map();

    (service as any).handleSocketData(
      socket,
      Buffer.from('x'.repeat(MAX_JSON_PAYLOAD_BYTES + 1)),
    );

    expect(destroy).toHaveBeenCalled();
    service.dispose();
  });
});

describe('events for clients', () => {
  it('reach only the ones that have shown the key', async () => {
    (vscode.workspace as any).workspaceFolders = [];
    const service = new CliConnectorService(
      {} as never,
      {
        extension: { packageJSON: { version: '0.9.5' } },
        subscriptions: [],
      } as never,
      undefined,
      null,
    );
    const known = { write: jest.fn() };
    const stranger = { write: jest.fn() };
    (service as any).connections = new Set([known, stranger]);
    const token = (service as any).authToken;
    await (service as any).handleSocketData(
      known,
      Buffer.from(
        `${JSON.stringify({ method: 'authenticate', data: { token } })}\n`,
      ),
    );
    known.write.mockClear();

    service.broadcastEvent({ type: 'log', data: 'private' });

    expect(known.write).toHaveBeenCalledTimes(1);
    expect(stranger.write).not.toHaveBeenCalled();
    (service as any).connections.clear();
    service.dispose();
  });
});
