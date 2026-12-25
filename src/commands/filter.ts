import * as vscode from 'vscode';
import { askForFilter } from '../ui/filterPicker';
import { NO_FILTER } from '../ui/snapshotFilter';
import { projectPath, register, type CommandDependencies } from './context';

export function registerFilterCommands(deps: CommandDependencies): void {
  const { snapshotManager, tree, view } = deps;
  const showOnlyChanged = (only: boolean) =>
    vscode.workspace
      .getConfiguration('vscode-snapshots')
      .update('showOnlyChangedFiles', only, vscode.ConfigurationTarget.Global);

  register(deps, {
    filterSnapshots: [
      'Could not filter the snapshots',
      async () => {
        const filter = await askForFilter(
          tree.getFilter(),
          snapshotManager.getSnapshots(),
          projectPath(deps, vscode.window.activeTextEditor?.document.uri),
        );
        if (filter) {
          tree.setFilter(filter);
          await view.focus();
        }
      },
    ],
    clearAllFilters: [
      'Could not clear the filter',
      () => tree.setFilter({ ...NO_FILTER }),
    ],
    showFileSnapshots: [
      'Could not show the snapshots of the file',
      async (uri?: vscode.Uri) => {
        const file = projectPath(
          deps,
          uri ?? vscode.window.activeTextEditor?.document.uri,
        );
        if (!file) {
          void vscode.window.showInformationMessage(
            'Open a file of this project first.',
          );
          return;
        }
        tree.setFilter({ ...NO_FILTER, file });
        await view.focus();
      },
    ],
    showAllFiles: ['Could not change the list', () => showOnlyChanged(false)],
    showOnlyChangedFiles: [
      'Could not change the list',
      () => showOnlyChanged(true),
    ],
  });
}
