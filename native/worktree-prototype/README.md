# Worktree prototype

An experiment: can an Odin program create a git worktree faster than
`git worktree add`? It is not wired into the CLI or the extension.

git unpacks every file from its object store. This program copies the files
that are already on disk, or clones them so that both worktrees share the data
until one changes. It asks git for the worktree's metadata, writes an index
that matches the new files, and hands git any file that differs from the index.

```
odin build . -o:speed -out:wt
wt add ../feature -b feature --include node_modules
node test.mjs ./wt [folder]
node bench/bench.mjs --wt ./wt --dir <folder on the disk to test>
```

## Results on Linux

Median of 7 runs in milliseconds, 10,001 files (62 MB), 4 cores, git 2.43,
Node 22, Odin dev-2026-12, files already in the disk cache. Btrfs and XFS were
disk images on top of the ext4 disk.

| | ext4 | XFS | Btrfs |
| --- | ---: | ---: | ---: |
| `git worktree add` | 487 | 540 | 706 |
| git with `checkout.workers=4` | 214 | 266 | 556 |
| Odin, byte copy, 1 thread | 139 | 195 | 477 |
| Odin, byte copy, 4 threads | 80 | 102 | 556 |
| Odin, clone, 1 thread | no cloning | 217 | 216 |
| Odin, clone, 4 threads | no cloning | 173 | 344 |
| Same approach in Node.js, best variant | 301 | 347 | 354 |
| Odin, 4 threads, clone if possible, plus 10,000 files in `node_modules` | 133 | 312 | 612 |

Extra disk space for the worktree: 88, 94 and 71 MB when copied; 9 MB (XFS) and
1 MB (Btrfs) when cloned.

## Results on Windows

A smaller race: median of 3 runs in milliseconds, 2,001 files (12 MB), NTFS,
Windows 11, i9-13900H (20 threads), git 2.56, Node 24, Kaspersky installed.
All tests pass there. The 10,000-file race was stopped after about 14 minutes.

| | NTFS |
| --- | ---: |
| `git worktree add` | 3,241 |
| git with `checkout.workers=20` | 1,740 |
| Odin, byte copy, 1 thread | 2,991 |
| Odin, 20 threads, best variant | 2,237 |
| Same approach in Node.js, best variant | 1,975 |

Placing files took about 2.1 s of Odin's 2.2 s, so the language made little
difference. Virus scanning may be the cause, but that was not tested.

## Not covered

- Cloning on Windows, which needs ReFS (a Dev Drive).
  `.github/workflows/worktree-prototype.yml` tests that, but has not run yet.
- macOS, which has no implementation.
- A cold disk cache, large files and slow disks.
- `post-checkout` hooks, which are not run.
- Links and junctions inside an included folder on Windows, which are reported
  as failures.
