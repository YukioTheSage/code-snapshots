import * as vscode from 'vscode';
import { IntervalSnapshots } from '../intervalSnapshots';

const MINUTE = 60_000;

function start(minutes: number, takeSnapshot: jest.Mock): IntervalSnapshots {
  (vscode.workspace.getConfiguration as jest.Mock).mockReturnValue({
    get: () => minutes,
  });
  (vscode.workspace as unknown as Record<string, unknown>)[
    'onDidChangeConfiguration'
  ] = () => ({ dispose: jest.fn() });
  return new IntervalSnapshots({ takeSnapshot } as never);
}

describe('IntervalSnapshots', () => {
  beforeEach(() => jest.useFakeTimers());
  afterEach(() => jest.useRealTimers());

  it('takes one snapshot in every interval', async () => {
    const take = jest.fn().mockResolvedValue({ created: true });
    const timed = start(10, take);
    await jest.advanceTimersByTimeAsync(35 * MINUTE);
    expect(take).toHaveBeenCalledTimes(3);
    timed.dispose();
    await jest.advanceTimersByTimeAsync(35 * MINUTE);
    expect(take).toHaveBeenCalledTimes(3);
  });

  it('waits the whole time when that is longer than a timer can', async () => {
    const take = jest.fn().mockResolvedValue({ created: true });
    const timed = start(50_000, take);
    await jest.advanceTimersByTimeAsync(49_999 * MINUTE);
    expect(take).not.toHaveBeenCalled();
    await jest.advanceTimersByTimeAsync(MINUTE);
    expect(take).toHaveBeenCalledTimes(1);
    timed.dispose();
  });

  it('does not start a snapshot while one is being taken', async () => {
    let finish = (): void => undefined;
    const take = jest.fn(
      () => new Promise((resolve) => (finish = () => resolve({}))),
    );
    const timed = start(1, take as jest.Mock);
    await jest.advanceTimersByTimeAsync(5 * MINUTE);
    expect(take).toHaveBeenCalledTimes(1);
    finish();
    await jest.advanceTimersByTimeAsync(MINUTE);
    expect(take).toHaveBeenCalledTimes(2);
    timed.dispose();
  });
});
