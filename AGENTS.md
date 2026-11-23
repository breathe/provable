# Agent instructions

- provable is a general open-source tool. It names no company, product, service, host or
  person, and its examples use generic names.
- docs/design.md is the target. A crate or command is described as supported only once it
  exists and is tested; whoever changes behaviour keeps the design doc true for it.
- Work in the flake's development shell. Run commands with
  `nix develop --command <command>`, or `nix develop --ignore-environment --keep HOME
  --keep TMPDIR --command <command>` when the calling shell carries another project's
  environment. Tools come from the flake, never from the calling shell.
- `provable check` runs the workspace's tests as provable's own check and reuses its pass
  until something the tests read changes. `cargo nextest run` is the same tests, unrecorded.
- Tests check behaviour with real code in one process: scripted fakes for remote services,
  real Nix where Nix is the subject. No skip flags or fallbacks.
- No cloud CLI or SDK: remote services are reached through the few HTTP endpoints each
  route needs.
- Records are JSON, written create-only. A record type changes by a new schema version.
- Repository-owned file names use snake_case.
