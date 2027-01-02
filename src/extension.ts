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
import { SemanticSearchWebview } from './ui/semanticSearchWebview';
import { Copies, COPY_SCHEME } from './ui/copies';
import { SnapshotList } from './ui/snapshotList';
import { SnapshotPanel } from './ui/snapshotPanel';

/** Settings that the program works with. */
const PROGRAM_SETTINGS = [
  'snapshotLocation',
  'maxSnapshots',
  'maxSnapshotStoreBytes',
  'git.addCommitInfo',
];

/** Search is prepared this late, so it does not slow down the opening window. */
const PREPARE_SEARCH_DELAY_MS = 10_000;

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
  const list = new SnapshotList(snapshotManager);
  const copies = new Copies(snapshotManager);
  const panel = new SnapshotPanel(
    context.extensionUri,
    list,
    snapshotManager,
    copies,
  );
  const statusBarController = new StatusBarController(snapshotManager);
  const changeNotifier = new ChangeNotifier(
    context,
    snapshotManager,
    (unsavedSince) => statusBarController.setReminder(unsavedSince),
  );
  const editorDecorator = new EditorDecorator(snapshotManager);
  context.subscriptions.push(
    snapshotManager,
    list,
    copies,
    panel,
    statusBarController,
    changeNotifier,
    editorDecorator,
    new IntervalSnapshots(snapshotManager),
    vscode.workspace.registerTextDocumentContentProvider(
      'snapshot-diff',
      new SnapshotContentProvider(snapshotManager),
    ),
    vscode.workspace.registerTextDocumentContentProvider(
      COPY_SCHEME,
      copies.textsBefore,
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
  );
  const terminalApi = new TerminalApiService(
    snapshotManager,
    semanticSearchService,
  );

  const gitApi = await findingGit;
  const deps = {
    context,
    snapshotManager,
    list,
    panel,
    copies,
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
  void credentialsManager.forgetUnusedKey();
  const preparing = setTimeout(
    () => semanticSearchService.prepareInBackground(),
    PREPARE_SEARCH_DELAY_MS,
  );
  context.subscriptions.push({ dispose: () => clearTimeout(preparing) });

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
    testHooks: { list, snapshotManager, editorDecorator, statusBarController },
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
