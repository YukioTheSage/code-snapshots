import * as vscode from 'vscode';
import { findProgram } from './engine';
import { log } from './logger';
import type { SnapshotManager } from './snapshotManager';

/** The program the hooks of this workspace start, when they were made here. */
const PROGRAM_KEY = 'gitHooks.program';

interface HookResult {
  hook: string;
  action: string;
}

interface HooksContext {
  context: vscode.ExtensionContext;
  snapshotManager: SnapshotManager;
}

/** Registers the commands that add and remove the Git hooks. */
export function registerGitHooksCommands(deps: HooksContext): void {
  deps.context.subscriptions.push(
    vscode.commands.registerCommand('vscode-snapshots.installGitHooks', () =>
      changeHooks(deps, 'installGitHooks', 'installed', 'install'),
    ),
    vscode.commands.registerCommand('vscode-snapshots.uninstallGitHooks', () =>
      changeHooks(deps, 'uninstallGitHooks', 'removed', 'remove'),
    ),
  );
}

async function changeHooks(
  { context, snapshotManager }: HooksContext,
  method: 'installGitHooks' | 'uninstallGitHooks',
  done: string,
  verb: string,
): Promise<void> {
  if (!snapshotManager.getWorkspaceRoot()) {
    vscode.window.showErrorMessage(
      `Open a folder before you ${verb} Git hooks.`,
    );
    return;
  }
  try {
    const { results } = await snapshotManager.ask<{ results: HookResult[] }>(
      method,
    );
    await context.workspaceState.update(
      PROGRAM_KEY,
      method === 'installGitHooks' ? findProgram() : undefined,
    );
    const hooks = results.map(({ hook, action }) => `${hook} ${action}`);
    vscode.window.showInformationMessage(
      `Git hooks ${done}: ${hooks.join(', ')}.`,
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    vscode.window.showErrorMessage(`Could not ${verb} Git hooks: ${message}`);
  }
}

/**
 * Hooks name the program by its full path, and an update of the extension puts
 * it in a new folder. This points the hooks made here to the new one, and
 * leaves all others alone.
 */
export async function renewGitHooks(deps: HooksContext): Promise<void> {
  const { context, snapshotManager } = deps;
  const before = context.workspaceState.get<string>(PROGRAM_KEY);
  if (!before || !snapshotManager.getWorkspaceRoot()) {
    return;
  }
  try {
    const program = findProgram();
    if (program !== before) {
      await snapshotManager.ask('installGitHooks', { upgrade: true });
      await context.workspaceState.update(PROGRAM_KEY, program);
      log(`Git hooks now start ${program}`);
    }
  } catch (error) {
    log(`Could not renew the Git hooks: ${error}`);
  }
}
