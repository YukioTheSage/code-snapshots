import * as vscode from 'vscode';
import type { CommandDependencies } from '../commands/context';
import { registerSearchCommands } from '../commands/search';
import { CancellationError } from '../utils/cancellation';

function harness(storedKey?: string) {
  const credentialsManager = {
    getGeminiApiKey: jest.fn().mockResolvedValue(storedKey),
    setGeminiApiKey: jest.fn().mockResolvedValue(undefined),
  };
  const semanticSearchService = {
    prepare: jest.fn().mockResolvedValue({ snapshots: 2, files: 5, read: 0 }),
  };
  const run: Record<string, () => Promise<unknown>> = {};
  (vscode.commands.registerCommand as jest.Mock).mockImplementation(
    (id: string, handler: () => Promise<unknown>) => {
      run[id.replace('vscode-snapshots.', '')] = handler;
      return { dispose: jest.fn() };
    },
  );
  registerSearchCommands({
    context: { subscriptions: [] },
    credentialsManager,
    semanticSearchService,
    semanticSearchWebview: { show: jest.fn() },
  } as unknown as CommandDependencies);
  return { run, credentialsManager, semanticSearchService };
}

const type = (text: string | undefined) =>
  (vscode.window.showInputBox as jest.Mock).mockResolvedValueOnce(text);

beforeEach(() => jest.clearAllMocks());

describe('Set AI Search Key', () => {
  it('stores a key', async () => {
    const { run, credentialsManager } = harness();
    type('new-key');
    await run.setSearchKey();
    expect(credentialsManager.setGeminiApiKey).toHaveBeenCalledWith('new-key');
  });

  it('removes the key when the box is left empty', async () => {
    const { run, credentialsManager } = harness('old-key');
    type('');
    await run.setSearchKey();
    expect(credentialsManager.setGeminiApiKey).toHaveBeenCalledWith('');
  });

  it('keeps the key when the box is closed', async () => {
    const { run, credentialsManager } = harness('old-key');
    type(undefined);
    await run.setSearchKey();
    expect(credentialsManager.setGeminiApiKey).not.toHaveBeenCalled();
  });
});

describe('Prepare Code Search', () => {
  it('says how many snapshots are ready', async () => {
    const { run } = harness();
    await run.indexForSemanticSearch();
    expect(vscode.window.setStatusBarMessage).toHaveBeenCalledWith(
      expect.stringContaining('2 snapshots are ready for search'),
      expect.any(Number),
    );
  });

  it('is quiet about being stopped, and names other failures', async () => {
    const { run, semanticSearchService } = harness();
    semanticSearchService.prepare.mockRejectedValueOnce(
      new CancellationError(),
    );
    await run.indexForSemanticSearch();
    expect(vscode.window.showErrorMessage).not.toHaveBeenCalled();
    semanticSearchService.prepare.mockRejectedValueOnce(new Error('no folder'));
    await run.indexForSemanticSearch();
    expect(vscode.window.showErrorMessage).toHaveBeenCalledWith(
      'Could not prepare the search: no folder',
      'Show Logs',
    );
  });
});
