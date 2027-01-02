/**
 * What the analysis says about code from its text alone. A claim that is mostly wrong is
 * worse than none, so a word such as "create" or a path such as "../util" is no reason.
 */

const PATTERNS: [string, RegExp][] = [
  ['Singleton', /singleton|\bget_?instance\b/i],
  ['Factory', /factory/i],
  [
    'Observer',
    /observer|\blisteners\b|\bsubscribe\s*\(|\b(?:add|remove)\w*Listener\b/i,
  ],
  ['Strategy', /strategy/i],
  ['Decorator', /decorator|^\s*@[a-z_][\w.]*/im],
  ['Adapter', /adapter/i],
  ['Builder', /builder/i],
];

/** Design patterns that the code names. */
export function designPatternsIn(content: string): string[] {
  return PATTERNS.filter(([, sign]) => sign.test(content)).map(
    ([name]) => name,
  );
}

/** `if`, loops and such, and also `a && b`, which goes two ways as well. */
export function branchesIn(content: string, language = ''): number {
  const signs =
    language === 'python'
      ? /\b(?:if|elif|for|while|except|and|or|try)\b/g
      : /\b(?:if|for|while|switch|case|catch)\b|&&|\|\|/g;
  return content.match(signs)?.length ?? 0;
}

/** Text that becomes part of a page, or runs as code. */
export function canInjectScript(content: string): boolean {
  return /\.(?:inner|outer)HTML\s*\+?=(?!=)|\bdangerouslySetInnerHTML\b|\bdocument\.write(?:ln)?\s*\(|\beval\s*\(/.test(
    content,
  );
}

/** A database statement that is put together from pieces. */
export function joinsSql(content: string): boolean {
  const statement =
    '(?:select\\s[^"\'`]*\\sfrom|insert\\s+into|update\\s+\\S+\\s+set|delete\\s+from)\\s';
  return new RegExp(
    `["']\\s*${statement}[^"\`\\n]*["']\\s*(?:\\+|%|\\.format\\()|\`\\s*${statement}[^\`]*\\$\\{|\\bf["']\\s*${statement}[^"\\n]*\\{`,
    'i',
  ).test(content);
}

/** A password or key that stands in the code. */
export function holdsSecret(content: string): boolean {
  return /(?:password|secret|token|key)["']?\s*[:=]\s*["'][^"'\s]+["']/i.test(
    content,
  );
}

/** A file whose name comes straight from a request. */
export function opensPathFromRequest(content: string): boolean {
  return /\b(?:open|unlink|sendFile|(?:read|write|append)File\w*|create(?:Read|Write)Stream|FileInputStream|FileReader)\s*\([^;\n]*\b(?:req|request)\b/.test(
    content,
  );
}
