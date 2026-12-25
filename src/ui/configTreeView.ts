import * as vscode from 'vscode';
import { CredentialsManager } from '../services/credentialsManager';

interface ConfigItem {
  key: string;
  label: string;
  type: 'string' | 'number' | 'boolean' | 'api-key' | 'json';
  section?: string;
}

interface ConfigTreeItem {
  key: string;
  label: string;
  value: string;
  section?: string;
  collapsibleState?: vscode.TreeItemCollapsibleState;
  contextValue?: string;
}

export class ConfigTreeDataProvider
  implements vscode.TreeDataProvider<ConfigTreeItem>
{
  private _onDidChangeTreeData = new vscode.EventEmitter<
    ConfigTreeItem | undefined
  >();
  readonly onDidChangeTreeData = this._onDidChangeTreeData.event;

  private credentialsManager: CredentialsManager;
  private configItems: ConfigItem[] = [
    // Regular configuration items
    {
      key: 'snapshotLocation',
      label: 'Snapshot Location',
      type: 'string',
      section: 'General',
    },
    {
      key: 'maxSnapshots',
      label: 'Max Snapshots',
      type: 'number',
      section: 'General',
    },
    {
      key: 'autoSnapshotInterval',
      label: 'Auto Snapshot Interval (min)',
      type: 'number',
      section: 'General',
    },
    {
      key: 'loggingEnabled',
      label: 'Enable Logging',
      type: 'boolean',
      section: 'General',
    },
    {
      key: 'verboseLogging',
      label: 'Enable Verbose Logging',
      type: 'boolean',
      section: 'General',
    },
    {
      key: 'autoSnapshot.rules',
      label: 'Auto Snapshot Rules',
      // Declared as a string, so the row rendered "[object Object]" and the
      // editor wrote a quoted string where an array belongs.
      type: 'json',
      section: 'General',
    },
    {
      key: 'showOnlyChangedFiles',
      label: 'Show Only Changed Files',
      type: 'boolean',
      section: 'General',
    },
    {
      key: 'ux.showWelcomeOnStartup',
      label: 'Show Welcome On Startup',
      type: 'boolean',
      section: 'UX',
    },
    {
      key: 'ux.showKeyboardShortcutHints',
      label: 'Show Keyboard Shortcut Hints',
      type: 'boolean',
      section: 'UX',
    },
    {
      key: 'ux.useAnimations',
      label: 'Use Animations',
      type: 'boolean',
      section: 'UX',
    },
    {
      key: 'ux.confirmRestoreOperations',
      label: 'Confirm Restore Operations',
      type: 'boolean',
      section: 'UX',
    },
    // API key configurations
    {
      key: 'geminiApiKey',
      label: 'Gemini API Key (optional)',
      type: 'api-key',
      section: 'API Keys',
    },
  ];

  constructor(private context: vscode.ExtensionContext) {
    this.credentialsManager = new CredentialsManager(context);
    context.subscriptions.push(
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration('vscode-snapshots')) {
          this.refresh();
        }
      }),
      vscode.commands.registerCommand(
        'vscode-snapshots.editConfig',
        async (key: string) => {
          const config = vscode.workspace.getConfiguration('vscode-snapshots');
          const item = this.configItems.find((i) => i.key === key);
          if (!item) {
            return;
          }
          let newValue: string | boolean | number | undefined;
          switch (item.type) {
            case 'boolean': {
              const choice = await vscode.window.showQuickPick(
                ['true', 'false'],
                { placeHolder: `Set ${item.label}` },
              );
              if (choice === undefined) return;
              newValue = choice === 'true';
              break;
            }
            case 'number': {
              const input = await vscode.window.showInputBox({
                prompt: `Set ${item.label}`,
                value: String(config.get(key)),
              });
              if (input === undefined) return;
              const num = Number(input);
              if (Number.isNaN(num)) {
                vscode.window.showErrorMessage('Invalid number');
                return;
              }
              newValue = num;
              break;
            }
            case 'string': {
              const str = await vscode.window.showInputBox({
                prompt: `Set ${item.label}`,
                value: String(config.get(key, '')),
              });
              if (str === undefined) return;
              newValue = str;
              break;
            }
            case 'json': {
              const current = config.get(key);
              const str = await vscode.window.showInputBox({
                prompt: `Set ${item.label} as JSON`,
                value: JSON.stringify(current ?? [], null, 2),
                ignoreFocusOut: true,
              });
              if (str === undefined) return;
              try {
                newValue = JSON.parse(str) as unknown as string;
              } catch {
                vscode.window.showErrorMessage(
                  `${item.label} must be valid JSON, for example [{"pattern":"src/**","intervalMinutes":10}]`,
                );
                return;
              }
              break;
            }
            case 'api-key': {
              // Handle API key update
              const str = await vscode.window.showInputBox({
                prompt: `Enter your ${item.label}`,
                password: true, // Mask the input for security
                ignoreFocusOut: true, // Keep the input box open when focus is lost
              });
              if (str === undefined) return;

              try {
                await this.credentialsManager.setGeminiApiKey(str);
                // No need to update config since we store in SecretStorage
                this.refresh();
                return;
              } catch (error) {
                vscode.window.showErrorMessage(
                  `Failed to update API key: ${error}`,
                );
                return;
              }
            }
          }
          await config.update(key, newValue, true);
          this.refresh();
        },
      ),
    );
  }

  refresh(): void {
    this._onDidChangeTreeData.fire(undefined);
  }

  getTreeItem(element: ConfigTreeItem): vscode.TreeItem {
    // If this is a section header
    if (element.collapsibleState !== undefined) {
      const treeItem = new vscode.TreeItem(
        element.label,
        element.collapsibleState,
      );
      if (element.contextValue) {
        treeItem.contextValue = element.contextValue;
      }
      treeItem.accessibilityInformation = {
        label: `${element.label} settings group`,
        role: 'treeitem',
      };
      return treeItem;
    }

    // Regular config item
    const treeItem = new vscode.TreeItem(
      element.label,
      vscode.TreeItemCollapsibleState.None,
    );
    treeItem.description = element.value;
    // The value lived only in `description`, which screen readers announce
    // inconsistently and which never appears on hover.
    treeItem.tooltip = `${element.label}: ${
      element.value || '(not set)'
    }\nClick to edit.`;
    treeItem.accessibilityInformation = {
      label: `${element.label}: ${element.value || 'not set'}`,
      role: 'button',
    };
    treeItem.command = {
      command: 'vscode-snapshots.editConfig',
      title: 'Edit Setting',
      arguments: [element.key],
    };
    return treeItem;
  }

  async getChildren(element?: ConfigTreeItem): Promise<ConfigTreeItem[]> {
    // If we're getting the root items, show section headers
    if (!element) {
      // Get unique sections
      const sections = Array.from(
        new Set(this.configItems.map((item) => item.section || 'General')),
      );
      return sections.map((section) => ({
        key: `section-${section}`,
        label: section,
        value: '',
        collapsibleState: vscode.TreeItemCollapsibleState.Expanded,
        contextValue: 'section',
      }));
    }

    // If we're getting children of a section
    const sectionName = element.label;
    const config = vscode.workspace.getConfiguration('vscode-snapshots');
    const sectionItems = this.configItems.filter(
      (item) => item.section === sectionName,
    );
    const results: ConfigTreeItem[] = [];
    for (const item of sectionItems) {
      let value = '';

      if (item.type === 'api-key') {
        const key = await this.credentialsManager.getGeminiApiKey();
        value = key ? '●●●●●●●●●●●●' : 'Not set';
      } else if (item.type === 'json') {
        // An array rendered with String() is "[object Object]".
        const raw = config.get<unknown[]>(item.key);
        const count = Array.isArray(raw) ? raw.length : 0;
        value =
          count === 0 ? 'No rules' : `${count} rule${count === 1 ? '' : 's'}`;
      } else {
        value = String(config.get(item.key));
      }

      results.push({
        key: item.key,
        label: item.label,
        value,
        section: item.section,
      });
    }
    return results;
  }
}
