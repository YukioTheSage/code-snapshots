import * as vscode from 'vscode';
import { EmbeddingService } from '../embeddingService';

let settings: Record<string, unknown>;
let key: string | undefined;
let asked: { url: string; key: string; requests: any[] }[];
let answers: (() => Response)[];

const vector = (first: number) => [first, 1, 0];
const isFine = () =>
  new Response(
    JSON.stringify({
      embeddings: asked[asked.length - 1].requests.map((_, i) => ({
        values: vector(i),
      })),
    }),
  );
const isBusy = (delay?: string) =>
  new Response(
    JSON.stringify({
      error: { message: 'Quota', details: [{ retryDelay: delay }] },
    }),
    { status: 429 },
  );

beforeEach(() => {
  settings = { 'embedding.dimension': 3 };
  key = 'secret';
  asked = [];
  answers = [];
  (vscode.workspace.getConfiguration as jest.Mock).mockReturnValue({
    get: (name: string, fallback: unknown) => settings[name] ?? fallback,
  });
  jest
    .spyOn(globalThis, 'fetch')
    .mockImplementation(async (url, options: any) => {
      asked.push({
        url: String(url),
        key: options.headers['x-goog-api-key'],
        requests: JSON.parse(options.body).requests,
      });
      return (answers.shift() ?? isFine)();
    });
});
afterEach(() => jest.restoreAllMocks());

const service = () =>
  new EmbeddingService({ getGeminiApiKey: async () => key } as never);

it('reads many pieces with one request, one vector for each', async () => {
  const pieces = [
    { path: 'a.ts', text: 'one' },
    { path: 'b.ts', text: 'two' },
  ];
  expect(await service().embedPieces(pieces)).toEqual([vector(0), vector(1)]);
  expect(asked).toEqual([
    {
      url: 'https://generativelanguage.googleapis.com/v1beta/models/gemini-embedding-2:batchEmbedContents',
      key: 'secret',
      requests: ['title: a.ts | text: one', 'title: b.ts | text: two'].map(
        (text) => ({
          model: 'models/gemini-embedding-2',
          content: { parts: [{ text }] },
          outputDimensionality: 3,
        }),
      ),
    },
  ]);
});

it('asks each question once, in the way the model wants it', async () => {
  const embedding = service();
  await embedding.embedQuestion('where?');
  await embedding.embedQuestion('where?');
  expect(asked).toHaveLength(1);
  expect(asked[0].requests[0].content.parts[0].text).toBe(
    'task: code retrieval | query: where?',
  );
  settings['embedding.model'] = 'gemini-embedding-001';
  await embedding.embedQuestion('where?');
  expect(asked[1].requests[0]).toMatchObject({
    content: { parts: [{ text: 'where?' }] },
    taskType: 'CODE_RETRIEVAL_QUERY',
  });
});

it('names vectors after what they depend on', () => {
  const embedding = service();
  const before = embedding.getName();
  settings['embedding.dimension'] = 1536;
  const other = embedding.getName();
  settings['embedding.model'] = 'gemini-embedding-001';
  expect(new Set([before, other, embedding.getName()]).size).toBe(3);
  settings = { 'embedding.dimension': -1 };
  expect(embedding.getDimension()).toBe(768);
});

it('waits as long as the service says, and tries again', async () => {
  answers = [() => isBusy('0.3s'), () => new Response('oops', { status: 503 })];
  jest.useFakeTimers();
  const run = service().embedPieces([{ path: 'a', text: 'b' }]);
  await jest.advanceTimersByTimeAsync(200);
  expect(asked).toHaveLength(1);
  await jest.advanceTimersByTimeAsync(200);
  expect(asked).toHaveLength(2);
  await jest.advanceTimersByTimeAsync(10_000);
  jest.useRealTimers();
  expect(await run).toEqual([vector(0)]);
});

it('does not repeat what cannot work, and says why', async () => {
  answers = [
    () =>
      new Response(JSON.stringify({ error: { message: 'Key not valid' } }), {
        status: 400,
      }),
    () => new Response(JSON.stringify({ embeddings: [{ values: [1] }] })),
  ];
  const pieces = [{ path: 'a', text: 'b' }];
  await expect(service().embedPieces(pieces)).rejects.toThrow(
    'Gemini answered 400: Key not valid',
  );
  await expect(service().embedPieces(pieces)).rejects.toThrow(
    'did not give a vector',
  );
  expect(asked).toHaveLength(2);
});

it('does nothing without a key, and stops when cancelled', async () => {
  const token = { isCancellationRequested: true } as vscode.CancellationToken;
  await expect(
    service().embedPieces([{ path: 'a', text: 'b' }], token),
  ).rejects.toThrow('cancelled');
  key = undefined;
  expect(await service().isSetUp()).toBe(false);
  await expect(service().embedQuestion('x')).rejects.toThrow('no Gemini');
  expect(asked).toEqual([]);
});
