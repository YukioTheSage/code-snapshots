import * as vscode from 'vscode';
import { isInteractiveUiDisabled } from '../headless';
import { log, showOutputChannel } from '../logger';
import { manageAutoSnapshots } from '../ui/autoSnapshotsPicker';
import { count } from '../ui/describeSnapshot';
import { register, type CommandDependencies } from './context';

export function registerHelpCommands(deps: CommandDependencies): void {
  const extensionId = deps.context.extension?.id;
  register(deps, {
    manageAutoSnapshotRules: [
      'Could not change the automatic snapshots',
      manageAutoSnapshots,
    ],
    openSettings: [
      'Could not open the settings',
      () =>
        vscode.commands.executeCommand(
          'workbench.action.openSettings',
          `@ext:${extensionId}`,
        ),
    ],
    gettingStarted: [
      'Could not open the introduction',
      () =>
        vscode.commands.executeCommand(
          'workbench.action.openWalkthrough',
          `${extensionId}#codelapse`,
        ),
    ],
    showLogs: ['Could not show the logs', showOutputChannel],
    diagnostics: ['Could not check the snapshots', () => check(deps)],
  });
}

async function check({ terminalApi }: CommandDependencies): Promise<void> {
  const report = await vscode.window.withProgress(
    {
      location: vscode.ProgressLocation.Notification,
      title: 'Checking every file in every snapshot',
    },
    () => terminalApi.runDiagnostics(),
  );
  log(`Check of the snapshots: ${JSON.stringify(report, null, 2)}`);
  if (isInteractiveUiDisabled()) {
    return;
  }
  const { snapshotCount } = report.store;
  const problems = report.checks.filter(({ ok }) => !ok);
  const choice = report.healthy
    ? await vscode.window.showInformationMessage(
        `${count(snapshotCount, 'snapshot')} checked. No problems found.`,
      )
    : await vscode.window.showWarningMessage(
        `Problems found: ${problems
          .map(({ name, detail }) => `${name} (${detail})`)
          .join(', ')}`,
        'Show Logs',
      );
  if (choice) {
    showOutputChannel();
  }
}
