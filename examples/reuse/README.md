# Prove a series once, then rewrite it

A check runs again only when something it reads changes, and a commit is judged from the
passes its tree already has. This flake is small enough to watch both.

`render` writes the first line of each file in `src/`. `verify` is a family: one check for
each file rendered, given that file and its own expected value, and nothing else.

A copy in a repository of its own keeps the exercise out of yours:

```sh
repo=$(mktemp -d) && cp -R examples/reuse/. "$repo/" && cd "$repo" &&
  git init -q && git add . && provable prove --staged && git commit -qm initial
```

The initial commit covers the first row. For each remaining row, run
`git add src expected && provable prove --staged` after the edit. Commit each passing
change. Leave the failing edit staged and commit it with the fix in the last row.

| Change | `render` | `verify.a` | `verify.b` |
| --- | --- | --- | --- |
| none, the first run | ran | ran | ran |
| a line added below the first of `src/a` | ran | reused | reused |
| a line added below the first of `expected/a` | reused | ran | reused |
| the first line of `src/a` | ran | ran, and failed | reused |
| the first line of `expected/a`, to match | reused | ran | reused |

The added line changes what `render` reads and not what it makes, so nothing after it
runs. The new first line changes the folder `render` makes and not the file `b` in it, so
`verify.b` is reused: had one check read the whole folder, it would have verified `b` again.

## Rewriting without running anything again

A pass is of what a check read, and the commit is no part of that. Reword the commits, and
each new one is admitted from the passes the old one had:

```sh
provable admit --only-judge --rev COMMIT x86_64-linux   # or aarch64-darwin, …
```

The target is named for the machine's system. `--only-judge` runs nothing: a commit whose
tree was never proven is refused, and the refusal names the checks that have no pass.

**So keep the trees when polishing a series.** Rewording keeps every tree. Squashing
commits that are next to each other keeps the last one's. Reordering, splitting, dropping,
or moving onto another base can make a tree nobody proved: judge each commit of the result,
and prove the ones that are refused. A check that reads the commit's own id has another key
in each commit, whatever its tree.

A pass outlives what it is about. Once the rendered files are gone from the Nix store the
commit is still admitted, and `render` runs again only for a check that must read them.

`provable show evidence` and the records in `.provable/` say what each admission stands on.
A run holds its outputs in the Nix store by a root under `~/.cache/provable/roots`, let go
after 7 days unused. provable's own tests hold this page's claims to the code
(`real_nix_the_reuse_example_does_what_its_page_says`).
