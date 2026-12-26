import { make } from './dom';

/** Lines of a result that are shown before it is opened. */
const LINES_SHOWN = 8;

/** Finds the words of a question. They come without their endings. */
export function wordPattern(words: string[]): RegExp | undefined {
  const escaped = words
    .filter(Boolean)
    // The longest first, or "sign" would hide "signature".
    .sort((a, b) => b.length - a.length)
    .map((word) => word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  return escaped.length > 0 ? new RegExp(escaped.join('|'), 'giu') : undefined;
}

/**
 * Where words are in a line, with their endings. In "designSessions" that is
 * "Sessions" for "session", but nothing for "sign".
 */
function findWords(line: string, pattern: RegExp | undefined) {
  return [...(pattern ? line.matchAll(pattern) : [])].flatMap((match) => {
    const start = match.index ?? 0;
    const [word] = match;
    const isInside =
      /\p{Ll}/u.test(line[start - 1] ?? '') && /^\p{Ll}/u.test(word);
    if (isInside) {
      return [];
    }
    const rest = line.slice(start + word.length);
    const ending = (/^\p{Lu}{2}/u.test(word) ? /^\p{Lu}*/u : /^\p{Ll}*/u).exec(
      rest,
    );
    const end = start + word.length + (ending?.[0].length ?? 0);
    return [{ start, end, word: word.toLowerCase() }];
  });
}

/** Without empty lines at the end, and without what all lines are indented by. */
export function codeLines(code: string): string[] {
  const lines = code.replace(/\s+$/, '').split(/\r?\n/);
  const indents = lines
    .filter((line) => line.trim())
    .map((line) => /^\s*/.exec(line)?.[0] ?? '');
  const shared = indents.reduce((a, b) => {
    let same = 0;
    while (same < a.length && a[same] === b[same]) {
      same += 1;
    }
    return a.slice(0, same);
  }, indents[0] ?? '');
  return lines.map((line) => line.slice(shared.length));
}

/**
 * Which lines to show of a long result: those with the most different words of
 * the question, and the first ones if others are not better.
 */
export function bestLines(
  lines: string[],
  pattern: RegExp | undefined,
): [from: number, to: number] {
  if (lines.length <= LINES_SHOWN + 1) {
    // To hide only one line would save no room.
    return [0, lines.length];
  }
  const found = lines.map((line) =>
    findWords(line, pattern).map(({ word }) => word),
  );
  let best = 0;
  let most = -1;
  for (let from = 0; from + LINES_SHOWN <= lines.length; from += 1) {
    const words = new Set(found.slice(from, from + LINES_SHOWN).flat());
    if (words.size > most) {
      best = from;
      most = words.size;
    }
  }
  return [best, best + LINES_SHOWN];
}

/** The text of a line, with the words marked. */
export function markedLine(
  line: string,
  pattern: RegExp | undefined,
): (string | HTMLElement)[] {
  const parts: (string | HTMLElement)[] = [];
  let shown = 0;
  for (const { start, end } of findWords(line, pattern)) {
    if (start >= shown) {
      parts.push(
        line.slice(shown, start),
        make('mark', {}, line.slice(start, end)),
      );
      shown = end;
    }
  }
  return [...parts, line.slice(shown)];
}
