import * as vscode from 'vscode';
import { getAutoSnapshotRules, type AutoSnapshotRule } from '../config';
import { count } from './describeSnapshot';

const REMOVE: vscode.QuickInputButton = {
  iconPath: new vscode.ThemeIcon('trash'),
  tooltip: 'Remove',
};

interface AutoItem extends vscode.QuickPickItem {
  run?(): Promise<void>;
  remove?(): Promise<void>;
}

/** Everything about automatic snapshots in one list, which stays until Escape. */
export async function manageAutoSnapshots(): Promise<void> {
  for (;;) {
    const action = await chooseAction(autoItems());
    if (!action) {
      return;
    }
    await action();
  }
}

function autoItems(): AutoItem[] {
  const interval = vscode.workspace
    .getConfiguration('vscode-snapshots')
    .get<number>('autoSnapshotInterval', 0);
  const rules = getAutoSnapshotRules();
  return [
    {
      label: '$(folder) All files',
      description: interval > 0 ? every(interval) : 'off',
      run: changeInterval,
    },
    {
      label: 'Only some files, when they change',
      kind: vscode.QuickPickItemKind.Separator,
    },
    ...rules.map((rule, index) => ({
      label: `$(file) ${rule.pattern}`,
      description:
        rule.enabled === false
          ? 'off'
          : `at most ${every(rule.intervalMinutes)}`,
      buttons: [REMOVE],
      run: () => editRule(rules, index),
      remove: () => saveRules(rules.filter((_, other) => other !== index)),
    })),
    {
      label: '$(add) Add files...',
      run: () => editRule(rules, rules.length),
    },
  ];
}

function chooseAction(
  items: AutoItem[],
): Promise<(() => Promise<void>) | undefined> {
  const picker = vscode.window.createQuickPick<AutoItem>();
  picker.title = 'Automatic Snapshots';
  picker.placeholder = 'Nothing is saved when nothing changed';
  picker.items = items;
  return new Promise((resolve) => {
    const finish = (action?: () => Promise<void>) => {
      resolve(action);
      picker.dispose();
    };
    picker.onDidAccept(() => finish(picker.selectedItems[0]?.run));
    picker.onDidTriggerItemButton(({ item }) => finish(item.remove));
    picker.onDidHide(() => finish());
    picker.show();
  });
}

function every(minutes: number): string {
  return `every ${minutes === 1 ? 'minute' : count(minutes, 'minute')}`;
}

async function changeInterval(): Promise<void> {
  const minutes = await askForMinutes('Snapshot of All Files', true);
  if (minutes !== undefined) {
    await vscode.workspace
      .getConfiguration('vscode-snapshots')
      .update(
        'autoSnapshotInterval',
        minutes,
        vscode.ConfigurationTarget.Workspace,
      );
  }
}

async function editRule(
  rules: AutoSnapshotRule[],
  index: number,
): Promise<void> {
  const before = rules[index] as AutoSnapshotRule | undefined;
  const pattern = await vscode.window.showInputBox({
    title: 'Which Files?',
    prompt: 'A file, a folder, or a pattern such as src/**/*.ts',
    value: before?.pattern ?? '',
    validateInput: (text) => (text.trim() ? undefined : 'Type a file name.'),
  });
  if (pattern === undefined) {
    return;
  }
  const intervalMinutes = await askForMinutes(pattern.trim(), false);
  if (intervalMinutes === undefined) {
    return;
  }
  const next = [...rules];
  next[index] = { ...before, pattern: pattern.trim(), intervalMinutes };
  await saveRules(next);
}

async function saveRules(rules: AutoSnapshotRule[]): Promise<void> {
  await vscode.workspace
    .getConfiguration('vscode-snapshots')
    .update('autoSnapshot.rules', rules, vscode.ConfigurationTarget.Workspace);
}

/** 0 means never. */
async function askForMinutes(
  title: string,
  canBeOff: boolean,
): Promise<number | undefined> {
  const items = [
    ...(canBeOff ? [{ label: 'Off', minutes: 0 }] : []),
    ...[5, 10, 15, 30, 60].map((minutes) => ({
      label: `Every ${minutes} minutes`,
      minutes,
    })),
    { label: 'Other...', minutes: undefined },
  ];
  const chosen = await vscode.window.showQuickPick(items, {
    title,
    placeHolder: 'How often?',
  });
  if (!chosen || chosen.minutes !== undefined) {
    return chosen?.minutes;
  }
  const typed = await vscode.window.showInputBox({
    title,
    prompt: 'Minutes between two snapshots',
    validateInput: (text) =>
      /^[1-9]\d*$/.test(text.trim())
        ? undefined
        : 'Type a whole number of minutes, 1 or more.',
  });
  return typed === undefined ? undefined : Number(typed);
}
