import * as vscode from 'vscode';
import { ProgramEngine } from './engine';
import { SnapshotManager } from './snapshotManager';
import { SnapshotQuickPick } from './ui/quickPick'; // Import new QuickPick UI
import { SnapshotTreeDataProvider, SnapshotType } from './ui/treeView';
import { FilterStatusBar } from './ui/filterStatusBar';
import { WelcomeView } from './ui/welcomeView';
import { ConfigTreeDataProvider } from './ui/configTreeView';

import { StatusBarController } from './statusBarController';
import { EditorDecorator } from './editorDecorator'; // Import the new decorator
import { initializeLogger, log } from './logger';
import { SnapshotContentProvider } from './snapshotContentProvider'; // Import the new provider
import { registerCommands, CommandDependencies } from './commands'; // Import the new command registration function and interface
import { ChangeNotifier } from './changeNotifier'; // Import the new notifier class
import { GitExtension, API as GitAPI } from './types/git.d'; // Import Git API types
import { renewGitHooks } from './gitHooks';
import { addCommandToTerminals } from './terminalCommand';
import { getProgramSettings, getUxSettings } from './config';
import { CredentialsManager } from './services/credentialsManager';
import { SemanticSearchService } from './services/semanticSearchService';
import { SemanticSearchWebview } from './ui/semanticSearchWebview';
import { TerminalApiService } from './services/terminalApiService';
import { CliConnectorService } from './services/cliConnectorService';

// --- Snapshot Content Provider Removed ---
// The class definition previously here has been moved to src/snapshotContentProvider.ts
// --- End Snapshot Content Provider Removed ---

export async function activate(context: vscode.ExtensionContext) {
  // Make activate async
  // Initialize logger first
  initializeLogger(context);
  log('CodeLapse extension is activating...'); // Use logger

  try {
    // The Git extension can take a while. The snapshots do not have to wait.
    const gitExtension = findGitApi();

    // Create a status bar item to show extension status
    const statusBarItem = vscode.window.createStatusBarItem(
      vscode.StatusBarAlignment.Left,
      100,
    );
    statusBarItem.text = '$(loading~spin) CodeLapse activating...';
    statusBarItem.tooltip = 'CodeLapse extension is activating';
    statusBarItem.show();
    context.subscriptions.push(statusBarItem);

    // Initialize core components
    log('Initializing SnapshotManager...'); // Use logger
    const workspaceRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    const snapshotManager = new SnapshotManager(
      workspaceRoot
        ? new ProgramEngine(workspaceRoot, getProgramSettings)
        : null,
    );
    context.subscriptions.push(
      snapshotManager,
      vscode.workspace.onDidChangeConfiguration((event) => {
        const changed = [
          'snapshotLocation',
          'maxSnapshots',
          'maxSnapshotStoreBytes',
          'git.addCommitInfo',
        ].some((key) => event.affectsConfiguration(`vscode-snapshots.${key}`));
        if (changed) {
          snapshotManager.reloadSettings().catch((error) => {
            const message =
              error instanceof Error ? error.message : String(error);
            log(`Could not use the changed settings: ${message}`);
            vscode.window.showErrorMessage(
              `CodeLapse could not use the changed settings: ${message}`,
            );
          });
        }
      }),
    );
    log('Initializing StatusBarController...'); // Use logger
    const statusBarController = new StatusBarController(snapshotManager);

    log('Initializing SnapshotQuickPick...'); // Use logger
    const snapshotQuickPick = new SnapshotQuickPick(snapshotManager);

    // Initialize Change Notifier
    log('Initializing ChangeNotifier...');
    const changeNotifier = new ChangeNotifier(context, snapshotManager);
    context.subscriptions.push(changeNotifier); // Add notifier to subscriptions for disposal
    log('ChangeNotifier initialized.');

    // Initialize Editor Decorator
    log('Initializing EditorDecorator...');
    const editorDecorator = new EditorDecorator(snapshotManager);
    context.subscriptions.push(editorDecorator); // Add decorator to subscriptions for disposal
    log('EditorDecorator initialized.');

    // Register the Tree View for Snapshots
    log('Registering Snapshot Tree View...');
    // Create tree data providers with different filter types
    const manualSnapshotTreeDataProvider = new SnapshotTreeDataProvider(
      snapshotManager,
      SnapshotType.MANUAL,
    );

    const autoSnapshotTreeDataProvider = new SnapshotTreeDataProvider(
      snapshotManager,
      SnapshotType.AUTO,
    );

    // Register manual snapshots tree view (upper view)
    const manualTreeView = vscode.window.registerTreeDataProvider(
      'manualSnapshotHistoryView',
      manualSnapshotTreeDataProvider,
    );
    context.subscriptions.push(manualTreeView);

    // Register auto snapshots tree view (lower view)
    const autoTreeView = vscode.window.registerTreeDataProvider(
      'autoSnapshotHistoryView',
      autoSnapshotTreeDataProvider,
    );
    context.subscriptions.push(autoTreeView);

    log('Snapshot Tree Views registered successfully');

    log('Initializing Filter Status Bars...');
    const manualFilterStatusBar = new FilterStatusBar(
      manualSnapshotTreeDataProvider,
      'My Snapshots',
    );

    const autoFilterStatusBar = new FilterStatusBar(
      autoSnapshotTreeDataProvider,
      'Auto Snapshots',
    );

    // Both status bars and both tree providers are Disposable, so they are
    // registered directly. The manual `{ dispose: () => x.dispose() }` wrappers
    // this replaces were the only disposal the tree providers ever had -- and
    // they had none, so their listeners outlived them.
    context.subscriptions.push(
      manualFilterStatusBar,
      autoFilterStatusBar,
      manualSnapshotTreeDataProvider,
      autoSnapshotTreeDataProvider,
    );
    log('Filter Status Bars initialized.');

    // Register the Snapshot Content Provider for diff views
    log('Registering SnapshotContentProvider for diffs...');
    const snapshotDiffContentProvider = new SnapshotContentProvider(
      snapshotManager,
    );
    context.subscriptions.push(
      vscode.workspace.registerTextDocumentContentProvider(
        'snapshot-diff', // Use the new scheme for diffs
        snapshotDiffContentProvider,
      ),
    );
    log('SnapshotContentProvider for diffs registered successfully');

    const credentialsManager = new CredentialsManager(context);
    const semanticSearchService = new SemanticSearchService(
      snapshotManager,
      credentialsManager,
      context,
    );
    const semanticSearchWebview = new SemanticSearchWebview(
      context,
      semanticSearchService,
    );
    snapshotManager.setSemanticSearchService(semanticSearchService);
    context.subscriptions.push(semanticSearchService);

    // Initialize Terminal API Service
    log('Initializing TerminalApiService...');
    const terminalApiService = new TerminalApiService(
      snapshotManager,
      semanticSearchService,
    );
    log('TerminalApiService initialized successfully');

    const gitApi = await gitExtension;

    // Initialize CLI Connector Service
    log('Initializing CliConnectorService...');
    const cliConnectorService = new CliConnectorService(
      terminalApiService,
      context,
      semanticSearchService,
      gitApi,
    );
    context.subscriptions.push(cliConnectorService);
    log('CliConnectorService initialized successfully');

    const config = vscode.workspace.getConfiguration('vscode-snapshots');
    const autoIndex = config.get<boolean>('semanticSearch.autoIndex', false);
    if (autoIndex) {
      // Use setTimeout to not block extension activation
      setTimeout(() => {
        semanticSearchService.indexAllSnapshots().catch((error) => {
          log(`Auto-indexing error: ${error}`);
        });
      }, 10000); // Wait 10 seconds after extension activation
    }
    // --- Notification logic moved to src/changeNotifier.ts ---

    // Create dependencies object - Explicitly type it
    const dependencies: CommandDependencies = {
      context,
      snapshotManager,
      snapshotQuickPick,
      snapshotTreeDataProvider: manualSnapshotTreeDataProvider, // Use manual as default
      autoSnapshotTreeDataProvider, // Add the auto provider
      changeNotifier,
      gitApi,
      semanticSearchService,
      semanticSearchWebview,
    };

    // Register all commands using the new function
    registerCommands(dependencies);
    addCommandToTerminals(context);
    void renewGitHooks(dependencies);

    // Expose the API for external use
    const api = {
      snapshotManager,
      terminalApi: terminalApiService,
      // Legacy compatibility
      getSnapshots: () => terminalApiService.getSnapshots(),
      takeSnapshot: (options: any) => terminalApiService.takeSnapshot(options),
      restoreSnapshot: (id: string, options?: any) =>
        terminalApiService.restoreSnapshot(id, options),
      deleteSnapshot: (id: string, options?: { skipConfirm?: boolean }) =>
        terminalApiService.deleteSnapshot(id, options),
      searchSnapshots: (query: string, options?: any) =>
        terminalApiService.searchSnapshots(query, options),
      // Internals surfaced for the integration test suite only; the tree
      // providers, decorator and status bar controller have no other way to be
      // reached from a test host.
      testHooks: {
        manualTreeProvider: manualSnapshotTreeDataProvider,
        autoTreeProvider: autoSnapshotTreeDataProvider,
        snapshotManager,
        editorDecorator,
        statusBarController,
      },
    };

    // Register the API command
    context.subscriptions.push(
      vscode.commands.registerCommand('vscode-snapshots.getApi', () => api),
    );

    // Register status bar controller for disposal
    context.subscriptions.push(statusBarController);

    // Register Config Tree View for settings
    const configTreeDataProvider = new ConfigTreeDataProvider(context);
    context.subscriptions.push(
      vscode.window.registerTreeDataProvider(
        'configSettingsView',
        configTreeDataProvider,
      ),
    );

    // --- Setup Git Command Interception ---
    // Removed. `setupGitCommandInterception` registered three private command
    // IDs (`vscode-snapshots.internal.preGitCommand.git.pull` and friends) that
    // nothing in the repository ever invoked, so `git.autoSnapshotBeforeOperation`
    // never fired -- and even if something had invoked them, re-registering a
    // command ID in another extension does not take over the built-in Git
    // extension's execution path, so the handler would have been a pass-through.
    // The advertised safety net did not exist, so the setting and the dead
    // registration are gone rather than left as a decorative promise. Take the
    // snapshot explicitly instead (`codelapse git auto-commit <operation>`, or
    // Ctrl+Alt+S before the Git operation).
    // --- End Git Command Interception ---

    // Setup auto-snapshot timer if enabled
    // TODO: Move config reading to config module if not already there
    let autoSnapshotTimer: NodeJS.Timeout | undefined;

    // Setup auto-snapshot timer if enabled
    const setupAutoSnapshotTimer = () => {
      // Clear existing timer if present
      if (autoSnapshotTimer) {
        clearInterval(autoSnapshotTimer);
        autoSnapshotTimer = undefined;
        log('Auto-snapshot timer cleared');
      }

      const config = vscode.workspace.getConfiguration('vscode-snapshots');
      const autoSnapshotInterval = config.get<number>(
        'autoSnapshotInterval',
        0,
      );

      if (autoSnapshotInterval > 0) {
        log(
          `Setting up auto-snapshot interval: ${autoSnapshotInterval} minutes`,
        );
        const intervalMs = autoSnapshotInterval * 60 * 1000;
        autoSnapshotTimer = setInterval(async () => {
          try {
            log('Auto-snapshot triggered by timer');

            // Take snapshot with enhanced context information. The manager
            // decides whether there is anything to record -- the change check
            // that used to live here asked a different question (it compared
            // against the newest snapshot) and the two could disagree, so a
            // "no changes" verdict here could contradict the manager's.
            const now = new Date();
            const formattedTime = now.toLocaleTimeString();
            const formattedDate = now.toLocaleDateString();

            const outcome = await snapshotManager.takeSnapshot(
              `Auto snapshot at ${formattedTime}`,
              {
                tags: ['auto', 'timed', 'scheduled'],
                notes: `Automatically created snapshot from the ${autoSnapshotInterval}-minute interval setting on ${formattedDate} at ${formattedTime}`,
                isFavorite: false, // Generally auto-snapshots aren't favorites
              },
            );

            if (outcome.created) {
              log('Time-based auto-snapshot completed successfully');
            } else {
              log('Time-based auto-snapshot skipped: no changes detected');
            }
          } catch (error: unknown) {
            const errMsg =
              error instanceof Error ? error.message : String(error);
            log(`Auto-snapshot failed: ${errMsg}`);
          }
        }, intervalMs);

        // Register for disposal
        context.subscriptions.push({
          dispose: () => {
            if (autoSnapshotTimer) {
              clearInterval(autoSnapshotTimer);
              autoSnapshotTimer = undefined;
            }
          },
        });
      } else {
        log('Auto-snapshot timer is disabled (interval set to 0)');
      }
    };

    setupAutoSnapshotTimer();

    // Add configuration change listener
    context.subscriptions.push(
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration('vscode-snapshots.autoSnapshotInterval')) {
          log('Auto-snapshot interval configuration changed');
          setupAutoSnapshotTimer();
        }
      }),
    );

    // --- First-time User Experience and Tour ---
    log('Initializing welcome experience...');
    // Register the Getting Started command for the command palette
    WelcomeView.registerGettingStartedCommand(context);

    // Show welcome view for first-time users
    WelcomeView.showWelcomeExperience(context);

    // Add keyboard shortcut hints to status bar for better discoverability
    //
    // Gated on `ux.showKeyboardShortcutHints` as well as the one-time flag: the
    // setting was previously ignored, so turning it off had no effect. Read
    // through getUxSettings() so all four ux.* settings share one accessor.
    const shortcutHintsEnabled = getUxSettings().showKeyboardShortcutHints;
    const takingSnapshotHintShown = context.globalState.get<boolean>(
      'codeSnapshots.takingSnapshotHintShown',
      false,
    );
    if (shortcutHintsEnabled && !takingSnapshotHintShown) {
      // Show keyboard shortcut hint after a short delay
      setTimeout(() => {
        vscode.window
          .showInformationMessage(
            'Pro tip: Take a snapshot quickly with Ctrl+Alt+S (Cmd+Alt+S on Mac)',
            "Don't Show Again",
          )
          .then((selection) => {
            if (selection === "Don't Show Again") {
              context.globalState.update(
                'codeSnapshots.takingSnapshotHintShown',
                true,
              );
            }
          });
      }, 10000); // Show after 10 seconds
    }

    // The "focus view" commands live in commands.ts: this file used to
    // register `focusSnapshotView`, an id no manifest entry declares and no
    // caller invokes, while the two ids that *are* contributed went
    // unregistered and reported "command not found" from the palette.

    // Enhance status bar with more help
    statusBarItem.tooltip =
      'CodeLapse extension is active\nClick to view snapshots\nCtrl+Alt+S to take a snapshot';

    // Log successful activation
    log('CodeLapse extension activated successfully'); // Use logger
    statusBarItem.text = '$(check) CodeLapse';
    statusBarItem.tooltip = 'CodeLapse extension is active';

    // Add the diagnostics command to the status bar
    statusBarItem.command = 'vscode-snapshots.diagnostics';

    // Don't show message on every activation, maybe only first time?
    // vscode.window.showInformationMessage(
    //   "CodeLapse extension is ready. Click on the status bar icon for diagnostics."
    // );
  } catch (error: unknown) {
    const errMsg = error instanceof Error ? error.message : String(error);
    log(`ACTIVATION ERROR: ${errMsg}`); // Use logger
    log((error as Error).stack || 'No stack trace available'); // Use logger
    vscode.window.showErrorMessage(
      `Failed to activate CodeLapse extension: ${errMsg}`,
    );
  }
}

/** Null when there is none, and what needs Git is not available then. */
async function findGitApi(): Promise<GitAPI | null> {
  try {
    const gitExtension =
      vscode.extensions.getExtension<GitExtension>('vscode.git');
    if (!gitExtension) {
      log('Git extension not found.');
      return null;
    }
    if (!gitExtension.isActive) {
      log('Git extension found but not active, activating...');
      await gitExtension.activate();
    }
    const api = gitExtension.exports.getAPI(1);
    log('Successfully retrieved Git API.');
    return api;
  } catch (err) {
    log(`Error getting Git API: ${err}`);
    return null;
  }
}

export function deactivate() {
  // Clean up resources when extension is deactivated
}
