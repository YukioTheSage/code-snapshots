import '@vscode/codicons/dist/codicon.css';
import './search.css';
import { bestLines, codeLines, markedLine, wordPattern } from './code';
import { count, icon, iconButton, make } from './dom';
import type {
  FromSearchPage,
  ResultAction,
  ResultState,
  ResultsState,
  ToSearchPage,
} from './searchMessages';

interface Kept {
  query: string;
  languages: string[];
  showsLanguages: boolean;
}

declare function acquireVsCodeApi(): {
  postMessage(message: FromSearchPage): void;
  getState(): Kept | undefined;
  setState(state: Kept): void;
};

const TYPING_PAUSE_MS = 180;
/** A shorter search is over before anybody sees that it runs. */
const QUIET_MS = 250;
/** The first search of a project reads all of its snapshots. */
const LONG_MS = 1500;
const RESULTS_AT_FIRST = 20;
const MOST_RESULTS = 100;
const LANGUAGES_SHOWN = 12;
const EXAMPLES = [
  'where are old sessions removed',
  'retry after a failed request',
  'parseConfig',
];
/** Names that do not only start with a capital letter. */
const LANGUAGE_NAMES: Record<string, string> = {
  typescript: 'TypeScript',
  javascript: 'JavaScript',
  csharp: 'C#',
  cpp: 'C++',
  php: 'PHP',
  powershell: 'PowerShell',
  sql: 'SQL',
  html: 'HTML',
  css: 'CSS',
  json: 'JSON',
  yaml: 'YAML',
  toml: 'TOML',
  xml: 'XML',
};

const vscode = acquireVsCodeApi();
const kept: Kept = {
  query: '',
  languages: [],
  showsLanguages: false,
  ...vscode.getState(),
};
const keep = () => vscode.setState(kept);

let lastId = 0;
let limit = RESULTS_AT_FIRST;
/** The results on the page, and the question they belong to. */
let shown: (ResultsState & { query: string }) | undefined;
let failure: string | undefined;
let languages: string[] = [];
let asked: { query: string; onlyWords: boolean } | undefined;
/** Results that show all of their lines. */
const opened = new Set<number>();
let typing: ReturnType<typeof setTimeout> | undefined;
let waiting: ReturnType<typeof setTimeout>[] = [];

// ---- The parts of the page ----

const input = make('input', {
  id: 'query',
  type: 'text',
  placeholder: 'Describe the code, or type a name from it',
  'aria-label': 'Search the code of all snapshots',
  autocomplete: 'off',
  spellcheck: 'false',
});
input.value = kept.query;
const state = make('span', { class: 'state' }, icon('search'));
const clear = iconButton('close', 'Clear', 'clear');
const languageButton = iconButton(
  'filter',
  'Choose Languages',
  'toggleLanguages',
);
const languageBar = make('div', {
  class: 'languages',
  role: 'group',
  'aria-label': 'Languages',
});
const status = make('div', { class: 'status', role: 'status' });
const list = make('div', { class: 'results' });
const nothing = make('div', { class: 'welcome' });

document.body.append(
  make(
    'form',
    { class: 'head', role: 'search' },
    make('div', { class: 'field' }, state, input, clear, languageButton),
    languageBar,
    status,
  ),
  make('main', { class: 'scroller' }, list, nothing),
);

// ---- Searching ----

function search(onlyWords: boolean): void {
  clearTimeout(typing);
  const query = input.value.trim();
  Object.assign(kept, { query });
  keep();
  lastId += 1;
  stopWaiting();
  if (!query) {
    shown = asked = failure = undefined;
    show();
    return;
  }
  asked = { query, onlyWords };
  waiting = [
    setTimeout(() => state.replaceChildren(icon('loading', 'spin')), QUIET_MS),
    setTimeout(
      () => status.replaceChildren('Reading the snapshots...'),
      LONG_MS,
    ),
  ];
  vscode.postMessage({
    type: 'search',
    id: lastId,
    query,
    languages: kept.languages,
    limit,
    onlyWords,
  });
}

/** A new question starts at the top again, with the first results. */
function searchAnew(onlyWords: boolean): void {
  limit = RESULTS_AT_FIRST;
  search(onlyWords);
}

function stopWaiting(): void {
  waiting.forEach(clearTimeout);
  state.replaceChildren(icon('search'));
}

window.addEventListener('message', ({ data }: MessageEvent<ToSearchPage>) => {
  if (data.type === 'focus') {
    input.focus();
    input.select();
  } else if (data.id === lastId && asked) {
    stopWaiting();
    if (data.type === 'failed') {
      failure = data.reason;
      shown = undefined;
    } else {
      failure = undefined;
      const isSame = shown?.query === asked.query;
      shown = { ...data, query: asked.query };
      languages = data.languages;
      if (!isSame) {
        opened.clear();
        list.parentElement?.scrollTo({ top: 0 });
      }
    }
    show();
  }
});

// ---- Showing the state ----

function show(): void {
  clear.hidden = input.value === '';
  showLanguages();
  showStatus();
  showNothing();
  const hadFocus = headOf(document.activeElement);
  list.replaceChildren(
    ...(shown?.results ?? []).map(resultCard),
    ...(shown && shown.results.length >= limit && limit < MOST_RESULTS
      ? [
          make(
            'button',
            { type: 'button', class: 'link more', 'data-action': 'more' },
            'Show more results',
          ),
        ]
      : []),
  );
  if (hadFocus !== undefined) {
    heads()[hadFocus]?.focus({ preventScroll: true });
  }
}

function showLanguages(): void {
  const { showsLanguages } = kept;
  const names = [
    ...new Set([...kept.languages, ...languages.slice(0, LANGUAGES_SHOWN)]),
  ];
  languageButton.hidden = names.length === 0;
  languageButton.setAttribute(
    'aria-pressed',
    String(kept.languages.length > 0),
  );
  languageButton.setAttribute('aria-expanded', String(showsLanguages));
  languageBar.hidden = !showsLanguages || names.length === 0;
  const focused = (document.activeElement as HTMLElement | null)?.dataset
    .language;
  languageBar.replaceChildren(
    ...names.map((name) =>
      make(
        'button',
        {
          type: 'button',
          class: 'pill choice',
          'data-action': 'language',
          'data-language': name,
          'aria-pressed': String(kept.languages.includes(name)),
        },
        languageName(name),
      ),
    ),
  );
  if (focused) {
    languageBar
      .querySelector<HTMLElement>(`[data-language="${focused}"]`)
      ?.focus();
  }
}

function languageName(name: string): string {
  return LANGUAGE_NAMES[name] ?? name[0].toUpperCase() + name.slice(1);
}

function showStatus(): void {
  if (!shown || shown.results.length === 0) {
    status.replaceChildren();
    return;
  }
  const { results, canAskModel } = shown;
  status.replaceChildren(
    `${count(results.length, 'result')}, the best first`,
    ...(canAskModel
      ? [make('span', {}, 'Enter also searches by meaning')]
      : []),
  );
}

function showNothing(): void {
  const text = (words: string) => make('p', {}, words);
  const link = (label: string, action: string, query?: string) =>
    make(
      'button',
      {
        type: 'button',
        class: 'link',
        'data-action': action,
        'data-query': query,
      },
      label,
    );
  let parts: (HTMLElement | false)[] = [];
  if (failure !== undefined) {
    parts = [
      icon('warning', 'big'),
      text(`The search did not work: ${failure}`),
      link('Show logs', 'showLogs'),
    ];
  } else if (!asked) {
    parts = [
      icon('search', 'big'),
      make('h2', {}, 'Search the code of all snapshots'),
      text('It also finds code that you have deleted since.'),
      make(
        'div',
        { class: 'examples' },
        ...EXAMPLES.map((example) => link(example, 'example', example)),
      ),
    ];
  } else if (shown?.results.length === 0) {
    const isLimited = kept.languages.length > 0;
    parts = [
      make('h2', {}, `Nothing found for "${shown.query}"`),
      text(
        shown.canAskModel
          ? 'Press Enter to search by meaning too.'
          : 'Try other words, or a name from the code.',
      ),
      isLimited && link('Search in all languages', 'allLanguages'),
      !isLimited &&
        !shown.canAskModel &&
        link('Search by meaning with a Gemini key', 'setSearchKey'),
    ];
  }
  nothing.replaceChildren(
    ...parts.filter((part): part is HTMLElement => part !== false),
  );
  nothing.hidden = parts.length === 0;
}

function resultCard(result: ResultState, index: number): HTMLElement {
  const { path, startLine, isGone, snapshotName } = result;
  const slash = path.lastIndexOf('/');
  const name = path.slice(slash + 1);
  const folder = path.slice(0, Math.max(slash, 0));
  return make(
    'section',
    {
      class: `result${isGone ? ' gone' : ''}`,
      'data-index': index,
      'aria-label': `${name}, line ${startLine}`,
    },
    make(
      'div',
      { class: 'result-head' },
      make(
        'button',
        {
          type: 'button',
          class: 'open',
          title: isGone
            ? `Open ${path} as it was in "${snapshotName}"`
            : `Open ${path}`,
          'data-action': 'open',
        },
        make('span', { class: 'name' }, name),
        folder && make('span', { class: 'folder' }, folder),
      ),
      isGone &&
        make(
          'span',
          {
            class: 'pill',
            title: 'The newest version of the file does not have this code',
          },
          'Not in the newest version',
        ),
      make(
        'span',
        { class: 'from', title: `${snapshotName}\n${result.fullTime}` },
        icon('history'),
        make('span', { class: 'name' }, snapshotName),
        make('span', { class: 'time' }, result.time),
      ),
      make(
        'span',
        { class: 'actions' },
        !isGone &&
          iconButton('go-to-file', 'Open the Saved Version', 'openSaved'),
        iconButton('diff', 'Compare with Current File', 'compare'),
        iconButton('discard', 'Restore File...', 'restore'),
      ),
    ),
    codeBox(result, index),
  );
}

function codeBox(result: ResultState, index: number): HTMLElement {
  const pattern = wordPattern(result.words);
  const lines = codeLines(result.code);
  const [from, to] = opened.has(index)
    ? [0, lines.length]
    : bestLines(lines, pattern);
  const hidden = lines.length - (to - from);
  return make(
    'div',
    { class: 'code' },
    make(
      'div',
      { class: 'lines', 'data-action': 'openLine' },
      ...lines
        .slice(from, to)
        .map((line, i) =>
          make(
            'div',
            { class: 'line', 'data-line': from + i },
            make(
              'span',
              { class: 'number', 'aria-hidden': 'true' },
              String(result.startLine + from + i),
            ),
            make('code', {}, ...markedLine(line, pattern)),
          ),
        ),
    ),
    hidden > 0 &&
      make(
        'button',
        { type: 'button', class: 'link all', 'data-action': 'allLines' },
        `Show ${count(hidden, 'more line')}`,
      ),
  );
}

// ---- What people do ----

/** The names of the results, which the arrow keys go through. */
function heads(): HTMLElement[] {
  return [...list.querySelectorAll<HTMLElement>('.open')];
}

function headOf(element: Element | null): number | undefined {
  const index = element?.closest<HTMLElement>('.result')?.dataset.index;
  return index === undefined ? undefined : Number(index);
}

function tell(action: ResultAction, target: Element, line = 0): void {
  const index = headOf(target);
  if (index !== undefined && shown) {
    vscode.postMessage({
      type: 'result',
      action,
      id: shown.id,
      index,
      line,
    });
  }
}

function firstLineOf(target: Element): number {
  const line = target.closest('.result')?.querySelector<HTMLElement>('.line');
  return Number(line?.dataset.line ?? 0);
}

function chooseLanguages(chosen: string[]): void {
  kept.languages = chosen;
  keep();
  showLanguages();
  searchAnew(asked?.onlyWords ?? true);
}

const ACTIONS: Record<string, (target: HTMLElement, event: Event) => void> = {
  clear: () => {
    input.value = '';
    input.focus();
    searchAnew(true);
  },
  toggleLanguages: () => {
    kept.showsLanguages = !kept.showsLanguages;
    keep();
    showLanguages();
  },
  language: ({ dataset }) => {
    const name = dataset.language as string;
    chooseLanguages(
      kept.languages.includes(name)
        ? kept.languages.filter((other) => other !== name)
        : [...kept.languages, name],
    );
  },
  allLanguages: () => chooseLanguages([]),
  example: ({ dataset }) => {
    input.value = dataset.query as string;
    input.focus();
    searchAnew(true);
  },
  more: () => {
    limit = Math.min(limit * 2.5, MOST_RESULTS);
    search(asked?.onlyWords ?? true);
  },
  allLines: (target) => {
    const index = headOf(target);
    if (index !== undefined && shown) {
      opened.add(index);
      const box = codeBox(shown.results[index], index);
      target.closest('.code')?.replaceWith(box);
      heads()[index].focus({ preventScroll: true });
    }
  },
  open: (target) => tell('open', target, firstLineOf(target)),
  openLine: (target, event) => {
    // Text can also be selected, to copy it.
    if (!getSelection()?.toString()) {
      const line = (event.target as Element).closest<HTMLElement>('.line');
      tell('open', target, Number(line?.dataset.line ?? 0));
    }
  },
  openSaved: (target) => tell('openSaved', target, firstLineOf(target)),
  compare: (target) => tell('compare', target),
  restore: (target) => tell('restore', target),
  setSearchKey: () =>
    vscode.postMessage({ type: 'run', command: 'setSearchKey' }),
  showLogs: () => vscode.postMessage({ type: 'run', command: 'showLogs' }),
};

document.addEventListener('click', (event) => {
  const target = (event.target as Element).closest<HTMLElement>(
    '[data-action]',
  );
  if (target) {
    ACTIONS[target.dataset.action as string]?.(target, event);
  }
});

input.addEventListener('input', () => {
  clear.hidden = input.value === '';
  clearTimeout(typing);
  typing = setTimeout(() => searchAnew(true), TYPING_PAUSE_MS);
});

input.form?.addEventListener('submit', (event) => {
  event.preventDefault();
  searchAnew(false);
});

document.addEventListener('keydown', (event) => {
  const { key } = event;
  if (key === 'Escape' && document.activeElement !== input) {
    input.focus();
    return;
  }
  const step = { ArrowDown: 1, ArrowUp: -1 }[key];
  const at =
    document.activeElement === input ? -1 : headOf(document.activeElement);
  if (step === undefined || at === undefined) {
    return;
  }
  const next = at + step;
  if (next === -1) {
    input.focus();
  } else if (heads()[next]) {
    heads()[next].focus({ preventScroll: true });
    heads()[next].closest('.result')?.scrollIntoView({ block: 'nearest' });
  } else {
    return;
  }
  event.preventDefault();
});

// VS Code gives the page the keyboard only after it has loaded.
window.addEventListener('focus', () => {
  if (document.activeElement === document.body) {
    input.focus();
  }
});

show();
input.focus();
if (kept.query) {
  search(true);
}
