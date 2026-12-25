import { randomBytes } from 'crypto';
import * as vscode from 'vscode';
import {
  PAGE_COMMANDS,
  type FromPage,
  type ListState,
  type PendingState,
  type ToPage,
} from '../panel/messages';
import type {
  Snapshot,
  SnapshotManager,
  TakeSnapshotOutcome,
} from '../snapshotManager';
import { showFailure } from './messages';
import { PendingChanges } from './pendingChanges';
import { describeFilter } from './snapshotFilter';
import { parseSnapshotText } from './snapshotInput';
import type { SnapshotList } from './snapshotList';

export const VIEW_ID = 'codelapseSnapshots';

/**
 * The panel in the sidebar. The page in it (`src/panel`) only draws: what it
 * shows comes from here, and what is clicked runs the same commands as the
 * Command Palette.
 */
export class SnapshotPanel
  implements vscode.WebviewViewProvider, vscode.Disposable
{
  private readonly subscriptions: vscode.Disposable[];
  private readonly pendingChanges: PendingChanges;
  private view?: vscode.WebviewView;
  private isLoaded = false;
  private isReady = false;
  private pending?: PendingState;
  private selectedIds: string[] = [];
  private lastUpdate = 0;

  constructor(
    private readonly extensionUri: vscode.Uri,
    private readonly list: SnapshotList,
    private readonly manager: SnapshotManager,
  ) {
    this.pendingChanges = new PendingChanges(manager);
    this.subscriptions = [
      vscode.window.registerWebviewViewProvider(VIEW_ID, this, {
        // Starting the page takes longer than all it does. This way, only the
        // first look at it has to wait.
        webviewOptions: { retainContextWhenHidden: true },
      }),
      this.pendingChanges,
      this.pendingChanges.onDidFind((pending) => {
        this.pending = pending;
        this.tell({ type: 'pending', pending });
      }),
      list.onDidChange(() => void this.update()),
    ];
    void manager.loaded.then(() => {
      this.isLoaded = true;
      return this.update();
    });
  }

  dispose(): void {
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }

  /** The snapshots whose rows are selected. */
  get selected(): Snapshot[] {
    return this.selectedIds.flatMap(
      (id) => this.manager.getSnapshotById(id) ?? [],
    );
  }

  async focus(): Promise<void> {
    await vscode.commands.executeCommand(`${VIEW_ID}.focus`);
  }

  /** Shows and selects a snapshot, but does not open the sidebar for it. */
  async reveal({ id }: Snapshot): Promise<void> {
    this.tell({ type: 'reveal', id });
  }

  resolveWebviewView(view: vscode.WebviewView): void {
    this.view = view;
    const dist = vscode.Uri.joinPath(this.extensionUri, 'dist', 'panel');
    view.webview.options = { enableScripts: true, localResourceRoots: [dist] };
    const subscriptions = [
      view.webview.onDidReceiveMessage(
        (message: FromPage) => void this.receive(message),
      ),
      view.onDidChangeVisibility(() => {
        // A hidden page gets no messages, so it can have missed some.
        if (view.visible && this.isReady) {
          void this.show();
        } else {
          this.pendingChanges.watch(false);
        }
      }),
    ];
    view.onDidDispose(() => {
      subscriptions.forEach((subscription) => subscription.dispose());
      this.pendingChanges.watch(false);
      this.view = undefined;
      this.isReady = false;
    });
    view.webview.html = pageHtml(view.webview, dist);
  }

  private async show(): Promise<void> {
    this.pendingChanges.watch(true);
    await this.update();
    if (this.pending) {
      this.tell({ type: 'pending', pending: this.pending });
    }
  }

  private tell(message: ToPage): void {
    if (this.isReady && this.view?.visible) {
      void this.view?.webview.postMessage(message);
    }
  }

  private async receive(message: FromPage): Promise<void> {
    switch (message.type) {
      case 'ready':
        this.isReady = true;
        await this.show();
        break;
      case 'run':
        // Any other name did not come from our page.
        if (PAGE_COMMANDS.includes(message.command)) {
          const { snapshotId, relativePath } = message;
          await run(
            message.command,
            ...(snapshotId ? [{ snapshotId, relativePath }] : []),
          );
        }
        break;
      case 'details':
        await this.sendDetails(message.id);
        break;
      case 'select':
        this.selectedIds = message.ids;
        break;
      case 'filter': {
        const { text, favorites, hideAutomatic } = message.change;
        this.list.setFilter({
          ...(text !== undefined && { text }),
          ...(favorites !== undefined && { favorites }),
          ...(hideAutomatic !== undefined && {
            madeBy: hideAutomatic ? 'me' : null,
          }),
        });
        break;
      }
      case 'take': {
        const outcome = await run<TakeSnapshotOutcome>('takeSnapshot', {
          ...parseSnapshotText(message.text),
          isFavorite: message.isFavorite,
        });
        this.tell({ type: 'taken', saved: outcome?.created === true });
        break;
      }
      case 'saveOpenFiles':
        await vscode.workspace.saveAll();
        this.pendingChanges.update();
        break;
      case 'openFolder':
        await vscode.commands.executeCommand('vscode.openFolder');
        break;
    }
  }

  private async sendDetails(id: string): Promise<void> {
    try {
      const details = await this.list.getDetails(id);
      this.tell({ type: 'details', id, details });
    } catch (error) {
      this.tell({ type: 'details', id, error: reasonOf(error) });
    }
  }

  /** Tells the page, and package.json for its menus. */
  private async update(): Promise<void> {
    this.lastUpdate += 1;
    const update = this.lastUpdate;
    let list: ListState;
    try {
      list = await this.describe();
    } catch (error) {
      showFailure('Could not filter the snapshots', error);
      list = { ...(await this.describe(false)), reason: reasonOf(error) };
    }
    if (update !== this.lastUpdate) {
      // A later one was faster, for example after typing the next letter.
      return;
    }
    this.tell({ type: 'list', list });
    const context = {
      state: list.status,
      filtered: describeFilter(this.list.getFilter()).length > 0,
    };
    for (const [key, value] of Object.entries(context)) {
      void vscode.commands.executeCommand(
        'setContext',
        `vscode-snapshots.${key}`,
        value,
      );
    }
  }

  private async describe(withGroups = true): Promise<ListState> {
    const { manager } = this;
    const total = manager.getSnapshots().length;
    const filter = this.list.getFilter();
    const status = !manager.getWorkspaceRoot()
      ? 'noFolder'
      : manager.loadError
      ? 'failed'
      : total > 0
      ? 'ready'
      : this.isLoaded
      ? 'empty'
      : 'loading';
    return {
      status,
      reason: manager.loadError,
      total,
      filter: {
        text: filter.text,
        favorites: filter.favorites,
        hideAutomatic: filter.madeBy === 'me',
        // These have a button or a field of their own.
        more: describeFilter({
          ...filter,
          text: '',
          favorites: false,
          madeBy: filter.madeBy === 'me' ? null : filter.madeBy,
        }),
      },
      groups:
        withGroups && this.isReady && this.view?.visible
          ? await this.list.getGroups()
          : [],
    };
  }
}

async function run<T>(command: string, ...args: unknown[]) {
  return await vscode.commands.executeCommand<T | undefined>(
    `vscode-snapshots.${command}`,
    ...args,
  );
}

function reasonOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function pageHtml(webview: vscode.Webview, dist: vscode.Uri): string {
  const nonce = randomBytes(16).toString('base64');
  const file = (name: string) =>
    webview.asWebviewUri(vscode.Uri.joinPath(dist, name));
  const allowed = [
    "default-src 'none'",
    `style-src ${webview.cspSource}`,
    `font-src ${webview.cspSource}`,
    `script-src 'nonce-${nonce}'`,
  ].join('; ');
  return `<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="UTF-8">
    <meta http-equiv="Content-Security-Policy" content="${allowed}">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <link rel="stylesheet" href="${file('main.css')}">
    <title>Snapshots</title>
  </head>
  <body>
    <script nonce="${nonce}" src="${file('main.js')}"></script>
  </body>
</html>`;
}
