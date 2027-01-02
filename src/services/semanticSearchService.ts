import * as vscode from 'vscode';
import { log, logVerbose } from '../logger';
import { SnapshotManager, Snapshot } from '../snapshotManager';
import {
  EnhancedSemanticSearchOptions,
  EnhancedSemanticSearchResult,
  ProcessedQuery,
} from '../types/enhancedSearch';
import { QualityMetrics } from '../types/enhancedChunking';
import { throwIfCancelled } from '../utils/cancellation';
import { runWithConcurrencyLimit } from '../utils/concurrency';
import { CredentialsManager } from './credentialsManager';
import { EmbeddingService, Piece } from './embeddingService';
import { EnhancedCodeChunker } from './enhancedCodeChunker';
import { QueryProcessor } from './queryProcessor';
import { ResultManager } from './resultManager';

export interface SemanticSearchOptions {
  query: string;
  snapshotIds?: string[];
  limit?: number;
  languages?: string[];
  /** The lowest score that is still shown, from 0 to 1. */
  scoreThreshold?: number;
  /** Does not send the question to the AI model, even if there is a key. */
  onlyWords?: boolean;
}

export interface SemanticSearchResult {
  /** The newest snapshot that has this code. */
  snapshotId: string;
  snapshot: Snapshot;
  filePath: string;
  /** From 1. */
  startLine: number;
  /** The last line that belongs to it. */
  endLine: number;
  /**
   * How much of the question is in the code, or how close it is in meaning, from
   * 0 to 1. The order of the results also goes by other things.
   */
  score: number;
  /** Set when results were put in an order of their own. */
  rankingScore?: number;
  content: string;
  timestamp: number;
  /** The words of the question that were found, without their endings. */
  matchedWords?: string[];
  /** The code is not in the newest state of the file any more. */
  isGone?: boolean;
  qualityMetrics?: QualityMetrics;
}

/** What a search found, the best first. */
export interface SearchAnswer {
  results: SemanticSearchResult[];
  byMeaning: boolean;
  /** What the snapshots are written in, the most used first. */
  languages: string[];
}

/** What preparing for search did. */
export interface PreparedSearch {
  snapshots: number;
  /** New ones, which no earlier run had. */
  files: number;
  /** Pieces of code that the AI model read. */
  read: number;
}

/** What the program answers. */
interface Answer {
  results: (Omit<SemanticSearchResult, 'snapshot'> & {
    snapshotId: string;
  })[];
  metadata: {
    piecesSearched: number;
    byMeaning: boolean;
    languages: string[];
  };
}
interface Unread {
  total: number;
  pieces: (Piece & { key: string })[];
}

const DEFAULT_LIMIT = 20;
const MOST_RESULTS = 100;
/** Pieces the model reads with one request, and requests at the same time. */
const PIECES_PER_REQUEST = 50;
const REQUESTS = 4;
/** Pieces that are taken from the program at once. */
const PIECES_PER_ROUND = 1000;
const CHUNKED_AT_ONCE = 4;

/**
 * Finds code in snapshots. The CodeLapse program has the index and does the
 * search. If there is a key for Gemini, that reads the code too, and the program
 * goes by meaning as well as by words.
 */
export class SemanticSearchService implements vscode.Disposable {
  private readonly embeddingService: EmbeddingService;
  private readonly codeChunker = new EnhancedCodeChunker();
  private readonly queryProcessor = new QueryProcessor();
  private readonly resultManager = new ResultManager();
  private readonly subscriptions: vscode.Disposable[];
  private readonly disposal = new vscode.CancellationTokenSource();
  /** The background run, and whether something changed since it started. */
  private background?: Promise<void>;
  private isStale = false;
  /** What went wrong with the AI model, so that it is told once. */
  private readonly toldProblems = new Set<string>();

  constructor(
    private readonly snapshotManager: SnapshotManager,
    credentialsManager: CredentialsManager,
  ) {
    this.embeddingService = new EmbeddingService(credentialsManager);
    this.subscriptions = [
      snapshotManager.onDidChangeSnapshots(() => this.prepareInBackground()),
      vscode.workspace.onDidChangeConfiguration((event) => {
        const section = 'vscode-snapshots.semanticSearch';
        if (
          event.affectsConfiguration(`${section}.chunkSize`) ||
          event.affectsConfiguration(`${section}.chunkOverlap`)
        ) {
          this.codeChunker.refreshConfig();
        }
      }),
    ];
  }

  dispose(): void {
    this.disposal.cancel();
    this.disposal.dispose();
    this.subscriptions.forEach((subscription) => subscription.dispose());
  }

  getSnapshotById(snapshotId: string): Snapshot | undefined {
    return this.snapshotManager.getSnapshotById(snapshotId);
  }

  getWorkspaceRoot(): string | undefined {
    return this.snapshotManager.getWorkspaceRoot() ?? undefined;
  }

  // ---- Searching ----

  /** The best first. */
  async searchCode(
    options: SemanticSearchOptions,
  ): Promise<SemanticSearchResult[]> {
    return (await this.search(options)).results;
  }

  async search(options: SemanticSearchOptions): Promise<SearchAnswer> {
    const started = Date.now();
    const { query, snapshotIds, languages, limit, scoreThreshold } = options;
    const { results, metadata } = await this.snapshotManager.ask<Answer>(
      'searchCode',
      {
        query,
        snapshotIds,
        languages,
        limit: limit || DEFAULT_LIMIT,
        scoreThreshold: Math.min(1, Math.max(0, scoreThreshold || 0)),
        ...(options.onlyWords ? {} : await this.readQuestion(query)),
      },
    );
    logVerbose(
      `Search: ${results.length} of ${metadata.piecesSearched} pieces in ${
        Date.now() - started
      } ms, by ${metadata.byMeaning ? 'words and meaning' : 'words'}`,
    );
    return {
      results: results.flatMap((result) => {
        const snapshot = this.snapshotManager.getSnapshotById(
          result.snapshotId,
        );
        return snapshot ? [{ ...result, snapshot }] : [];
      }),
      byMeaning: metadata.byMeaning,
      languages: metadata.languages,
    };
  }

  /** Whether there is a key for the AI model. */
  async canGoByMeaning(): Promise<boolean> {
    return await this.embeddingService.isSetUp();
  }

  /** The same, with what AI agents want to know about each result. */
  async searchCodeEnhanced(
    options: EnhancedSemanticSearchOptions,
  ): Promise<EnhancedSemanticSearchResult[]> {
    const limit = options.limit || DEFAULT_LIMIT;
    const keepsOrder = (options.rankingStrategy ?? 'relevance') === 'relevance';
    const leavesOut =
      Boolean(options.maxResultsPerFile) ||
      Object.keys(options.filterCriteria ?? {}).length > 0;
    let results = await this.searchCode({
      ...options,
      limit:
        keepsOrder && !leavesOut ? limit : Math.min(MOST_RESULTS, limit * 3),
    });
    if (options.maxResultsPerFile) {
      results = limitPerFile(results, options.maxResultsPerFile);
    }
    if (options.includeQualityMetrics !== false) {
      results = await runWithConcurrencyLimit(
        results,
        CHUNKED_AT_ONCE,
        (result) => this.measureQuality(result),
      );
    }
    const query = await this.describeQuery(options);
    const enhanced = keepsOrder
      ? await this.resultManager.describeResults(results, query, options)
      : (await this.resultManager.processResults(results, query, options))
          .results;
    return enhanced.slice(0, limit);
  }

  private async describeQuery(
    options: EnhancedSemanticSearchOptions,
  ): Promise<ProcessedQuery> {
    const { query, languages, searchMode, rankingStrategy } = options;
    const processed = await this.queryProcessor.processQuery(query, {
      language: languages?.[0],
      languages,
    });
    processed.searchStrategy.mode = searchMode ?? processed.searchStrategy.mode;
    processed.searchStrategy.ranking = rankingStrategy ?? 'relevance';
    // Only what the user asked for. The program puts tests lower by itself.
    processed.filters = options.filterCriteria ?? {};
    return processed;
  }

  private async measureQuality(
    result: SemanticSearchResult,
  ): Promise<SemanticSearchResult> {
    try {
      const [chunk] = await this.codeChunker.chunkFileEnhanced(
        result.filePath,
        result.content,
        result.snapshotId,
      );
      return chunk
        ? { ...result, qualityMetrics: chunk.qualityMetrics }
        : result;
    } catch (error) {
      log(`Search: cannot measure ${result.filePath}: ${error}`);
      return result;
    }
  }

  /** The question as the AI model sees it, if there is something to compare. */
  private async readQuestion(
    question: string,
  ): Promise<{ model: string; vector: string } | undefined> {
    try {
      if (!(await this.embeddingService.isSetUp())) {
        return undefined;
      }
      const model = this.embeddingService.getName();
      const { known } = await this.snapshotManager.ask<{ known: number }>(
        'getPiecesWithoutVector',
        { model, limit: 0 },
      );
      if (known === 0) {
        return undefined;
      }
      const vector = await this.embeddingService.embedQuestion(question);
      return { model, vector: encode(vector) };
    } catch (error) {
      this.tellProblem(error);
      return undefined;
    }
  }

  private tellProblem(error: unknown): void {
    const reason = error instanceof Error ? error.message : String(error);
    log(`Search: the AI model did not help: ${reason}`);
    if (!this.toldProblems.has(reason)) {
      this.toldProblems.add(reason);
      void vscode.window.showWarningMessage(
        `Search works by words only for now. ${reason}`,
      );
    }
  }

  // ---- Preparing ----

  /**
   * Gets snapshots ready before anybody searches: all of them if no ids are
   * given. Code the AI model has read once is not sent again.
   */
  async prepare(snapshotIds: string[] = []): Promise<PreparedSearch> {
    return vscode.window.withProgress(
      {
        location: vscode.ProgressLocation.Notification,
        title: 'Preparing snapshots for search',
        cancellable: true,
      },
      (progress, token) => this.prepareQuietly(snapshotIds, token, progress),
    );
  }

  private async prepareQuietly(
    snapshotIds: string[],
    token: vscode.CancellationToken,
    progress?: vscode.Progress<{ message?: string; increment?: number }>,
  ): Promise<PreparedSearch> {
    const { snapshotsIndexed, filesAdded } = await this.snapshotManager.ask<{
      snapshotsIndexed: number;
      filesAdded: number;
    }>('prepareSearch', { snapshotIds });
    const read = (await this.embeddingService.isSetUp())
      ? await this.readCode(snapshotIds, token, progress)
      : 0;
    log(
      `Search: ${snapshotsIndexed} snapshots are ready, ${filesAdded} files are new, the AI model read ${read} pieces`,
    );
    return { snapshots: snapshotsIndexed, files: filesAdded, read };
  }

  /** Lets the AI model read what it does not know yet. */
  private async readCode(
    snapshotIds: string[],
    token: vscode.CancellationToken,
    progress?: vscode.Progress<{ message?: string; increment?: number }>,
  ): Promise<number> {
    const model = this.embeddingService.getName();
    const sent = new Set<string>();
    let read = 0;
    for (;;) {
      const { total, pieces } = await this.snapshotManager.ask<Unread>(
        'getPiecesWithoutVector',
        { model, snapshotIds, limit: PIECES_PER_ROUND },
      );
      if (pieces.length === 0) {
        return read;
      }
      if (pieces.some(({ key }) => sent.has(key))) {
        throw new Error('The program did not keep what the AI model made.');
      }
      pieces.forEach(({ key }) => sent.add(key));
      // It can grow, as snapshots can be taken meanwhile.
      const all = read + total;
      const requests: (typeof pieces)[] = [];
      for (let i = 0; i < pieces.length; i += PIECES_PER_REQUEST) {
        requests.push(pieces.slice(i, i + PIECES_PER_REQUEST));
      }
      let hasFailed = false;
      await runWithConcurrencyLimit(requests, REQUESTS, async (batch) => {
        if (hasFailed) {
          return;
        }
        const vectors = await this.embeddingService
          .embedPieces(batch, token)
          .catch((error) => {
            hasFailed = true;
            throw error;
          });
        throwIfCancelled(token);
        await this.snapshotManager.ask('saveVectors', {
          model,
          keys: batch.map(({ key }) => key),
          vectors: vectors.map(encode),
        });
        read += batch.length;
        progress?.report({
          message: `${read} of ${all} pieces of code read by Gemini`,
          increment: (batch.length / all) * 100,
        });
      });
    }
  }

  /** Follows new snapshots, if the user wants that. One run at a time. */
  prepareInBackground(): void {
    const isWanted = vscode.workspace
      .getConfiguration('vscode-snapshots')
      .get<boolean>('semanticSearch.autoIndex', false);
    if (!isWanted || this.disposal.token.isCancellationRequested) {
      return;
    }
    this.isStale = true;
    this.background ??= this.runInBackground().finally(() => {
      this.background = undefined;
    });
  }

  private async runInBackground(): Promise<void> {
    while (this.isStale && !this.disposal.token.isCancellationRequested) {
      this.isStale = false;
      try {
        await this.prepareQuietly([], this.disposal.token);
      } catch (error) {
        log(`Search: preparing in the background failed: ${error}`);
      }
    }
  }
}

function limitPerFile(
  results: SemanticSearchResult[],
  most: number,
): SemanticSearchResult[] {
  const counts = new Map<string, number>();
  return results.filter(({ filePath }) => {
    const count = (counts.get(filePath) ?? 0) + 1;
    counts.set(filePath, count);
    return count <= most;
  });
}

/** Numbers of 4 bytes, the lowest first, as base64. */
function encode(vector: number[]): string {
  const bytes = Buffer.alloc(vector.length * 4);
  vector.forEach((number, i) => bytes.writeFloatLE(number, i * 4));
  return bytes.toString('base64');
}
