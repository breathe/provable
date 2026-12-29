# Security

This document describes what provable enforces when running checks, what its records and
signatures prove (and to whom), and the limits of both. See [docs/design.md](docs/design.md)
for the underlying rationale. Automated tests verify that the three record-value lists below
(`output.confined`, `output.network`, `output.reads`) match what the code actually writes;
the rest is prose, accurate when it was written.

## Reporting a vulnerability

Report security issues privately to the repository maintainers using the hosting platform's
private vulnerability reporting feature rather than opening a public issue. Include the
commit hash, operating system, and reproduction steps. There is no bug bounty and no
promised response time.

## What provable runs

`provable prove`, `run`, `admit`, and `take` execute commands declared in a flake, and
evaluating a flake executes its Nix expressions. Running provable against a repository runs
that repository's code under your user account—only run it on repositories you trust enough
to build.

## Check confinement

Each check command runs with an empty environment (or only its declared shell's variables), a
fresh scratch directory as `HOME`, and a copy of its declared inputs. On top of that,
provable confines the process using a sandbox profile on macOS and namespaces on Linux:

| Boundary | macOS | Linux |
|---|---|---|
| Writes | Restricted to the check's scratch and persistent cache folders. | Restricted to the same folders; everything else visible is read-only. |
| Signals | Blocked for any process outside the sandbox. | Isolated inside a dedicated PID namespace. |
| Network (unless `network = true`) | All addresses blocked except the host's loopback interface. | Isolated inside a private network namespace with its own loopback. |
| Host files (including the caller's home directory) | Hidden from reads and execution, except for the Nix store, system binaries/libraries, and the few `/etc` files needed for user identity, loopback resolution, and Nix config. | Same, except those `/etc` files are replaced with standardized provable-provided files so user and host identity stay uniform across machines. |

Confinement is designed to catch accidental dependence on host state—it is **not** a security
sandbox against malicious checks:

- **Shared loopback on macOS:** checks can still reach services listening on `localhost`, and
  macOS system daemons respond to requests using their own file access.
- **Opt-in capabilities widen exposure:** declaring `network = true` exposes DNS resolution
  and system trust stores; declaring `gpu = true` exposes graphics drivers (and `/sys` on
  Linux).
- **Host checks (`host = true`):** run completely unconfined, and only when explicitly
  declared in the flake.
- **Nested sandboxes and builds without confinement:** inside an outer sandbox that forbids
  nesting (such as some agent environments), provable cannot apply its own sandbox and runs
  under the outer one. A provable built without the means to confine performs no confinement.

Every step record and pass records the exact confinement applied: `output.confined` is
`provable`, `inherited`, or `none`; `output.network` is `cut`, `declared`, or `open`;
`output.reads` is `named` or `open`. Setting `provable.requireConfined` in a flake refuses to
run checks without provable's own confinement, and setting `requireConfined` on a target
rejects passes made without it.

## Auditing beyond confinement

Two additional mechanisms audit what a check accessed, without blocking runs on their own:

- **Markers:** a marker planted in a file a check should never read is scanned for in each
  step's logs, events, and outputs; any match is recorded in the step and pass records.
- **Process observation:** on a machine with provable's collector, or with `--observer
  PROGRAM`, a run records the files opened outside each check's own folders and the Nix
  store, unless it is told `--no-observe`. Provable validates the
  observer before trusting its output and records observation completeness on each step. On
  macOS, observation relies on an external tool where roughly one in five opens cannot be
  attributed and events may drop under load.

On Linux, the observer is provable's own collector service (`nixosModules.collector`). It
does not run as root; it runs under a dedicated user with `CAP_BPF` and `CAP_PERFMON` so it
can inspect kernel events read-only without modifying system state. Authorized callers can
only observe their own processes, never another user's.

## What passes and admissions prove

A pass is stored under a key that covers everything the check was given. A gate evaluates
passes and binary-cache entries without executing checks.

- **Single machine:** local passes live as files under `.provable/`. Anyone with write access
  to that directory can forge a pass. It is evidence for people who share the machine, not
  proof against someone who controls it.
- **Across machines:** remote passes and rechecks are accepted only when signed by a
  hardware-backed post-quantum key pinned in the target's `passKeys`.
- **Channel updates:** each channel advance is a Git commit signed by a pinned key and, when
  configured, co-signed by a post-quantum key. Consumers enforce their own pinned keys and
  only accept fast-forward updates.
- **Binary cache builds:** Nix installs cached build paths only when signed by a trusted
  build key.

Each key has a single, narrow purpose and cannot be substituted for another. See the
"Who is trusted with what" table in [docs/design.md](docs/design.md) for what an attacker
could do with each key alone.

## Keys and credentials

- Provable never reads ambient credentials (such as cloud config files in `$HOME` or
  inherited environment variables). Every credential is declared as a named authority and
  resolved through the machine's routes file.
- Hardware-backed keys sign in place without exporting private material, and their handles
  are useless on other machines. They do not yet require user presence per signature, so any
  process running under the same user account can invoke them.
- Secrets and tokens are never written to records or logs.
- Not yet built: short-lived credentials other than the app tokens a `vault` route provides,
  the credential broker, and audit events.

## Files for coding agents

`AGENTS.md` and `.claude/settings.json` configure coding agents working in this repository.
The settings grant sandboxed sessions access to Nix and Cargo and automatically load the
flake's development shell before each command.
