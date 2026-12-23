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

## Not covered

- Windows. The code compiles for it but has never run there.
  `.github/workflows/worktree-prototype.yml` tests NTFS and a Dev Drive.
- macOS, which has no implementation.
- A cold disk cache, large files and slow disks.
- `post-checkout` hooks, which are not run.
- Links and junctions inside an included folder on Windows, which are reported
  as failures.
