import {
  ACTIVE_NONE,
  resolveActiveIndex,
  resolveNavigationTarget,
} from '../snapshotSelection';
import { snapshot } from './fakeEngine';

describe('resolveActiveIndex', () => {
  it('returns the index of the active snapshot', () => {
    const all = [snapshot('a', 1), snapshot('b', 2), snapshot('c', 3)];
    expect(resolveActiveIndex(all, 'b')).toBe(1);
  });

  it('returns ACTIVE_NONE when nothing is active', () => {
    const all = [snapshot('a', 1), snapshot('b', 2)];
    expect(resolveActiveIndex(all, null)).toBe(ACTIVE_NONE);
  });

  it('returns ACTIVE_NONE when the active id is no longer present', () => {
    const all = [snapshot('a', 1)];
    expect(resolveActiveIndex(all, 'gone')).toBe(ACTIVE_NONE);
  });

  it('is independent of array order', () => {
    const all = [snapshot('c', 3), snapshot('a', 1), snapshot('b', 2)];
    expect(resolveActiveIndex(all, 'a')).toBe(1);
  });
});

describe('resolveNavigationTarget', () => {
  const all = [snapshot('a', 1), snapshot('b', 2), snapshot('c', 3)];

  it('steps back one snapshot', () => {
    expect(resolveNavigationTarget(all, 2, 'previous')).toBe(1);
  });

  it('steps forward one snapshot', () => {
    expect(resolveNavigationTarget(all, 0, 'next')).toBe(1);
  });

  it('starts from the newest snapshot when detached, in both directions', () => {
    // The bug this guards: with no active snapshot the old guards compared
    // `currentIndex <= 0`, so "previous" reported having no history while five
    // snapshots existed, and "next" resolved to `snapshots[0]` -- the oldest.
    expect(resolveNavigationTarget(all, ACTIVE_NONE, 'previous')).toBe(2);
    expect(resolveNavigationTarget(all, ACTIVE_NONE, 'next')).toBe(2);
  });

  it('reports nothing to navigate to at each end', () => {
    expect(resolveNavigationTarget(all, 0, 'previous')).toBe(ACTIVE_NONE);
    expect(resolveNavigationTarget(all, 2, 'next')).toBe(ACTIVE_NONE);
  });

  it('reports nothing to navigate to in an empty store', () => {
    expect(resolveNavigationTarget([], ACTIVE_NONE, 'previous')).toBe(
      ACTIVE_NONE,
    );
    expect(resolveNavigationTarget([], ACTIVE_NONE, 'next')).toBe(ACTIVE_NONE);
  });
});
