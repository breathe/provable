# provable: design

provable builds, tests, lands and deploys with Nix so that every result can be shown: each
step leaves a record, each reused result names the pass it stands on, and each credential
use is audited. This document is the target. A crate or command is described as supported
only once it exists and is tested.

## Concepts

| Concept | Meaning |
|---|---|
| **Source** | A repository, read at a pinned commit from its remote or from a checkout named explicitly; never from a working tree. |
| **Catalogue** | What a source's flake declares: buildable entries, checks, targets, deployments, authorities. |
| **Record** | A typed, versioned JSON document, written create-only: the same bytes again are confirmed, other bytes are refused. Files come first; a database only mirrors them. |
| **Step** | One unit of work: a name, a kind (build, test, change, read), whom it acts as, and an optional reuse key. Ends in exactly one state. |
| **State** | `Succeeded`, `Failed`, `Reused`, `Blocked`, `NotStarted`, `Uncertain`. A state that is not a success has a cause holding the original error. |
| **Run** | Steps run in order or as a graph, sharing one evidence directory. |
| **Key** | The digest of what a check depends on: the check, its command, the shell it runs in, one store path holding everything it reads. |
| **Verdict** | A check's outcome, stored create-only under its key. A stored pass stands in for running the check (`Reused`). |
| **Explain** | Why a key missed: the nearest earlier pass of the same check, which key field differs, and which files changed. |
| **Target** | What a promotion changes (main, a deployment, a release channel) and the checks it requires. |
| **Gate** | Reads the verdicts a target requires, without running anything, and admits or refuses. |
| **Lock** | For one commit, a record per deployment of the exact store paths it runs. A deploy reads the lock and builds nothing. |
| **Land** | Moving main to exactly one tested commit: ancestry plus an exact lease, then main read back. No rewrite, no retry after an uncertain write. |
| **Deploy** | Switching a deployment to a lock. A target older than what the deployment runs is refused. |
| **Qualify** | Proving a deployment. It counts only if everything that ran is the commit's. |
| **Promotion** | A lock moves to the next deployment only after it qualified on the one before. |
| **Authority** | A named credential a step may ask for. See Trust. |
| **Holder / custody** | Who holds a resource (a worktree, a run, a lease). The resource ends with its holder and is settled before another may take it. Connection loss is not proof of stop. |

## Crates

| Crate | Does | Status |
|---|---|---|
| `provable-records` | Create-only record stores: a local directory now; S3, GCS and Azure Blob through the same interface. | Directory store |
| `provable-steps` | A sequence declared as a plain Rust function over typed steps; one record per declared step, reached or not; reuse of stored passes. The replacement for shell scripts. | Step record |
| `provable-supervise` | Children as process groups (cgroup v2 on Linux, kqueue on macOS); a whole tree stopped and proven gone; every process journalled into its step. | Planned |
| `provable-trust` | Authority catalogue, `acquire`, routes, audit. | Planned |
| `provable-broker` | The credential broker daemon (separate small binary, own system user). | Planned |
| `provable-verdict` | Keys, the verdict store, targets, the gate, explain. | Keys, passes, explain |
| `provable-build` | Catalogue entries built at a commit, pushed to a binary cache and read back; build records; locks. | Planned |
| `provable-promote` | `land`, `check`, `deploy`, `qualify`, `publish`; switching through a plugin. | Planned |
| `provable-cli` | The one `provable` binary. | `check`, `run`, `shell-env` |

Later, designed for now so they need no record changes:
- `provable-graph`: steps as a dependency graph with a parallelism bound. Until it has a
  user of its own, a sequence is the graph.
- `provable-custody`: holders, leases and settlement; removing a worktree settles what it
  held. Also the resource classes, budgets and `provable gc` of Resources and cleanup.
  Not built.
- `provable-control`: the control plane. A durable store of requests, runs, claims and
  leases with admission, follow-ons and settlement, and a controller that runs admitted
  work as supervised steps. The store mirrors the file records; commands still run with no
  database. SQLite first, Postgres next, other stores as adapters.

## Trust

### Rules

- No ambient credentials and no default environment. Nothing reads `~/.aws`, application
  default credentials or inherited cloud variables.
- No long-lived static keys except bootstrap keys named in the catalogue.
- A person acts as a role only through their own federated sign-in, and the audit names
  them.
- One request per acquisition, with no hidden retry.

### Model

| Concept | Meaning |
|---|---|
| **Authority** | A named credential, for example `deployer_staging`. Code names authorities, never cloud client ids. |
| **Identity** | The principal an authority maps to, resolved from published infrastructure outputs. |
| **Grant** | What the identity may do. Grants live in the cloud and its Terraform; they are the only security boundary. provable records and narrows, never grants. |
| **Audience** | What a token is for: a storage account, a registry, an API. |
| **Environment** | Where the process runs: `operator`, `ci`, `host`, `container` or `test`. Declared by the process; a missing or unknown value refuses. |
| **Route** | How an authority's token is minted in one environment. One route per authority per environment. |
| **Declaration** | The authorities a program or step may request. A guard against bugs, not a boundary. |
| **Acquisition** | One mint: a durable attempt event, one request, a claims check, an outcome event. |
| **Use** | One hand-out of an acquired token, naming the acquisition. |
| **Broker** | A daemon on a Unix socket that caches tokens per authority, audience and scope until shortly before expiry. It checks the caller's uid and the caller checks its uid. One per user, like ssh-agent, and one per host for services. |

- **Delivery.** A token reaches only the child of the step that declared it, through a file
  descriptor or a mode-0600 file. Never an argument, a record, a log or the parent's
  environment.
- **Visibility.** A step record lists the acquisition and use ids it made.
- **Audit.** Events never hold a token or a claim value. They are hashed: an exact replay is
  a no-op, a changed replay is refused. They are buffered locally, forced to disk, and
  written create-only to the record store.
- **Faults.** A refusal keeps the original error: which name, which status, which answer.
- **Containers.** `container` is an environment. On Linux the broker socket is mounted in and
  the broker checks the uid it sees. Where a socket cannot be shared (Docker Desktop on
  macOS), the step writes a short-lived token file into the container's mount: one use, no
  refresh. A container that is itself a host runs its own broker.

### Routes

Each route and store speaks a few HTTP endpoints itself. provable depends on no cloud CLI
and no cloud SDK: they bring implicit credential chains and hidden retries.

| Need | Endpoints |
|---|---|
| AWS credentials | STS `AssumeRoleWithWebIdentity` |
| AWS requests | SigV4 signing |
| GCP credentials | STS token exchange; IAM Credentials `generateAccessToken`, `signJwt`; the metadata server |
| GCP secrets and storage | Secret Manager `access`; GCS get and create-if-absent |
| Azure | Entra token exchange; instance metadata; Key Vault secret get; Blob put with `If-None-Match: *` |
| GitHub | App JWT, then `POST /app/installations/{id}/access_tokens` for named repositories and permissions |
| OIDC sources | GitHub Actions or GitLab job tokens; a person's sign-in by device or browser flow |
| Tests | A self-signed route that only a throwaway server trusts |

Credential helpers for other tools (`credential_process`, git credential helpers) are not in
the core. If wanted later they go in a separate crate.

## Catalogue

Authorities, checks, targets and deployments are declared in the flake, so they are pinned
with everything else. The Rust side reads the evaluated catalogue as JSON.

## Checks

A flake declares `provable.checks.<system>.<name> = { command; inputs; shell; }`. Each word
of `command` and `inputs` is interpolated at evaluation: a path is copied to the store, a
derivation becomes its output path. The inputs must then be a store path, or the check
cannot be keyed and fails as `unkeyable_check`. Derivations in the command or inputs are
built before the check runs, and only then.

`shell` is optional: a development shell (for example `self.devShells.${system}.default`)
whose variables the check runs with, so its command is the plain tool and no wrapper
script repeats what the shell already says:

```nix
provable.checks.${system}.tests = {
  shell = self.devShells.${system}.default;
  inputs = source;
  command = [ "cargo" "nextest" "run"
              "--config" ''source.crates-io.replace-with="vendored"''
              "--config" ''source.vendored.directory="${vendor}"''
              "--workspace" "--offline" ];
};
```

- With a shell, a program without a `/` is found on the shell's `PATH` and must resolve into
  the store. Without one, the program must be a store path.
- The shell's variables are what `nix print-dev-env` reports as exported, filtered by one
  rule that `provable shell-env` shares: derivation attributes (lower-case and `__` names)
  are dropped, and so are the variables that belong to whoever runs the command (`HOME`,
  `TMPDIR`, `TZ`, `USER`, `SHELL`, `TERM`, `PWD`, the build's own `TMP`, `NIX_BUILD_TOP`,
  `NIX_LOG_FD` and the like).
- A shell with a non-empty `shellHook` is refused before anything runs, with
  `shell_hook_refused`: `nix develop` runs a hook, the check and `provable shell-env` do
  not, so a hook would make them differ. Variables and packages are the only way a shell
  says what a check sees.
- The shell's store path is a key field, `shell`, so a toolchain change runs the check
  again and explain names `shell`.

`provable check [--flake DIR] [--state DIR] [CHECK ...]` runs the checks in name order, one
step each:
- The key binds the check's name, the system, every word of the command, the inputs' store
  path and the shell's. A pass under the key is `Reused` without building or running
  anything.
- Otherwise the step record's `output.reuse` says why it ran: no earlier pass, or which key
  fields differ from the newest pass of the same check and, for the inputs, which files.
- The command runs in a writable copy of the inputs, inside a fresh scratch folder under
  the system temporary directory, never in a source tree. Its environment is the shell's
  variables (none without a shell) and `HOME` (the scratch folder), `TMPDIR` (inside it),
  `PROVABLE_INPUTS` (the inputs' store path) and `PROVABLE_CHECK`; with no shell there is
  no `PATH`. Its output goes to `logs/<name>.log`. Exit 0 stores a pass; anything else is
  `Failed` with `check_failed`, the exit code and the end of the log.
- State lives in `<flake>/.provable` (ignored by Git): `verdicts/<key>.json` and
  `runs/<run>/steps/NN_<name>.json` and `logs/`. A failed check's scratch folder is kept
  and named in its cause; a passing one's is removed.

`provable run [--flake DIR] CHECK [-- COMMAND ...]` runs the check's command, or the given
one, in exactly the check's environment and a fresh copy of its inputs, with the terminal
attached. It records nothing, keeps the scratch folder and prints its path. This is how a
person reproduces a check that fails as a check and passes for them.

`provable shell-env [--flake DIR] [SHELL]` prints a development shell's variables as
`export` lines, by the same rule, with `PATH` put before the caller's: an agent's session
loads the shell this way, without `nix develop`. `SHELL` is an attribute of the flake,
`devShells.<system>.default` by default. It also exports `PROVABLE_SHELL` (the shell's
store path) and `PROVABLE_SHELL_FROM` (the flake and attribute); `provable check` and
`provable run` evaluate that attribute again and warn when the session's shell is out of
date.

### What a check is

- **The check is the authority.** A pass counts only from `provable check`; an interactive
  shell or `provable run` is a convenience for getting there.
- **The caller's configuration does not reach it.** `HOME` is the scratch folder and the
  environment is the shell's, so `~/.cargo/config.toml`, `~/.gitconfig`, `RUSTFLAGS`,
  `CARGO_HOME`, an inherited `PATH` and the rest never affect a check.
- **What stays impure in every mode.** The key covers what a check is given, not what it
  reaches for. A check still sees the network, the filesystem by absolute path (`/usr`,
  `/etc`, `/bin/sh`), the Nix daemon and its settings, the kernel, the CPU and its count,
  and the clock. A check that reads anything else must take it as an input. An interactive
  shell adds the caller's own `HOME`, `PATH` tail and variables.

Exit status of `provable check`: 0 when every check `Succeeded` or was `Reused`, 1
otherwise, 2 when the checks could not be evaluated. `provable run` exits with the
command's status.

## Resources and cleanup

An agent can be started, work for a long time, and have what it left behind reclaimed
without anyone tending it, so a machine neither wastes nor runs out of disk. Everything
provable creates has a holder (see `provable-custody`), a class and a limit, and removing
it is itself recorded.

| Class | Examples | Rule |
|---|---|---|
| Evidence | step records, verdicts | Kept. A verdict that a lock or a pin depends on is never removed. Optional pruning by age. |
| Logs | `logs/*.log` | Kept for N days or within a size budget. |
| Scratch | a check's scratch folder | Removed on a pass. On a failure, kept until that check's next run or a time limit, within a size budget. |
| Caches | a shared Cargo `target`, a Cargo registry | An explicit cache with a size budget and least-recently-used eviction. Never part of a key, so it cannot change a result. |
| Nix store | inputs, runners, locks | provable never deletes store paths. It holds GC roots, with an expiry, only for what it needs (each check's last passing inputs, current locks), and leaves collection to Nix. |

- **Budgets.** Enforced at the end of every run and by `provable gc`. Each removal is a step
  record naming what was removed and which rule removed it, so a missing directory can be
  explained.
- **Free-space floor.** Below it a check does not start: it is `Blocked` with cause
  `disk_low`, rather than failing halfway.
- **Worktrees as holders.** An agent's worktree can hold its scratch and caches; removing
  the worktree releases them. Lifetimes then follow something that ends, rather than a
  timer someone has to tune.

Today none of this is built: a passing check's scratch folder is removed, a failed one's is
kept with no limit, `.provable/` grows without bound, and nothing is GC-rooted, so Nix's
collection can take an earlier pass's inputs and explain then reports them as collected.
There is no shared cache either: each run of the `tests` check builds the workspace from
scratch.

## Practice

- Tests check behaviour against real code in one process, with scripted fakes for remote
  services. No skip flags or fallbacks.
- Rust, built with plain Cargo in the Nix development shell; `cargo nextest run`.
- Repository-owned file names use snake_case.
