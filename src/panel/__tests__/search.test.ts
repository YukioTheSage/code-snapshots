/** @jest-environment jsdom */
import { bestLines, codeLines, markedLine, wordPattern } from '../code';
import type {
  FromSearchPage,
  ResultState,
  ToSearchPage,
} from '../searchMessages';

const said: FromSearchPage[] = [];

jest.mock('@vscode/codicons/dist/codicon.css', () => ({}), { virtual: true });
jest.mock('../search.css', () => ({}), { virtual: true });

const find = (selector: string) =>
  document.querySelector<HTMLElement>(selector) as HTMLElement;
const all = (selector: string) => [
  ...document.querySelectorAll<HTMLElement>(selector),
];
const click = (selector: string) => find(selector).click();
const press = (key: string) =>
  document.activeElement?.dispatchEvent(
    new KeyboardEvent('keydown', { key, bubbles: true }),
  );
const input = () => find('#query') as HTMLInputElement;

function result(path: string, more: Partial<ResultState> = {}): ResultState {
  return {
    snapshotId: 'a',
    snapshotName: 'First',
    time: '9:00',
    fullTime: 'Friday at 9:00',
    path,
    startLine: 10,
    code: 'one\ntwo\n',
    words: ['two'],
    isGone: false,
    ...more,
  };
}

function type(text: string): void {
  input().value = text;
  input().dispatchEvent(new Event('input', { bubbles: true }));
}

/** The last question of the page. */
function question() {
  return said.filter(({ type }) => type === 'search').pop() as Extract<
    FromSearchPage,
    { type: 'search' }
  >;
}

function tell(data: ToSearchPage): void {
  window.dispatchEvent(new MessageEvent('message', { data }));
}

function answer(results: ResultState[], more = {}): void {
  const { id } = question();
  const languages = ['typescript', 'csharp'];
  tell({
    type: 'results',
    id,
    results,
    languages,
    canAskModel: false,
    ...more,
  });
}

beforeAll(async () => {
  let state: unknown;
  Object.assign(globalThis, {
    acquireVsCodeApi: () => ({
      postMessage: (message: FromSearchPage) => said.push(message),
      getState: () => state,
      setState: (next: unknown) => (state = next),
    }),
  });
  Element.prototype.scrollIntoView = jest.fn();
  Element.prototype.scrollTo = jest.fn() as never;
  jest.useFakeTimers();
  await import('../search');
});

describe('the search page', () => {
  it('searches once after typing, and only by words', () => {
    expect(find('.welcome').textContent).toContain('Search the code');
    type('ses');
    type('session');
    jest.advanceTimersByTime(1000);
    expect(said).toEqual([
      {
        type: 'search',
        id: expect.any(Number),
        query: 'session',
        languages: [],
        limit: 20,
        onlyWords: true,
      },
    ]);
    answer([result('src/<b>.ts', { code: '<img src=x> two' })]);
    expect(find('.open').textContent).toBe('<b>.tssrc');
    expect(document.querySelector('img')).toBeNull();
    expect(find('mark').textContent).toBe('two');
    expect(find('.number').textContent).toBe('10');
  });

  it('asks the AI model only on Enter', () => {
    answer([result('a.ts')], { canAskModel: true });
    expect(find('.status').textContent).toContain('Enter also searches');
    const form = input().form as HTMLFormElement;
    form.dispatchEvent(new Event('submit', { cancelable: true }));
    expect(question()).toMatchObject({ query: 'session', onlyWords: false });
  });

  it('leaves out answers that come too late', () => {
    const { id } = question();
    type('other');
    jest.advanceTimersByTime(1000);
    const late = [result('late.ts')];
    tell({
      type: 'results',
      id,
      results: late,
      languages: [],
      canAskModel: false,
    });
    expect(find('.results').textContent).not.toContain('late.ts');
    answer([result('a.ts'), result('b.ts', { isGone: true })]);
    expect(all('.open .name').map((name) => name.textContent)).toEqual([
      'a.ts',
      'b.ts',
    ]);
    expect(all('.pill:not(.choice)')).toHaveLength(1);
  });

  it('goes through the results with the arrow keys', () => {
    input().focus();
    press('ArrowDown');
    press('ArrowDown');
    expect(document.activeElement?.textContent).toBe('b.ts');
    press('ArrowDown');
    expect(document.activeElement?.textContent).toBe('b.ts');
    press('ArrowUp');
    press('ArrowUp');
    expect(document.activeElement).toBe(input());
  });

  it('opens the line that was clicked', () => {
    all('.line')[1].click();
    all('[data-action="restore"]')[1].click();
    expect(said.slice(-2)).toEqual([
      expect.objectContaining({ action: 'open', index: 0, line: 1 }),
      expect.objectContaining({ action: 'restore', index: 1 }),
    ]);
  });

  it('offers the languages that are there', () => {
    click('[data-action="toggleLanguages"]');
    expect(all('.choice').map((choice) => choice.textContent)).toEqual([
      'TypeScript',
      'C#',
    ]);
    click('[data-language="csharp"]');
    expect(question()).toMatchObject({ languages: ['csharp'] });
    answer([]);
    expect(find('.welcome').textContent).toContain('Nothing found');
    click('[data-action="allLanguages"]');
    expect(question()).toMatchObject({ languages: [] });
  });

  it('shows more when there can be more', () => {
    answer(Array.from({ length: 20 }, (_, i) => result(`${i}.ts`)));
    click('.more');
    expect(question()).toMatchObject({ limit: 50 });
    answer([result('a.ts')]);
    expect(document.querySelector('.more')).toBeNull();
  });

  it('shows some lines of a long result, and then all', () => {
    const code = Array.from({ length: 30 }, (_, i) => `line ${i}`).join('\n');
    type('long');
    jest.advanceTimersByTime(1000);
    answer([result('a.ts', { code, words: ['25'] })]);
    expect(all('.line')).toHaveLength(8);
    expect(find('.lines').textContent).toContain('line 25');
    click('.all');
    expect(all('.line')).toHaveLength(30);
  });

  it('says why a search failed', () => {
    type('again');
    jest.advanceTimersByTime(1000);
    tell({ type: 'failed', id: question().id, reason: 'no folder' });
    expect(find('.welcome').textContent).toContain('no folder');
    expect(all('.result')).toHaveLength(0);
  });
});

describe('the code of a result', () => {
  const marks = (line: string, ...words: string[]) =>
    markedLine(line, wordPattern(words)).flatMap((part) =>
      typeof part === 'string' ? [] : [part.textContent],
    );

  it('marks words with their endings, but not inside other words', () => {
    expect(marks('removeSessions(old_session)', 'session')).toEqual([
      'Sessions',
      'session',
    ]);
    expect(marks('design SIGNED signature', 'sign')).toEqual([
      'SIGNED',
      'signature',
    ]);
    expect(marks('a.*b', '.*')).toEqual(['.*b']);
    expect(marks('nothing')).toEqual([]);
  });

  it('takes away the indentation that all lines have', () => {
    expect(codeLines('    a\n\n      b\n\n')).toEqual(['a', '', '  b']);
    expect(codeLines('')).toEqual(['']);
  });

  it('starts at the top if no other lines are better', () => {
    const lines = Array.from({ length: 20 }, (_, i) => `x${i}`);
    expect(bestLines(lines, undefined)).toEqual([0, 8]);
    expect(bestLines(lines, wordPattern(['x15', 'x16']))).toEqual([9, 17]);
    expect(bestLines(lines.slice(0, 9), undefined)).toEqual([0, 9]);
  });
});
