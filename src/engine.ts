import { chmodSync, existsSync } from 'fs';
import * as path from 'path';
import * as readline from 'readline';
import { spawn, type ChildProcessWithoutNullStreams } from 'child_process';
import { log } from './logger';

/**
 * The CodeLapse program: the same one the command line uses. It owns the
 * snapshot store, so everything that saves, reads or restores asks it.
 */
export interface Engine {
  call<T = unknown>(method: string, data?: object): Promise<T>;
  /** For what can take long. Other questions do not have to wait for it. */
  callAside<T = unknown>(method: string, data?: object): Promise<T>;
  /** Use changed settings from the next call on. */
  restart(): void;
  dispose(): void;
}

interface Reply {
  /** Missing when the program could not even start its work. */
  id?: number;
  success: boolean;
  result?: unknown;
  error?: string;
}

interface Waiting {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
}

/** Where the program is: packed with the extension, or built in this repository. */
export function findProgram(
  extensionRoot = path.join(__dirname, '..'),
): string {
  const name = process.platform === 'win32' ? 'codelapse.exe' : 'codelapse';
  const candidates = [
    process.env.CODELAPSE_BIN,
    path.join(extensionRoot, 'bin', name),
    path.join(extensionRoot, 'native', 'codelapse', 'target', 'release', name),
  ];
  const found = candidates.find((file) => file && existsSync(file));
  if (!found) {
    throw new Error(
      `This copy of the extension has no CodeLapse program for ${process.platform}-${process.arch}.`,
    );
  }
  return found;
}

/** Unpacking an extension can lose the permission to run the program. */
export function makeRunnable(program: string): void {
  if (process.platform === 'win32') {
    return;
  }
  try {
    chmodSync(program, 0o755);
  } catch (error) {
    log(`Engine: could not mark ${program} as a program: ${error}`);
  }
}

/**
 * Runs the program once and keeps it, with one line of JSON per question and
 * per answer. It starts with the first question, and again after it stopped.
 */
export class ProgramEngine implements Engine {
  private child?: ChildProcessWithoutNullStreams;
  private waiting = new Map<number, Waiting>();
  private lastId = 0;
  private disposed = false;

  constructor(
    private readonly workspaceRoot: string,
    /** Settings that win over the ones in `.vscode/codelapse.json`. */
    private readonly settings: () => object,
    private readonly program: () => string = findProgram,
  ) {}

  public async call<T = unknown>(
    method: string,
    data: object = {},
  ): Promise<T> {
    if (this.disposed) {
      throw new Error('CodeLapse is shutting down.');
    }
    const child = this.child ?? this.start();
    const waiting = this.waiting;
    const id = ++this.lastId;
    return new Promise<T>((resolve, reject) => {
      waiting.set(id, {
        resolve: resolve as (result: unknown) => void,
        reject,
      });
      child.stdin.write(`${JSON.stringify({ id, method, data })}\n`);
    });
  }

  /** In a program of its own, because one answers one question after the other. */
  public async callAside<T = unknown>(
    method: string,
    data: object = {},
  ): Promise<T> {
    const other = new ProgramEngine(
      this.workspaceRoot,
      this.settings,
      this.program,
    );
    try {
      return await other.call<T>(method, data);
    } finally {
      other.dispose();
    }
  }

  public restart(): void {
    // The old one still answers what it was asked, and then stops.
    this.child?.stdin.end();
    this.child = undefined;
  }

  public dispose(): void {
    this.disposed = true;
    this.restart();
  }

  private start(): ChildProcessWithoutNullStreams {
    const program = this.program();
    makeRunnable(program);
    const child = spawn(
      program,
      [
        'serve',
        '--workspace',
        this.workspaceRoot,
        '--settings',
        JSON.stringify(this.settings()),
      ],
      { cwd: this.workspaceRoot, windowsHide: true },
    );
    const waiting = new Map<number, Waiting>();
    let problem = '';
    let refusal: string | undefined;

    const stopped = (reason: string) => {
      if (this.child === child) {
        this.child = undefined;
      }
      for (const { reject } of waiting.values()) {
        reject(
          new Error(
            refusal ?? `The CodeLapse program ${reason}. ${problem}`.trim(),
          ),
        );
      }
      waiting.clear();
    };
    child.on('error', (error) => {
      problem = error.message;
      stopped('could not run');
    });
    child.on('close', (code, signal) => stopped(`stopped (${signal ?? code})`));
    // Writing to a program that just stopped; `close` tells the callers.
    child.stdin.on('error', (error) => log(`Engine: ${error.message}`));
    child.stderr.setEncoding('utf8').on('data', (text: string) => {
      problem = text.trim().slice(-1000);
      log(`Engine: ${text.trim()}`);
    });
    readline
      .createInterface({ input: child.stdout, crlfDelay: Infinity })
      .on('line', (line) => {
        let reply: Reply;
        try {
          reply = JSON.parse(line) as Reply;
        } catch {
          log(`Engine: not an answer: ${line.slice(0, 200)}`);
          return;
        }
        if (reply.id === undefined) {
          refusal = reply.error;
          return;
        }
        const caller = waiting.get(reply.id);
        waiting.delete(reply.id);
        if (reply.success) {
          caller?.resolve(reply.result);
        } else {
          caller?.reject(new Error(reply.error ?? 'Unknown error'));
        }
      });

    log(`Engine: started ${program}`);
    this.waiting = waiting;
    this.child = child;
    return child;
  }
}
