import * as claims from '../codeClaims';

describe('what the analysis claims', () => {
  it('needs more than a word that looks alike', () => {
    const plain = `import { a } from '../x';
      const medieval = createUser(a) || build(a);
      page.selected = 'update ' + medieval;
      const same = node.innerHTML === a;`;
    expect(claims.designPatternsIn(plain)).toEqual([]);
    expect(claims.canInjectScript(plain)).toBe(false);
    expect(claims.joinsSql(plain)).toBe(false);
    expect(claims.holdsSecret(plain)).toBe(false);
    expect(claims.opensPathFromRequest(plain)).toBe(false);
  });

  it.each([
    [claims.canInjectScript, 'node.innerHTML = text'],
    [claims.canInjectScript, 'return eval(text)'],
    [claims.joinsSql, `db.query("SELECT * FROM users WHERE id = " + id)`],
    [claims.joinsSql, 'db.query(`delete from users where id = ${id}`)'],
    [claims.holdsSecret, `const password = 'abc123'`],
    [claims.opensPathFromRequest, 'fs.readFile(dir + req.params.name, done)'],
  ])('%p finds %s', (finds, code) => {
    expect(finds(code)).toBe(true);
  });

  it('counts both ways of a condition', () => {
    expect(claims.branchesIn('if (a && b || c) {}')).toBe(3);
    expect(claims.branchesIn('if a and b:\n  pass', 'python')).toBe(2);
  });
});
