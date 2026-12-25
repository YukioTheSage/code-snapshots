import type { Snapshot } from '../snapshotManager';
import { isAutomatic, nameOf } from './describeSnapshot';

/** Which snapshots the list shows. */
export interface SnapshotFilter {
  /** Only the ones with all of these words in their name, tags, notes or task. */
  text: string;
  /** Only the ones of the last days. */
  days: number | null;
  /** Only the ones with all of these. */
  tags: string[];
  favorites: boolean;
  madeBy: 'me' | 'codelapse' | null;
  /** Only the ones that changed a file that matches: a path, a part of one, or a glob. */
  file: string | null;
}

export const NO_FILTER: Readonly<SnapshotFilter> = {
  text: '',
  days: null,
  tags: [],
  favorites: false,
  madeBy: null,
  file: null,
};

const DAY_MS = 24 * 60 * 60 * 1000;

/** All of the filter except the file, which only the program can answer. */
export function matchesFilter(
  snapshot: Snapshot,
  { text, days, tags, favorites, madeBy }: SnapshotFilter,
): boolean {
  return (
    hasWords(snapshot, text) &&
    (days === null || snapshot.timestamp >= Date.now() - days * DAY_MS) &&
    tags.every((tag) => snapshot.tags?.includes(tag)) &&
    (!favorites || snapshot.isFavorite === true) &&
    (madeBy === null || (madeBy === 'codelapse') === isAutomatic(snapshot))
  );
}

function hasWords(snapshot: Snapshot, text: string): boolean {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) {
    return true;
  }
  const { tags = [], notes, taskReference } = snapshot;
  const all = [
    nameOf(snapshot),
    ...tags.map((tag) => `#${tag}`),
    notes,
    taskReference,
  ]
    .join('\n')
    .toLowerCase();
  return words.every((word) => all.includes(word));
}

/** Each part of the filter in words. Empty when it lets everything through. */
export function describeFilter(filter: SnapshotFilter): string[] {
  return [
    filter.text.trim() && `"${filter.text.trim()}"`,
    filter.favorites && 'favorites',
    filter.madeBy === 'me' && 'made by me',
    filter.madeBy === 'codelapse' && 'automatic',
    filter.days !== null && daysInWords(filter.days),
    ...filter.tags.map((tag) => `#${tag}`),
    filter.file && `changed ${filter.file}`,
  ].filter((part): part is string => !!part);
}

export function daysInWords(days: number): string {
  return days === 1 ? 'last 24 hours' : `last ${days} days`;
}
