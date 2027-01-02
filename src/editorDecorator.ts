import * as vscode from 'vscode';
import { log } from './logger';
import {
  toSnapshotPath,
  type Snapshot,
  type SnapshotManager,
} from './snapshotManager';

/** Marking waits until someone stops typing for this long. */
const TYPING_PAUSE_MS = 500;

type Kind = 'added' | 'modified' | 'deleted';

/** A thin bar at the line numbers, as Git changes have. */
function bar(kind: Kind, dark: string, light: string) {
  const shape =
    kind === 'deleted'
      ? '<path d="M6 10l4 4H6z"'
      : '<rect x="6" width="2" height="18"';
  const icon = (color: string) =>
    vscode.Uri.parse(
      `data:image/svg+xml;base64,${Buffer.from(
        `<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18">${shape} fill="${color}"/></svg>`,
      ).toString('base64')}`,
    );
  return vscode.window.createTextEditorDecorationType({
    dark: { gutterIconPath: icon(dark) },
    light: { gutterIconPath: icon(light) },
    overviewRulerColor: new vscode.ThemeColor(
      `editorOverviewRuler.${kind}Foreground`,
    ),
    overviewRulerLane: vscode.OverviewRulerLane.Left,
  });
}

/**
 * Marks the lines of the open file that changed since the snapshot the files
 * are at, or else the last one.
 */
export class EditorDecorator implements vscode.Disposable {
  private readonly marks: Record<Kind, vscode.TextEditorDecorationType> = {
    added: bar('added', '#2ea043', '#2ea043'),
    modified: bar('modified', '#0078d4', '#005fb8'),
    deleted: bar('deleted', '#f85149', '#cf222e'),
  };
  private readonly subscriptions: vscode.Disposable[];
  private timer?: NodeJS.Timeout;

  constructor(private readonly manager: SnapshotManager) {
    const now = () => void this.update();
    this.subscriptions = [
      manager.onDidChangeSnapshots(now),
      vscode.window.onDidChangeActiveTextEditor(now),
      vscode.workspace.onDidChangeTextDocument(({ document }) => {
        if (document === vscode.window.activeTextEditor?.document) {
          clearTimeout(this.timer);
          this.timer = setTimeout(now, TYPING_PAUSE_MS);
        }
      }),
      vscode.workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration('vscode-snapshots.editor.showChanges')) {
          now();
        }
      }),
    ];
    now();
  }

  dispose(): void {
    clearTimeout(this.timer);
    Object.values(this.marks).forEach((mark) => mark.dispose());
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }

  /**
   * The snapshot the files are at, or the last one. A snapshot of a few files
   * says nothing of the others, so for those it is one before it.
   */
  private lastWith(file: string): Snapshot | undefined {
    const all = this.manager.getSnapshots();
    const active = this.manager.getActiveSnapshot();
    const at = active ? all.findIndex(({ id }) => id === active.id) : -1;
    return all
      .slice(0, at < 0 ? undefined : at + 1)
      .reverse()
      .find(
        ({ isSelective, selectedFiles }) =>
          !isSelective ||
          selectedFiles?.some(
            (path) => file === path || file.startsWith(`${path}/`),
          ),
      );
  }

  private async update(): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    const root = this.manager.getWorkspaceRoot();
    if (!editor || !root || editor.document.uri.scheme !== 'file') {
      return;
    }
    const { document } = editor;
    const { version } = document;
    const lines: Record<Kind, number[]> = {
      added: [],
      modified: [],
      deleted: [],
    };
    try {
      const file = toSnapshotPath(root, document.uri.fsPath);
      const snapshot = this.lastWith(file);
      const isWanted = vscode.workspace
        .getConfiguration('vscode-snapshots')
        .get<boolean>('editor.showChanges', true);
      // The program compares: a long file takes a while, and VS Code would wait.
      const changed =
        snapshot && isWanted
          ? await this.manager.getChangedLines(
              snapshot.id,
              file,
              document.getText(),
            )
          : null;
      const goneAfter = new Set(changed?.goneAfter);
      for (const [start, end] of changed?.added ?? []) {
        // New lines where others are gone are changed ones.
        const kind = goneAfter.delete(start - 1) ? 'modified' : 'added';
        for (let line = start; line < end; line++) {
          lines[kind].push(line);
        }
      }
      // -1 is before the first line.
      lines.deleted = [...goneAfter].map((line) => Math.max(line, 0));
    } catch (error) {
      log(`Could not mark the changes in ${document.uri.fsPath}: ${error}`);
    }
    if (document.version !== version) {
      // The answer is about another text. That change asks again itself.
      return;
    }
    for (const kind of Object.keys(lines) as Kind[]) {
      editor.setDecorations(
        this.marks[kind],
        lines[kind].map((line) => document.lineAt(line).range),
      );
    }
  }
}
