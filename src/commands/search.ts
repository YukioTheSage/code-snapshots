import * as vscode from 'vscode';
import { isCancellationError } from '../utils/cancellation';
import { showDone } from '../ui/messages';
import { register, type CommandDependencies } from './context';

export function registerSearchCommands(deps: CommandDependencies): void {
  const { semanticSearchService, semanticSearchWebview, credentialsManager } =
    deps;
  register(deps, {
    searchSnapshots: [
      'Could not open the search',
      async () => {
        if (await isSearchOn()) {
          await semanticSearchWebview.show();
        }
      },
    ],
    indexForSemanticSearch: [
      'Could not prepare the search',
      async () => {
        try {
          if (await isSearchOn()) {
            await semanticSearchService.indexAllSnapshots();
          }
        } catch (error) {
          if (!isCancellationError(error)) {
            throw error;
          }
          showDone('Stopped');
        }
      },
    ],
    setSearchKey: [
      'Could not save the key',
      async () => {
        const key = await vscode.window.showInputBox({
          title: 'Set AI Search Key',
          prompt: 'Your Gemini API key. VS Code keeps it encrypted.',
          password: true,
          ignoreFocusOut: true,
        });
        if (key?.trim()) {
          await credentialsManager.setGeminiApiKey(key.trim());
          showDone('Key saved');
        }
      },
    ],
  });
}

/** Offers to turn the search on when the settings have it off. */
async function isSearchOn(): Promise<boolean> {
  const config = vscode.workspace.getConfiguration('vscode-snapshots');
  if (config.get<boolean>('semanticSearch.enabled', true)) {
    return true;
  }
  const choice = await vscode.window.showInformationMessage(
    'Searching snapshots is turned off in the settings.',
    'Turn On',
  );
  if (choice !== 'Turn On') {
    return false;
  }
  await config.update(
    'semanticSearch.enabled',
    true,
    vscode.ConfigurationTarget.Global,
  );
  return true;
}
