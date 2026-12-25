import { buildChunkId } from '../services/codeChunker';

describe('buildChunkId', () => {
  it('distinguishes same-named files in different directories', () => {
    const a = buildChunkId('snap1', 'src/a/util.js', 0, 2, 'function a() {}');
    const b = buildChunkId('snap1', 'src/b/util.js', 0, 2, 'function b() {}');
    expect(a).not.toBe(b);
  });

  it('distinguishes different content at the same location', () => {
    const before = buildChunkId('snap1', 'src/a.js', 0, 2, 'let x = 1;');
    const after = buildChunkId('snap1', 'src/a.js', 0, 2, 'let x = 2;');
    expect(before).not.toBe(after);
  });

  it('is stable for identical inputs', () => {
    const one = buildChunkId('snap1', 'src/a.js', 0, 2, 'let x = 1;');
    const two = buildChunkId('snap1', 'src/a.js', 0, 2, 'let x = 1;');
    expect(one).toBe(two);
  });

  it('distinguishes the same file across snapshots', () => {
    const s1 = buildChunkId('snap1', 'src/a.js', 0, 2, 'let x = 1;');
    const s2 = buildChunkId('snap2', 'src/a.js', 0, 2, 'let x = 1;');
    expect(s1).not.toBe(s2);
  });

  it('produces an id safe for a vector store record key', () => {
    const id = buildChunkId('snap1', 'src/deep/path/file name.ts', 0, 2, 'x');
    expect(id).toMatch(/^[A-Za-z0-9_.-]+$/);
  });

  it('normalizes Windows separators so ids match across platforms', () => {
    // Without this a chunk indexed on Windows and the same chunk on Linux
    // produce different record keys for identical content.
    const posix = buildChunkId('snap1', 'src/a/util.js', 0, 2, 'let x = 1;');
    const windows = buildChunkId(
      'snap1',
      'src\\a\\util.js',
      0,
      2,
      'let x = 1;',
    );
    expect(windows).toBe(posix);
  });
});
