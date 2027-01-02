import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import { findProgram, ProgramEngine } from '../../engine';
import { SnapshotManager } from '../../snapshotManager';
import { EnhancedSemanticSearchOptions } from '../../types/enhancedSearch';
import { SemanticSearchService } from '../semanticSearchService';

const extensionRoot = path.join(__dirname, '..', '..', '..');

function programIsBuilt(): boolean {
  try {
    findProgram(extensionRoot);
    return true;
  } catch {
    return false;
  }
}

const CART = `export class Cart {
  private items: Item[] = [];

  /** What the customer has to pay. */
  computeTotal(): number {
    return this.items.reduce((sum, item) => sum + item.price, 0);
  }
}
`;

// Needs CODELAPSE_BIN, or a release build in native/codelapse.
(programIsBuilt() ? describe : describe.skip)('search', () => {
  let root: string;
  let engine: ProgramEngine;
  let manager: SnapshotManager;
  let service: SemanticSearchService;
  let key: string | undefined;
  let settings: Record<string, unknown>;
  /** The texts the AI model got. */
  let read: string[];
  let status: number;

  beforeEach(async () => {
    root = fs.realpathSync(
      fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-search-')),
    );
    key = undefined;
    read = [];
    status = 200;
    settings = { 'embedding.dimension': 2 };
    (vscode.workspace.getConfiguration as jest.Mock).mockReturnValue({
      get: (name: string, fallback: unknown) => settings[name] ?? fallback,
      inspect: () => undefined,
    });
    (vscode.window as any).withProgress = jest.fn((_, run) =>
      run({ report: jest.fn() }, { isCancellationRequested: false }),
    );
    // Texts about a zoo are close to each other, and far from all others.
    jest.spyOn(globalThis, 'fetch').mockImplementation(async (_, options) => {
      const { requests } = JSON.parse(String(options?.body));
      const texts = requests.map(
        (request: any) => request.content.parts[0].text,
      );
      read.push(...texts);
      const embeddings = texts.map((text: string) => ({
        values: /giraffe|animals/.test(text) ? [1, 0] : [0, 1],
      }));
      return new Response(JSON.stringify({ embeddings }), { status });
    });
    (vscode.workspace as any).workspaceFolders = [
      { uri: vscode.Uri.file(root) },
    ];
    (vscode.window as any).visibleTextEditors = [];
    engine = new ProgramEngine(
      root,
      () => ({}),
      () => findProgram(extensionRoot),
    );
    manager = new SnapshotManager(engine);
    service = new SemanticSearchService(manager, {
      getGeminiApiKey: async () => key,
    } as never);
    write('src/cart.ts', CART);
    write('src/cart.test.ts', "test('computeTotal of a cart', () => {});\n");
    write('zoo.txt', 'giraffe, lion, zebra\n');
    await manager.takeSnapshot('first');
  });

  afterEach(async () => {
    jest.restoreAllMocks();
    service.dispose();
    engine.dispose();
    await fs.promises.rm(root, { recursive: true, force: true, maxRetries: 9 });
  });

  function write(file: string, content: string): void {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), content);
  }

  const files = async (query: string) =>
    (await service.searchCode({ query })).map(({ filePath }) => filePath);

  it('works without a key, and sends nothing', async () => {
    const [best] = await service.searchCode({ query: 'total of the cart' });
    expect(best).toMatchObject({
      filePath: 'src/cart.ts',
      startLine: 1,
      endLine: 8,
      isGone: false,
      snapshot: { description: 'first' },
      matchedWords: ['total', 'cart'],
    });
    expect(best.content).toBe(CART);
    expect(await service.prepare()).toEqual({
      snapshots: 1,
      files: 0,
      read: 0,
    });
    expect(await files('animals')).toEqual([]);
    expect(
      await service.searchCode({ query: 'cart', scoreThreshold: 1.5 }),
    ).not.toEqual([]);
    expect(fetch).not.toHaveBeenCalled();
  });

  it('goes by meaning too when the AI model has read the code', async () => {
    key = 'secret';
    // There is nothing to compare the question with yet.
    await files('animals');
    expect(read).toEqual([]);

    expect(await service.prepare()).toMatchObject({ read: 3 });
    expect((await files('animals'))[0]).toBe('zoo.txt');

    // Only what is new is sent.
    read = [];
    write('new.ts', 'export const answer = 42;\n');
    await manager.takeSnapshot('second');
    expect(await service.prepare()).toMatchObject({ files: 1, read: 1 });
    expect(read).toEqual(['title: new.ts | text: export const answer = 42;\n']);
  });

  it('also reads what a snapshot adds meanwhile', async () => {
    key = 'secret';
    const answer = (fetch as jest.Mock).getMockImplementation() as typeof fetch;
    (fetch as jest.Mock).mockImplementationOnce(async (...request) => {
      write('farm.txt', 'cow, goat, hen\n');
      await manager.takeSnapshot('second');
      return await answer(...(request as Parameters<typeof fetch>));
    });
    await expect(service.prepare()).resolves.toMatchObject({ read: 4 });
    expect(read.join()).toContain('goat');
  });

  it('still finds words when the AI model does not answer', async () => {
    key = 'secret';
    await service.prepare();
    status = 400;
    expect((await files('cart total'))[0]).toBe('src/cart.ts');
    await files('cart sum');
    expect(vscode.window.showWarningMessage).toHaveBeenCalledTimes(1);
    write('new.ts', 'export const answer = 42;\n');
    await manager.takeSnapshot('second');
    await expect(service.prepare()).rejects.toThrow('Gemini answered 400');
  });

  it('follows new snapshots only if that is wanted', async () => {
    key = 'secret';
    write('a.ts', 'export const a = 1;\n');
    await manager.takeSnapshot('second');
    expect(read).toEqual([]);
    settings['semanticSearch.autoIndex'] = true;
    write('b.ts', 'export const b = 1;\n');
    await manager.takeSnapshot('third');
    for (let i = 0; i < 100 && read.length < 5; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    expect(read).toHaveLength(5);
  });

  it('keeps the order for agents, unless they want another', async () => {
    const search = (options: object) =>
      service.searchCodeEnhanced(options as EnhancedSemanticSearchOptions);
    const plain = await files('computeTotal cart');
    const enhanced = await search({
      query: 'computeTotal cart',
    });
    expect(enhanced.map(({ filePath }) => filePath)).toEqual(plain);
    expect(plain).toEqual(['src/cart.ts', 'src/cart.test.ts']);
    expect(enhanced[0].qualityMetrics.readabilityScore).toBeGreaterThan(0);
    const one = { query: 'cart', limit: 1 };
    expect(await search(one)).toHaveLength(1);
    const byQuality = await search({
      query: 'computeTotal cart',
      rankingStrategy: 'quality',
    });
    expect(byQuality[0].rankingScore).toBeDefined();
    const filtered = await search({
      query: 'computeTotal cart',
      filterCriteria: { excludeFilePatterns: ['*.test.*'] },
    });
    expect(filtered).toHaveLength(1);
  });
});
