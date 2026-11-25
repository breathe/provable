# Agent instructions

- provable is a general open-source tool. It names no company, product, service, host or
  person, and its examples use generic names.
- docs/design.md is the target. A crate or command is described as supported only once it
  exists and is tested; whoever changes behaviour keeps the design doc true for it.
- docs/reference.md catalogues every command-line option, environment variable, flake
  attribute and file provable reads or writes. A change to any of them updates it in the
  same commit; a test holds the lists to the code. Add an environment variable only when no
  flag or flake attribute will do, and prefer one variable to two.
- Commands run in the flake's development shell. In Claude Code this is automatic: the
  `SessionStart` hook in `.claude/settings.json` writes the shell's exported variables
  (`nix run .#provable -- shell-env`) to `CLAUDE_ENV_FILE`, which runs before every Bash
  command, so `cargo` and `nix` are the flake's. It keeps the caller's `HOME`, `TMPDIR` and
  time zone, and sets `CARGO_HOME` (the flake's `provable.homes`) to a folder under
  `~/.cache/provable`, so nothing in `~/.cargo` reaches a session.
  After changing `flake.nix` or `flake.lock`, run `/clear` or start a new session to load
  the new shell. Elsewhere, use `nix develop --command <command>`.
- `.claude/settings.json` also lets sandboxed commands use Nix and Cargo: `~/.cache/nix`
  and `~/.cache/provable` (which holds the session's `CARGO_HOME`) are writable, `~/.cargo`
  is not, the Nix daemon's socket is reachable, and the hosts Nix and Cargo fetch from are
  allowed. Commands should not need the sandbox turned off; if one does, say why.
- `provable check` runs provable's own checks (`clippy`, `compile`, `fmt`, `tests`) and
  reuses their passes until something they read changes. `cargo nextest run` is the same tests,
  unrecorded. `provable gate main` then judges a commit from those passes and the built
  `provable` command in this machine's binary cache, running nothing: check, commit, build,
  then gate the commit. `build` and `gate` find this machine's binary cache in
  `PROVABLE_BINARY_CACHE`; the README says how to make it.
- Design for time to explain: how long it takes to go from "it failed" to "I can say why"
  from what provable recorded. docs/time_to_explain.md holds the cases and strategies. When a
  failure takes more than a minute to explain, or is explained at once for a reason worth
  repeating, add a case with its measured time, and cite or write the strategy it supports.
- Normal use must not grow disk use excessively. Small records may accumulate. Anything
  large (a build folder, a check's outputs, a copy of inputs) has one owner, a bound, and a
  rule for when it is deleted, so that no large thing accrues per commit or per run.
  docs/design.md, Resources and cleanup, says which rule covers what; a change that keeps
  something large adds its rule there.
- Tests check behaviour with real code in one process: scripted fakes for remote services,
  real Nix where Nix is the subject. No skip flags or fallbacks.
- No cloud CLI or SDK: remote services are reached through the few HTTP endpoints each
  route needs.
- Records are JSON, written create-only. A record type changes by a new schema version.
- Repository-owned file names use snake_case.
