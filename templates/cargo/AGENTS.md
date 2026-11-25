# Agent instructions

- Commands run in the flake's development shell. In Claude Code the `SessionStart` hook in
  `.claude/settings.json` loads it (`provable shell-env`) before every Bash command;
  elsewhere, use `nix develop --command <command>`.
- `provable check` runs the checks the flake declares (`clippy`, `compile`, `fmt`, `tests`) and reuses a
  pass until something they read changes. Records are in `.provable/`.
- Before a commit lands: check, commit, then `provable gate main`, which judges the commit
  from the passes alone and runs nothing.
