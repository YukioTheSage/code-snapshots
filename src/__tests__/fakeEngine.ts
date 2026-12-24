import type { Engine } from '../engine';
import type { Snapshot } from '../snapshotManager';

type Answer = unknown | ((data: any) => unknown);

export interface FakeEngine extends Engine {
  call: jest.Mock;
  restart: jest.Mock;
  dispose: jest.Mock;
  /** What the store has. Tests change it as the program would. */
  store: { snapshots: Snapshot[]; current: string | null };
}

/** Stands in for the program: a list of snapshots, and an answer per method. */
export function fakeEngine(
  answers: Record<string, Answer> = {},
  snapshots: Snapshot[] = [],
  current: string | null = null,
): FakeEngine {
  const store = { snapshots, current };
  const known: Record<string, Answer> = {
    getSnapshots: () => store.snapshots.map((snapshot) => ({ ...snapshot })),
    getStatus: () => ({ currentSnapshot: store.current }),
    getSnapshotChanges: { added: [], modified: [], deleted: [] },
    ...answers,
  };
  return {
    store,
    call: jest.fn(async (method: string, data?: object) => {
      if (!(method in known)) {
        throw new Error(`The test has no answer for ${method}`);
      }
      const answer = known[method];
      return typeof answer === 'function' ? await answer(data) : answer;
    }),
    restart: jest.fn(),
    dispose: jest.fn(),
  };
}

export function snapshot(id: string, timestamp: number): Snapshot {
  return { id, timestamp, description: id };
}
