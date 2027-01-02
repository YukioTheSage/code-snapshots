/* eslint-disable @typescript-eslint/no-explicit-any */
import { CliConnectorService } from '../cliConnectorService';
import { TerminalApiService } from '../terminalApiService';
import { EnhancedCodeChunker } from '../enhancedCodeChunker';

jest.mock('vscode');

function connector(fields: object = {}): any {
  return Object.assign(Object.create(CliConnectorService.prototype), {
    socketBuffers: new Map(),
    socketWork: new WeakMap(),
    ...fields,
  });
}

function socket(service: any): any {
  const answers: any[] = [];
  const it = {
    answers,
    destroyed: false,
    write: (text: string) => answers.push(JSON.parse(text)),
    destroy() {
      this.destroyed = true;
    },
  };
  service.authenticatedSockets = new Set([it]);
  return it;
}

const line = (message: object) => Buffer.from(JSON.stringify(message) + '\n');

describe('requests of one socket', () => {
  it('run once each, in order, when data comes in during a request', async () => {
    const running: number[] = [];
    const service = connector({
      handleCliRequest: async ({ id }: any) => {
        running.push(id);
        await new Promise((resolve) => setTimeout(resolve, 5));
        return { id };
      },
    });
    const client = socket(service);
    await Promise.all([
      service.handleSocketData(
        client,
        Buffer.concat([line({ id: 1 }), line({ id: 2 })]),
      ),
      service.handleSocketData(client, line({ id: 3 })),
      service.handleSocketData(client, line({ id: 4 })),
    ]);
    expect(running).toEqual([1, 2, 3, 4]);
    expect(client.answers.map(({ id }: any) => id)).toEqual([1, 2, 3, 4]);
  });

  it('keep a character that is split over two pieces of data', async () => {
    const seen: string[] = [];
    const service = connector({
      handleCliRequest: async ({ data }: any) => seen.push(data),
    });
    const client = socket(service);
    const bytes = line({ data: 'ä€😀' });
    for (const byte of bytes) {
      await service.handleSocketData(client, Buffer.from([byte]));
    }
    expect(seen).toEqual(['ä€😀']);
  });

  it('after a refused one are not run', async () => {
    const handleCliRequest = jest.fn();
    const service = connector({ handleCliRequest });
    const client = socket(service);
    service.authenticatedSockets.clear();
    await service.handleSocketData(
      client,
      Buffer.concat([line({ id: 1 }), line({ id: 2 })]),
    );
    expect(client.answers).toHaveLength(1);
    expect(handleCliRequest).not.toHaveBeenCalled();
  });
});

describe('trying a failed part of a batch again', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  async function batch(
    answers: any[],
  ): Promise<{ result: any; run: jest.Mock }> {
    const run = jest.fn(async () => answers.shift());
    const service = connector({ executeAnalysisOperation: run });
    const work = service.handleBatchAnalyze({
      operations: [
        {
          id: 'one',
          type: 'analyzeFile',
          data: { filePath: 'a.ts', snapshotId: 'one' },
        },
      ],
      retryFailedOperations: true,
      maxRetries: 2,
    });
    await jest.advanceTimersByTimeAsync(10_000);
    return { result: await work, run };
  }
  const failure = (error: string) => ({ success: false, error });

  it('counts an answer that says it failed as a failure', async () => {
    const { result, run } = await batch([
      failure('network 1'),
      failure('network 2'),
      failure('network 3'),
    ]);
    expect(run).toHaveBeenCalledTimes(3);
    expect(result).toMatchObject({ success: false, failedOperations: 1 });
    expect(result.results[0]).toMatchObject({
      success: false,
      retryCount: 2,
      result: { error: 'network 3' },
    });
  });

  it('reports the retry that worked', async () => {
    const { result } = await batch([failure('network'), { success: true }]);
    expect(result).toMatchObject({ success: true, successfulOperations: 1 });
    expect(result.results[0]).toMatchObject({ success: true, retryCount: 1 });
  });

  it('does not repeat what cannot work out', async () => {
    const { result, run } = await batch([failure('File not found: a.ts')]);
    expect(run).toHaveBeenCalledTimes(1);
    expect(result.failedOperations).toBe(1);
  });
});

describe('TerminalApiService asks the program', () => {
  it.each([
    [
      'exportSnapshot',
      ['one', 'zip', 'out.zip'],
      { id: 'one', format: 'zip', outputPath: 'out.zip' },
    ],
    ['validateSnapshot', ['one'], { id: 'one' }],
  ])('for %s', async (method, args, data) => {
    const ask = jest.fn().mockResolvedValue({ from: 'program' });
    const api: any = new TerminalApiService({ ask } as never);
    expect(await api[method](...args)).toEqual({ from: 'program' });
    expect(ask).toHaveBeenCalledWith(method, data);
  });

  it.each([
    ['exportSnapshot', ['one']],
    ['validateSnapshot', ['one']],
    ['getSnapshotChanges', ['one']],
    ['compareSnapshots', ['one', 'two']],
    ['getSnapshot', ['one']],
    ['deleteSnapshot', ['one']],
  ])('and passes on that %s went wrong', async (method, args) => {
    const fail = jest.fn().mockRejectedValue(new Error('store damaged'));
    const api: any = new TerminalApiService({
      ask: fail,
      getSnapshotFiles: fail,
      deleteSnapshot: fail,
      getSnapshotById: () => ({ id: 'one' }),
    } as never);
    await expect(api[method](...args)).rejects.toThrow('store damaged');
  });
});

describe('options for chunks', () => {
  const content = `
function first() {
  return second();
}

function second() {
  return third();
}

function third() {
  if (Math.random() > 0.5) {
    return 1;
  }
  return 2;
}
`;
  const files = ['src/a.ts', 'src/a.test.ts', 'lib/b.js', 'empty.ts'];
  const service = connector({
    enhancedCodeChunker: new EnhancedCodeChunker(),
    terminalApiService: {
      getSnapshot: async () => ({
        files: Object.fromEntries([
          ...files.map((file) => [file, {}]),
          ['src/gone.ts', { deleted: true }],
        ]),
      }),
      getSnapshotFileContent: async (_: string, file: string) =>
        file === 'empty.ts' ? '' : content,
    },
  });
  const chunked = async (data: object) =>
    (
      await service.handleChunkSnapshot({ snapshotId: 'one', ...data })
    ).results.map(({ filePath }: any) => filePath);

  it('match files by pattern and leave out tests', async () => {
    expect(await chunked({})).toEqual(files);
    expect(await chunked({ filePatterns: ['src/*.ts'] })).toEqual([
      'src/a.ts',
      'src/a.test.ts',
    ]);
    expect(await chunked({ filePatterns: ['*.js'] })).toEqual(['lib/b.js']);
    expect(await chunked({ filePatterns: ['src/'] })).toHaveLength(2);
    expect(await chunked({ options: { excludeTests: true } })).toEqual([
      'src/a.ts',
      'lib/b.js',
      'empty.ts',
    ]);
  });

  it('accept an empty file, and leave out the surroundings', async () => {
    const ask = (data: object) =>
      service.handleEnhancedChunkFile({ snapshotId: 'one', ...data });
    const empty = await ask({ filePath: 'empty.ts' });
    expect(empty.success).toBe(true);
    expect(empty.summary.averageSize).not.toBeNaN();
    const bare = await ask({
      filePath: 'src/a.ts',
      options: { includeContext: false },
    });
    expect(bare.chunks[0]).not.toHaveProperty('contextInfo');
    const odd = await ask({ filePath: 'src/a.ts', strategy: 'fixed' });
    expect(odd.error).toMatch(/Unknown strategy: fixed\. Use semantic/);
  });

  it('sort by what the CLI calls quality, complexity and type', async () => {
    for (const [sortBy, field] of [
      ['quality', 'qualityScore'],
      ['complexity', 'complexityScore'],
      ['type', 'semanticType'],
    ]) {
      const read = async (sortOrder: string) =>
        (
          await service.handleListChunks({
            snapshotId: 'one',
            filePath: 'src/a.ts',
            sortBy,
            sortOrder,
          })
        ).chunks.map((chunk: any) => chunk[field]);
      const up = await read('asc');
      const sorted = [...up].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      expect(up).toEqual(sorted);
      expect(await read('desc')).toEqual(sorted.reverse());
    }
  });

  it('follow dependencies up to a depth', async () => {
    const link = (id: string, ...to: string[]) => ({
      id,
      relationships: to.map((targetChunkId) => ({
        targetChunkId,
        type: 'calls',
        direction: 'outgoing',
      })),
    });
    const chain = connector({
      enhancedCodeChunker: {
        chunkFileEnhanced: async () => [
          link('a', 'b'),
          link('b', 'c', 'a'),
          link('c', 'd'),
          link('d'),
        ],
      },
      terminalApiService: { getSnapshotFileContent: async () => 'text' },
    });
    const ask = async (maxDepth: number) =>
      (
        await chain.handleGetChunkDependencies({
          chunkId: 'a',
          snapshotId: 'one',
          filePath: 'a.ts',
          includeTransitive: true,
          maxDepth,
        })
      ).dependencies.transitive;
    expect(await ask(1)).toEqual([]);
    expect(await ask(2)).toEqual([{ chunkId: 'c', depth: 2, via: 'b' }]);
    expect(await ask(9)).toEqual([
      { chunkId: 'c', depth: 2, via: 'b' },
      { chunkId: 'd', depth: 3, via: 'c' },
    ]);
  });
});

describe('a large file', () => {
  it('is split without holding up everything else', async () => {
    const part = (i: number) =>
      `export function fn${i}(value: number) {\n  return helper${i}(value);\n}\n\n`;
    const text = Array.from({ length: 8000 }, (_, i) => part(i)).join('');
    let turns = 0;
    let going = true;
    const count = () => {
      turns++;
      if (going) setImmediate(count);
    };
    setImmediate(count);
    const chunks = await new EnhancedCodeChunker().chunkFileEnhanced(
      'a.ts',
      text,
      'one',
    );
    going = false;
    expect(chunks.length).toBe(8000);
    expect(turns).toBeGreaterThan(1);
  });
});
