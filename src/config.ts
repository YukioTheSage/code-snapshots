import * as vscode from 'vscode';
import { resolveSetting } from './configSource';

const CONFIG_SECTION = 'vscode-snapshots';

export function getSnapshotLocation(): string {
  return resolveSetting('snapshotLocation', '.snapshots').value;
}

/**
 * The settings the CodeLapse program works with, as far as they are set in
 * VS Code. It reads the ones in `.vscode/codelapse.json` itself, checks both,
 * and refuses to work with an invalid one instead of guessing.
 */
export function getProgramSettings(): Record<string, unknown> {
  // JSON leaves out what is undefined.
  const given = ({ value, source }: { value: unknown; source: string }) =>
    source === 'settings' ? value : undefined;
  return {
    snapshotLocation: given(resolveSetting('snapshotLocation', undefined)),
    maxSnapshots: given(resolveSetting('maxSnapshots', undefined)),
    maxSnapshotStoreBytes: given(
      resolveSetting('maxSnapshotStoreBytes', undefined),
    ),
    git: {
      addCommitInfo: given(resolveSetting('git.addCommitInfo', undefined)),
    },
  };
}

/** Fallbacks for the chunker settings; they match the schema defaults in `package.json`. */
export const DEFAULT_SEMANTIC_SEARCH_CHUNK_SIZE = 200;
export const DEFAULT_SEMANTIC_SEARCH_CHUNK_OVERLAP = 50;

/**
 * Reads a numeric setting, ignoring a stored value of the wrong type.
 *
 * `.vscode/codelapse.json` is written by the CLI and can be hand-edited, and
 * `resolveSetting` casts a shared-file value to the caller's type without
 * checking it. A string would reach the chunker's clamp, and
 * `Math.max(10, NaN)` is `NaN`: a chunk size of `NaN` produces no chunks at all.
 */
function asNumber(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

/**
 * The semantic-search chunker's line-count settings.
 *
 * Read through `resolveSetting` rather than a raw `getConfiguration` call, so a
 * value explicitly set in VS Code keeps winning over `.vscode/codelapse.json`
 * (the D1 precedence) and so `manifestConsistency.test.ts` can see the declared
 * key being read.
 */
export function getSemanticSearchChunkSize(): number {
  return asNumber(
    resolveSetting(
      'semanticSearch.chunkSize',
      DEFAULT_SEMANTIC_SEARCH_CHUNK_SIZE,
    ).value,
    DEFAULT_SEMANTIC_SEARCH_CHUNK_SIZE,
  );
}

export function getSemanticSearchChunkOverlap(): number {
  return asNumber(
    resolveSetting(
      'semanticSearch.chunkOverlap',
      DEFAULT_SEMANTIC_SEARCH_CHUNK_OVERLAP,
    ).value,
    DEFAULT_SEMANTIC_SEARCH_CHUNK_OVERLAP,
  );
}

// Note: Logging config is handled directly in logger.ts for simplicity
// as it needs to react to changes immediately. If more complex config
// interactions are needed later, this could be centralized here.

// `getGitAutoSnapshotEnabled` was removed along with `git.autoSnapshotBeforeOperation`
// and the unreachable command interception it fed. Nothing invoked the wrapper
// commands, so the setting could never have an effect.

// Add a type for auto-snapshot rules
export interface AutoSnapshotRule {
  pattern: string;
  intervalMinutes: number;
  enabled?: boolean;
}

export function getAutoSnapshotRules(): AutoSnapshotRule[] {
  return resolveSetting<AutoSnapshotRule[]>('autoSnapshot.rules', []).value;
}

export function getShowOnlyChangedFiles(): boolean {
  return resolveSetting('showOnlyChangedFiles', true).value;
}

/**
 * Whether to ask before a restore. A value of the wrong type, which someone can
 * write by hand, must not turn the question off.
 */
export function getConfirmRestore(): boolean {
  return (
    vscode.workspace
      .getConfiguration(CONFIG_SECTION)
      .get<boolean>('ux.confirmRestoreOperations', true) !== false
  );
}

/** What a new copy for an agent gets besides the files that snapshots have. */
export function getCopyInclude(): string[] {
  const names: unknown = resolveSetting('copies.include', [
    'node_modules',
  ]).value;
  return Array.isArray(names)
    ? names.filter((name): name is string => typeof name === 'string' && !!name)
    : [];
}
