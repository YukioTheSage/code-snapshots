/* eslint-disable @typescript-eslint/no-explicit-any */
import { CliConnectorService } from '../cliConnectorService';
import { TerminalApiService } from '../terminalApiService';
import * as vscode from 'vscode';

jest.mock('vscode');
jest.mock('../terminalApiService');
jest.mock('../semanticSearchService');
jest.mock('../enhancedCodeChunker', () => ({
  EnhancedCodeChunker: jest.fn().mockImplementation(() => ({})),
}));
jest.mock('../queryProcessor');
jest.mock('../resultManager');
jest.mock('../qualityMetricsCalculator');

describe('CliConnectorService config methods', () => {
  let service: CliConnectorService;
  const askProgram = jest.fn();

  function dispatch(
    method: string,
    data: Record<string, unknown>,
  ): Promise<any> {
    return (service as any).handleCliRequest({
      id: 'config-request',
      method,
      data,
    });
  }

  function setInVsCode(values: Record<string, unknown>): void {
    (vscode.workspace as any).getConfiguration = jest.fn(() => ({
      inspect: (key: string) => ({ globalValue: values[key] }),
    }));
  }

  beforeEach(() => {
    (vscode.workspace as any).workspaceFolders = [{ uri: { fsPath: '/ws' } }];
    setInVsCode({});
    service = new CliConnectorService(
      { askProgram } as unknown as TerminalApiService,
      {
        extension: { packageJSON: { version: '0.9.5' } },
        subscriptions: [],
      } as any,
    );
  });

  afterEach(() => service.dispose());

  it('lets the program answer', async () => {
    askProgram.mockResolvedValue({ config: 7 });
    const { success, result } = await dispatch('getConfig', {
      key: 'maxSnapshots',
    });
    expect(success).toBe(true);
    expect(result).toMatchObject({ config: 7, value: 7 });
    await dispatch('exportConfig', { filePath: 'x.json' });
    expect(askProgram).toHaveBeenLastCalledWith('exportConfig', {
      filePath: 'x.json',
    });
  });

  it('says when a VS Code setting wins', async () => {
    setInVsCode({ maxSnapshots: 9 });
    askProgram.mockResolvedValue({ config: 7, value: 7 });
    expect(
      (await dispatch('getConfig', { key: 'maxSnapshots' })).result,
    ).toMatchObject({ config: 9, source: 'settings' });
    const { result } = await dispatch('setConfig', {
      key: 'maxSnapshots',
      value: 7,
    });
    expect(result.value).toBe(7);
    expect(result.warning).toContain('is explicitly set to 9');
  });

  it('passes on what is wrong', async () => {
    askProgram.mockRejectedValue(new Error('Unknown setting'));
    expect(await dispatch('setConfig', { key: 'x', value: 1 })).toMatchObject({
      success: false,
      error: 'Unknown setting',
    });
  });
});
