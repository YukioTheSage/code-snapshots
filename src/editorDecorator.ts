import * as vscode from 'vscode';
import { SnapshotManager } from './snapshotManager';
import { log, logVerbose } from './logger';

export class EditorDecorator implements vscode.Disposable {
  private snapshotManager: SnapshotManager;
  private disposables: vscode.Disposable[] = [];
  private decorationTypes: {
    added: vscode.TextEditorDecorationType;
    modified: vscode.TextEditorDecorationType;
  };
  private timeout: NodeJS.Timeout | undefined = undefined;
  private activeEditor = vscode.window.activeTextEditor;

  constructor(snapshotManager: SnapshotManager) {
    this.snapshotManager = snapshotManager;

    // Define decoration types (customize colors/styles as needed)
    this.decorationTypes = {
      added: vscode.window.createTextEditorDecorationType({
        isWholeLine: true,
        gutterIconPath: this.createGutterIcon('rgba(0, 255, 0, 0.7)'), // Greenish
        // overviewRulerColor: 'rgba(0, 255, 0, 0.7)', // Optional: color in the overview ruler
        // overviewRulerLane: vscode.OverviewRulerLane.Left,
      }),
      modified: vscode.window.createTextEditorDecorationType({
        isWholeLine: true,
        gutterIconPath: this.createGutterIcon('rgba(0, 150, 255, 0.7)'), // Bluish
        // overviewRulerColor: 'rgba(0, 150, 255, 0.7)',
        // overviewRulerLane: vscode.OverviewRulerLane.Left,
      }),
    };

    // Listen for snapshot changes
    this.disposables.push(
      this.snapshotManager.onDidChangeSnapshots(() => {
        logVerbose('Decorator: Snapshots changed, triggering update.');
        this.triggerUpdateDecorations();
      }),
    );

    // Listen for editor changes
    this.disposables.push(
      vscode.window.onDidChangeActiveTextEditor(
        (editor) => {
          this.activeEditor = editor;
          if (editor) {
            logVerbose('Decorator: Active editor changed, triggering update.');
            this.triggerUpdateDecorations();
          }
        },
        null,
        this.disposables,
      ),
    );

    // Listen for text document changes (debounced)
    this.disposables.push(
      vscode.workspace.onDidChangeTextDocument(
        (event) => {
          if (
            this.activeEditor &&
            event.document === this.activeEditor.document
          ) {
            this.triggerUpdateDecorations(true); // Use debounce
          }
        },
        null,
        this.disposables,
      ),
    );

    // Initial update
    if (this.activeEditor) {
      this.triggerUpdateDecorations();
    }
  }

  // Helper to create a simple colored block SVG for the gutter icon
  private createGutterIcon(color: string): vscode.Uri {
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="${color}" /></svg>`;
    return vscode.Uri.parse(
      `data:image/svg+xml;base64,${Buffer.from(svg).toString('base64')}`,
    );
  }

  // Debounce mechanism for updates
  private triggerUpdateDecorations(debounce = false): void {
    if (this.timeout) {
      clearTimeout(this.timeout);
      this.timeout = undefined;
    }

    if (debounce) {
      this.timeout = setTimeout(() => this.updateDecorations(), 500); // 500ms debounce
    } else {
      this.updateDecorations();
    }
  }

  private async updateDecorations(): Promise<void> {
    if (!this.activeEditor) {
      logVerbose('Decorator: No active editor, clearing decorations.');
      return;
    }

    const editor = this.activeEditor;
    const document = editor.document;
    const workspaceRoot = this.snapshotManager.getWorkspaceRoot(); // Use public getter

    if (!workspaceRoot || document.uri.scheme !== 'file') {
      this.clearDecorations(editor); // Clear decorations for non-workspace files
      return;
    }

    const relativePath = vscode.workspace.asRelativePath(document.uri, false); // Use VS Code's relative path

    // Get the last snapshot
    const snapshots = this.snapshotManager.getSnapshots();
    if (snapshots.length === 0) {
      logVerbose('Decorator: No snapshots exist, clearing decorations.');
      this.clearDecorations(editor);
      return;
    }
    const lastSnapshot = snapshots[snapshots.length - 1];

    try {
      logVerbose(
        `Decorator: Comparing ${relativePath} with snapshot ${lastSnapshot.id}`,
      );
      const version = document.version;
      // Asked of the program, because comparing a long file takes a while and
      // VS Code would wait for it here.
      const changed = await this.snapshotManager.getChangedLines(
        lastSnapshot.id,
        relativePath,
        document.getText(),
      );
      if (this.activeEditor !== editor || document.version !== version) {
        // The answer is about another text. That change asks again itself.
        return;
      }

      if (!changed) {
        logVerbose(
          `Decorator: No text of ${relativePath} in the last snapshot. Clearing decorations.`,
        );
        this.clearDecorations(editor);
        return;
      }

      const addedLines: vscode.Range[] = [];
      for (const [start, end] of changed.added) {
        for (let line = start; line < end; line++) {
          addedLines.push(document.lineAt(line).range);
        }
      }
      // Lines that are gone cannot be marked, so the one before them is.
      const modifiedLines = changed.goneAfter.map(
        (line) => document.lineAt(line).range,
      );

      logVerbose(
        `Decorator: Applying decorations for ${relativePath}: +${addedLines.length} ~${modifiedLines.length}`,
      );
      editor.setDecorations(this.decorationTypes.added, addedLines);
      editor.setDecorations(this.decorationTypes.modified, modifiedLines);
    } catch (error) {
      log(
        `Decorator: Error updating decorations for ${relativePath}: ${error}`,
      );
      this.clearDecorations(editor); // Clear on error
    }
  }

  private clearDecorations(editor: vscode.TextEditor): void {
    editor.setDecorations(this.decorationTypes.added, []);
    editor.setDecorations(this.decorationTypes.modified, []);
  }

  public dispose(): void {
    log('Disposing EditorDecorator');
    if (this.timeout) {
      clearTimeout(this.timeout);
    }
    // Dispose decoration types
    Object.values(this.decorationTypes).forEach((type) => type.dispose());
    // Dispose listeners
    this.disposables.forEach((d) => d.dispose());
    this.disposables = [];
  }
}
