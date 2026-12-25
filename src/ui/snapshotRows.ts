import * as path from 'path';
import * as vscode from 'vscode';
import type {
  Snapshot,
  SnapshotFile,
  SnapshotManager,
} from '../snapshotManager';
import {
  asMarkdown,
  changesInWords,
  count,
  fullTime,
  isAutomatic,
  nameOf,
  shortTime,
  timeAgo,
} from './describeSnapshot';

/** The scheme of file rows, which `ChangeDecorations` gives their letter. */
export const CHANGE_SCHEME = 'codelapse-change';

const { None, Collapsed, Expanded } = vscode.TreeItemCollapsibleState;

export class GroupRow extends vscode.TreeItem {
  readonly kind = 'group';

  constructor(
    readonly name: string,
    readonly snapshots: Snapshot[],
    isFirst: boolean,
  ) {
    super(name, isFirst ? Expanded : Collapsed);
    this.id = `group:${name}`;
    this.contextValue = 'snapshotGroup';
    this.description = String(snapshots.length);
    this.accessibilityInformation = {
      label: `${name}, ${count(snapshots.length, 'snapshot')}`,
    };
  }
}

export class SnapshotRow extends vscode.TreeItem {
  readonly kind = 'snapshot';

  constructor(
    readonly snapshot: Snapshot,
    private readonly manager: Pick<
      SnapshotManager,
      | 'isSnapshotActive'
      | 'getSnapshotChangeSummary'
      | 'getUnrecoverableFilesFor'
    >,
  ) {
    super(nameOf(snapshot), Collapsed);
    const { id, tags = [], isFavorite, isSelective, timestamp } = snapshot;
    const isCurrent = manager.isSnapshotActive(id);
    const damaged = manager.getUnrecoverableFilesFor(id).length;
    const isMadeByCodeLapse = isAutomatic(snapshot);

    this.id = id;
    this.contextValue = isFavorite ? 'snapshotItem.favorite' : 'snapshotItem';
    const facts = [
      isCurrent && 'current',
      damaged > 0 && `${count(damaged, 'damaged file')}`,
      shortTime(timestamp),
      isSelective && 'some files',
      // What made an automatic one is in its hover text.
      !isMadeByCodeLapse && tags.map((tag) => `#${tag}`).join(' '),
    ].filter(Boolean);
    // The icon says it, unless it already says that this is the current one.
    this.description = `${isFavorite && isCurrent ? '★ ' : ''}${facts.join(
      ' · ',
    )}`;
    this.iconPath = damaged
      ? icon('warning', 'list.warningForeground')
      : isCurrent
      ? icon('circle-filled', 'charts.blue')
      : isFavorite
      ? icon('star-full', 'charts.yellow')
      : isMadeByCodeLapse
      ? icon('clock', 'descriptionForeground')
      : icon('circle-outline', 'descriptionForeground');
    this.accessibilityInformation = {
      label: [
        nameOf(snapshot),
        fullTime(timestamp),
        isCurrent && 'current snapshot',
        isFavorite && 'favorite',
        isMadeByCodeLapse && 'automatic',
        isSelective && 'some files only',
        damaged > 0 && count(damaged, 'damaged file'),
      ]
        .filter(Boolean)
        .join(', '),
    };
  }

  /** The hover text. Only written when it is shown: there can be thousands. */
  describe(): vscode.MarkdownString {
    const { snapshot, manager } = this;
    const text = new vscode.MarkdownString('', true);
    const part = (label: string, value: string) =>
      text.appendMarkdown(`\n\n${label}${asMarkdown(value)}`);
    text.appendMarkdown(`**${asMarkdown(nameOf(snapshot))}**`);
    part(
      '',
      `${fullTime(snapshot.timestamp)} (${timeAgo(snapshot.timestamp)})`,
    );
    const changes = changesInWords(
      manager.getSnapshotChangeSummary(snapshot.id),
    );
    part('$(diff) ', changes || 'No changes since the snapshot before it');
    if (snapshot.isSelective) {
      part(
        '$(list-selection) ',
        `Only has ${count(
          snapshot.selectedFiles?.length ?? 0,
          'file',
        )} you chose`,
      );
    }
    if (snapshot.tags?.length) {
      part('$(tag) ', snapshot.tags.join(', '));
    }
    if (snapshot.gitBranch) {
      part(
        '$(git-branch) ',
        `${snapshot.gitBranch} ${snapshot.gitCommitHash?.slice(0, 7) ?? ''}`,
      );
    }
    if (snapshot.taskReference) {
      part('$(issues) ', snapshot.taskReference);
    }
    if (snapshot.notes) {
      part('$(note) ', snapshot.notes);
    }
    const damaged = manager.getUnrecoverableFilesFor(snapshot.id);
    if (damaged.length > 0) {
      part('$(warning) ', `Damaged, cannot be restored: ${damaged.join(', ')}`);
    }
    return text;
  }
}

export class FileRow extends vscode.TreeItem {
  readonly kind = 'file';
  readonly snapshotId: string;

  constructor(
    readonly snapshot: Snapshot,
    readonly relativePath: string,
    private readonly file: SnapshotFile,
  ) {
    super(path.posix.basename(relativePath), None);
    const folder = path.posix.dirname(relativePath);
    this.snapshotId = snapshot.id;
    this.id = `${snapshot.id}:${relativePath}`;
    this.contextValue =
      file.status === 'deleted' ? 'snapshotFile.deleted' : 'snapshotFile';
    this.description = folder === '.' ? '' : folder;
    this.iconPath = vscode.ThemeIcon.File;
    // The path gives the row the icon of its language.
    this.resourceUri = vscode.Uri.file(`/${relativePath}`).with({
      scheme: CHANGE_SCHEME,
      query: file.status,
    });
    this.command = {
      command: 'vscode-snapshots.showFileChange',
      title: 'Show Change',
      arguments: [{ snapshotId: snapshot.id, relativePath }],
    };
    this.accessibilityInformation = {
      label: `${this.label}, ${file.status}${
        this.description && `, in ${this.description}`
      }`,
    };
  }

  describe(): vscode.MarkdownString {
    const { linesAdded, linesRemoved, status } = this.file;
    const lines =
      status === 'modified' && linesAdded !== undefined
        ? `, +${linesAdded} -${linesRemoved ?? 0} lines`
        : '';
    const change = `${status[0].toUpperCase()}${status.slice(1)}`;
    const where = asMarkdown(nameOf(this.snapshot));
    return new vscode.MarkdownString(
      `${asMarkdown(this.relativePath)}\n\n${change} in ${where}${lines}`,
      true,
    );
  }
}

/** Says why there are no files. Does nothing when clicked. */
export class MessageRow extends vscode.TreeItem {
  readonly kind = 'message';

  constructor(message: string, detail?: string) {
    super(message, None);
    this.contextValue = 'message';
    this.iconPath = new vscode.ThemeIcon('info');
    this.tooltip = detail;
    this.accessibilityInformation = {
      label: detail ? `${message}. ${detail}` : message,
    };
  }
}

export type Row = GroupRow | SnapshotRow | FileRow | MessageRow;

function icon(id: string, color: string): vscode.ThemeIcon {
  return new vscode.ThemeIcon(id, new vscode.ThemeColor(color));
}
