/**
 * What the extension and the search page tell each other. Both sides use these
 * types, so this file must not import anything of VS Code.
 */

export interface ResultState {
  snapshotId: string;
  snapshotName: string;
  /** Short, for the row. */
  time: string;
  fullTime: string;
  path: string;
  /** From 1. */
  startLine: number;
  code: string;
  /** Words of the question that are in the code, without their endings. */
  words: string[];
  /** It is not in the newest version of the file any more. */
  isGone: boolean;
}

export interface ResultsState {
  /** That of the question, so that late answers can be told apart. */
  id: number;
  results: ResultState[];
  /** What the snapshots are written in, the most used first. */
  languages: string[];
  /** There is an AI model that was not asked. */
  canAskModel: boolean;
}

export type ToSearchPage =
  | ({ type: 'results' } & ResultsState)
  | { type: 'failed'; id: number; reason: string }
  | { type: 'focus' };

/** Commands that the page may start, without "vscode-snapshots.". */
export const SEARCH_PAGE_COMMANDS = ['setSearchKey', 'showLogs'] as const;

/** One of the results that the page got last, by its position. */
export type ResultAction = 'open' | 'openSaved' | 'compare' | 'restore';

export type FromSearchPage =
  | {
      type: 'search';
      id: number;
      query: string;
      languages: string[];
      limit: number;
      /** While typing. Every question to the AI model can cost money. */
      onlyWords: boolean;
    }
  | {
      type: 'result';
      action: ResultAction;
      /** The question it is an answer to. */
      id: number;
      index: number;
      /** The line of the code that was clicked, from 0. */
      line: number;
    }
  | { type: 'run'; command: (typeof SEARCH_PAGE_COMMANDS)[number] };
