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
            const { snapshots } = await semanticSearchService.prepare();
            showDone(
              `${snapshots} ${
                snapshots === 1 ? 'snapshot is' : 'snapshots are'
              } ready for search`,
            );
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
        const isSet = Boolean(await credentialsManager.getGeminiApiKey());
        const key = await vscode.window.showInputBox({
          title: 'Set AI Search Key',
          prompt: `Optional Gemini API key, for search by meaning. Your code and questions are then sent to Google. VS Code keeps the key encrypted.${
            isSet ? ' Leave it empty to remove the key you have.' : ''
          }`,
          password: true,
          ignoreFocusOut: true,
        });
        if (key?.trim()) {
          await credentialsManager.setGeminiApiKey(key);
          showDone('Key saved. Run "Prepare Code Search" to use it');
        } else if (key !== undefined && isSet) {
          await credentialsManager.setGeminiApiKey('');
          showDone('Key removed');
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
