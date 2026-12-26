import * as vscode from 'vscode';
import { isInteractiveUiDisabled } from '../headless';
import type { SnapshotManager } from '../snapshotManager';
import { count } from './describeSnapshot';

export interface SnapshotInput {
  description: string;
  tags: string[];
  isFavorite: boolean;
  /** The files to save, or undefined for all of them. */
  files?: string[];
}

/** "Fix the total #cart" is a description and a tag. "#42" stays: it is an issue. */
export function parseSnapshotText(
  text: string,
): Pick<SnapshotInput, 'description' | 'tags'> {
  const tag = /(^|\s)#([\p{L}_][\p{L}\p{N}_/-]*)/gu;
  const tags = [...text.matchAll(tag)].map(([, , name]) => name);
  return {
    description: text.replace(tag, '').replace(/\s+/g, ' ').trim(),
    tags: [...new Set(tags)],
  };
}

/** Asks for a snapshot in one step. Undefined means no snapshot is wanted. */
export async function askForSnapshot(
  manager: Pick<SnapshotManager, 'ask'>,
): Promise<SnapshotInput | undefined> {
  if (isInteractiveUiDisabled()) {
    return undefined;
  }
  let text = '';
  let isFavorite = false;
  let files: string[] | undefined;
  for (;;) {
    const answer: BoxAnswer = await showBox({ text, isFavorite, files });
    ({ text, isFavorite } = answer);
    if (answer.action === 'choose') {
      files = await chooseFiles(manager, files);
    } else {
      return answer.action === 'save'
        ? { ...parseSnapshotText(text), isFavorite, files }
        : undefined;
    }
  }
}

interface BoxState {
  text: string;
  isFavorite: boolean;
  files?: string[];
}

type BoxAnswer = BoxState & { action: 'save' | 'choose' | 'cancel' };

function showBox({ text, isFavorite, files }: BoxState): Promise<BoxAnswer> {
  const box = vscode.window.createInputBox();
  box.title = files
    ? `Take Snapshot of ${count(files.length, 'File')}`
    : 'Take Snapshot';
  box.placeholder =
    'What changed? Add #tags if you like. You can leave it empty.';
  box.value = text;
  box.ignoreFocusOut = true;

  const save: vscode.QuickInputButton = {
    iconPath: new vscode.ThemeIcon('save-all'),
    tooltip: 'Save All Open Files First',
  };
  const choose: vscode.QuickInputButton = {
    iconPath: new vscode.ThemeIcon('list-selection'),
    tooltip: 'Choose Files...',
  };
  let favorite: vscode.QuickInputButton;
  const update = () => {
    const unsaved = vscode.workspace.textDocuments.filter(
      ({ isDirty, uri }) => isDirty && uri.scheme === 'file',
    ).length;
    favorite = {
      iconPath: new vscode.ThemeIcon(isFavorite ? 'star-full' : 'star-empty'),
      tooltip: isFavorite ? 'Not a Favorite' : 'Mark as Favorite',
    };
    box.buttons = [...(unsaved ? [save] : []), favorite, choose];
    const { tags } = parseSnapshotText(box.value);
    box.prompt = [
      unsaved > 0 &&
        `${count(
          unsaved,
          'open file',
        )} not saved yet, so the snapshot will not have the latest edits.`,
      tags.length > 0 && `Tags: ${tags.join(', ')}.`,
      isFavorite && 'Favorites are never deleted by the limit.',
    ]
      .filter(Boolean)
      .join(' ');
  };
  update();

  return new Promise((resolve) => {
    const finish = (action: BoxAnswer['action']) => {
      resolve({ text: box.value, isFavorite, files, action });
      box.dispose();
    };
    box.onDidChangeValue(update);
    box.onDidAccept(() => finish('save'));
    box.onDidHide(() => finish('cancel'));
    box.onDidTriggerButton(async (button) => {
      if (button === choose) {
        finish('choose');
      } else if (button === save) {
        await vscode.workspace.saveAll();
        update();
      } else if (button === favorite) {
        isFavorite = !isFavorite;
        update();
      }
    });
    box.show();
  });
}

/** The program lists them, so none is offered that is then left out. */
export async function listSelectableFiles(
  manager: Pick<SnapshotManager, 'ask'>,
): Promise<string[]> {
  const { matches } = await manager.ask<{ matches: string[] }>(
    'testAutoSnapshotRule',
    { pattern: '**' },
  );
  return matches;
}

/** Choosing none means all of them again. */
async function chooseFiles(
  manager: Pick<SnapshotManager, 'ask'>,
  before: string[] | undefined,
): Promise<string[] | undefined> {
  const items = listSelectableFiles(manager).then((files) =>
    files.map((label) => ({ label, picked: before?.includes(label) })),
  );
  const chosen = await vscode.window.showQuickPick(items, {
    title: 'Files in This Snapshot',
    placeHolder: 'Choose files, or none to save all of them',
    canPickMany: true,
    ignoreFocusOut: true,
  });
  if (!chosen) {
    return before;
  }
  return chosen.length > 0 ? chosen.map(({ label }) => label) : undefined;
}
