import * as vscode from 'vscode';
import type { ChangeNotifier } from '../changeNotifier';
import type { CredentialsManager } from '../services/credentialsManager';
import type { SemanticSearchService } from '../services/semanticSearchService';
import type { TerminalApiService } from '../services/terminalApiService';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import { toSnapshotPath } from '../snapshotManager';
import type { API as GitAPI } from '../types/git.d';
import type { SemanticSearchWebview } from '../ui/semanticSearchWebview';
import { showFailure } from '../ui/messages';
import { pickSnapshot } from '../ui/snapshotPicker';
import type { Copies } from '../ui/copies';
import type { SnapshotList } from '../ui/snapshotList';
import type { SnapshotPanel } from '../ui/snapshotPanel';

/** What the commands work with. */
export interface CommandDependencies {
  context: vscode.ExtensionContext;
  snapshotManager: SnapshotManager;
  list: SnapshotList;
  panel: SnapshotPanel;
  copies: Copies;
  changeNotifier: ChangeNotifier;
  gitApi: GitAPI | null;
  terminalApi: Pick<TerminalApiService, 'runDiagnostics'>;
  semanticSearchService: SemanticSearchService;
  semanticSearchWebview: SemanticSearchWebview;
  credentialsManager: CredentialsManager;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Handler = (...args: any[]) => unknown;

/**
 * Registers commands by the part of their name after "vscode-snapshots.". One
 * that fails says so, in a message that starts with what it could not do.
 */
export function register(
  { context }: Pick<CommandDependencies, 'context'>,
  commands: Record<string, [failure: string, run: Handler]>,
): void {
  for (const [name, [failure, run]] of Object.entries(commands)) {
    context.subscriptions.push(
      vscode.commands.registerCommand(
        `vscode-snapshots.${name}`,
        async (...args: unknown[]) => {
          try {
            return await run(...args);
          } catch (error) {
            showFailure(failure, error);
            return undefined;
          }
        },
      ),
    );
  }
}

/** A row of the list, or what other parts of the extension pass for one. */
export interface SnapshotArgument {
  snapshot?: Snapshot;
  snapshotId?: string;
}

/**
 * The snapshot a command is for: the row it was started from, or else one that
 * is picked now. So every command also works from the Command Palette.
 */
export async function snapshotFor(
  { snapshotManager }: Pick<CommandDependencies, 'snapshotManager'>,
  argument: SnapshotArgument | string | undefined,
  title: string,
): Promise<Snapshot | undefined> {
  const id =
    typeof argument === 'string'
      ? argument
      : argument?.snapshot?.id ?? argument?.snapshotId;
  if (id === undefined) {
    return await pickSnapshot(snapshotManager, title);
  }
  const snapshot = snapshotManager.getSnapshotById(id);
  if (!snapshot) {
    throw new Error('this snapshot does not exist anymore');
  }
  return snapshot;
}

export interface SnapshotFileArgument extends SnapshotArgument {
  relativePath?: string;
}

/** The path of a file as snapshots know it, or undefined outside the project. */
export function projectPath(
  { snapshotManager }: Pick<CommandDependencies, 'snapshotManager'>,
  uri: vscode.Uri | undefined,
): string | undefined {
  const root = snapshotManager.getWorkspaceRoot();
  if (!root || uri?.scheme !== 'file') {
    return undefined;
  }
  const file = toSnapshotPath(root, uri.fsPath);
  return file && !file.startsWith('../') && !/^[a-z]:/i.test(file)
    ? file
    : undefined;
}

/**
 * The file and the snapshot a command is for. The file is the one of the row,
 * or the given or open one, and then the snapshot is picked from those that
 * changed it: the others have the same text.
 */
export async function snapshotFileFor(
  deps: Pick<CommandDependencies, 'snapshotManager'>,
  argument: SnapshotFileArgument | vscode.Uri | undefined,
  title: string,
): Promise<{ snapshot: Snapshot; file: string } | undefined> {
  if (argument && 'relativePath' in argument && argument.relativePath) {
    const snapshot = await snapshotFor(deps, argument, title);
    return snapshot && { snapshot, file: argument.relativePath };
  }
  const uri =
    argument instanceof vscode.Uri
      ? argument
      : vscode.window.activeTextEditor?.document.uri;
  const file = projectPath(deps, uri);
  if (!file) {
    void vscode.window.showInformationMessage(
      'Open a file of this project first.',
    );
    return undefined;
  }
  const { snapshotManager } = deps;
  const changing = await snapshotManager.findSnapshotsChanging(
    (path) => path === file,
  );
  const candidates = snapshotManager
    .getSnapshots()
    .filter(
      ({ id, isSelective, selectedFiles }) =>
        changing.has(id) || (isSelective && selectedFiles?.includes(file)),
    );
  if (candidates.length === 0) {
    void vscode.window.showInformationMessage(`No snapshot has ${file}.`);
    return undefined;
  }
  const snapshot = await pickSnapshot(snapshotManager, title, candidates);
  return snapshot && { snapshot, file };
}
