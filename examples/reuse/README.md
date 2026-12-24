# Prove a series once, then rewrite it

A check only re-runs when something it reads changes, and a commit is judged from the passes
already recorded for its tree. This small flake demonstrates both.

`render` writes the first line of each file in `src/` to its outputs directory. `verify` is a
check family with one member per rendered file, taking only that rendered file and its
matching file in `expected/`.

Copy the example into a temporary repository to try it without modifying this checkout:

```sh
repo=$(mktemp -d) && cp -R examples/reuse/. "$repo/" && cd "$repo" &&
  git init -q && git add . && provable prove --staged && git commit -qm initial
```

The initial commit corresponds to the first row below. For each remaining row, edit the files
and run `git add src expected && provable prove --staged`. Commit each passing change; leave
the failing edit staged and commit it together with the fix in the final row.

| Change | `render` | `verify.a` | `verify.b` |
| --- | --- | --- | --- |
| None (initial run) | ran | ran | ran |
| Append a line below the first line of `src/a` | ran | reused | reused |
| Append a line below the first line of `expected/a` | reused | ran | reused |
| Change the first line of `src/a` | ran | ran (failed) | reused |
| Update the first line of `expected/a` to match | reused | ran | reused |

Appending a second line to `src/a` changes `render`'s inputs without changing its output
bytes, so early cutoff skips both downstream `verify` checks. Changing the first line of
`src/a` updates `render`'s output directory, but leaves `b` untouched—so `verify.b` is still
reused. (If a single check had consumed the entire output directory, it would have re-run on
`b` unnecessarily.)

## Rewriting history without re-running checks

A pass is keyed by what a check read, not by commit hash or message. Reword the commits, and
every rewritten commit is still admitted using the passes from earlier runs:

```sh
provable admit --only-judge --rev COMMIT x86_64-linux   # or aarch64-darwin, …
```

Here the target is named after the machine's system. `--only-judge` runs no checks—it simply
verifies that a valid pass exists for each required key, even if those passes came from
different runs.

For example, if you start from the initial commit and apply only the `expected/a` edit from
row 3, that exact tree has never been passed to `provable prove`. Admission still succeeds
because row 1 already proved `render` and `verify.b`, and row 3 proved `verify.a`. Conversely,
changing `src/b` to a brand-new value causes admission to reject the commit because `render`
has no pass for that input.

Rewording commits preserves every tree, and squashing adjacent commits preserves the final
tree. After reordering, splitting, or rebasing commits, judge each resulting commit and run
`prove` only on the ones that fail admission. (Checks that explicitly read the commit ID are
the exception and will require a new pass even after a reword.)

Even if `render`'s output files are later garbage-collected from the Nix store, the passes
themselves still admit the commit. `prove --target` only rebuilds `render`'s outputs when a
downstream verifier actually needs to read them; running `provable prove render` directly
also recreates them.

Use `provable show evidence` or inspect `.provable/` to see the exact records backing an
admission. Check outputs are pinned in the Nix store via GC roots under
`~/.cache/provable/roots` and released after 7 days without use. Provable's own test suite
verifies the behavior described on this page
(`real_nix_the_reuse_example_does_what_its_page_says`).
