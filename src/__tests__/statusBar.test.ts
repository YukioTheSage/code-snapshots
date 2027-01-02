import * as vscode from 'vscode';
import { StatusBarController } from '../statusBarController';

const MINUTE = 60_000;

describe('the status bar item', () => {
  let controller: StatusBarController;

  beforeEach(() => {
    jest.useFakeTimers();
    jest.setSystemTime(0);
  });

  afterEach(() => {
    controller.dispose();
    jest.useRealTimers();
  });

  function build(count: number, activeId?: string) {
    const snapshots = Array.from({ length: count }, (_, index) => ({
      id: `s${index + 1}`,
      timestamp: 0,
      description: `number ${index + 1}`,
    }));
    const changed = new vscode.EventEmitter<void>();
    const manager = {
      getSnapshots: jest.fn(() => snapshots),
      getActiveSnapshot: () => snapshots.find(({ id }) => id === activeId),
      getWorkspaceRoot: () => '/ws',
      onDidChangeSnapshots: changed.event,
    };
    const create = vscode.window.createStatusBarItem as jest.Mock;
    controller = new StatusBarController(manager as never);
    const item = create.mock.results[create.mock.results.length - 1].value;
    return { manager, item, changed, snapshots };
  }

  it('offers to take a snapshot while there is none', () => {
    const { item } = build(0);
    expect(item.text).toBe('$(history) Take Snapshot');
    expect(item.command).toBe('vscode-snapshots.takeSnapshot');
    expect(item.accessibilityInformation.label).toMatch(/no snapshots yet/);
  });

  it('says where the files are, in its hover text and to a screen reader', () => {
    const { item } = build(3, 's2');
    expect(item.text).toBe('$(history) now');
    expect(item.tooltip.value).toContain('Your files are at number 2 (2 of 3)');
    expect(item.accessibilityInformation.label).toContain('at snapshot 2 of 3');
  });

  it('says that the files are at no snapshot', () => {
    const { item } = build(1);
    expect(item.tooltip.value).toContain('at no snapshot (1 snapshot)');
    expect(item.accessibilityInformation.label).toContain('not at a snapshot');
  });

  it('may run only the commands it links to', () => {
    const { item } = build(1);
    const links = [...item.tooltip.value.matchAll(/command:([\w.-]+)/g)];
    expect(links.map(([, id]) => id)).toEqual(
      item.tooltip.isTrusted.enabledCommands,
    );
  });

  it('follows the clock without any other event', () => {
    const { item } = build(1);
    jest.advanceTimersByTime(30 * MINUTE);
    expect(item.text).toBe('$(history) 30m ago');
    jest.advanceTimersByTime(MINUTE);
    expect(item.text).toBe('$(history) 31m ago');
  });

  it('reminds of changes that are in no snapshot, until told otherwise', () => {
    const { item } = build(1);
    jest.advanceTimersByTime(25 * MINUTE);
    controller.setReminder(5 * MINUTE);
    expect(item.text).toBe('$(history) Last snapshot 25m ago');
    expect(item.tooltip.value).toContain('Changes from 20m ago are in no');
    controller.setReminder(undefined);
    expect(item.text).toBe('$(history) 25m ago');
  });

  it('stops the clock and listening on dispose, also twice', () => {
    const { manager, item, changed } = build(1);
    expect(jest.getTimerCount()).toBe(1);
    changed.fire();
    const calls = manager.getSnapshots.mock.calls.length;
    controller.dispose();
    expect(jest.getTimerCount()).toBe(0);
    changed.fire();
    expect(manager.getSnapshots.mock.calls.length).toBe(calls);
    expect(item.dispose).toHaveBeenCalled();
    expect(() => controller.dispose()).not.toThrow();
  });
});
