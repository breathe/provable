# provable

Provable builds, tests, and deploys software with Nix so that every result is backed by
verifiable evidence.

- Every step produces a typed record with a single final state and, on failure, the original
  error.
- Each check's pass is stored under a key covering everything the check read, so passes are
  reused instead of rerunning unchanged work, and cache misses explain what changed.
- `main` advances only to tested commits, and deployments advance only to commits that were
  previously built and admitted.
- Every credential is named, obtained through a single declared route, and audited on each
  use.

Provable is a self-hosted CI/CD system that runs on your own machines: no third-party service
decides whether a commit passes, and every decision can be audited afterwards from its
records.

Built today, on macOS and Linux:

- **Checks with evidence** (`provable prove`, `run`, `update`): checks run in confined
  environments, reuse passes until an input changes, re-verify stored passes in the
  background, run independent steps in parallel, and support scheduled runs.
- **Evidence-based gating** (`provable admit`): commits are admitted purely from recorded
  passes and binary-cache artifacts without re-running work; passes can be signed and shared
  between machines, and `show evidence` walks the full chain behind any admitted commit.
- **Deferred cross-machine evidence** (`provable ask`): request checks from other machines
  without blocking; `show due` reports what a commit still needs, what has been requested,
  and how many commits have deferred it.
- **Builds** (`provable prove --builds`): build artifacts, push them to a binary
  cache, verify them on read-back, and record a build lock.
- **Machine maintenance subcommands** (`provable machine`): background and maintenance
  commands that humans rarely run directly (`answer`, `command`, `gc`, `hint`, `service`,
  `turn`) live under `provable machine` (for example, `provable machine gc`); run
  `provable --help` for the rest.
- **Channels and deployments** (`provable deploy`, `take`, `gate`, `hint`, `service`):
  admitted commits are published to signed channels for downstream repositories to take and
  machines to deploy; deployments retry until verified, and downstream repositories gate
  dependency updates through their own checks, with `show taken` reporting how each update
  ended.
- **Live run inspection** (`provable sample`, `mark`, `status`): inspect what a running step
  is doing, detect whether markers or undeclared host files leaked into a check,
  measure how quickly runs report results, and export machine and repository status as a
  structured document for dashboards.
- **Cross-repo convergence** (`provable converge`): report what keeps downstream repositories
  and deployments behind the latest admitted commits, and which side needs to act.
- **Record inspection** (`provable show`): `show change` tracks a single commit stage by
  stage (proved, admitted, published, taken by downstream repositories, deployed to target
  machines), showing what each stage is waiting on or blocked by locally and on remote
  machines; `show board` renders the latest changes together as a single HTML page. The
  other inspection reports live under the same subcommand: `show taken`, `show costs`,
  `show keys`, `show signal`, and `show evidence`.
- **Cost breakdowns** (`provable show costs`): see which checks and tests consume the most
  time and machine resources, computed strictly from recorded runs.
- **Key accuracy metrics** (`provable show keys`): measure for each check how often a recheck
  disagreed with a cached pass, which undeclared files an observed run opened, and how often
  runs triggered by unread files matched predictions.
- **Named credentials** (`provable authority`): manage hardware-backed signing keys by name.
- **Flake-matched shells** (`provable shell`, `shell-env`, `shell-hook`).
- **Repository documentation rules** (`provable guide`): `guide docs` prints the doc layout
  rules, which any repository can adopt by referencing that command in its agent
  instructions.
- **Human-approved root commands** (`provable root`): execute commands as root only after the
  machine's owner approves a specific command—or a declared scope for a limited window—using
  a hardware key requiring physical touch, with every request and execution logged.
- **Managed Nix store garbage collection** (`provable machine gc`): runs as a scheduled
  provable step once roots are released, never overlaps with active runs, records every
  collection, and surfaces any external garbage collector in `status`.

Designed and not built: short-lived credentials minted by an auditing broker, per-crate
check keying, and a unified task model spanning CI and production.
[docs/how_it_works.md](docs/how_it_works.md) gives a concise walkthrough of the lifecycle of
a change, the CLI, and machine-to-machine exchange. [docs/design.md](docs/design.md)
describes the full design target, and [docs/status.md](docs/status.md) tracks the remaining
gaps. [docs/theory.md](docs/theory.md) compares provable with the build-systems literature.
Run `provable COMMAND --help` for command usage, see [docs/reference.md](docs/reference.md)
for the complete index of commands, environment variables, flake attributes, and files, and
read [SECURITY.md](SECURITY.md) for the security model and boundaries.

## In your project

`provable` works on any Nix flake—either in the current directory or via `--flake DIR`. Each
project declares its checks in `flake.nix` and stores its records in `.provable/`.

To bootstrap a new Cargo project that is checked and gated from its first commit:

```bash
nix flake init -t github:breathe/provable#cargo
```

This creates the flake below, a starter crate with one test, `.gitignore`, `AGENTS.md`, and a
`.claude/settings.json` whose session hook loads the development shell automatically. Checks
run in a toolchain shell that excludes `provable` itself so upgrading `provable` does not
invalidate every cached pass; `mainSystems` lists the target systems required for admission.

Helper functions in `provable.lib` cover common setups. For a Cargo workspace:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.provable.url = "github:breathe/provable";   # pinned like any other input
  outputs = { self, nixpkgs, provable }:
    let
      system = "aarch64-darwin";
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      devShells.${system}.default = pkgs.mkShell {
        packages = [ (provable.lib.rust { inherit self pkgs; }) pkgs.cargo-nextest
                     provable.packages.${system}.provable ];
      };
      provable.checks.${system} = provable.lib.cargo {
        inherit pkgs;
        src = ./.;
        shell = self.devShells.${system}.default;
      };
      provable.targets.main.systems = [ system ];
    };
}
```

From there, run `provable prove` and `provable admit main` inside the project, and declare its
own checks beside those. A check with an attribute provable does not know is refused.

## provable prove

Declare checks in `flake.nix`. Both the command and its inputs are copied into the Nix store,
so the check's key hashes their exact bytes:

```nix
provable.checks.aarch64-darwin.no_trailing_spaces = {
  command = [ ./no_trailing_spaces.sh ];
  inputs = ./words;
};
```

Then run them:

```text
$ provable prove
provable prove: 1 checks on aarch64-darwin, run 20261123T174931473Z-28897
  no_trailing_spaces  Succeeded      0.0s  ran: no earlier pass
$ provable prove
  no_trailing_spaces  Reused         0.0s  reused the pass from run 20261123T174931473Z-28897
$ printf 'wasp \n' >> words/insects.txt; provable prove
  no_trailing_spaces  Failed         0.0s  no_trailing_spaces ended with exit code 1; see logs/no_trailing_spaces.log
    | insects.txt:3 ends with a space
$ # fix the file
$ provable prove
  no_trailing_spaces  Succeeded      0.0s  ran: inputs changed (1 file: ~insects.txt)
```

Without a `shell`, a check runs with an empty environment and no `PATH`, so its command must
reference every executable by Nix store path. With a `shell`, the check receives that
development shell's environment variables and can invoke tools by name:

```nix
provable.checks.${system}.tests = {
  shell = self.devShells.${system}.default;
  inputs = ./.;
  command = [ "cargo" "test" ];
};
```

In both cases, the command executes in a writable copy of its inputs with a fresh scratch
directory as `HOME`, isolating it from your home directory and host environment. The shell's
store path is included in the key, so any toolchain update invalidates cached passes. Shells
that define a `shellHook` are rejected—express what the check needs through packages and
environment variables instead.

Checks can also persist build directories between runs so cache misses only rebuild what
changed: setting `cache = [ "CARGO_TARGET_DIR" ];` points that variable at a persistent
directory under `~/.cache/provable` and runs the command in a persistent copy of the inputs
updated incrementally. Cache directories are never included in the key.

You can set a time limit with `timeout = 600;` (in seconds). Every check runs in its own
process group, and when a run ends—whether by timeout (`timed_out`), Ctrl-C (`interrupted`,
marking remaining checks `NotStarted` and exiting with 130), or normal exit—provable
terminates the entire process group, including background jobs. On macOS, processes that
escape the group (such as daemons calling `setsid` or test runners creating sub-groups) are
also tracked and terminated on a best-effort basis; see [docs/design.md](docs/design.md),
Stopping a check.

Run records live under `.provable/`. As with any Nix flake, untracked Git files are ignored.
See [examples/hello](examples/hello) for a minimal example, and
[examples/reuse](examples/reuse) to see which checks re-run after edits and how passes
survive commit rewrites.

If a check fails under `provable prove` but passes in your normal terminal, you can run it
interactively in the exact check environment while keeping the scratch directory:

```bash
provable run tests
```

```bash
provable run tests -- cargo test -p some-crate
```

`provable shell-env` prints the development shell's environment variables as `export` lines
using the exact same evaluation rules, letting you load the shell without `nix develop`. It
registers a Nix garbage-collection root for the shell so active sessions never lose their
tools; `provable prove` similarly pins each check's shell and declared outputs. Unused shell
roots expire after 30 days, and pass output roots after 7 days. If a flake declares isolated
tool homes (`provable.homes = [ "CARGO_HOME" ];`), `shell-env` points each one at a dedicated
directory so Cargo never reads `~/.cargo`. `provable shell` launches an interactive shell or
command with the same environment. `nix develop` does none of this.

To keep your interactive shell synced automatically with the current project's flake, add
`provable shell-hook fish ~/work | source` (or `eval "$(provable shell-hook zsh ~/work)"` /
`bash`) to your shell startup file. It loads the project's shell when entering any project
under `~/work`, reloads when the flake changes, and restores your previous environment on
exit. Inside a Git repo, the flake is evaluated once per tracked-file state, so each prompt
only pays for a `git status`. Coding-agent harnesses can use the single line emitted by
`provable shell-env --deferred`, which loads the current shell before each command.

If an edit breaks the shell you need to repair it, `provable shell --last -- COMMAND` runs a
command in the shell that last loaded.

## provable prove --builds

Flakes declare build outputs and their target binary cache as follows:

```nix
provable.binaryCache = { url = "file:///path/to/nix-cache"; publicKeys = [ "cache-1:…" ]; };
provable.builds.${system}.app = self.packages.${system}.app;
```

Add `signAuthority = "cache-signer";` and run `provable prove --builds --authority
cache-signer=FILE` (pointing to a private key file or a routes file for a hardware-sealed
key). Any build missing from the cache is built, signed, pushed, and verified by reading it
back; entries already present in the cache are marked `Reused` without building. Builds that
depend on the flake's Git revision or timestamp are rejected so a commit that changes
nothing a build uses rebuilds nothing. On a clean commit, provable writes a build lock
recording each entry's exact store paths.

Because binary cache locations and keys are machine-specific, you can override them at
runtime rather than hardcoding them in the flake: `PROVABLE_BINARY_CACHE` sets the machine
default, and `--binary-cache URL` / `--public-key KEY` override a single run.

A `file://` cache requires an absolute path to a writable directory. On macOS, the root
volume `/` is read-only (there is no `/srv`), so place the cache under your home directory or
another writable volume.

## provable admit

A target specifies everything a commit must satisfy before landing:

```nix
provable.targets.main = { systems = [ system ]; builds.${system} = [ "app" ]; };
```

Every check declared for those systems is required, except those that run only when named or
at an interval. To leave out another, give the reason:
`except.${system}.slow = "needs a second screen";`.

`provable admit --only-judge main` evaluates `HEAD` (or `--rev COMMIT`) purely from existing
evidence—checking for passing check records matching that commit's keys and matching builds
in the binary cache. Because it runs and builds nothing, work proven before committing counts
automatically for the commit containing that exact tree. If admission fails, the output names
each missing check and the files that changed; every decision is saved under
`.provable/admissions/`.

`provable show evidence main` audits the full chain backing an admitted commit: the admission
record, each check's pass and any subsequent rechecks, and the signed channel update pointing
to the commit. It reports whether the chain is complete or where a link is missing. Passing
`--lean FILE` exports the chain so Lean can verify it directly against the formal model in
`proofs/evidence.lean`.

## Development

Provable tests and gates itself. Its flake defines `fmt` (`cargo fmt --check`), `clippy`
(with warnings denied), `compile` (building all workspace test binaries via `cargo nextest
run --no-run`), and `tests` (a check family with one step per test binary that holds tests—such as
`tests.provable-cli` and `tests.provable-records`—each timed and recorded independently). All
of them run offline in the development shell using vendored `Cargo.lock` dependencies fetched
by Nix, with `clippy` and `compile` sharing a persistent target directory. A test binary only
re-runs when its own bytes or test fixtures change, so editing one crate re-runs only the
affected test binaries and editing this README reuses everything. A fifth check, `proofs`,
runs Lean to verify the assumptions behind pass reuse, run correctness, admission, channels,
and held deployments (`proofs/`; see [docs/design.md](docs/design.md), What reuse assumes and
What is proved).

```bash
nix develop --command cargo run --bin provable -- prove
```

To run tests directly without recording evidence: `nix develop --command cargo nextest run`.

Before a commit lands on `main`, the gate verifies that all checks passed on macOS and that
the `provable` binary was built for both macOS and Linux in a shared binary cache. The gating
machine builds for its own platform and requests the other platform's build from a peer
(`provable admit main --wait SECONDS`). Either machine can act as the gate: passes are
published to the cache signed by a hardware-backed post-quantum key, and peers verify them
against pinned `passKeys`.

For single-machine development, a local directory cache and signing key are enough. Set them
up once:

```bash
mkdir -p ~/.cache/provable/binary-cache ~/.cache/provable/keys && chmod 700 ~/.cache/provable/keys
(umask 077; nix key generate-secret --key-name provable-local-1 > ~/.cache/provable/keys/provable-local-1.sec)
nix key convert-secret-to-public < ~/.cache/provable/keys/provable-local-1.sec > ~/.cache/provable/keys/provable-local-1.pub
```

Then configure your shell profile with your local binary cache and the `provable-build`
signing authority declared in the flake:

```bash
export PROVABLE_BINARY_CACHE="file://$HOME/.cache/provable/binary-cache"
export PROVABLE_AUTHORITIES="provable-build=$HOME/.cache/provable/keys/provable-local-1.sec"
```

Keys are always referenced by authority name so every signature records its authority, route,
and audit entry. A key file is the simplest route and requires no special hardware; since
your local key differs from the one pinned in the flake, pass its public key for read-back
verification (`--public-key "$(cat ~/.cache/provable/keys/provable-local-1.pub)"`). On
machines that avoid plaintext key files, set `PROVABLE_AUTHORITIES` to a routes file using
hardware-sealed keys (`provable authority seal`) for `provable-build` and hardware-backed
keys (`provable authority make-key`) for `this-machine` (which signs channel updates before
pushing to `origin`) and `this-machine-pq` (the post-quantum key that co-signs channels and
signs shared passes). A single key pair serves all projects on that machine. Without a
channel signing key, the gate still judges and records the admission, reporting that the
channel did not advance.

Prove, commit, build and push, then judge the commit without re-running anything:

```bash
nix develop --command cargo run --bin provable -- prove
nix develop --command cargo run --bin provable -- prove --builds
nix develop --command cargo run --bin provable -- admit --only-judge main
```

Or, once your work is committed, run all three in a single command (stopping at the first
failure):

```bash
nix develop --command cargo run --bin provable -- admit main
```

## License

provable is dual-licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or
the [MIT license](LICENSE-MIT), at your option.
