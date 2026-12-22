# Agent instructions

- provable is a general open-source tool. It names no company, product, service, host or
  person, and its examples use generic names.
- docs/design.md is the target: the shape provable is meant to have, written so that work
  can move toward it without being told each step. It does not say what is built. A change
  to what provable should do changes the design first.
- docs/status.md says where the code falls short of the design, and nothing else. It stays
  small and is meant to shrink: whoever closes a gap removes its entry in the same commit,
  and whoever finds or opens one adds it.
- The names a person types and declares (commands, options, flake attributes, a commit's
  trailers) are part of the design and matter as much as behaviour: they are the model's
  words, few and plain. When one changes, every repository that uses it is moved to the new
  name and the old one is removed. No alias or old spelling is kept.
- Each command-line option, environment variable, flake attribute and file provable reads or
  writes is described once, where the code defines it. docs/reference.md is the index of
  them, and a test holds it to the code: a change to any of them updates it in the same
  commit. Parts of it still hold the descriptions themselves, and shrink as those move to
  the code. Add an environment variable only when no flag or flake attribute will do, and
  prefer one variable to two.
- Commands run in the flake's development shell. In Claude Code this is automatic: the
  `SessionStart` hook in `.claude/settings.json` writes one line to `CLAUDE_ENV_FILE`
  (`nix run .#provable -- shell-env --deferred`), which runs before every Bash command and
  loads the shell the flake has at that moment, so `cargo` and `nix` are the flake's and a
  change to `flake.nix` or `flake.lock` reaches the next command. It keeps the caller's
  `HOME`, `TMPDIR` and time zone, and sets `CARGO_HOME` (the flake's `provable.homes`) to a
  folder under `~/.cache/provable`, so nothing in `~/.cargo` reaches a session. The
  `provable` that line calls is the one built when the session started. A person's shell
  does the same on entering the folder with `provable shell-hook`. Elsewhere, use
  `provable shell -- <command>` or `nix develop --command <command>`.
- `.claude/settings.json` also lets sandboxed commands use Nix and Cargo: `~/.cache/nix`
  and `~/.cache/provable` (which holds the session's `CARGO_HOME`) are writable, `~/.cargo`
  is not, the Nix daemon's socket is reachable, and the hosts Nix and Cargo fetch from are
  allowed. Commands should not need the sandbox turned off; if one does, say why.
- `provable prove` runs provable's own checks (`clippy`, `compile`, `fmt`, `formats`, `proofs`,
  `shell-lint`, `tests`, and `tests-real-nix` and `tests-real-shells`, the tests that call Nix
  itself or drive real shells) and reuses their passes until something they read changes.
  `cargo nextest run` is the same tests, unrecorded. `nix fmt` writes every Nix, TOML and shell
  file as `formats` asks; `cargo fmt` the Rust. `provable admit --only-judge main` then judges a commit from
  those passes and the built `provable` command in this machine's binary cache, running
  nothing: prove, commit, build, then judge the commit, which `provable admit main` does in
  one step. `prove --builds` and `admit` find this machine's binary cache in
  `PROVABLE_BINARY_CACHE`; the README says how to make it.
- A run takes its source when it starts and is of that to its end (docs/design.md, A run's
  subject): `provable prove` the working tree, `prove --staged` the index, `admit` the commit
  `HEAD` names. Editing, staging or committing while one runs does not reach it, so keep
  working: there is no need to wait for a run, or to keep the checkout clean for `admit`.
  A commit of what was proven reuses its passes by their keys.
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
- A fix says which rule was broken, and the rule decides the test. A rule over a function's
  inputs is tested over many inputs (`crates/provable_cli/src/properties.rs`, the same
  inputs on every run). A sequence of events, such as a race, is tested as that sequence.
  A rule of the design is stated in `proofs/`. A property that restates the code proves
  nothing: write the scenario instead.
- No cloud CLI or SDK: remote services are reached through the few HTTP endpoints each
  route needs.
- Records are JSON, written create-only. A record type changes by a new schema version.
- Repository-owned file names use snake_case.
