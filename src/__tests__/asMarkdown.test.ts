import { asMarkdown } from '../ui/describeSnapshot';

describe('a name in Markdown with icons', () => {
  it.each([
    // VS Code takes "$(" for an icon only with a name behind it.
    ['cost $(5 + 1)', 'cost $\\(5 \\+ 1\\)'],
    ['$(bug) fix', '\\\\$\\(bug\\) fix'],
    ['a_b*c', 'a\\_b\\*c'],
  ])('%s shows as it is', (name, markdown) => {
    expect(asMarkdown(name)).toBe(markdown);
  });
});
