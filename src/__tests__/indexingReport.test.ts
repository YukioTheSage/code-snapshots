import { TerminalApiService } from '../services/terminalApiService';

describe('TerminalApiService.indexSnapshots reporting', () => {
  function apiWithOutcome(outcome: unknown) {
    const api = new TerminalApiService({
      getSnapshots: () => [{ id: 'a' }, { id: 'b' }, { id: 'c' }],
    } as never);
    (
      api as unknown as { semanticSearchService: unknown }
    ).semanticSearchService = {
      prepare: jest.fn().mockResolvedValue(outcome),
    };
    return api;
  }

  it('reports success with the indexed count when nothing failed', async () => {
    const api = apiWithOutcome({ snapshots: 3, files: 7, read: 0 });

    const result = await api.indexSnapshots();

    expect(result.success).toBe(true);
    expect(result.snapshotsIndexed).toBe(3);
    expect(result.filesIndexed).toBe(7);
    expect(result.error).toBeUndefined();
  });

  it('treats an empty id list as every snapshot', async () => {
    const api = new TerminalApiService({
      getSnapshots: () => [{ id: 'a' }, { id: 'b' }],
    } as never);
    const prepare = jest.fn().mockResolvedValue({
      snapshots: 2,
      files: 0,
      read: 0,
    });
    (
      api as unknown as { semanticSearchService: unknown }
    ).semanticSearchService = { prepare };

    const result = await api.indexSnapshots({ snapshotIds: [] });

    // The regression: [] used to take the explicit-ids branch and answer
    // "Individual snapshot indexing not supported".
    expect(prepare).toHaveBeenCalledWith([]);
    expect(result.success).toBe(true);
    expect(result.snapshotsIndexed).toBe(2);
  });

  it.each([
    ['a string', 'a'],
    ['an object', { ids: ['a'] }],
    ['null', null],
    ['a non-string element', ['a', 5]],
    ['a blank string element', ['']],
    ['a whitespace-only element', ['  ']],
  ])(
    'refuses %s as snapshotIds with a clean error',
    async (_label, snapshotIds) => {
      const api = new TerminalApiService({} as never);
      const prepare = jest.fn();
      (
        api as unknown as { semanticSearchService: unknown }
      ).semanticSearchService = { prepare };

      const result = await api.indexSnapshots({
        snapshotIds: snapshotIds as unknown as string[],
      });

      // An untyped payload from 'codelapse api' must not surface an internal
      // expression, and must not degrade to 'every snapshot' either.
      expect(prepare).not.toHaveBeenCalled();
      expect(result.success).toBe(false);
      expect(result.error).toBe('snapshotIds must be an array of strings');
    },
  );

  it('reports the real elapsed time when the run throws', async () => {
    const api = new TerminalApiService({} as never);
    (
      api as unknown as { semanticSearchService: unknown }
    ).semanticSearchService = {
      prepare: jest.fn().mockRejectedValue(new Error('no store')),
    };
    const now = jest.spyOn(Date, 'now');
    now.mockReturnValueOnce(1000).mockReturnValueOnce(1420);

    const result = await api.indexSnapshots();

    now.mockRestore();
    expect(result.success).toBe(false);
    expect(result.error).toBe('no store');
    expect(result.timeElapsed).toBe(420);
  });
});
