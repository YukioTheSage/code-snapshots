import * as vscode from 'vscode';
import type { Snapshot, SnapshotManager } from '../snapshotManager';
import { describeFilter } from './snapshotFilter';
import { SnapshotRow, type Row } from './snapshotRows';
import type { SnapshotTree } from './snapshotTree';

export const VIEW_ID = 'codelapseSnapshots';

/**
 * The list in the sidebar: the tree, a line that says what is filtered out, and
 * what package.json has to know to choose the welcome text and the buttons.
 */
export class SnapshotView implements vscode.Disposable {
  private readonly view: vscode.TreeView<Row>;
  private readonly subscriptions: vscode.Disposable[];

  constructor(
    private readonly tree: SnapshotTree,
    private readonly manager: SnapshotManager,
  ) {
    this.view = vscode.window.createTreeView(VIEW_ID, {
      treeDataProvider: tree,
      canSelectMany: true,
    });
    this.subscriptions = [
      this.view,
      tree.onDidChangeTreeData(() => void this.update()),
    ];
    void manager.loaded.then(() => this.update());
  }

  dispose(): void {
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }

  /** The snapshots whose rows are selected. */
  get selected(): Snapshot[] {
    return this.view.selection.flatMap((row) =>
      row instanceof SnapshotRow ? [row.snapshot] : [],
    );
  }

  async focus(): Promise<void> {
    await vscode.commands.executeCommand(`${VIEW_ID}.focus`);
  }

  /** Selects a snapshot, but does not open the sidebar for it. */
  async reveal(snapshot: Snapshot): Promise<void> {
    if (this.view.visible) {
      await this.view.reveal(this.tree.rowOf(snapshot), { select: true });
    }
  }

  private async update(): Promise<void> {
    const all = this.manager.getSnapshots().length;
    const filter = describeFilter(this.tree.getFilter());
    const shown =
      filter.length === 0
        ? all
        : await this.tree.getVisibleSnapshots().then(
            (snapshots) => snapshots.length,
            () => 0,
          );
    // With a message VS Code does not show the welcome text of an empty list.
    this.view.message =
      filter.length > 0 && shown > 0
        ? `${shown} of ${all}: ${filter.join(', ')}`
        : undefined;
    const context = {
      state: this.manager.loadError ? 'failed' : all === 0 ? 'empty' : 'ready',
      filtered: filter.length > 0,
    };
    for (const [key, value] of Object.entries(context)) {
      void vscode.commands.executeCommand(
        'setContext',
        `vscode-snapshots.${key}`,
        value,
      );
    }
  }
}
