import * as path from 'path';
import * as vscode from 'vscode';
import type { FromSearchPage } from '../../panel/searchMessages';
import { findCode, SemanticSearchWebview } from '../semanticSearchWebview';

const ROOT = path.resolve('/ws');
const snapshot = { id: 'a', description: 'First', timestamp: 1 };
const result = {
  snapshotId: 'a',
  snapshot,
  filePath: 'src/a.ts',
  startLine: 2,
  endLine: 3,
  score: 1,
  content: 'two\nthree\n',
  timestamp: 1,
};

function harness(results: object[] = [result], text = 'one\ntwo\nthree\n') {
  const said: { type: string; [key: string]: unknown }[] = [];
  let receive: (message: FromSearchPage) => Promise<void> = async () =>
    undefined;
  const panel = {
    webview: {
      html: '',
      cspSource: 'vscode-resource:',
      asWebviewUri: (uri: vscode.Uri) => uri,
      postMessage: jest.fn((message) => said.push(message)),
      onDidReceiveMessage: jest.fn((handler) => (receive = handler)),
    },
    onDidDispose: jest.fn(),
    reveal: jest.fn(),
  };
  const open = jest.fn(async (uri: vscode.Uri) => ({
    uri,
    lineCount: 4,
    getText: () => text,
  }));
  const show = jest.fn().mockResolvedValue({ revealRange: jest.fn() });
  Object.assign(vscode.window, {
    createWebviewPanel: jest.fn(() => panel),
    showTextDocument: show,
  });
  Object.assign(vscode.workspace, {
    openTextDocument: open,
    workspaceFolders: [{ uri: vscode.Uri.file(ROOT) }],
  });
  const search = jest.fn().mockResolvedValue({
    results,
    languages: ['typescript'],
    byMeaning: false,
  });
  const page = new SemanticSearchWebview(
    { subscriptions: [], extensionUri: vscode.Uri.file('/ext') },
    {
      search,
      canGoByMeaning: async () => true,
      getWorkspaceRoot: () => ROOT,
    } as never,
  );
  page.show();
  const ask = (id: number) =>
    receive({
      type: 'search',
      id,
      query: 'x',
      languages: [],
      limit: 20,
      onlyWords: true,
    });
  const act = (
    action: 'open' | 'openSaved' | 'compare',
    { id = 1, index = 0, line = 0 } = {},
  ) => receive({ type: 'result', action, id, index, line });
  /** Where the last file was opened. */
  const opened = () => ({
    scheme: open.mock.calls.slice(-1)[0]?.[0].scheme,
    line: show.mock.calls.slice(-1)[0]?.[1].selection.start.line,
  });
  return {
    page,
    panel,
    said,
    search,
    ask,
    act,
    open,
    show,
    opened,
    receive: (m: unknown) => receive(m as FromSearchPage),
  };
}

beforeEach(() => jest.clearAllMocks());

describe('the search page', () => {
  it('only runs its own script', () => {
    const { panel } = harness();
    const { html } = panel.webview;
    const nonce = /script-src 'nonce-([^']+)'/.exec(html)?.[1];
    expect(html).toContain("default-src 'none'");
    expect(html).toContain(`<script nonce="${nonce}" src=`);
  });

  it('answers the last question only', async () => {
    const { ask, said, search } = harness();
    let finish: (value: object) => void = () => undefined;
    search.mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));
    const first = ask(1);
    await ask(2);
    finish({ results: [], languages: [], byMeaning: false });
    await first;
    expect(said).toEqual([
      expect.objectContaining({ type: 'results', id: 2, canAskModel: true }),
    ]);
  });

  it('says why a search failed', async () => {
    const { ask, said, search } = harness();
    search.mockRejectedValueOnce(new Error('no folder'));
    await ask(1);
    expect(said).toEqual([{ type: 'failed', id: 1, reason: 'no folder' }]);
  });

  it('opens the file of now where the code is now', async () => {
    const { ask, act, opened } = harness([result], 'new\none\ntwo\nthree\n');
    await ask(1);
    await act('open', { line: 1 });
    expect(opened()).toEqual({ scheme: 'file', line: 3 });
  });

  it('opens the saved version if the file has the code no more', async () => {
    const changed = harness([result], 'other');
    await changed.ask(1);
    await changed.act('open');
    expect(changed.opened()).toEqual({ scheme: 'snapshot-diff', line: 1 });

    const gone = harness([{ ...result, isGone: true }]);
    await gone.ask(1);
    await gone.act('open');
    expect(gone.open).toHaveBeenCalledTimes(1);
    expect(gone.opened()).toMatchObject({ scheme: 'snapshot-diff' });
  });

  it('opens nothing outside the project, and nothing it did not find', async () => {
    const outside = { ...result, filePath: '../../etc/passwd' };
    const { ask, act, open } = harness([outside]);
    await act('open');
    await ask(1);
    await act('open', { index: 5 });
    await act('open', { id: 7 });
    await act('open');
    expect(open).not.toHaveBeenCalled();
    expect(vscode.window.showErrorMessage).toHaveBeenCalledTimes(1);
  });

  it('runs no command that is not its own', async () => {
    const { ask, act, receive } = harness();
    const { executeCommand } = vscode.commands as unknown as {
      executeCommand: jest.Mock;
    };
    await receive({ type: 'run', command: 'deleteSnapshot' });
    expect(executeCommand).not.toHaveBeenCalled();
    await ask(1);
    await act('compare');
    expect(executeCommand).toHaveBeenCalledWith(
      'vscode-snapshots.compareFileWithWorkspace',
      { snapshotId: 'a', relativePath: 'src/a.ts' },
    );
  });

  it('is there once', () => {
    const { page, panel, said } = harness();
    page.show();
    expect(panel.reveal).toHaveBeenCalled();
    expect(said).toEqual([{ type: 'focus' }]);
  });
});

describe('finding code in a file', () => {
  it('takes the closest of several places', () => {
    const text = 'x\na\nb\nx\nx\nx\na\nb\r\nx';
    expect(findCode(text, { content: 'a\nb\n', startLine: 6 })).toBe(6);
    expect(findCode(text, { content: 'a\nb', startLine: 1 })).toBe(1);
    expect(findCode(text, { content: 'c', startLine: 1 })).toBeUndefined();
  });
});
