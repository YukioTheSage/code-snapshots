import * as vscode from 'vscode';
import { log } from '../logger';
import { throwIfCancelled } from '../utils/cancellation';
import { CredentialsManager } from './credentialsManager';

/** A piece of code for the model to read. */
export interface Piece {
  path: string;
  text: string;
}

/** The service said no, or gave an answer that is of no use. */
class ServiceError extends Error {
  constructor(message: string, readonly canRetry = false, readonly wait = 0) {
    super(message);
    this.name = 'ServiceError';
  }
}

const SERVICE = 'https://generativelanguage.googleapis.com/v1beta/models/';
const DEFAULT_MODEL = 'gemini-embedding-2';
const DEFAULT_DIMENSION = 768;
/** Raised when what is sent for a piece changes, so that old vectors are not mixed in. */
const FORMAT = 1;
const ATTEMPTS = 6;
const FIRST_WAIT_MS = 2000;
const LONGEST_WAIT_MS = 60_000;
const TIMEOUT_MS = 60_000;
/** Somebody waits for a question, and there is an answer without the model. */
const QUESTION_TIMEOUT_MS = 5000;
const QUESTIONS_KEPT = 100;

/**
 * Asks Gemini what code means, as vectors: what is alike in meaning is close to
 * each other. Nothing is sent unless the user has stored a key.
 */
export class EmbeddingService {
  /** Questions that were asked before. */
  private readonly questions = new Map<string, number[]>();
  /** Every request waits until then after the service said it has too many. */
  private busyUntil = 0;

  constructor(private readonly credentialsManager: CredentialsManager) {}

  /** Whether there is a key. */
  async isSetUp(): Promise<boolean> {
    return Boolean(await this.credentialsManager.getGeminiApiKey());
  }

  /** What vectors are kept under: only those with the same name can be compared. */
  getName(): string {
    return `${this.getModel()}@${this.getDimension()}#${FORMAT}`;
  }

  getModel(): string {
    return (
      this.config().get<string>('embedding.model', DEFAULT_MODEL).trim() ||
      DEFAULT_MODEL
    );
  }

  getDimension(): number {
    const dimension = this.config().get<number>(
      'embedding.dimension',
      DEFAULT_DIMENSION,
    );
    return Number.isInteger(dimension) && dimension > 0
      ? dimension
      : DEFAULT_DIMENSION;
  }

  /** One vector for each piece, in the same order. */
  async embedPieces(
    pieces: Piece[],
    token?: vscode.CancellationToken,
  ): Promise<number[][]> {
    const requests = pieces.map(({ path, text }) =>
      this.takesTasks()
        ? {
            content: { parts: [{ text }] },
            taskType: 'RETRIEVAL_DOCUMENT',
            title: path,
          }
        : { content: { parts: [{ text: `title: ${path} | text: ${text}` }] } },
    );
    for (let attempt = 1; ; attempt += 1) {
      await this.waitUntilFree(token);
      try {
        return await this.ask(requests, TIMEOUT_MS);
      } catch (error) {
        if (
          !(error instanceof ServiceError) ||
          !error.canRetry ||
          attempt === ATTEMPTS
        ) {
          throw error;
        }
        const wait = Math.min(
          error.wait || FIRST_WAIT_MS * 2 ** (attempt - 1),
          LONGEST_WAIT_MS,
        );
        log(`Embedding: ${error.message}. Next attempt in ${wait} ms.`);
        this.busyUntil = Math.max(this.busyUntil, Date.now() + wait);
      }
    }
  }

  async embedQuestion(question: string): Promise<number[]> {
    const key = `${this.getName()}\n${question}`;
    const known = this.questions.get(key);
    if (known) {
      return known;
    }
    const [vector] = await this.ask(
      [
        this.takesTasks()
          ? {
              content: { parts: [{ text: question }] },
              taskType: 'CODE_RETRIEVAL_QUERY',
            }
          : {
              content: {
                parts: [{ text: `task: code retrieval | query: ${question}` }],
              },
            },
      ],
      QUESTION_TIMEOUT_MS,
    );
    this.questions.set(key, vector);
    if (this.questions.size > QUESTIONS_KEPT) {
      this.questions.delete(this.questions.keys().next().value as string);
    }
    return vector;
  }

  /** The first model has a field for the task, later ones want it in the text. */
  private takesTasks(): boolean {
    return this.getModel() === 'gemini-embedding-001';
  }

  private config(): vscode.WorkspaceConfiguration {
    return vscode.workspace.getConfiguration('vscode-snapshots.semanticSearch');
  }

  private async waitUntilFree(token?: vscode.CancellationToken): Promise<void> {
    const STEP_MS = 250;
    for (;;) {
      if (token) {
        throwIfCancelled(token);
      }
      const left = this.busyUntil - Date.now();
      if (left <= 0) {
        return;
      }
      await new Promise((resolve) =>
        setTimeout(resolve, Math.min(left, STEP_MS)),
      );
    }
  }

  private async ask(requests: object[], timeout: number): Promise<number[][]> {
    const key = await this.credentialsManager.getGeminiApiKey();
    if (!key) {
      throw new ServiceError('There is no Gemini API key');
    }
    const model = this.getModel();
    const dimension = this.getDimension();
    const outputDimensionality = dimension;
    let answer: Response;
    let text: string;
    try {
      answer = await fetch(
        `${SERVICE}${encodeURIComponent(model)}:batchEmbedContents`,
        {
          method: 'POST',
          headers: {
            'content-type': 'application/json',
            'x-goog-api-key': key,
          },
          body: JSON.stringify({
            requests: requests.map((request) => ({
              model: `models/${model}`,
              ...request,
              outputDimensionality,
            })),
          }),
          signal: AbortSignal.timeout(timeout),
        },
      );
      text = await answer.text();
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      throw new ServiceError(`Gemini cannot be reached: ${reason}`, true);
    }
    if (!answer.ok) {
      const canRetry = answer.status === 429 || answer.status >= 500;
      const [, seconds] = /"retryDelay":\s*"([\d.]+)s"/.exec(text) ?? [];
      throw new ServiceError(
        `Gemini answered ${answer.status}: ${readMessage(text)}`,
        canRetry,
        Number(seconds ?? 0) * 1000,
      );
    }
    const { embeddings = [] } = JSON.parse(text) as {
      embeddings?: { values?: number[] }[];
    };
    const vectors = embeddings.map(({ values }) => values ?? []);
    if (
      vectors.length !== requests.length ||
      vectors.some(({ length }) => length !== dimension)
    ) {
      throw new ServiceError('Gemini did not give a vector for each text');
    }
    return vectors;
  }
}

function readMessage(text: string): string {
  try {
    const { error } = JSON.parse(text) as { error?: { message?: string } };
    return error?.message ?? 'no reason given';
  } catch {
    return text.slice(0, 200);
  }
}
