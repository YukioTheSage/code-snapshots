import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as path from 'path';

/**
 * Installs codelapse's snapshot hooks into a repository's `hooks` directory.
 *
 * `codelapse-core`'s `GitIntegration` exposes no hooks API and cannot be
 * extended without a core release, so this module drives `git rev-parse
 * --git-path hooks` itself and writes a small POSIX `sh` wrapper for the
 * pre-rebase, pre-merge-commit and pre-push events. The wrapper always exits 0,
 * so a failed snapshot can never block the git operation the user asked for: a
 * failing snapshot prints one line to stderr and git proceeds. A hook that was
 * already present is preserved as `<hook>.codelapse-original` and chained first,
 * and its exit status is honoured.
 *
 * Two known gaps, stated here so they are not mistaken for bugs:
 *
 * 1. A fast-forward `git pull`/`git merge` creates no merge commit, so git
 *    never runs `pre-merge-commit`; that hook therefore does not fire for it.
 * 2. `--no-verify` bypasses client-side hooks entirely, so no snapshot is
 *    taken when the user passes it.
 */

export type HookName = 'pre-rebase' | 'pre-merge-commit' | 'pre-push';

export interface HookResult {
  hook: HookName;
  action:
    | 'installed'
    | 'chained'
    | 'upgraded'
    | 'restored'
    | 'removed'
    | 'unchanged';
}

/** Marks a hook file as one this module wrote. Always the second line. */
const MARKER = '# codelapse-managed-hook';

interface HookSpec {
  hook: HookName;
  /** The `git auto-commit` operation the snapshot is recorded as. */
  operation: string;
  description: string;
}

const HOOKS: HookSpec[] = [
  {
    hook: 'pre-rebase',
    operation: 'pre-rebase',
    description: 'Snapshot before git rebase',
  },
  {
    hook: 'pre-merge-commit',
    operation: 'pre-merge',
    description: 'Snapshot before git merge',
  },
  {
    hook: 'pre-push',
    operation: 'pre-push',
    description: 'Snapshot before git push',
  },
];

/**
 * The hooks directory as git itself resolves it (worktree-correct), made
 * absolute against `workspaceRoot`.
 */
function hooksDir(workspaceRoot: string): string {
  let gitPath: string;
  try {
    gitPath = execFileSync('git', ['rev-parse', '--git-path', 'hooks'], {
      cwd: workspaceRoot,
      encoding: 'utf8',
      stdio: ['pipe', 'pipe', 'pipe'],
    }).trim();
  } catch {
    throw new Error(`Not a git repository: ${workspaceRoot}`);
  }

  if (!gitPath) {
    throw new Error(`Not a git repository: ${workspaceRoot}`);
  }

  return path.resolve(workspaceRoot, gitPath);
}

/** True when the file's second line is the ownership marker. */
function isOurs(hookPath: string): boolean {
  const lines = fs.readFileSync(hookPath, 'utf8').split(/\r?\n/);
  return lines[1] === MARKER;
}

function wrapperBody(
  spec: HookSpec,
  nodePath: string,
  cliEntry: string,
): string {
  return `#!/bin/sh
${MARKER}
# Installed by \`codelapse git install-hooks\`; removed by \`codelapse git uninstall-hooks\`.
HOOKS_DIR=$(dirname "$0")
if [ -x "$HOOKS_DIR/${spec.hook}.codelapse-original" ]; then
  "$HOOKS_DIR/${spec.hook}.codelapse-original" "$@" || exit $?
fi
if [ -x "${nodePath}" ] && [ -f "${cliEntry}" ]; then
  "${nodePath}" "${cliEntry}" git auto-commit ${spec.operation} --description "${spec.description}" </dev/null >/dev/null 2>&1 || echo "codelapse: ${spec.operation} snapshot failed (git continues)" >&2
else
  codelapse git auto-commit ${spec.operation} --description "${spec.description}" </dev/null >/dev/null 2>&1 || echo "codelapse: ${spec.operation} snapshot failed (git continues)" >&2
fi
exit 0
`;
}

/**
 * Writes (or upgrades) the three snapshot hooks.
 *
 * Validation of every hook happens before the first mutation, so a repository
 * in an ambiguous state is rejected whole -- never left with some hooks
 * rewritten and others not.
 */
export function installGitHooks(
  workspaceRoot: string,
  nodePath: string,
  cliEntry: string,
): HookResult[] {
  const dir = hooksDir(workspaceRoot);
  const targets = HOOKS.map((spec) => ({
    spec,
    hookPath: path.join(dir, spec.hook),
    originalPath: path.join(dir, `${spec.hook}.codelapse-original`),
  }));

  // Phase 1: validate every hook before mutating any file.
  for (const { hookPath, originalPath } of targets) {
    const hookExists = fs.existsSync(hookPath);
    const originalExists = fs.existsSync(originalPath);

    if (hookExists && originalExists && !isOurs(hookPath)) {
      throw new Error(
        `Refusing to install hook: ${hookPath} exists without the codelapse marker and ${originalPath} already exists`,
      );
    }

    if (!hookExists && originalExists) {
      throw new Error(
        `Refusing to install hook: ${hookPath} is missing but ${originalPath} exists`,
      );
    }
  }

  // Phase 2: mutate.
  const results: HookResult[] = [];
  for (const { spec, hookPath, originalPath } of targets) {
    let action: HookResult['action'];

    if (fs.existsSync(hookPath) && !isOurs(hookPath)) {
      fs.renameSync(hookPath, originalPath);
      action = 'chained';
    } else if (fs.existsSync(hookPath)) {
      action = 'upgraded';
    } else {
      action = 'installed';
    }

    fs.writeFileSync(hookPath, wrapperBody(spec, nodePath, cliEntry));
    fs.chmodSync(hookPath, 0o755);
    results.push({ hook: spec.hook, action });
  }

  return results;
}

/**
 * Removes the hooks this module wrote, restoring any chained original.
 *
 * A hook that does not carry the ownership marker is left exactly as it is --
 * this never deletes a hook the user (or another tool) put there.
 */
export function uninstallGitHooks(workspaceRoot: string): HookResult[] {
  const dir = hooksDir(workspaceRoot);
  const results: HookResult[] = [];

  for (const spec of HOOKS) {
    const hookPath = path.join(dir, spec.hook);
    const originalPath = path.join(dir, `${spec.hook}.codelapse-original`);

    if (!fs.existsSync(hookPath) || !isOurs(hookPath)) {
      results.push({ hook: spec.hook, action: 'unchanged' });
      continue;
    }

    fs.unlinkSync(hookPath);
    results.push({ hook: spec.hook, action: 'removed' });

    if (fs.existsSync(originalPath)) {
      fs.renameSync(originalPath, hookPath);
      results.push({ hook: spec.hook, action: 'restored' });
    }
  }

  return results;
}
