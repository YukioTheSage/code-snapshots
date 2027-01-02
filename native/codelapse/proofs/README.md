# Proofs

A test tries some inputs. A proof here holds for all of them. [Anneal](https://anneal.rs/)
reads the compiled form of the functions in [`src/proved`](../src/proved/mod.rs), which the
program itself calls, and [Lean](https://lean-lang.org/) checks each step of the proof.

| Folder    | Proved                                                                                   |
| --------- | ---------------------------------------------------------------------------------------- |
| `paths`   | A path is accepted exactly if no name in it is empty, `.`, `..` or a name of `.git`, or has a byte that cannot be in a name. On Windows also: no `\`, no `:`, and no name of dots and spaces alone |
| `history` | The program says that your files came from a snapshot exactly if a chain of snapshots leads from there to now, however often you went back in between |
| `merges`  | A merge takes the version of one side only if the other side changed nothing or did the same. Both sides get the same file |

`Spec.lean` in each folder says it exactly. Read that file to know what is proved. `Proof.lean`
only has to convince Lean.

## What is not proved

- **The loops around the rules**, in `is_safe` and `came_from`, and what the program does with an
  answer. `Spec.lean` describes the loops, and tests check them.
- **Which version two copies had last.** `take` is told which versions are the same. Finding the
  version that both had is `last_common` in `src/engine/copies.rs` and `src/link/common.rs`.
- **A history that is not in order.** `history` relies on it that the program notes jumps in order,
  each to an older snapshot. It also keeps only the last 100.
- **Files, crashes and power cuts, threads, the network, encryption, and merging line by line.**
  Anneal cannot follow calls into the system, or functions of other packages.
- **Links in the file system.** An accepted path can still lead through one. `src/fs` takes care
  of that.

Anneal is an early version and says itself that it is not yet to be trusted alone. `paths` and
`merges` use the part of it that it calls experimental. It checks the code as compiled for Linux.
The rules for Windows are proved there too, as they are chosen by an argument.

## Check them

On Linux, with [bubblewrap](https://github.com/containers/bubblewrap), which keeps the proofs in a
sandbox:

```sh
cargo install cargo-anneal --version 0.2.0-alpha.19 --locked
cargo anneal setup
cd native/codelapse/proofs
for unit in merges history paths; do
  (cd $unit && cargo anneal verify --request request.json --artifacts /tmp/anneal-$unit \
    --overwrite-artifacts)
done
```

Each must say `[SCOPED] VERIFIED` and `0 sorry`. Scoped means that only the functions named in
`request.json` are proved. `paths` takes two to three minutes, the others a few seconds.

If `setup` cannot download its archive, get it another way, compare its SHA-256 with the one that
Anneal expects, and pass it with `--local-archive`.

## Change a rule

Change `src/proved/mod.rs` and check the proofs. If one fails, the rule may be wrong, or it is right
and the proof has to follow. Change `Spec.lean` only if you want the program to do something else.
