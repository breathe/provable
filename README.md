# provable

Provable builds, tests and deploys with Nix: every result carries its evidence.

- Every step leaves a typed record with one state and, when it fails, the original error.
- A check's pass is stored under a key that covers everything it read, so a pass stands in
  for running it again, and a miss says what changed.
- Main moves only to a tested commit; a deployment moves only to what was built and
  admitted before it.
- Every credential is named, minted through one declared route, and audited at each use.

It is a continuous integration system you run on your own machines: no service of anyone
else's judges a commit, and what was judged can be read afterwards from records.

Built today, on macOS and Linux:

- **Checks with evidence** (`provable prove`, `run`, `update`): each
  check runs confined, its pass is reused until something it read changes, passes are
  tried again to see that they still hold, steps that need nothing of each other run at
  once, and a check can say how often it runs of itself.
- **A gate** (`provable admit`): a commit is admitted from passes and
  what a binary cache holds, running nothing; passes are shared between machines, signed;
  `show evidence` reads the chain behind an admitted commit.
- **Evidence gathered later** (`provable ask`): another machine is asked for the checks named,
  and nobody waits; `show due` says what a commit still lacks, what of it is asked for, and
  how many commits it has been put off.
- **Builds** (`provable prove --builds`): built, pushed to a binary cache, read back and locked.
- **One word for a machine's upkeep** (`provable machine`): the commands a machine's jobs run
  and a person seldom types (`answer`, `gc`, `hint`, `service`, `turn`) are
  `provable machine gc` and so on; `provable --help` says the rest.
- **Channels and deployment** (`provable deploy`, `take`, `gate`, `hint`, `service`): an admitted
  commit is published for repositories to take and machines to deploy, a deployment is
  run until it is proven,
  and a repository takes what an input's gate admitted through its own gate; `show taken`
  says how each take ended.
- **Looking at a run** (`provable sample`, `mark`, `status`): what a step is
  doing now, whether marked data or files outside a check's own folders reached it, how
  long runs take to say something and where that time goes, and where each repository
  stands, as a document a program that shows it can rely on.
- **Bringing everything up to date** (`provable converge`): what keeps each repository and
  deployment from the newest admitted commits, and whose it is to act.
- **What the records say** (`provable show`): `show change` says where one commit
  stands, stage by stage (proved, admitted, published, taken by the repositories that
  take it, deployed to the machines that do), what each stage waits on and what holds it,
  here and on each machine it is told to ask; `show board` writes the same for the newest
  changes as one page. The reports below are under the same name and no other:
  `show taken`, `show costs`, `show keys`, `show signal` and `show evidence`, each with its
  own options.
- **Where the time goes** (`provable show costs`): which checks and which of their tests a
  repository's runs spend their time in, and what each used of the machine, from records
  alone.
- **How right the keys are** (`provable show keys`): for each check, how often a pass run
  again ended otherwise, what a watched run opened that its key does not hold, and how
  often a run for files it never read ended as predicted.
- **Credentials by name** (`provable authority`): keys a machine's hardware holds.
- **A shell that is the flake's** (`provable shell`, `shell-env`, `shell-hook`).
- **Rules for a repository's documents** (`provable guide`): `guide docs` prints them, and a
  repository follows them by naming that command in its agents' instructions.
- **Root on a machine, approved in person** (`provable root`): a command runs as root
  only once its owner approved it by name, or a declared scope of commands for a while,
  with a key that asks for their touch; each request and run recorded.
- **The store's garbage collection** (`provable machine gc`): a step of provable's, due once a
  root it held was let go and never run during a run, each collection recorded, and any
  other collector on the machine named by `status`.

Designed and not built: short-lived credentials from a broker with an audit, checks keyed
per crate, and one task model for integration and production.
[docs/how_it_works.md](docs/how_it_works.md) is a short map: what a change goes through,
what a person types, and how machines exchange information. [docs/design.md](docs/design.md)
is the target, and [docs/status.md](docs/status.md) says where the code falls short of
it. [docs/theory.md](docs/theory.md) sets it beside the published account of build systems.
`provable COMMAND --help` describes a command, and
[docs/reference.md](docs/reference.md) lists every command, environment variable, flake
attribute and file. [SECURITY.md](SECURITY.md) says what provable protects against and what it does not.

## In your project

provable judges any flake: the one in the current folder, or `--flake DIR`. A project
declares its checks in its own `flake.nix`, and its records go to its own `.provable/`.

A new Cargo project starts from the template, checked and gated from its first commit:

```bash
nix flake init -t github:breathe/provable#cargo
```

It writes the flake below, a crate with one test, `.gitignore`, `AGENTS.md`, and a
`.claude/settings.json` whose session hook loads the development shell. The checks run in a
toolchain shell without provable in it, so a new provable does not run every check again;
`mainSystems` names the systems a commit must have passed on.

The helpers in provable's `lib` declare common shapes; for a Cargo workspace:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.provable.url = "github:breathe/provable";   # pinned, like any input
  outputs = { self, nixpkgs, provable }:
    let
      system = "aarch64-darwin";
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      devShells.${system}.default = pkgs.mkShell {
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest
                     provable.packages.${system}.provable ];
      };
      provable.checks.${system} = provable.lib.cargo {
        inherit pkgs;
        src = ./.;
        shell = self.devShells.${system}.default;
      };
      provable.targets.main.checks.${system} = [ "fmt" "clippy" "compile" "tests" ];
    };
}
```

Then `provable prove` and `provable admit main` in that project. `provable.lib.check { … }`
declares any other check, and refuses an attribute provable does not know.

## provable prove

Declare checks in your flake. The command and the inputs are copied to the store, so a
check's key covers their bytes:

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

Without a shell, a check runs with an empty environment and no `PATH`, so it names every
program it uses by store path. With `shell`, it runs with that development shell's
variables, so the command can be the plain tool:

```nix
provable.checks.${system}.tests = {
  shell = self.devShells.${system}.default;
  inputs = ./.;
  command = [ "cargo" "test" ];
};
```

Either way the command runs in a writable copy of the inputs, with `HOME` a scratch folder,
so nothing in your own home directory or environment reaches it. The shell's store path is
part of the key: a toolchain change runs the check again. A shell with a `shellHook` is
refused; say what the check needs as the shell's packages and variables.

A check may also keep folders between runs, so a miss rebuilds only what changed:
`cache = [ "CARGO_TARGET_DIR" ];` sets that variable to a kept folder under
`~/.cache/provable`, and the command then runs in a kept copy of the inputs, updated by
writing only the files that changed. A cache is never part of the key.

A check may declare `timeout = 600;` (seconds). Its command runs as its own process
group, and every run ends by stopping that group, background jobs included: past the
timeout (`timed_out`), on Ctrl-C (`interrupted`, later checks `NotStarted`, exit 130), or
after the command exits. On macOS, processes that leave the group (a daemon's `setsid`, a
test runner's own groups) are followed and stopped with it, as a best effort: see
[docs/design.md](docs/design.md), Stopping a check.

Records are under `.provable/`. As with any flake, a file Git does not track is not part of
it. See [examples/hello](examples/hello), and [examples/reuse](examples/reuse) for which
checks a change runs again and how a rewritten series of commits keeps its passes.

A check that fails as a check and passes for you can be run by hand in exactly its
environment, with the scratch folder kept:

```bash
provable run tests
```

```bash
provable run tests -- cargo test -p some-crate
```

`provable shell-env` prints the development shell's variables as `export` lines by the same
rule, for loading the shell without `nix develop`. It first holds the shell by a Nix
garbage-collection root, so a collection cannot take a session's tools; `provable prove`
likewise holds each check's shell, and the outputs of each pass that declares any. Roots unused
for 30 days are let go, a pass's outputs after 7. A flake may name tool
homes (`provable.homes = [ "CARGO_HOME" ];`): `shell-env` points each at a folder of its
own, so a session's Cargo reads nothing from `~/.cargo`. `provable shell` starts your own
shell, or a command, with the same variables. `nix develop` does none of this.

A session keeps the shell its project has now. `provable shell-hook fish ~/work | source`
(or `eval "$(provable shell-hook zsh ~/work)"`, or `bash`) in your shell's startup file
loads a project's shell when you enter a project under `~/work`, loads it again when the
flake changes it, and puts your own environment back when you leave. A flake in a Git
repository is evaluated once for each state of its tracked files, so a prompt costs one
`git status`. An agent's harness keeps the one line `provable shell-env --deferred` prints,
which loads the shell before each command.

## provable prove --builds

A flake declares what may be built and pushed, and where:

```nix
provable.binaryCache = { url = "file:///path/to/nix-cache"; publicKeys = [ "cache-1:…" ]; };
provable.builds.${system}.app = self.packages.${system}.app;
```

With `signAuthority = "cache-signer";` beside those, `provable prove --builds --authority
cache-signer=FILE` (the key in a file only you can read; or a routes file, for a key sealed
to the machine) builds each entry the cache lacks, pushes it signed and reads it back; an entry the cache already holds is `Reused` with nothing built. An entry
that reads the flake's revision or time is refused, so a commit that changes nothing
rebuilds nothing. At a clean commit it writes a lock: each entry's exact store paths.

A cache's folder and keys belong to your machine, so they can be given instead of declared:
`PROVABLE_BINARY_CACHE` names this machine's cache, and `--binary-cache URL` and
`--public-key KEY` one run's; each stands over what the flake declares.

A `file://` cache needs an absolute path to a folder you can write. On macOS that is not
under `/` (the system volume is read-only and has no `/srv`): use a folder in your home or
on another volume.

## provable admit

A target names what a commit must meet:

```nix
provable.targets.main = { checks.${system} = [ "tests" ]; builds.${system} = [ "app" ]; };
```

`provable admit --only-judge main` judges the repository's HEAD (or `--rev COMMIT`) from evidence alone:
each check's pass under the key it has at that commit, and each build held in the binary
cache. It runs and builds nothing, so work checked and built before it was committed counts
for the commit that holds exactly that work. A refusal says which check lacks a pass and
which files changed; every judgement is recorded under `.provable/admissions/`.

`provable show evidence main` reads back what stands behind an admitted commit, as the records
are now: the admission, the pass each check rests on and how it fared each time it ran
again, and the channel's signed move that named the commit. It says whether that chain is
complete and which link is not, and `--lean FILE` writes the chain for Lean to judge by
the definition its proofs are about (`proofs/evidence.lean`).

## Development

provable proves itself: the flake declares `fmt` (`cargo fmt --check`), `clippy` (warnings
denied), `compile` (the workspace's test binaries built, with `cargo nextest run --no-run`)
and `tests`, one step for each test binary (`tests.provable-cli`, `tests.provable-records`
and so on), each with its own time and result, run in the development shell, offline, with
the crates in `Cargo.lock` fetched by Nix. `clippy` and `compile` share one kept target
folder. A test binary runs again only when its own bytes or the data the tests read
change, so editing one crate runs the binaries built from it and reuses the rest, and
editing this README reuses everything. A fifth check, `proofs`, has Lean check what that
reuse is stated to rest on, what a run of checks promises, and what admission, a channel
and a held deployment are stated to do (`proofs/`; docs/design.md, What reuse assumes and What is
proved).

```bash
nix develop --command cargo run --bin provable -- prove
```

For the tests without a record: `nix develop --command cargo nextest run`.

Before a commit lands, the gate judges it against the target `main`: its checks passed on
the Mac, and the `provable` command built for the Mac and for Linux in a binary cache both
kinds of machine reach. The gating machine builds its own system's; a machine of the other
system builds the rest when the gate asks (`provable admit main --wait SECONDS`). Either
machine may gate: each gate shares the passes it made in that cache, signed by a
post-quantum key its hardware holds, and takes the ones the other shared (`passKeys`). To build
and check on one machine, a cache in a folder and a key of your own are enough, made once:

```bash
mkdir -p ~/.cache/provable/binary-cache ~/.cache/provable/keys && chmod 700 ~/.cache/provable/keys
(umask 077; nix key generate-secret --key-name provable-local-1 > ~/.cache/provable/keys/provable-local-1.sec)
nix key convert-secret-to-public < ~/.cache/provable/keys/provable-local-1.sec > ~/.cache/provable/keys/provable-local-1.pub
```

and named once, in your shell's profile: where this machine's binary cache is, and how it
has the authority the flake names to sign builds (`provable-build`):

```bash
export PROVABLE_BINARY_CACHE="file://$HOME/.cache/provable/binary-cache"
export PROVABLE_AUTHORITIES="provable-build=$HOME/.cache/provable/keys/provable-local-1.sec"
```

A key is only ever had by name, so each signature has an authority, a route and a line on
the record. A key in a file, named so, is the simplest route and needs no hardware; your
key is not the one the flake pins, so give its public half for the read-back (`--public-key
"$(cat ~/.cache/provable/keys/provable-local-1.pub)"`). A machine that keeps no key in a
file names a routes file in `PROVABLE_AUTHORITIES` instead, with `provable-build` sealed to
its hardware (`provable authority seal`), and for the flake's other authorities
`this-machine`, a key the machine's hardware holds (`provable authority make-key`), which
signs the channel of admitted commits before the gate pushes it to `origin`, and
`this-machine-pq`, the post-quantum key that co-signs it and signs the passes the machine
shares. One pair serves every project the machine works for. On a machine without
the channel's key the gate still judges and records; it says the channel did not move.

Then prove, commit, build and push, and judge the commit, running nothing:

```bash
nix develop --command cargo run --bin provable -- prove
nix develop --command cargo run --bin provable -- prove --builds
nix develop --command cargo run --bin provable -- admit --only-judge main
```

Or, once the work is committed, all three in one step, stopping at the first that does not
succeed:

```bash
nix develop --command cargo run --bin provable -- admit main
```

## License

provable is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or
the [MIT license](LICENSE-MIT), at your option.
