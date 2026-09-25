import { execFileSync } from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { GitIntegration } from 'codelapse-core';
import { StandaloneHandler } from '../standaloneHandler';
import { useRealFileSystem } from './realFs';

/**
 * 'git commit from a snapshot' in standalone mode, driven by a REAL repository.
 *
 * The suite used to hand StandaloneHandler a fakeGit double, so the paths it
 * "staged" and the commit it "created" were answers the test itself wrote. It
 * now builds a temporary repository the way the comparison suite does -- local
 * identity, signing off, `execFileSync` for setup -- and lets GitIntegration
 * shell out to git. `jest.spyOn` is used where the test has to see WHICH paths
 * were staged: a spy is a pass-through wrapper, so the real method still runs
 * and still talks to git, and only the call log is synthetic.
 *
 * One thing the double hid is asserted below: `hasUncommittedChanges` counts
 * untracked files, so a real repository carrying clutter never reaches the
 * staging filter at all. The paths a snapshot adds are therefore untracked
 * when git first sees them, which is exactly what the default run excludes.
 */

/** Run git in a fixture repository, and fail the test if it fails. */
function git(cwd: string, ...args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

const SNAPSHOT_ID = 'snapshot-1';

interface CommitFixture {
  root: string;
  handler: StandaloneHandler;
  gitIntegration: GitIntegration;
}

let fixture: CommitFixture;

describe('standalone git commit from a snapshot', () => {
  beforeEach(() => {
    useRealFileSystem();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-gitcommit-'));
    const gitIntegration = new GitIntegration(root);
    const handler = new StandaloneHandler();
    (handler as any).workspaceRoot = root;
    (handler as any).gitIntegration = gitIntegration;
    // Assigned before the first git command, not after it: a setup failure must
    // leave THIS root where afterEach can find it. Assigned at the end, a
    // failing `git init` would leave the previous test's (already removed) root
    // in the variable and leak the directory mkdtemp just created.
    fixture = { root, handler, gitIntegration };

    // A real repository with a local identity and no signing, so the fixture
    // commits on a machine with a global git configuration -- or none at all.
    git(root, 'init', '--quiet', '--initial-branch=main');
    git(root, 'config', 'user.name', 'CodeLapse Test');
    git(root, 'config', 'user.email', 'codelapse-test@example.invalid');
    git(root, 'config', 'commit.gpgsign', 'false');
  });

  afterEach(() => {
    // A beforeEach failure leaves `fixture` unset; without this guard the
    // TypeError here would mask the real error and leak the temp repository.
    if (fixture) {
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });

  /** Commit files so the working tree is clean when a test starts. */
  function commitFiles(files: Record<string, string>): string {
    for (const [relativePath, content] of Object.entries(files)) {
      fs.writeFileSync(path.join(fixture.root, relativePath), content);
    }
    git(fixture.root, 'add', '--', ...Object.keys(files));
    git(fixture.root, 'commit', '--quiet', '-m', 'baseline');
    return git(fixture.root, 'rev-parse', 'HEAD');
  }

  /** Lines git printed, split the way git printed them. */
  function gitLines(...args: string[]): string[] {
    return git(fixture.root, ...args)
      .split(/\r?\n/)
      .filter(Boolean);
  }

  /** The paths a commit's tree contains, as git itself reports them. */
  function treePaths(commit: string): string[] {
    return gitLines('ls-tree', '-r', '--name-only', commit);
  }

  /**
   * The snapshot store alone is stubbed: a healthy store cannot be asked for a
   * snapshot that exists only in a test, and the snapshot's content is the
   * input this suite drives git's write path with. Git stays real.
   */
  function handlerWithSnapshot(
    files: Record<string, unknown>,
  ): StandaloneHandler {
    const handler = fixture.handler;
    (handler as any).snapshotManager = {
      getSnapshot: async () => ({
        id: SNAPSHOT_ID,
        description: 'd',
        files,
      }),
      getSnapshotFileContent: async (_id: string, rel: string) =>
        (files[rel] as any)?.content ?? null,
    };
    return handler;
  }

  /**
   * Run an operation and hand back the error it threw.
   *
   * A test that wants the failure message would otherwise have to run the
   * operation twice (`rejects.toThrow` for each pattern), and the first run has
   * already removed the files the second one would write. Failing loudly when
   * the operation *resolves* is also what makes the untracked case below cover
   * the defect: reverted code commits happily, and this throws instead.
   */
  async function failureOf(operation: () => Promise<unknown>): Promise<Error> {
    try {
      await operation();
    } catch (error) {
      return error as Error;
    }
    throw new Error('Expected the operation to fail, but it resolved.');
  }

  it('refuses to write over a dirty working tree', async () => {
    const { root, gitIntegration } = fixture;
    const baseCommit = commitFiles({ 'kept.txt': 'committed' });

    // The user's own uncommitted edit, in the repository the handler uses.
    fs.writeFileSync(path.join(root, 'kept.txt'), 'uncommitted work');

    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const stageAll = jest.spyOn(gitIntegration, 'stageAll');
    const createCommit = jest.spyOn(gitIntegration, 'createCommit');
    const handler = handlerWithSnapshot({
      'kept.txt': { content: 'from snapshot' },
    });

    await expect(
      handler.createGitCommitFromSnapshot({ snapshotId: SNAPSHOT_ID }),
    ).rejects.toThrow(/dirty working tree/i);

    // The uncommitted edit survived: nothing was written, staged or committed.
    expect(fs.readFileSync(path.join(root, 'kept.txt'), 'utf8')).toBe(
      'uncommitted work',
    );
    expect(stageFiles).not.toHaveBeenCalled();
    expect(stageAll).not.toHaveBeenCalled();
    expect(createCommit).not.toHaveBeenCalled();
    // A git fact rather than a mock fact: HEAD did not move.
    expect(git(root, 'rev-parse', 'HEAD')).toBe(baseCommit);
  });

  it('removes files the snapshot records as deleted', async () => {
    const { root, gitIntegration } = fixture;
    commitFiles({ 'kept.txt': 'one', 'gone.txt': 'x' });

    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const stageAll = jest.spyOn(gitIntegration, 'stageAll');
    const handler = handlerWithSnapshot({
      'kept.txt': { content: 'one' },
      'gone.txt': { deleted: true },
    });

    const result = await handler.createGitCommitFromSnapshot({
      snapshotId: SNAPSHOT_ID,
    });

    expect(fs.existsSync(path.join(root, 'gone.txt'))).toBe(false);
    // `stageAll` is what the pre-fix implementation called; a real one would
    // now run `git add -A` if the handler still went through it. Asserted
    // before the staging log is dereferenced, so the regression reports itself
    // instead of surfacing as a TypeError on an empty call list.
    expect(stageAll).not.toHaveBeenCalled();
    // Named before the dereference, for the same reason: an empty staging list
    // is a failed expectation, not a TypeError on `calls[0]`.
    expect(stageFiles).toHaveBeenCalledTimes(1);
    const staged = stageFiles.mock.calls[0][0];
    // kept.txt already holds this content, so the handler does not rewrite it
    // and there is nothing of it to stage; only the tombstone is a change.
    expect(staged).toEqual(['gone.txt']);
    expect(fs.readFileSync(path.join(root, 'kept.txt'), 'utf8')).toBe('one');

    // What the repository recorded, which the double could only pretend: the
    // tombstone is gone from the tree, the message is the handler's, and the
    // hash the handler reports is the commit git actually made.
    expect(treePaths('HEAD')).toEqual(['kept.txt']);
    expect(git(root, 'log', '-1', '--format=%s')).toBe(
      `Snapshot ${SNAPSHOT_ID}: d`,
    );
    expect(result.commitHash).toBe(git(root, 'rev-parse', 'HEAD'));
    expect(result.branch).toBe('main');
  });

  it('leaves untracked files out of the commit by default', async () => {
    const { gitIntegration } = fixture;
    commitFiles({ 'kept.txt': 'old' });

    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const stageAll = jest.spyOn(gitIntegration, 'stageAll');
    const handler = handlerWithSnapshot({
      'kept.txt': { content: 'one' },
      'new.txt': { content: 'fresh' },
    });

    await handler.createGitCommitFromSnapshot({ snapshotId: SNAPSHOT_ID });

    // new.txt is not in git yet, so once the handler writes it git reports it
    // untracked and the default run leaves it out; the tracked change is what
    // gets staged and committed.
    expect(stageAll).not.toHaveBeenCalled();
    expect(stageFiles).toHaveBeenCalledTimes(1);
    const staged = stageFiles.mock.calls[0][0];
    expect(staged).toContain('kept.txt');
    expect(staged).not.toContain('new.txt');
    expect(treePaths('HEAD')).toEqual(['kept.txt']);
    // Nor is there a trace of it on disk: a file the commit will not carry is
    // not written into the working tree either.
    expect(fs.existsSync(path.join(fixture.root, 'new.txt'))).toBe(false);
  });

  it('includes untracked files when asked', async () => {
    const { root, gitIntegration } = fixture;
    commitFiles({ 'kept.txt': 'old' });

    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const stageAll = jest.spyOn(gitIntegration, 'stageAll');
    const handler = handlerWithSnapshot({
      'kept.txt': { content: 'one' },
      'new.txt': { content: 'fresh' },
    });

    await handler.createGitCommitFromSnapshot({
      snapshotId: SNAPSHOT_ID,
      includeUntracked: true,
    });

    expect(stageAll).not.toHaveBeenCalled();
    expect(stageFiles).toHaveBeenCalledTimes(1);
    const staged = stageFiles.mock.calls[0][0];
    expect(staged).toContain('new.txt');
    expect(treePaths('HEAD')).toEqual(['kept.txt', 'new.txt']);
    expect(git(root, 'show', 'HEAD:new.txt')).toBe('fresh');
  });

  it('refuses over untracked clutter, because git status counts it', async () => {
    const { root, gitIntegration } = fixture;
    const baseCommit = commitFiles({ 'kept.txt': 'old' });
    fs.writeFileSync(path.join(root, 'clutter.tmp'), 'noise');

    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const handler = handlerWithSnapshot({ 'kept.txt': { content: 'one' } });

    // The old double could hold an untracked file and still report a clean
    // tree. A real one cannot: `git status --porcelain` lists the clutter, so
    // the guard refuses before the staging filter -- the code path the old
    // clutter case believed it was covering -- is ever reached.
    await expect(
      handler.createGitCommitFromSnapshot({ snapshotId: SNAPSHOT_ID }),
    ).rejects.toThrow(/dirty working tree/i);

    expect(stageFiles).not.toHaveBeenCalled();
    expect(git(root, 'rev-parse', 'HEAD')).toBe(baseCommit);
    expect(fs.readFileSync(path.join(root, 'clutter.tmp'), 'utf8')).toBe(
      'noise',
    );
  });

  it('commits onto a branch it creates when asked', async () => {
    const { root, gitIntegration } = fixture;
    const baseCommit = commitFiles({ 'kept.txt': 'old' });

    const stageAll = jest.spyOn(gitIntegration, 'stageAll');
    const handler = handlerWithSnapshot({ 'kept.txt': { content: 'one' } });
    await handler.createGitCommitFromSnapshot({
      snapshotId: SNAPSHOT_ID,
      createBranch: 'snapshot-branch',
    });

    expect(git(root, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe(
      'snapshot-branch',
    );
    expect(git(root, 'rev-parse', 'HEAD')).not.toBe(baseCommit);
    expect(stageAll).not.toHaveBeenCalled();
    expect(treePaths('HEAD')).toEqual(['kept.txt']);
    expect(
      gitLines('branch', '--list', '--format=%(refname:lstrip=2)').sort(),
    ).toEqual(['main', 'snapshot-branch']);
  });

  it('explains itself when every path the snapshot adds is untracked', async () => {
    const { root, gitIntegration } = fixture;
    const baseCommit = commitFiles({ 'kept.txt': 'committed' });
    const stageFiles = jest.spyOn(gitIntegration, 'stageFiles');
    const handler = handlerWithSnapshot({
      'brand-new.txt': { content: 'fresh' },
    });

    const failure = await failureOf(() =>
      handler.createGitCommitFromSnapshot({
        snapshotId: SNAPSHOT_ID,
        createBranch: 'topic',
      }),
    );

    // Bare `git commit` would have answered "nothing added to commit", which
    // names neither the file that was dropped nor the flag that includes it.
    expect(failure.message).toMatch(/only adds files git has not tracked/);
    expect(failure.message).toMatch(/-u, --include-untracked/);
    expect(failure.message).toContain('brand-new.txt');

    // The refusal touched nothing: no staged paths, no file left behind in the
    // working tree, no commit and no branch.
    expect(stageFiles).not.toHaveBeenCalled();
    expect(fs.existsSync(path.join(root, 'brand-new.txt'))).toBe(false);
    expect(git(root, 'rev-parse', 'HEAD')).toBe(baseCommit);
    expect(git(root, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe('main');
    expect(
      gitLines('branch', '--list', '--format=%(refname:lstrip=2)'),
    ).toEqual(['main']);
  });

  it('the documented -u retry succeeds after the explained failure', async () => {
    const { root } = fixture;
    commitFiles({ 'kept.txt': 'committed' });
    const handler = handlerWithSnapshot({
      'brand-new.txt': { content: 'fresh' },
    });

    await failureOf(() =>
      handler.createGitCommitFromSnapshot({ snapshotId: SNAPSHOT_ID }),
    );

    // The retry the error itself names: same snapshot, this time including the
    // path git had not tracked.
    await handler.createGitCommitFromSnapshot({
      snapshotId: SNAPSHOT_ID,
      includeUntracked: true,
    });

    expect(treePaths('HEAD')).toContain('brand-new.txt');
    expect(git(root, 'show', 'HEAD:brand-new.txt')).toBe('fresh');
  });

  it('reports when the snapshot matches the working tree', async () => {
    const { root } = fixture;
    const baseCommit = commitFiles({ 'kept.txt': 'committed' });
    const handler = handlerWithSnapshot({
      'kept.txt': { content: 'committed' },
    });

    const failure = await failureOf(() =>
      handler.createGitCommitFromSnapshot({ snapshotId: SNAPSHOT_ID }),
    );

    expect(failure.message).toMatch(/matches the working tree/);
    expect(git(root, 'rev-parse', 'HEAD')).toBe(baseCommit);
    expect(fs.readFileSync(path.join(root, 'kept.txt'), 'utf8')).toBe(
      'committed',
    );
  });
});
