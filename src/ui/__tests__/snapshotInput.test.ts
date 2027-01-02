import * as vscode from 'vscode';
import {
  askForSnapshot,
  listSelectableFiles,
  parseSnapshotText,
} from '../snapshotInput';

/** An input box that a test types into. */
function fakeBox() {
  const events = {
    accept: new vscode.EventEmitter<void>(),
    hide: new vscode.EventEmitter<void>(),
    value: new vscode.EventEmitter<string>(),
    button: new vscode.EventEmitter<vscode.QuickInputButton>(),
  };
  const box = {
    value: '',
    title: '',
    prompt: '',
    buttons: [] as vscode.QuickInputButton[],
    onDidAccept: events.accept.event,
    onDidHide: events.hide.event,
    onDidChangeValue: events.value.event,
    onDidTriggerButton: events.button.event,
    show: jest.fn(),
    dispose: jest.fn(),
  };
  return {
    box,
    type: (text: string) => {
      box.value = text;
      events.value.fire(text);
    },
    accept: () => events.accept.fire(),
    hide: () => events.hide.fire(),
    press: (tooltip: string) =>
      events.button.fire(
        box.buttons.find(
          (button) => button.tooltip === tooltip,
        ) as vscode.QuickInputButton,
      ),
  };
}

const ask = jest.fn().mockResolvedValue({ matches: ['a.ts', 'b.ts'] });
const nextStep = () => new Promise((resolve) => setImmediate(resolve));

describe('what is typed for a snapshot', () => {
  it.each([
    ['', '', []],
    ['Fix the total', 'Fix the total', []],
    ['Fix the total #cart #ui', 'Fix the total', ['cart', 'ui']],
    ['#wip half done #wip', 'half done', ['wip']],
    // Numbers of issues and what is inside a word are no tags.
    ['Close #42 in C#sharp', 'Close #42 in C#sharp', []],
    ['#müll/alt weg', 'weg', ['müll/alt']],
  ])('%j', (text, description, tags) => {
    expect(parseSnapshotText(text)).toEqual({ description, tags });
  });
});

describe('the box to take a snapshot', () => {
  const show = (...boxes: ReturnType<typeof fakeBox>[]) => {
    const { createInputBox } = vscode.window as unknown as {
      createInputBox: jest.Mock;
    };
    createInputBox.mockReset();
    boxes.forEach(({ box }) => createInputBox.mockReturnValueOnce(box));
    return askForSnapshot({ ask });
  };

  it('needs only Enter', async () => {
    const box = fakeBox();
    const answer = show(box);
    box.accept();
    expect(await answer).toEqual({
      description: '',
      tags: [],
      isFavorite: false,
      files: undefined,
    });
  });

  it('means no snapshot when it is closed', async () => {
    const box = fakeBox();
    const answer = show(box);
    box.type('half a sent');
    box.hide();
    expect(await answer).toBeUndefined();
    expect(box.box.dispose).toHaveBeenCalled();
  });

  it('keeps the text and the star while files are chosen', async () => {
    const [first, second] = [fakeBox(), fakeBox()];
    (vscode.window.showQuickPick as jest.Mock).mockResolvedValueOnce([
      { label: 'b.ts' },
    ]);
    const answer = show(first, second);
    first.type('Half #wip');
    expect(first.box.prompt).toContain('Tags: wip');
    first.press('Mark as Favorite');
    first.press('Choose Files...');
    await nextStep();
    expect(second.box).toMatchObject({
      value: 'Half #wip',
      title: 'Take Snapshot of 1 File',
    });
    second.accept();
    expect(await answer).toEqual({
      description: 'Half',
      tags: ['wip'],
      isFavorite: true,
      files: ['b.ts'],
    });
  });

  it('warns about open files that are not saved, and can save them', async () => {
    const document = { isDirty: true, uri: vscode.Uri.file('/ws/a.ts') };
    Object.assign(vscode.workspace, { textDocuments: [document] });
    (vscode.workspace.saveAll as jest.Mock).mockImplementationOnce(async () => {
      document.isDirty = false;
    });
    const box = fakeBox();
    const answer = show(box);
    expect(box.box.prompt).toContain('1 open file not saved yet');
    box.press('Save All Open Files First');
    await nextStep();
    expect(box.box.prompt).toBe('');
    box.accept();
    await answer;
    Object.assign(vscode.workspace, { textDocuments: [] });
  });

  it('offers the files the program would save', async () => {
    expect(await listSelectableFiles({ ask })).toEqual(['a.ts', 'b.ts']);
    expect(ask).toHaveBeenCalledWith('testAutoSnapshotRule', { pattern: '**' });
  });
});
