import * as vscode from 'vscode';
import { EditorDecorator } from '../editorDecorator';

const nextStep = () => new Promise((resolve) => setImmediate(resolve));

async function marks(
  changed: { added: [number, number][]; goneAfter: number[] },
  { active = 'at', isWanted = true } = {},
) {
  const styles: string[] = [];
  Object.assign(vscode.window, {
    createTextEditorDecorationType: jest.fn(({ overviewRulerColor }) => {
      styles.push(overviewRulerColor.id.match(/\.(\w+)Foreground/)[1]);
      return { kind: styles[styles.length - 1], dispose: jest.fn() };
    }),
  });
  (vscode.workspace.getConfiguration as jest.Mock).mockReturnValue({
    get: () => isWanted,
  });
  const found: Record<string, number[]> = {};
  vscode.window.activeTextEditor = {
    document: {
      uri: vscode.Uri.file('/ws/a.ts'),
      version: 1,
      getText: () => 'text',
      lineAt: (range: number) => ({ range }),
    },
    setDecorations: ({ kind }: { kind: string }, lines: number[]) => {
      found[kind] = lines;
    },
  } as never;
  const getChangedLines = jest.fn().mockResolvedValue(changed);
  const decorator = new EditorDecorator({
    getWorkspaceRoot: () => '/ws',
    getSnapshots: () => [{ id: 'at' }, { id: 'last' }],
    getActiveSnapshot: () => (active ? { id: active } : undefined),
    onDidChangeSnapshots: () => ({ dispose: jest.fn() }),
    getChangedLines,
  } as never);
  await nextStep();
  decorator.dispose();
  vscode.window.activeTextEditor = undefined;
  return { found, asked: getChangedLines.mock.calls };
}

describe('the marks in the editor', () => {
  it('tells new lines from changed ones and from places with lines gone', async () => {
    const { found } = await marks({
      added: [
        [2, 4],
        [8, 9],
      ],
      goneAfter: [1, 20],
    });
    expect(found).toEqual({ added: [8], modified: [2, 3], deleted: [20] });
    const top = async (added: [number, number][]) =>
      (await marks({ added, goneAfter: [-1] })).found;
    expect(await top([[0, 1]])).toMatchObject({ modified: [0], deleted: [] });
    expect(await top([])).toMatchObject({ modified: [], deleted: [0] });
  });

  it('compares with the snapshot the files are at, or else the last', async () => {
    const none = { added: [], goneAfter: [] };
    expect((await marks(none)).asked).toEqual([['at', 'a.ts', 'text']]);
    expect((await marks(none, { active: '' })).asked[0][0]).toBe('last');
  });

  it('marks nothing when that is turned off', async () => {
    const { found, asked } = await marks(
      { added: [[0, 1]], goneAfter: [] },
      { isWanted: false },
    );
    expect(asked).toEqual([]);
    expect(found).toEqual({ added: [], modified: [], deleted: [] });
  });
});
