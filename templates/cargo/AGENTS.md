# Agent instructions

- Commands run in the flake's development shell. In Claude Code the `SessionStart` hook in
  `.claude/settings.json` writes the line that loads it (`provable shell-env --deferred`)
  before every Bash command, as the flake has it then; elsewhere, use
  `provable shell -- <command>` or `nix develop --command <command>`.
- `provable prove` runs the checks the flake declares (`clippy`, `compile`, `fmt`, `tests`) and reuses a
  pass until something they read changes. Records are in `.provable/`.
- Before changing a document, run `provable guide docs` and follow it.
- Before a commit lands: check, commit, then `provable admit --only-judge main`, which judges the commit
  from the passes alone and runs nothing.
