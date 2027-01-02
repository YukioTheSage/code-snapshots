import * as path from 'path';
import * as vscode from 'vscode';
import { log } from '../logger';
import {
  SEARCH_PAGE_COMMANDS,
  type FromSearchPage,
  type ResultAction,
  type ResultState,
  type ToSearchPage,
} from '../panel/searchMessages';
import { ensureWithinDirectory } from '../pathSecurity';
import type {
  SemanticSearchResult,
  SemanticSearchService,
} from '../services/semanticSearchService';
import { SnapshotContentProvider } from '../snapshotContentProvider';
import { fullTime, nameOf, rowTime } from './describeSnapshot';
import { showDone, showFailure } from './messages';
import { pageHtml } from './pageHtml';

type Request = Extract<FromSearchPage, { type: 'search' }>;

/**
 * The search page. The page itself (`src/panel/search.ts`) only draws: it asks
 * here, and names results by their position, so it cannot open other files.
 */
export class SemanticSearchWebview {
  private panel?: vscode.WebviewPanel;
  /** What the page shows, or is about to show. */
  private answer: { id: number; results: SemanticSearchResult[] } = {
    id: 0,
    results: [],
  };
  private lastId = 0;

  constructor(
    private readonly context: Pick<
      vscode.ExtensionContext,
      'extensionUri' | 'subscriptions'
    >,
    private readonly searchService: SemanticSearchService,
  ) {}

  show(): void {
    if (this.panel) {
      this.panel.reveal();
      this.tell({ type: 'focus' });
      return;
    }
    const { extensionUri } = this.context;
    const dist = vscode.Uri.joinPath(extensionUri, 'dist', 'panel');
    const panel = vscode.window.createWebviewPanel(
      'semanticSearchPanel',
      'Search in Snapshots',
      vscode.ViewColumn.Active,
      {
        enableScripts: true,
        retainContextWhenHidden: true,
        localResourceRoots: [dist],
      },
    );
    this.panel = panel;
    const icon = (theme: string) =>
      vscode.Uri.joinPath(extensionUri, 'images', `search-${theme}.svg`);
    panel.iconPath = { light: icon('light'), dark: icon('dark') };
    panel.onDidDispose(() => {
      this.panel = undefined;
    });
    panel.webview.onDidReceiveMessage((message: FromSearchPage) =>
      this.receive(message),
    );
    panel.webview.html = pageHtml(
      panel.webview,
      dist,
      'search',
      'Search in Snapshots',
    );
  }

  private tell(message: ToSearchPage): void {
    void this.panel?.webview.postMessage(message);
  }

  private async receive(message: FromSearchPage): Promise<void> {
    switch (message.type) {
      case 'search':
        await this.search(message);
        break;
      case 'result': {
        const { id, index, action, line } = message;
        const result =
          id === this.answer.id ? this.answer.results[index] : undefined;
        if (result) {
          await this.act(action, result, Number(line) || 0);
        }
        break;
      }
      case 'run':
        // Any other name did not come from our page.
        if (SEARCH_PAGE_COMMANDS.includes(message.command)) {
          await run(message.command);
        }
        break;
    }
  }

  private async search(request: Request): Promise<void> {
    const { id, query, languages, limit, onlyWords } = request;
    this.lastId = id;
    try {
      const { results, languages: used } = await this.searchService.search({
        query,
        languages,
        limit,
        onlyWords,
      });
      const canAskModel =
        onlyWords && (await this.searchService.canGoByMeaning());
      if (id === this.lastId) {
        this.answer = { id, results };
        this.tell({
          type: 'results',
          id,
          results: results.map(describe),
          languages: used,
          canAskModel,
        });
      }
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      log(`Search failed: ${reason}`);
      this.tell({ type: 'failed', id, reason });
    }
  }

  private async act(
    action: ResultAction,
    result: SemanticSearchResult,
    line: number,
  ): Promise<void> {
    const { snapshotId, filePath: relativePath } = result;
    switch (action) {
      case 'compare':
        await run('compareFileWithWorkspace', { snapshotId, relativePath });
        break;
      case 'restore':
        await run('restoreFileFromSnapshot', { snapshotId, relativePath });
        break;
      case 'open':
      case 'openSaved':
        try {
          if (
            action === 'openSaved' ||
            !(await this.openCurrent(result, line))
          ) {
            await this.openSaved(result, line);
          }
        } catch (error) {
          showFailure(`Could not open ${relativePath}`, error);
        }
        break;
    }
  }

  /** False if the file of now does not have this code. */
  private async openCurrent(
    result: SemanticSearchResult,
    line: number,
  ): Promise<boolean> {
    const root = this.searchService.getWorkspaceRoot();
    if (result.isGone || !root) {
      return false;
    }
    // The paths are those of a snapshot store, which can come from others.
    const file = vscode.Uri.file(ensureWithinDirectory(root, result.filePath));
    let document: vscode.TextDocument;
    try {
      document = await vscode.workspace.openTextDocument(file);
    } catch {
      return false;
    }
    const start = findCode(document.getText(), result);
    if (start === undefined) {
      return false;
    }
    await showLine(document, start + line);
    return true;
  }

  private async openSaved(
    result: SemanticSearchResult,
    line: number,
  ): Promise<void> {
    const { snapshot, filePath, startLine } = result;
    const document = await vscode.workspace.openTextDocument(
      SnapshotContentProvider.getUri(snapshot.id, filePath),
    );
    await showLine(document, startLine - 1 + line);
    showDone(
      `${path.posix.basename(filePath)} as it was in "${nameOf(snapshot)}"`,
    );
  }
}

function describe(result: SemanticSearchResult): ResultState {
  const { snapshot, snapshotId, filePath, startLine, content } = result;
  return {
    snapshotId,
    snapshotName: nameOf(snapshot),
    time: rowTime(snapshot.timestamp),
    fullTime: fullTime(snapshot.timestamp),
    path: filePath,
    startLine,
    code: content,
    words: result.matchedWords ?? [],
    isGone: result.isGone ?? false,
  };
}

/**
 * The line, from 0, where the code of a result starts in a text. Lines above it
 * can be new, so of several places the one closest to the old one is taken.
 */
export function findCode(
  text: string,
  { content, startLine }: Pick<SemanticSearchResult, 'content' | 'startLine'>,
): number | undefined {
  const lines = text.split(/\r?\n/);
  const code = content.replace(/\r?\n$/, '').split(/\r?\n/);
  let found: number | undefined;
  for (let start = 0; start + code.length <= lines.length; start++) {
    if (
      code.every((line, i) => lines[start + i] === line) &&
      (found === undefined ||
        Math.abs(start + 1 - startLine) < Math.abs(found + 1 - startLine))
    ) {
      found = start;
    }
  }
  return found;
}

async function showLine(
  document: vscode.TextDocument,
  line: number,
): Promise<void> {
  const last = Math.max(document.lineCount - 1, 0);
  const position = new vscode.Position(Math.min(Math.max(line, 0), last), 0);
  const range = new vscode.Range(position, position);
  const editor = await vscode.window.showTextDocument(document, {
    preview: true,
    selection: range,
  });
  editor.revealRange(range, vscode.TextEditorRevealType.InCenter);
}

async function run(command: string, ...args: unknown[]): Promise<void> {
  await vscode.commands.executeCommand(`vscode-snapshots.${command}`, ...args);
}
