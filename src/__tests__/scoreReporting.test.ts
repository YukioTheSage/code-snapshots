import { ResultManager } from '../services/resultManager';

function rawResult(overrides: Record<string, unknown>) {
  return {
    id: 'c1',
    chunkId: 'c1',
    snapshotId: 'snap1',
    filePath: 'src/a.ts',
    content: 'alpha',
    startLine: 0,
    endLine: 1,
    score: 0.52,
    timestamp: 1,
    language: 'typescript',
    ...overrides,
  };
}

/**
 * A ProcessedQuery with no filters and no diversification, so every fixture
 * result reaches the score assertions.
 */
function processedQuery() {
  return {
    originalQuery: 'unrelated query',
    enhancedQuery: 'unrelated query',
    intent: {
      primary: 'find_implementation',
      secondary: [],
      confidence: 0.9,
      context: [],
      suggestedParameters: {},
    },
    searchStrategy: {
      mode: 'semantic',
      ranking: 'relevance',
      diversification: false,
      contextRadius: 5,
      boostFactors: [],
      penaltyFactors: [],
    },
    filters: undefined,
    expectedResultTypes: [],
    complexityScore: 0.5,
    processingMetadata: {
      processingTime: 0,
      enhancementsApplied: [],
      autoFiltersApplied: [],
      warnings: [],
      improvementSuggestions: [],
    },
  } as never;
}

function threeResults() {
  return [
    rawResult({ id: 'c1', chunkId: 'c1', score: 0.52, timestamp: 1 }),
    rawResult({
      id: 'c2',
      chunkId: 'c2',
      filePath: 'src/b.ts',
      content: 'beta',
      score: 0.51,
      timestamp: 2,
    }),
    rawResult({
      id: 'c3',
      chunkId: 'c3',
      filePath: 'src/c.ts',
      content: 'gamma',
      score: 0.5,
      timestamp: 3,
    }),
  ];
}

const options = {
  limit: 10,
  scoreThreshold: 0.1,
  includeExplanations: true,
} as never;

describe('score reporting', () => {
  it('preserves raw cosine similarity on the returned result', async () => {
    const manager = new ResultManager();

    const processed = await manager.processResults(
      threeResults() as never,
      processedQuery(),
      options,
    );

    expect(processed.results.length).toBeGreaterThan(0);

    // The bug: the top result was min-max rescaled to exactly 1.0 and written
    // back over `score`, so every query -- including nonsense -- reported the
    // top hit as a 100% match.
    expect(processed.results.every((r) => r.score <= 0.52)).toBe(true);
    expect(processed.results.every((r) => r.score >= 0.5)).toBe(true);
    expect(processed.results.some((r) => r.score === 1)).toBe(false);
  });

  it('keeps the normalized value for ranking, available as rankingScore', async () => {
    const manager = new ResultManager();

    const processed = await manager.processResults(
      threeResults() as never,
      processedQuery(),
      options,
    );

    // Normalization is a ranking device and must still happen -- it just must
    // not be what the user is shown as a similarity.
    const rankingScores = processed.results.map((r) => r.rankingScore);
    expect(rankingScores.every((s) => typeof s === 'number')).toBe(true);
    expect(Number.isFinite(Math.max(...(rankingScores as number[])))).toBe(
      true,
    );
  });

  it('orders by rankingScore, so the composite ranking survives', async () => {
    const manager = new ResultManager();

    const processed = await manager.processResults(
      threeResults() as never,
      processedQuery(),
      options,
    );

    // The returned order must still be driven by the ranking value. Sorting on
    // the raw similarity instead would silently discard the composite ranking
    // that ResultManager exists to compute.
    const ordering = processed.results.map((r) => r.rankingScore as number);
    const descending = [...ordering].sort((a, b) => b - a);
    expect(ordering).toEqual(descending);
  });

  it('ranks by composite while still reporting the raw similarity', async () => {
    const manager = new ResultManager();

    // 'boosted' has the worst cosine similarity but matches the hasTests boost
    // factor, so it takes the top rank. Verified: without `rankingScore` this
    // returns the 0.5-similarity result first while reporting its score as 1.0.
    const results = [
      rawResult({
        id: 'high',
        chunkId: 'high',
        filePath: 'src/plain.ts',
        content: 'const x = 1;',
        score: 0.9,
        timestamp: 1,
      }),
      rawResult({
        id: 'mid',
        chunkId: 'mid',
        filePath: 'src/middle.ts',
        content: 'const y = 2;',
        score: 0.7,
        timestamp: 2,
      }),
      rawResult({
        id: 'boosted',
        chunkId: 'boosted',
        filePath: 'src/thing.test.ts',
        content: 'function test() { /* test code */ }',
        score: 0.5,
        timestamp: 3,
      }),
    ];

    const boostedQuery = processedQuery() as {
      searchStrategy: { boostFactors: unknown[] };
    };
    boostedQuery.searchStrategy.boostFactors = [
      {
        condition: 'hasTests',
        multiplier: 3,
        description: 'boost tests',
        weight: 1,
      },
    ];

    const processed = await manager.processResults(
      results as never,
      boostedQuery as never,
      options,
    );

    const top = processed.results[0];
    expect(top.filePath).toBe('src/thing.test.ts');
    // The whole point: the top-ranked result reports its real similarity, not
    // the fact that it ranked first.
    expect(top.score).toBe(0.5);
    expect(top.rankingScore).toBeGreaterThan(0.9);
  });
});
