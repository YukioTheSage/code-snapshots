import * as vscode from 'vscode';
import { ChangeNotifier } from './changeNotifier';
import { registerCommands } from './commands';
import { getProgramSettings } from './config';
import { EditorDecorator } from './editorDecorator';
import { ProgramEngine } from './engine';
import { renewGitHooks } from './gitHooks';
import { IntervalSnapshots } from './intervalSnapshots';
import { initializeLogger, log } from './logger';
import { CliConnectorService } from './services/cliConnectorService';
import { CredentialsManager } from './services/credentialsManager';
import { SemanticSearchService } from './services/semanticSearchService';
import { TerminalApiService } from './services/terminalApiService';
import { SnapshotContentProvider } from './snapshotContentProvider';
import { SnapshotManager } from './snapshotManager';
import { StatusBarController } from './statusBarController';
import { addCommandToTerminals } from './terminalCommand';
import type { API as GitAPI, GitExtension } from './types/git.d';
import { ChangeDecorations } from './ui/changeDecorations';
import { SemanticSearchWebview } from './ui/semanticSearchWebview';
import { SnapshotTree } from './ui/snapshotTree';
import { SnapshotView } from './ui/snapshotView';

/** Settings that the program works with. */
const PROGRAM_SETTINGS = [
  'snapshotLocation',
  'maxSnapshots',
  'maxSnapshotStoreBytes',
  'git.addCommitInfo',
];

/** Indexing waits this long, so it does not slow down the opening window. */
const AUTO_INDEX_DELAY_MS = 10_000;

export async function activate(
  context: vscode.ExtensionContext,
): Promise<void> {
  initializeLogger(context);
  log('CodeLapse starts');
  try {
    await start(context);
    log('CodeLapse is ready');
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    log(`CodeLapse could not start: ${(error as Error)?.stack ?? reason}`);
    void vscode.window.showErrorMessage(`CodeLapse could not start: ${reason}`);
  }
}

async function start(context: vscode.ExtensionContext): Promise<void> {
  // Git can take a while. The snapshots do not have to wait for it.
  const findingGit = findGitApi();

  const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  const snapshotManager = new SnapshotManager(
    root ? new ProgramEngine(root, getProgramSettings) : null,
  );
  const tree = new SnapshotTree(snapshotManager);
  const view = new SnapshotView(tree, snapshotManager);
  const statusBarController = new StatusBarController(snapshotManager);
  const changeNotifier = new ChangeNotifier(
    context,
    snapshotManager,
    (unsavedSince) => statusBarController.setReminder(unsavedSince),
  );
  const editorDecorator = new EditorDecorator(snapshotManager);
  context.subscriptions.push(
    snapshotManager,
    tree,
    view,
    statusBarController,
    changeNotifier,
    editorDecorator,
    new IntervalSnapshots(snapshotManager),
    vscode.window.registerFileDecorationProvider(new ChangeDecorations()),
    vscode.workspace.registerTextDocumentContentProvider(
      'snapshot-diff',
      new SnapshotContentProvider(snapshotManager),
    ),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (
        PROGRAM_SETTINGS.some((key) =>
          event.affectsConfiguration(`vscode-snapshots.${key}`),
        )
      ) {
        void useChangedSettings(snapshotManager);
      }
    }),
  );

  const credentialsManager = new CredentialsManager(context);
  const semanticSearchService = new SemanticSearchService(
    snapshotManager,
    credentialsManager,
    context,
  );
  snapshotManager.setSemanticSearchService(semanticSearchService);
  const terminalApi = new TerminalApiService(
    snapshotManager,
    semanticSearchService,
  );

  const gitApi = await findingGit;
  const deps = {
    context,
    snapshotManager,
    tree,
    view,
    changeNotifier,
    gitApi,
    terminalApi,
    semanticSearchService,
    semanticSearchWebview: new SemanticSearchWebview(
      context,
      semanticSearchService,
    ),
    credentialsManager,
  };
  context.subscriptions.push(
    semanticSearchService,
    new CliConnectorService(
      terminalApi,
      context,
      semanticSearchService,
      gitApi,
    ),
  );
  registerCommands(deps);
  addCommandToTerminals(context);
  void renewGitHooks(deps);
  indexLater(context, semanticSearchService);

  const api = {
    snapshotManager,
    terminalApi,
    getSnapshots: () => terminalApi.getSnapshots(),
    takeSnapshot: (
      options: Parameters<TerminalApiService['takeSnapshot']>[0],
    ) => terminalApi.takeSnapshot(options),
    restoreSnapshot: (
      id: string,
      options?: Parameters<TerminalApiService['restoreSnapshot']>[1],
    ) => terminalApi.restoreSnapshot(id, options),
    deleteSnapshot: (id: string, options?: { skipConfirm?: boolean }) =>
      terminalApi.deleteSnapshot(id, options),
    searchSnapshots: (
      query: string,
      options?: Parameters<TerminalApiService['searchSnapshots']>[1],
    ) => terminalApi.searchSnapshots(query, options),
    /** For the tests in the editor, which have no other way to these. */
    testHooks: { tree, snapshotManager, editorDecorator, statusBarController },
  };
  context.subscriptions.push(
    vscode.commands.registerCommand('vscode-snapshots.getApi', () => api),
  );
}

async function useChangedSettings(manager: SnapshotManager): Promise<void> {
  try {
    await manager.reloadSettings();
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    log(`Could not use the changed settings: ${reason}`);
    void vscode.window.showErrorMessage(
      `CodeLapse could not use the changed settings: ${reason}`,
    );
  }
}

function indexLater(
  context: vscode.ExtensionContext,
  search: SemanticSearchService,
): void {
  const isWanted = vscode.workspace
    .getConfiguration('vscode-snapshots')
    .get<boolean>('semanticSearch.autoIndex', false);
  if (isWanted) {
    const timer = setTimeout(() => {
      search
        .indexAllSnapshots()
        .catch((error) => log(`Automatic indexing failed: ${error}`));
    }, AUTO_INDEX_DELAY_MS);
    context.subscriptions.push({ dispose: () => clearTimeout(timer) });
  }
}

/** Null when there is none, and what needs Git is not available then. */
async function findGitApi(): Promise<GitAPI | null> {
  try {
    const extension =
      vscode.extensions.getExtension<GitExtension>('vscode.git');
    if (!extension) {
      log('Git extension not found.');
      return null;
    }
    if (!extension.isActive) {
      await extension.activate();
    }
    return extension.exports.getAPI(1);
  } catch (error) {
    log(`Could not use the Git extension: ${error}`);
    return null;
  }
}
