// A stand-in for VS Code that does nothing, for extension.mjs.
'use strict';

const nothing = { dispose() {} };
const on = () => nothing;
const settings = () => global.benchSettings ?? {};

class EventEmitter {
  listeners = new Set();
  event = (listener) => {
    this.listeners.add(listener);
    return { dispose: () => this.listeners.delete(listener) };
  };
  fire(value) {
    for (const listener of this.listeners) listener(value);
  }
  dispose() {
    this.listeners.clear();
  }
}
class Uri {
  constructor(scheme, path) {
    Object.assign(this, { scheme, path, fsPath: path });
  }
  with(change) {
    return Object.assign(new Uri(this.scheme, this.path), change);
  }
  static file = (path) => new Uri('file', path);
  static parse = (text) => new Uri(text.split(':')[0], text);
  static joinPath = (base, ...parts) =>
    new Uri(base.scheme, [base.path, ...parts].join('/'));
}
class Range {
  constructor(start, end) {
    Object.assign(this, { start, end });
  }
  isEqual(other) {
    return this.start === other.start && this.end === other.end;
  }
}
class MarkdownString {
  constructor(value = '') {
    this.value = value;
  }
  appendMarkdown(text) {
    this.value += text;
    return this;
  }
}
class TreeItem {
  constructor(label, collapsibleState) {
    Object.assign(this, { label, collapsibleState });
  }
}
class CancellationTokenSource {
  token = { isCancellationRequested: false };
  cancel() {}
  dispose() {}
}
class Named {
  constructor(id, color) {
    Object.assign(this, { id, color });
  }
}
const item = () => ({ show() {}, hide() {}, dispose() {} });

module.exports = {
  EventEmitter,
  Uri,
  Range,
  MarkdownString,
  TreeItem,
  CancellationTokenSource,
  ThemeIcon: Object.assign(Named, { File: new Named('file') }),
  ThemeColor: Named,
  RelativePattern: Named,
  Disposable: { from: () => nothing },
  TreeItemCollapsibleState: { None: 0, Collapsed: 1, Expanded: 2 },
  StatusBarAlignment: { Left: 1, Right: 2 },
  OverviewRulerLane: { Left: 1 },
  ProgressLocation: { Notification: 15, Window: 10 },
  QuickPickItemKind: { Separator: -1, Default: 0 },
  ViewColumn: { One: 1, Two: 2, Active: -1 },
  ConfigurationTarget: { Global: 1, Workspace: 2 },
  extensions: { getExtension: () => undefined },
  commands: { registerCommand: on, executeCommand: async () => undefined },
  window: {
    createOutputChannel: () => ({ ...item(), appendLine() {} }),
    createStatusBarItem: item,
    createTextEditorDecorationType: item,
    registerTreeDataProvider: on,
    createTreeView: item,
    registerWebviewViewProvider: item,
    registerWebviewViewProvider: on,
    onDidChangeActiveTextEditor: on,
    onDidChangeVisibleTextEditors: on,
    showInformationMessage: async () => undefined,
    showWarningMessage: async () => undefined,
    showErrorMessage: async (text) => console.error(`error shown: ${text}`),
    withProgress: (_, run) =>
      run({ report() {} }, { onCancellationRequested: on }),
    visibleTextEditors: [],
    get activeTextEditor() {
      return global.benchEditor;
    },
  },
  workspace: {
    get workspaceFolders() {
      return [{ uri: Uri.file(global.benchFolder) }];
    },
    getConfiguration: () => ({
      get: (key, fallback) => settings()[key] ?? fallback,
      inspect: (key) => ({ globalValue: settings()[key] }),
      update: async () => undefined,
    }),
    asRelativePath: ({ path }) => path.slice(global.benchFolder.length + 1),
    onDidChangeConfiguration: on,
    onDidSaveTextDocument: on,
    onDidChangeTextDocument: on,
    onDidChangeWorkspaceFolders: on,
    registerTextDocumentContentProvider: on,
    createFileSystemWatcher: () => ({
      onDidCreate: on,
      onDidChange: on,
      onDidDelete: on,
      dispose() {},
    }),
  },
};
