# provable: reference

An index of every command, environment variable, flake attribute and file provable reads or
writes. A command is described by its `--help`, and a file or a document by the type that
defines it; each table links to the text. What is still described here in full is on its
way there. Tests hold the lists to the code, so a change to any of them changes this page in
the same commit. provable has no configuration file of its own: what a project declares is
in its flake, and what one run does is in its flags.

## Commands

`provable --help` lists what a person types, `provable --help all` every command with its
options, and `provable COMMAND --help` describes one. The commands follow the stages a
change goes through: `prove`, `admit`, `take`, `deploy`, and `show` to read what was
recorded.

Evaluating a flake never changes its `flake.lock`: a missing lock, or one that does not lock
every input, is an error that says to run `nix flake lock`, and the command exits 2. Only
`provable take` moves a lock, on a commit of its own.

| Command | Does | Its help |
|---|---|---|
| `provable prove` | Runs the checks a change made due | [prove.txt](../crates/provable_cli/src/help/prove.txt) |
| `provable prove --builds` | Builds and pushes the flake's build entries | [prove_builds.txt](../crates/provable_cli/src/help/prove_builds.txt) |
| `provable prove --due` | Runs the checks whose scheduled time has come | [prove_due.txt](../crates/provable_cli/src/help/prove_due.txt) |
| `provable prove --recheck --budget` | Tries stored passes again, for a length of time | [prove_recheck_budget.txt](../crates/provable_cli/src/help/prove_recheck_budget.txt) |
| `provable ask` | Asks other machines for evidence of a commit, and does not wait | [ask.txt](../crates/provable_cli/src/help/ask.txt) |
| `provable admit` | Takes a commit through everything a target requires, and lands it | [admit.txt](../crates/provable_cli/src/help/admit.txt) |
| `provable admit --only-judge` | Judges a commit from the evidence there is | [admit_only_judge.txt](../crates/provable_cli/src/help/admit_only_judge.txt) |
| `provable admit --due` | Admits what a branch brings to the targets that judge it | [admit_due.txt](../crates/provable_cli/src/help/admit_due.txt) |
| `provable take` | Moves a flake input to what its own gate admitted, through this gate | [take.txt](../crates/provable_cli/src/help/take.txt) |
| `provable gate` | Does once everything a repository starts of itself | [gate.txt](../crates/provable_cli/src/help/gate.txt) |
| `provable deploy` | Runs, checks and approves this machine's deployments | [deploy.txt](../crates/provable_cli/src/help/deploy.txt) |
| `provable deploy want` | Says what a deployment wants | [deploy_want.txt](../crates/provable_cli/src/help/deploy_want.txt) |
| `provable status` | Says where repositories and this machine stand | [status.txt](../crates/provable_cli/src/help/status.txt) |
| `provable converge` | Says what keeps repositories and deployments from the newest admitted commits | [converge.txt](../crates/provable_cli/src/help/converge.txt) |
| `provable show change` | Says where one commit stands, stage by stage | [show_change.txt](../crates/provable_cli/src/help/show_change.txt) |
| `provable show board` | Prints a page of where the newest changes stand | [show_board.txt](../crates/provable_cli/src/help/show_board.txt) |
| `provable show due` | Says what a commit still lacks, and what of it is asked for | [show_due.txt](../crates/provable_cli/src/help/show_due.txt) |
| `provable show taken` | Says how far each repository is with an input | [show_taken.txt](../crates/provable_cli/src/help/show_taken.txt) |
| `provable show costs` | Says where the time of a repository's checks goes, or what each run of one check cost | [show_costs.txt](../crates/provable_cli/src/help/show_costs.txt) |
| `provable show keys` | Says how right each check's key has been | [show_keys.txt](../crates/provable_cli/src/help/show_keys.txt) |
| `provable show signal` | Says how long runs take to say something | [show_signal.txt](../crates/provable_cli/src/help/show_signal.txt) |
| `provable show evidence` | Reads the records behind an admitted commit together | [show_evidence.txt](../crates/provable_cli/src/help/show_evidence.txt) |
| `provable show run` | Reads one run and its steps | [show_run.txt](../crates/provable_cli/src/help/show_run.txt) |
| `provable show attempt` | Says what came of one `provable admit` | [show_attempt.txt](../crates/provable_cli/src/help/show_attempt.txt) |
| `provable sample` | Reads a step while it runs or after it ended | [sample.txt](../crates/provable_cli/src/help/sample.txt) |
| `provable guide docs` | Prints the rules a repository's documents keep | [guide_docs.txt](../crates/provable_cli/src/help/guide_docs.txt) |
| `provable run` | Runs a check's command by hand, in its environment | [run.txt](../crates/provable_cli/src/help/run.txt) |
| `provable update` | Writes what checks generate into the working tree | [update.txt](../crates/provable_cli/src/help/update.txt) |
| `provable shell` | Starts a command or a shell with the project's tools | [shell.txt](../crates/provable_cli/src/help/shell.txt) |
| `provable shell-env` | Prints a development shell's variables | [shell_env.txt](../crates/provable_cli/src/help/shell_env.txt) |
| `provable shell-hook` | Prints a startup file's lines that load each project's shell | [shell_hook.txt](../crates/provable_cli/src/help/shell_hook.txt) |
| `provable authority` | Makes, uses and reports the keys this machine acts with | [authority.txt](../crates/provable_cli/src/help/authority.txt) |
| `provable root` | Runs a command as root when the machine's owner approves it | [root.txt](../crates/provable_cli/src/help/root.txt) |
| `provable mark` | Plants markers and looks for them | [mark.txt](../crates/provable_cli/src/help/mark.txt) |
| `provable machine answer` | Proves here what a gate elsewhere asked for, and answers it | [machine_answer.txt](../crates/provable_cli/src/help/machine_answer.txt) |
| `provable machine command` | Stops a check's command when the provable that ran it was killed | [machine_command.txt](../crates/provable_cli/src/help/machine_command.txt) |
| `provable machine gc` | Collects the Nix store, and a binary cache | [machine_gc.txt](../crates/provable_cli/src/help/machine_gc.txt) |
| `provable machine hint` | Tells another machine to look now | [machine_hint.txt](../crates/provable_cli/src/help/machine_hint.txt) |
| `provable machine service` | Restarts, stops or removes a launchd agent, each stage confirmed | [machine_service.txt](../crates/provable_cli/src/help/machine_service.txt) |
| `provable machine turn` | Runs a job when it is its turn among the machine's jobs | [machine_turn.txt](../crates/provable_cli/src/help/machine_turn.txt) |

Two small programs send events for what cannot send its own. They are a package of their
own (`provable.lib.eventTools pkgs`) and no part of the `provable` command.

| Program | Does | Described in |
|---|---|---|
| `provable-event KIND [NAME=TEXT \| NAME:=JSON] ...` | Sends one event, for a script | [provable-event.rs](../crates/provable_event_tools/src/bin/provable-event.rs) |
| `provable-nextest-events -- COMMAND ...` | Runs a cargo-nextest command and sends each test's start and result | [provable-nextest-events.rs](../crates/provable_event_tools/src/bin/provable-nextest-events.rs) |

### Documents printed as JSON

A field that is not known is left out or null, as its type says. A name that ends in
`_seconds`, `_ms` or `_bytes` is in that unit, and a time is UTC, as
`2026-01-31T12:00:00.000Z`. A change that would break a reader is a new version.

| Schema | Printed by | Described in |
|---|---|---|
| `provable.status` | `provable status --json` | `Status` in [status.rs](../crates/provable_cli/src/status.rs) |
| `provable.change` | `provable show change --json`, and a list of them by `show board --json` | `Change` in [change.rs](../crates/provable_cli/src/change.rs) |
| `provable.converge` | `provable converge --json` | `Converged` in [converge.rs](../crates/provable_cli/src/converge.rs) |
| `provable.taken` | `provable show taken --json` | `taken_json` in [stands.rs](../crates/provable_cli/src/stands.rs) |
| `provable.costs` | `provable show costs --json` | `Costs` in [costs.rs](../crates/provable_observation/src/costs.rs) |
| `provable.check_costs` | `provable show costs CHECK --json` | `CheckCosts` in [costs.rs](../crates/provable_observation/src/costs.rs) |
| `provable.keys` | `provable show keys --json` | `Keys` in [keys.rs](../crates/provable_observation/src/keys.rs) |
| `provable.signal` | `provable show signal --json` | `json` in [signal.rs](../crates/provable_observation/src/signal.rs) |
| `provable.evidence` | `provable show evidence --json` | `Chain` in [evidence.rs](../crates/provable_cli/src/evidence.rs) |
| `provable.attempt_shown` | `provable show attempt --json` | `Shown` in [attempt.rs](../crates/provable_cli/src/attempt.rs) |
| `provable.run_shown` | `provable show run --json` | `View` in [run_view.rs](../crates/provable_cli/src/run_view.rs) |

`provable sample` prints JSON that its help describes, and `provable deploy status` one line
of it.

### A commit's trailers

A commit may claim what it does, in its message's last paragraph, when every line of that is
`Name: value` (design.md, A change says what it is). How each claim is judged is on `judge`
in [claims.rs](../crates/provable_cli/src/claims.rs).

| Trailer | Says |
|---|---|
| `Change:` | What kind of change it is: `fix`, `feature`, `refactor`, `performance`, `dependency` or `declaration`; several separated by commas |
| `Rule:` | For a `fix`, the rule that was broken and now holds, in words |
| `Test:` | The test that shows it, by its name or the last part of it; several separated by commas |
| `Metric:` | The metric that moves (its name, the check that sends it, or `CHECK.METRIC`), and which way: `down` or `up` |

## Environment variables

provable reads few variables and sets as few as it can. Anything not listed here is neither
read nor set by provable itself; the `nix` it runs reads its own (`NIX_*`) from provable's
environment.

### Read by provable

`PROVABLE_BINARY_CACHE`, `PROVABLE_AUTHORITIES` and `PROVABLE_HINTS` are the machine's own to
say. When one is unset or empty, its file is read (`provable/machine.json`, Files).

| Variable | Meaning |
|---|---|
| `PROVABLE_SHELL` | The shell this session loaded, as `provable shell-env` wrote it: `<store path> <flake directory>#<attribute>`. `prove` and `run` warn when that attribute now evaluates to another path. Unset or malformed: no warning. |
| `PROVABLE_SHELL_BEFORE` | What the session had before `provable shell-env --within` loaded a shell into it: a JSON object of each variable the shell set and the value it had, `null` for none. A prompt puts these back on leaving the project or before loading a changed shell, and replaces or removes only a shell that has it. It is a variable so that a shell started from the session can do the same; `--within` sets it and nothing else does. |
| `PROVABLE_BINARY_CACHE` | This machine's binary cache, for `prove --builds`, `admit` and `take` without `--binary-cache`: a Nix store URL, over the flake's `provable.binaryCache.url`. One that carries a `secret-key` is refused: the key that signs is the flake's `signAuthority`, had by a route. |
| `PROVABLE_AUTHORITIES` | How this machine has each authority, without `--authority` or `--routes`: the whole path of the machine's routes file (The routes file), or `NAME=FILE`, several separated by commas. |
| `PROVABLE_HINTS` | The machines that `admit` and `take` tell to look, without `--hint`: `HOST:PORT`, several separated by commas. |
| `XDG_CACHE_HOME` | The cache folder's parent, when set and not empty. |
| `XDG_RUNTIME_DIR` | On Linux, where a secret is opened, when it is in memory (tmpfs). `/dev/shm` otherwise; with neither in memory the secret is not opened. |
| `HOME` | The cache folder's parent (`$HOME/.cache`) when `XDG_CACHE_HOME` is not set. What a machine keeps for its user is under `$HOME/.local/state`, and no other variable moves it. |
| `TMPDIR` | Where scratch folders are made (`provable-<run>/<check>`, `provable-run-<time>-<pid>/<check>`). `/tmp` when unset. |
| `NIX_STATE_DIR` | Nix's state folder, as Nix reads it: where a check's step reads the store's database (`db/db.sqlite`) for what each phase added (`output.store`). `/nix/var/nix` when unset. |
| `AWS_*` | Not read, and not passed on: every `nix` provable starts has the static keys, session, profile and role variables removed, its shared credentials and configuration files pointed away from the user's (`/dev/null`) and the instance metadata service turned off, so a cache or a fetch gets credentials only as an authority (`--authority`). |
| `PATH` | Only to find `nix`, `git` to publish a channel, `ssh-keygen` (which Git runs) to sign one, `curl` to read and write an object store and to ask a vault for what it keeps, and, for `provable deploy wait --commit`, to order commits. |

### Set for a check's command

A check's command gets these and nothing else; with no shell there is no `PATH`.

| Variable | Meaning |
|---|---|
| `HOME` | The check's scratch folder, so no file in the caller's home reaches it. With `host`: the caller's own `HOME`. |
| `PATH` | With `host` (and so no shell): `/usr/bin:/bin:/usr/sbin:/sbin`, and on Linux also `/run/current-system/sw/bin`, where a system that keeps nothing in `/usr/bin` links its tools. |
| the `generates` variable | With `generates`: a new, empty folder in the scratch folder, for the files the check generates. |
| `TMPDIR` | `tmp` inside the scratch folder. |
| `TZ` | `UTC`: a command does not take the machine's time zone. Not for a `host` check. |
| `LC_ALL` | `C.UTF-8`, unless the shell says its own: a command does not take the machine's locale. Not for a `host` check. |
| `OPENSSL_CONF` | `/dev/null`, unless the shell says its own: a program that carries OpenSSL does not read `openssl.cnf` from a prefix of the machine's. Not for a `host` check. |
| `PROVABLE_EVENTS` | The command's event channel: a file in the scratch folder (`.provable/events.jsonl`) that it adds one line to for each event, which provable follows while the command runs and records among the step's events. A line is a JSON object: `at_ms`, when the event happened by the sender's clock, in milliseconds since 1970; `log_bytes`, optionally, how many bytes of its output the sender had written; and `event`, an object with a `kind`. The `provable_events` crate and the event tools write it, taking the file's lock for the one write. The file beside it with `.log` added names the step's log by its device and file number, which a sender compares its own standard output with before it says `log_bytes`. The variable is set whoever runs the command (`provable run` too, where nothing follows it). |
| `DIRHELPER_USER_DIR_SUFFIX` | For a check that declares `gpu`, on macOS: `provable-<digest of the check's root folder>`, which gives the command's per-user cache folder that name inside the user's, so the shaders a graphics driver compiles for it are kept there between runs (`gpu`, above). Programs the system signed ignore it. |
| `NIX_BUILD_TOP` | With `shell`: the same folder as `TMPDIR`. A shell's compiler wrappers expect the build folder `nix develop` gives (Linux's gcc wrapper fails without it). |
| `NIX_CONFIG` | When provable's confinement cut the check's network: `substitute = true`, then what the shell gives for it, so that the Nix daemon still fetches what the check asks Nix for. |
| the shell's variables | With `shell`: what `nix print-dev-env` reports as exported, upper case, and not one of `HOME`, `USER`, `LOGNAME`, `SHELL`, `TERM`, `PWD`, `OLDPWD`, `SHLVL`, `TZ`, `TMPDIR`, `TMP`, `TEMP`, `TEMPDIR`, `NIX_BUILD_TOP`, `NIX_ENFORCE_PURITY`, `NIX_REMOTE`, `NIX_LOG_FD`, `BASHOPTS`, `SHELLOPTS`, `PPID`, `UID`, `SOURCE_DATE_EPOCH`, `CONFIG_SHELL`: those `nix develop` ignores, and the caller's own. |
| each `cache` variable | With `cache`: the kept folder for that name. |
| the `outputs` variable | With `outputs`: a new, empty folder in the scratch folder, for what the check makes. |
| each `consumes` variable | With `consumes`: the store path of the outputs of the check it names. Read-only. For a variable also in `copies`: a writable copy of them in the scratch folder. |
| the `each` variable | With `each`: a writable copy of the member's item, alone in a folder of the scratch folder (`<scratch>/item/<item>`). |

### Set for a deploy command

The programs a deployment names (`provable deploy want`, `--command` and `--verify`) are each
called with the wanted store path as their only argument, and answer by their exit status:

| Exit status | The deploy command | The verify command |
|---|---|---|
| 0 | Deployed, everywhere it runs | Every place runs the path |
| 75 | Not yet: a place out of reach, or something that must not be interrupted now. It is called again | It cannot tell now |
| 77 | It holds: it would do what a person should see first, and named it in its report | As any other |
| any other | Failed. It is called again | Some place does not run it |

The deploy command must be safe to run again; the verify command must change nothing. Past
the deployment's `--timeout` every process of either is stopped, and it failed.

| Variable | Meaning |
|---|---|
| `PROVABLE_DEPLOY_REPORT` | A file either command may write one JSON value to, describing each place: what the deploy command did there (`{"phone-1": "installed 42"}`), or what the verify command found. It is kept in the record as `places`. In an object, a `reason` says in words why it did what it did, and `provable status` shows it. |
| `PROVABLE_DEPLOY_APPROVED` | The `id` of what was held and is now approved; not set otherwise, whatever the caller had. The command works out again what it would do, and acts only if that still has this id. If not, it holds for the new one. Holding for the id it was given is a failure. |
| `PROVABLE_DEPLOY_COMMIT` | For both: the commit that wants the path. A command that switches a machine to a configuration passes it on, so that the configuration's own deployments (`provable.deployments.<name>` with no `commit`) are wanted by it, and the configuration does not hold its own commit. |

A command that holds writes an object with a `held` member to its report. Without one, 77
is a failure.

| In `held` | Meaning |
|---|---|
| `id` | Exactly what it would do, as only the command can read it: 1 to 200 letters, digits or `. _ : -` |
| `summary` | One line for the person who approves it, of at most 400 bytes |
| `scope`, `within_scope` | Optionally, the bounds it judged that by, written as an `id`, and whether it is within them. A blessing of that scope then lets it through once someone confirmed the id |

The commands inherit the environment `provable deploy run` has, except that a verify command
with `--verify-detached` has only these variables and what the service manager gives.

### provable's own development

| Variable | Meaning |
|---|---|
| `PROVABLE_TEST_NIXPKGS` | Set by provable's development shell to its nixpkgs source; its tests build a fixture flake's shell from it. Nothing else reads it. |
| `PROVABLE_TEST_HOME_MANAGER` | Set by provable's development shell to the home-manager source its flake locks; its tests evaluate `homeManagerModules.machine` in it. Nothing else reads it. |
| `PROVABLE_TEST_BORROWS` | Set by one of provable's tests for a copy of the test program it starts, which then borrows that service and is killed. Nothing else sets or reads it. |
| `PROVABLE_TEST_RUNS` | Set by one of provable's tests for a copy of the test program it starts, which then runs the check whose program this is, and may be killed. Nothing else sets or reads it. |
| `PROVABLE_TEST_RECHECK_LOCK` | Set by one of provable's tests for a copy of the test program it starts, which then holds that lock file as a recheck does. Nothing else sets or reads it. |
| `PROVABLE_BWRAP` | Read when provable is compiled, not when it runs: the place of bubblewrap (`bwrap`), with which a provable for Linux confines a check in namespaces. provable's package and its development shell set it on Linux. Built without it, a provable for Linux confines nothing and says so (`output.confined`: `none`). |
| `PROVABLE_BPF_CLANG` | Read when the collector is compiled for Linux: the clang that compiles its programs for the kernel, one not wrapped for the machine's own target. The collector's package and provable's development shell set it on Linux; `clang` without it. |
| `PROVABLE_BPF_INCLUDE` | Read when the collector is compiled for Linux: the folders of the kernel's and libbpf's headers, with `:` between. Set where `PROVABLE_BPF_CLANG` is. |

## Flake attributes

### Checks

`provable.checks.<system>.<name>`, where `<name>` is ASCII letters, digits, `.`, `_` and `-`,
not starting with `.`. A check with an attribute that is not in this table is refused:

| Attribute | Required | Meaning | In the key |
|---|---|---|---|
| `command` | yes | The program and its arguments. Each word is interpolated: a path is copied to the store, a derivation becomes its output path and is built first. The program is a store path, or with `shell` a name on the shell's `PATH`, or with `host` an absolute path on the machine. | yes |
| `inputs` | yes | A store path holding everything the check reads; its copy is the working directory, so it is a folder. A path given here that is a file is refused. | yes |
| `shell` | no | A development shell whose variables the command runs with. Refused if it has a `shellHook`. | yes, its store path |
| `env` | no | Variables the command is given beside its shell's: an attribute set from an upper-case name to a string, a path (copied to the store) or a derivation (its output path), for example `{ CORPUS = corpus; }`. What a value names in the store is built or fetched when the check runs, and held from garbage collection by the check's root. A path outside the store is only its name: nothing keys what is there. A name provable sets (`HOME`, `TMPDIR`, `PATH`, `NIX_BUILD_TOP`, `PROVABLE_EVENTS`), one the shell sets, or one the check uses for something else is refused (`env_refused`). | yes, each name and value; a miss names those that differ, with both values (`output.reuse.env`) |
| `cache` | no | Upper-case variable names provable sets to kept folders; with any, the working directory is a kept copy of the inputs. Not `HOME`, `TMPDIR` or `PATH`. | no |
| `timeout` | no | Seconds the command may run before its processes are stopped: all it started, in its process group or not. | no |
| `detached` | no | `true` for a host check whose command the machine's service manager starts, apart from provable's own processes: on macOS a job of the user's launchd (`provable.check.<run>.<check>`, defined in the step's scratch folder), which is the command itself, run in the check's folder with its environment and standard input `/dev/null`, writing to its log, with its exit status read from launchd. On macOS a process below one that is not the system's own (provable, or a program from the Nix store) is shown less of the machine: `netstat` lists no other process's sockets, which it does when launchd started it. Its time up or the run interrupted, the job is removed, which ends it. Its record says so (`output.supervision.containment`: `service_manager`). Its processes are not provable's, so the run's observer does not follow them. Only a host check may be (`lib.check` refuses another); on another system the step fails, saying why. | no |
| `silent` | no | `true` for a check predicted to write nothing to its standard error. Its command is then given a pipe for it: what comes through is copied to the step's log as it arrives, so the log holds it with the standard output (the order of the two is as they arrived, which may differ by a moment from the order written), and counted. When any was written, the step's record says so (`output.stderr`: how many `lines` and `bytes`, the `first` five lines that say anything, without control characters and cut to 200 bytes each, and the SHA-256 `digest` of all of it), whatever the step's outcome. The step is not failed for it. `provable status` says a pass that wrote any as a notice, once for the same words however many runs wrote them, until a run writes none. It is watched from the check's next run: a pass made before it was declared says nothing of it. A `detached` check cannot be (`lib.check` refuses it), since its output is written by the machine's service manager. | no |
| `quiet` | no | The older name for `exclusive = true`, read as the same. | no |
| `notNow` | no | An exit code (1 to 255) by which the command says it could not observe now: what it needs of the machine is not so at the moment (a display asleep for a measurement at rest, say), and that is no fault of the commit. Exiting with it, the step is `NotStarted` with the cause `not_now`, and the end of its log: no pass is stored, nothing failed, and it holds no schedule, so `provable prove --due` runs it again at the next look. Any other code fails as it would; the same code from a check that does not declare it is a failure. 75 is the usual one ("try again later"). A shell script's exit status is its last command's, an `EXIT` trap's included: a trap that ends in a test that fails (`[[ … ]] && …` under `set -e`) turns 75 into 1. | no |
| `summary` | no | An upper-case variable that provable sets to a file in the step's scratch folder, to which the command may write a line saying what it found in a few words (a measurement's numbers, say). After the command, whatever the step's outcome (a pass, a failure, `not_now`, a time out), its first line is recorded (`output.summary`): without control characters, cut to 200 bytes at a character's end. One that holds marked data is not kept (`output.summary_withheld`). No file, or an empty line, records nothing. `provable status` shows it. A variable provable sets, or that the check uses for anything else (`cache`, `outputs`, `generates`, what it consumes), is refused (`summary_refused`). | no |
| `testFiles` | no | Which of the repository's files are the check's tests: patterns from the repository's root, as Git matches them with `:(glob)` (`tests/**`, `**/test_*.py`). Red (`provable admit`) takes a fix's changes to these files, and only these, onto the parent's tree, and the test modules a fix changed in a Rust file of the parent's, whether or not it declares any. Without it, red is not observed for tests in files of their own, and says so. It runs nothing and is not part of the key. | no |
| `selectTests` | no | An upper-case variable that provable sets, when it runs only some of the check's tests (red), to a file naming them one to a line, by their full names as the check's events name them; unset, the command runs them all. The command reads it and runs those (a pytest plugin keeping only those node ids, a nextest filter). The names are part of the key, and recorded (`output.selected`), so such a run never stands for the whole check. A variable provable sets, or that the check uses for anything else (`summary`, `cache`, `outputs`, `generates`, what it consumes), is refused (`select_tests_refused`). | yes, when set |
| `on` | no | When the check runs of itself: `on = { every = SECONDS; }`, due that long after its newest run here (`provable prove --due`). Such a check is left out of a run of every check, unless a check that runs follows it, and runs when it is due or named. Or `on = { named = true; }`: it runs only when named (`provable prove NAME`, or a member by its name), for a check that costs too much to run but when someone asks for its answer. It is left out of a run of every check, unless a check that runs follows it, and is never due; its pass is reused as any check's, its step says so (`output.on.named`), and `provable status` says when it last passed and never finds it overdue. No target requires it. Any other shape is refused. | no |
| `gpu` | no | `true` for a check that uses the machine's graphics processor. Without it, where provable confines a check on Linux, the check's `/dev` is its own and holds no render device, so a program that asks for one finds none or a software one. With it, the machine's render devices (`/dev/dri`) are put there, where the machine has any. On macOS the profile denies no such device; there the check is given a shader cache of its own (`DIRHELPER_USER_DIR_SUFFIX` set to `provable-<digest of its root folder>`, which names its per-user cache folder `<the user's>/<that>`), whose Metal folders (`com.apple.metal`, `com.apple.metalfe`) it may write and nothing else of it, kept between runs and removed when the check's root expires; the step says where (`output.gpu.shader_cache`). Which processor the check found is outside its key: the step says which (`output.gpu.devices`, each render device's vendor and device as the system names them, `1002:1586`; empty on macOS and on a machine with none), so a pass names the processor it was made on, and a pass made on one machine is reused there whatever it holds, as a host check's is. A host check is not confined, so it needs none. | yes: that it declares one |
| `exclusive` | no | What the check has to itself while its command runs: `true`, the whole machine, or a list of names, the machine-wide locks it holds. **`exclusive = true`**, for a measurement say: while its command runs, no other step of provable's runs its command on this machine, of any run or repository whose cache folder is this one (`<cache>/machine/`, Files). Every step whose command runs holds the machine shared, and so does every `build` step while Nix builds (`output.machine` when it waited); an exclusive one waits until none does and holds it alone, and no step starts while it waits, so it is for a check run when named (`on.named`). In its own run it runs with no other step beside it. It records what it waited for (`output.machine`, with `exclusive: true`). What else runs on the machine, provable does not hold back. Where the lock cannot be made, it fails (`machine_lock_failed`) and another check runs as it would. **A list of names**, for what only one check on the machine may use at a time (the screen, an installed application, a port): `exclusive = [ "idle-measure" ]`. A name is ASCII letters, digits, `.`, `_` and `-` (`exclusive_refused`). Just before the command starts, the machine, the locks and the turns of the services it `borrows` are taken all at once, and held to the end of the step. While another holds one of them, the check holds none: it waits, says who holds it, and records the wait (`output.exclusive`). Waiting is no part of `timeout`, and an interrupt ends it. The locks are files under `--cache`, so they are machine-wide for the runs that share a cache folder. `provable run` and `provable update` take the machine and the named locks in the same way. If one cannot be taken, the command does not start. Checks that each load a large model onto the graphics processor name one lock between them (`exclusive = [ "gpu" ]`), so that two never hold its memory at once; `gpu = true` alone does not say so, since most checks that use one can share it. | no |
| `borrows` | no | Services of the machine the check holds while its command runs, by name, each `"stopped"` or `"running"`: `borrows = { app = "running"; }`. A service is what the machine declares under that name (`<state>/provable-service/<name>.json`, below). Just before the command, provable takes the service's turn (the lock its restarts and deployments take), asks its health, and with `stopped` stops it; one that is not healthy, or will not stop, means the check does not start (`service_not_ready`), which is the machine's fault and not the commit's. Whatever becomes of the command, the service is then given back: started again when it was stopped, and asked its health. One that was stopped is started again even if provable is killed. One that is not as it was fails the step (`service_not_returned`) though the command passed. With `running` nothing stops or starts it: it is held, so that nothing swaps it under the check, and its health is asked before and after. A machine that declares no such service runs the check as it is, and the step says so. Any other word is `borrows_refused`. The step records it (`output.borrows`). | yes: each service's name and which of the two |
| `cacheSlot` | no | The slot whose kept tree and folders the check uses, the check's name by default. Checks of one checkout naming the same slot share it, so one can build what the next uses (checks run in name order, a consumer after its producers). Needs `cache`; a name as for a check. | no |
| `outputs` | no | One upper-case variable name, for example `"OUT"`, that provable sets to a new, empty folder the command fills (`outputs/` in the scratch folder). When the command passes, the folder is added to the Nix store under `<name>-outputs`, addressed by its content, held by a garbage-collection root, and named in the pass. A folder the command removed, or outputs that cannot be stored and held, fail the check with no pass. Not a variable provable sets, nor one of the check's `cache` variables. | yes, the variable's name |
| `consumes` | no | Other checks' outputs the check reads: an attribute set from an upper-case variable name to a check's name, for example `{ OBJECTS = "compile"; }`. The check runs after each check it names, with the variable set to the store path of that check's outputs; when one of them did not pass, it does not start (`producer_not_passed`). Each named check must be declared, declare `outputs`, and not consume from this one in turn. A variable is not one provable sets, nor one of the check's `cache` variables, nor its `outputs` variable. | yes: each variable, the check it names, and the store path and manifest of those outputs |
| `copies` | no | Variables of `consumes` to give as a writable copy, for example `[ "BUILD" ]`, for a command that writes beside what it reads. Each is then set to a copy in the scratch folder (`consumed/<VARIABLE>`) and not to the store path; the copy goes with the scratch folder. A name that is not a `consumes` variable is refused (`consumes_refused`). | yes |
| `needs` | no | Names of checks that must have passed in this run before this one starts, for example `[ "toolchain" ]`. The check runs after them, and when one did not pass it does not start, whether or not it has a pass (`needed_not_passed`). Each must be declared. `needs` gives the check nothing to read. | no |
| `always` | no | `true` when the check reads something its key does not hold, such as the machine's installed tools. `provable prove` then runs it every time and never reuses its pass. A pass is still stored, and `provable admit --only-judge`, which runs nothing, reads it. | no |
| `generates` | no | One upper-case variable name, for example `"GENERATED"`, that provable sets to a new, empty folder. The command writes there each file it generates, at the path the committed file has in `inputs`. The check passes only when every file it wrote equals the committed one; otherwise it fails (`generated_differs`), naming each file and, for small text files, the lines that differ, and `provable update` writes them into the working tree. A check that writes no file fails (`generated_nothing`), and so does one that writes a symbolic link (`generated_refused`). The variable follows the rule for the `outputs` variable. | yes: the variable; the committed files are in `inputs` |
| `host` | no | `true` for a check that takes its tools from the machine. Its command's program may then be an absolute path outside the Nix store, `HOME` is the caller's home folder, and `PATH` is the system's (see `PATH` above). It is not confined: every other check may write only in its scratch folder and its slot, and signal only processes it started (macOS; `output.confined`). What it reads of the machine is outside its key; the step records the home folder and `PATH` it was given (`output.host`). A host check declares no `shell` (`host_refused`). To notice a machine that changed, pin what matters in a committed file with `generates` and `always`, and name that check in `needs`. | yes: that it is a host check |
| `network` | no | `true` for a check that must reach a network. Without it, where provable confines a check, its network is cut. On macOS it reaches this machine's loopback, unix sockets under its own scratch and kept folders, and the Nix daemon, and nothing else, not even name resolution. On Linux it has a loopback of its own and no other network. A check whose network is cut is given `NIX_CONFIG` beginning with `substitute = true`, so that the Nix daemon still fetches what it asks Nix for; what its shell sets there comes after and still decides. The step says which (`output.network`). A host check is not confined, so it needs none. | yes: that it declares one |
| `each` | no | Makes the check a family: an attribute set with one upper-case variable name and a check's name, or `<check>/<folder>` for a folder inside that check's outputs, for example `{ BINARY = "compile"; }` or `{ TEST = "compile/tests-slow"; }`. The check is then one step for each entry (file, link or folder) directly inside that folder (or at the top of those outputs), named `<check>.<item>`, in name order, with the variable set to a copy of that entry. For `<check>/<folder>`, a relative symbolic link whose target stays inside those outputs is followed to its target, so several families can share one item without copying it, and a `members` entry shared across sibling families of that producer is accepted when another sibling holds that item. The named check must be declared and declare `outputs`; nothing may consume a family's outputs. Outputs that hold nothing (`no_items`), an entry whose name cannot name a step, a broken internal link, or a member named as a declared check is (`item_refused`), leave one failed step under the check's own name. A target that requires the check requires every member. The variable follows the rule for a `consumes` variable and is not one of them. | yes: the variable, the check it names, the item's name and the manifest of the item alone, so a member's key does not move when another item does |
| `members` | no | For a family (`each`), what single members are given that the others are not, by the item's name: `{ "app.reads_corpus".env = { CORPUS = corpus; }; }`. A member's `env` is as a check's, beside the family's own; it is all a member may declare. It is built or fetched only when that member runs. A name that is no item of the outputs (`no_such_item`), or a variable the family's `env` has too (`env_refused`), leaves one failed step under the family's name. | yes, in that member's key alone, as `env` |

### Builds

| Attribute | Required | Meaning |
|---|---|---|
| `provable.builds.<system>.<name>` | no | A derivation `provable prove --builds` builds, pushes and locks; `<name>` as for a check. It must not read the flake's revision or time (`self.rev`, `self.dirtyRev`, `self.shortRev`, `self.lastModified`, `self.revCount`, …): an entry that does is refused. |
| `provable.binaryCache.url` | for `build`, unless `--binary-cache` or `PROVABLE_BINARY_CACHE` gives one; a flake may declare `publicKeys` alone | The Nix store URL entries are pushed to and read back from, for example `file:///path/to/nix-cache` (an absolute path to a writable folder; on macOS not under `/`, which is read-only). |
| `provable.binaryCache.publicKeys` | for `build`, unless `--public-key` is given | Public keys (`name:base64`); every path read back must be signed by one of them. |
| `provable.binaryCache.substituter` | no | The URL the same cache is read from by those who follow a channel, when it differs from the one it is pushed to: an object store pushed to as `s3://…` with credentials and read as `http://…` with none. A channel's record names it as the `binary_cache` of each build entry it offers. Without it the record names no cache: where a gate read the cache is that machine's own word for it, and a machine that follows says where it fetches from (`provable.deploy.<name>.binaryCache`). |
| `provable.binaryCache.readAuthority` | no | The name of the authority that reading the cache needs (`build`, `admit`). A machine gives its route with `--authority`. Without it, and without `writeAuthority`, the cache is reached with no credentials. A cache given for a run as a folder (`file://…`) asks for no credentials, so neither this nor `writeAuthority` is had for it: a machine with no route for them still builds into a folder of its own. |
| `provable.binaryCache.writeAuthority` | no | The name of the authority that pushing to the cache needs (`build`). One of the two alone serves for both. |
| `provable.binaryCache.signAuthority` | no | The name of the authority whose key signs what `build` pushes: a Nix secret key as this machine has it: a `sealed` route, a `vault` one, or a `file` one (`--authority NAME=FILE`, for a machine with no hardware to seal to). It is the only way a build is given its key, so each signature has a name, a route and a line on the step's record. It is had only by `build`, for that run, and gone with it; its public key is one of `publicKeys`. Without it an entry the cache lacks fails with `no_signing_key`, and on a machine with no route for it with `no_authority`; one the cache holds is still `Reused`. |
| `provable.binaryCache.uncompressed` | no | The names of the build entries whose outputs `build` pushes as they are, not compressed: `[ "weights" ]`. For what does not compress (a model's weights, an archive already compressed): Nix compresses what it pushes on one processor, so gigabytes that will not shrink cost that time at every push, and the time to undo it at every fetch. Such an entry is pushed with the store's own setting for it (`compression=none` on the cache's address, in place of whatever compression the address names for everything else), and its step's `pushed` event says `compressed: false`. Nix writes a path's whole closure the same way, so what the entry depends on and the cache lacks goes uncompressed with it; what the cache already holds is not written again. Reading is unchanged: a cache says of each path how it was written. Apart from this, every push to an `s3://` address is made with `multipart-upload=true&multipart-chunk-size=67108864` added to it, so a file over 100 MiB goes up in parts of 64 MiB and one over 5 GiB can go up at all; an address that already says `multipart-upload` is left as it is. |

### Targets

| Attribute | Required | Meaning |
|---|---|---|
| `provable.project` | no | The project's name: letters, digits, `-`, `_` and `.`. What is signed of its targets names it, and what follows it (the `project` of a `provable.deploy`, `provable.prove` or gate's input) refuses another's. Without it the project admits its own commits, and that is all: nothing can follow it, and no machine is asked to prove for it. |
| `provable.targets.<name>.systems` | no | The systems the target covers: `[ "aarch64-darwin" "x86_64-linux" ]`. Every check declared for one of them must have passed there at the commit, but a check that runs only when named or at an interval (`on`), and one `except` leaves out. A family is required member by member, listed from its producer's pass. An attribute of a target that is not in this table is refused. |
| `provable.targets.<name>.except.<system>.<check>` | no | Why the target does not require that check there, in words: `"needs a screen no gate has"`. One that would not be required anyway is an error. |
| `provable.targets.<name>.builds.<system>` | no | Build entries the binary cache must hold for the commit, on that system. |
| `provable.targets.<name>.channel.<system>` | no | What the target's channel offers on that system: an attribute set of an offer's name and what it is. `"<check>"` is the outputs of a check, for example `{ app = "release"; }`: the check is one the target requires there, and declares `outputs`. `{ build = "<entry>"; }` is the output `out` of a build entry, for example `{ tool = { build = "tool"; }; }`: the entry is one the target requires there. See `provable admit --only-judge`. |
| `provable.targets.<name>.channelRemote` | no | A Git remote of the gating checkout, by name (`"origin"`) or URL, that the channel's ref is pushed to before it moves. Consumers may then fetch the channel from there (`git+https://host/owner/repository?ref=refs/provable/channel/<name>`). Only the ref and the channel's own commits are pushed, no branch; the offers' store paths are not, so the channel still installs only where they are. |
| `provable.targets.<name>.channelKeys` | no | SSH public keys (`ssh-ed25519 AAAA…`, a comment after it is ignored). With any, the gate signs the channel's commit with one of them (the key of its `channelAuthority`) or does not publish it, so a channel is never moved unsigned by a machine that has no key for it. A consumer pins the same keys (the `signedBy` of its `provable.deploy`, `provable.prove` or gate's input). |
| `provable.targets.<name>.channelAuthority` | no | The name of the authority that signs the channel's commits; the machine's routes (`PROVABLE_AUTHORITIES`) say how it has it. A `hardware` route signs with a key the machine's hardware holds, through the routes' `helper`: Git makes the commit, the helper signs it, and provable writes the signed commit as Git would (an SSH signature by an `ecdsa-sha2-nistp256` key, which `git verify-commit` and a `signedBy` accept as any other). A `file` route signs with the SSH secret key in its file, without a passphrase, as Git signs a commit with one, and so does a `sealed` one, unsealed for the one publication: how a key of an algorithm no hardware holds as an SSH key (`ssh-mldsa44-ed25519`) signs a channel. What verifies it, the Git of whoever takes the channel, needs an OpenSSH that knows the key's type. There is no other way to give a channel its key: a key signs by name, so every signature has an authority, a route and a line in the audit. |
| `provable.targets.<name>.channelCosigner` | no | The name of the authority that co-signs the channel: a post-quantum key the machine's hardware holds (`provable authority make-key --algorithm mldsa65`, a `hardware` route), whose public key (`mldsa65 <base64>`) is one of `channelKeys`. The gate then adds `channel.sig` to the channel's commit: the ML-DSA-65 signature, by that key, of the target's name, the count of the channel's moves, and the SHA-256 of `channel.json` and of `flake.nix`. With such a key in `channelKeys` and no co-signer this machine has, the channel is not published. Whoever takes the channel and names the key (`signedBy`) requires that signature as well as the commit's own. |
| `provable.targets.<name>.channelSource` | no | With it, the channel also gives, or with no offer (`channel`) gives only, the admitted commit's own flake outputs (its modules, its library, the packages the channel does not offer), read from the commit's source: `{ }`, or `{ code = <store path>; }`. The gate then names in the channel's record where the source is fetched from (the `channelRemote`, by its URL, or without one the repository on this machine), the hash of its archive, the name of every output, the derivation of each package, and what stands for the outputs other than packages: `code`, a store path holding everything they are made of (for example `lib.fileset.toSource` of the flake's own files and its Nix helpers), or without it the whole source, which is different at every commit. The commit is pushed to `refs/provable/source/<name>` of the remote before the channel names it, so its source is there whether or not its branch was pushed: with `channelSource`, the remote receives the repository's history up to that commit. The record says what each commit gives a system (its offers, packages and `code`), so `code` must name every file those outputs read. |
| `provable.targets.<name>.wait` | no | Seconds a gate of this target waits for what a machine of another system must make, when its command line gives no `--wait`. |
| `provable.targets.<name>.recheckAfter` | no | `true`: `admit` starts a recheck behind itself once the gate has answered, as `--then-recheck` does. |
| `provable.targets.<name>.land` | no | Where an admitted commit lands: `{ remote = "origin"; branch = "main"; }`, a Git remote of the gating checkout by name or URL and a branch of it. The gate pushes the admitted commit to that branch, never forced, in one push with the channel where both are on one remote: when the branch has moved to where the commit is not after it, neither moves, and the gate says so. A target with no channel pushes the branch alone; a gate with `--no-channel` lands nothing. |
| `provable.targets.<name>.on.branch` | no | A branch the target judges of itself: the machine that gates the repository on that branch (`provable.gate.<name>.branch`, `provable gate`) admits the target at each commit that lands on it, with nobody asking. For a configuration's target, which requires the configuration's build and offers it. Which remote has the branch is the machine's to say. |
| `provable.targets.<name>.requireConfined` | no | `true`: for a check of this target the gate takes only a pass made under provable's own confinement (the pass's `confined` is `provable`), a host check's aside. A pass made inside a sandbox around provable, or where nothing confines, is then not met, and the gate says where it was made. |
| `provable.targets.<name>.authorities` | no | `true`: the commit's `authorities.lock` (Files) must stand on its parent's: each key new in it, or replaced, carries an endorsement (`provable authority endorse`) that verifies, by a key the parent's lock has as one that asks for its holder (`mldsa65`, `presence`). A requirement of kind `authorities` (`name` the file, `why` the first key that fails it); unmet, the commit is refused. A lock whose parent's trusts no key to endorse (none yet, the first) stands as committed: that commit is the step a person takes by hand. Removing a key needs nothing. Read from the commit and its parent with Git; a lock that cannot be read fails it. |
| `provable.targets.<name>.claims` | no | What the commit's claims (its `Change:` trailers, judged as `provable.claims.v6` says) must come to for the gate to admit it: `"uncontradicted"`, no claim is judged `not_borne_out`; `"borne_out"`, every claim is judged `borne_out`. The gate that publishes judges them before it decides, from the admission as it would be written, and adds a requirement of kind `claims` (`name` the value, and `why`, the first claim that fails it and what was said of it); unmet, the commit is refused like any other. A gate that only answers for its system (`--no-channel`) leaves them to the gate that publishes. When the commit claims a `fix` and names its test, `admit` runs red before that gate decides: it gates once without publishing, runs red, and gates again with red's finding and publishes. The first gate does not wait for another system's passes and may not admit; red runs when it admitted and left the fix's red unobserved, or when it did not admit and every check of this system is met. Any other value is refused when the targets are read. |
| `provable.targets.<name>.passKeys` | no | Post-quantum public keys (`mldsa65 <base64>`, as `provable authority make-key --algorithm mldsa65` prints one): the machines that may say a check passed. With any, a gate that has no pass of its own for a required check, for the outputs a check consumes, or for a family's producer takes the one shared beside the builds, in the binary cache this run has (a folder, `file://`, or an object store, `s3://`), when one of these keys signed it; its evidence then says the pass was made on another machine, where it is shared and which key signed it. A shared pass that does not verify, or that another key signed, is a refusal that says so, never read as no pass. A signature is checked by provable itself (ML-DSA-65, FIPS 204, in code fixed when provable is built: no program on `PATH` has a say), and an object store is reached with `curl`. Without it a gate reads the passes in its own state folder only. |
| `provable.targets.<name>.passAuthority` | no | The name of the authority that signs the passes a gate shares: a post-quantum key the machine's hardware holds (a `hardware` route), whose public key is one of `passKeys`. Each gate, whatever it judges, then shares every pass it read from its own state folder that is not shared yet: the pass, signed, and before it the manifest of its outputs. The cache is written as its `writeAuthority`. A machine that has no route for it, or whose key is not among `passKeys`, shares nothing and the gate says why (`passes: not shared: …`); its judgement is unchanged. |

### Sessions

| Attribute | Required | Meaning |
|---|---|---|
| `provable.homes` | no | Upper-case variable names that are tool homes, for example `[ "CARGO_HOME" ]`. `provable shell-env` sets each to a folder of its own in the shell's root, so in a session the tool reads nothing from the caller's home through it (a stale `~/.cargo/bin`, a `~/.cargo/config.toml`). Not a variable provable or the shell sets: that is refused. A check needs none: its `HOME` is its scratch folder. |
| `provable.underHome` | no | Variables that name a path under the home folder of whoever loads the shell: an attribute set from an upper-case variable name to a path from that folder, for example `{ TOOL_CONFIG = ".config/tool"; }`. `provable shell-env` sets each to that path under the caller's `HOME`, so a shell says where a tool's own configuration is without a hook (which is refused) and without writing anyone's home folder into the flake. The path is relative, with no `.` or `..`; the variable is not one provable or the shell sets, nor a tool home. Nothing is created there. A check has none: its `HOME` is its scratch folder. |
| `provable.checkedBy` | no | The name of a build entry (`provable.builds.<system>.<name>`) that is a provable: the one this repository is checked with by a machine that proves for it (`provable.prove`), built at the commit being checked. For a repository that builds provable itself, whose gate runs the commit's own command: a check's key is computed by the provable that runs it, and two machines that used different ones would not find each other's passes. Without it, such a machine checks with the provable it has. |
| `provable.requireConfined` | no | `true`: this flake's checks run only under provable's own confinement. Where provable cannot give it (inside a sandbox that forbids another: `inherited`; built without the means: `none`), a check that is not a host check does not run: it is `Failed` with `not_confined`, saying why and to run it outside that sandbox. A pass that is already there is still reused. The same name on a target (`provable.targets.<name>.requireConfined`) is what the gate takes as evidence. |
| `provable.takes.<input>.also` | no | A command, as a list of words, that moves whatever else in the repository names the commit of the flake input `<input>`: another lock file that pins the same source. `provable take` runs it in the flake's development shell, in the checkout it made, after the lock file is moved and before the commit; a word's `{commit}` is the commit taken. What it changes goes in the same commit. When it fails, nothing is committed and the take ends `companion_failed`. |
| `provable.takes.<input>.crates` | no | `true`: Cargo has crates from the repository of the flake input `<input>` too, and `provable take` moves them with it, in `Cargo.lock` and the manifests that name them by `rev`, when what they are built from changed ([crates.rs](../crates/provable_cli/src/crates.rs)). Crates that are the same at the new commit stay where they are, so nothing is built again for them. After a move it runs `cargo update --workspace` in the flake's development shell, which adds to `Cargo.lock` what the moved crates newly use and leaves the versions already locked as they are. When that fails, nothing is committed and the take ends `companion_failed`. |
| `provable.recheckAfter` | no | `true`: every `provable prove` and `provable admit` of this flake starts a recheck behind itself once it has reported, as `--then-recheck` does, whatever the run came to (but an interrupt, and a `prove --recheck`, which is one). The flake is asked once the run has reported. The same name on a target (`provable.targets.<name>.recheckAfter`) asks it of an `admit` of that target only. |
| `provable.differs.rust` | no | `{ version = "1.99.0"; why = "the reason"; }`: this project stays at another stable Rust than provable gives every project. `provable.lib.rust` then gives that one, and `provable converge` lists it. Both are needed. |

## Files

Each file is described by the code that defines it: a record's fields and its schema's
version are the Rust type's. A record is JSON, written once and never changed. A file that
is replaced or added to, and so is no record, says so. How long each large thing is kept
is in [design.md](design.md), Resources and cleanup.

### A repository's state folder

`<state>` is `.provable` in the flake's folder, or what `--state` names.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `passes/<key>.json` | A pass, under its key | `provable.pass`, with its `provable.key` | [provable_judgement](../crates/provable_judgement/src/lib.rs) |
| `found/<key>.json` | That the pass was made in another checkout here, and where its run is recorded | `provable.found` | [passes.rs](../crates/provable_cli/src/passes.rs) |
| `remade/<key>/<run>.json` | The outputs that stand for a pass's from that run on | `provable.remade` | [provable_judgement](../crates/provable_judgement/src/lib.rs) |
| `manifests/<sha256>.json` | What a tree of inputs or outputs holds, shared by the passes that name it | `provable.manifest` | [manifest.rs](../crates/provable_judgement/src/manifest.rs) |
| `rechecks/<key>/<run>.json` | A pass run again, and whether it agreed | `provable.recheck` | [recheck.rs](../crates/provable_judgement/src/recheck.rs) |
| `reads/<check>.json` | What the check's newest observed run read of its inputs; replaced | `provable.reads` | [reads.rs](../crates/provable_observation/src/reads.rs) |
| `runs/<run>/began.json`, `ended.json`, `lock` | The attempt that the run is: when it began, before the flake was evaluated, for which command and as part of which admission; that it ended with a report, or why it ended with none; and the lock it holds while it goes on | `provable.attempt`, `provable.attempt_end` | [attempt.rs](../crates/provable_steps/src/attempt.rs), [runs.rs](../crates/provable_steps/src/runs.rs) |
| `runs/<run>/run.json` | What the run is of, and the checks or builds it means to run | `provable.run` | [runs.rs](../crates/provable_steps/src/runs.rs) |
| `runs/<run>/steps/NN_<check>.json` | How one check, family member, build entry or collection of the store ended, and what was observed of it | `provable.step` | [provable_steps](../crates/provable_steps/src/lib.rs) |
| `runs/<run>/logs/<check>.log` | What the command printed, after one header line, and nothing else | | [events.rs](../crates/provable_computation/src/events.rs) |
| `runs/<run>/events/<check>.jsonl` | What changed while the step ran, a line for each; added to | | [events.rs](../crates/provable_computation/src/events.rs) |
| `runs/<run>/usage/<check>.jsonl` | What the command had used of the machine as it ran; added to | | [usage.rs](../crates/provable_computation/src/usage.rs) |
| `runs/<run>/observed.jsonl` | What the observer wrote, removed after the run when over 1 MiB | | [observer.rs](../crates/provable_observation/src/observer.rs) |
| `runs/<run>/measurements/<check>.<projection>.json` | What was read of the check's command, and under what conditions; stands when what it was made from is gone | `provable.measurement` | [measurement.rs](../crates/provable_steps/src/measurement.rs) |
| `runs/<run>/removed.json` | That the run's logs, events and usage went, and by which rule | `provable.run_removed` | [runs.rs](../crates/provable_steps/src/runs.rs) |
| `old_runs` | When old runs were last looked at, by its modification time; replaced | | [old_runs.rs](../crates/provable_cli/src/old_runs.rs) |
| `samples/<run>/<check>/<at>-<pid>-<n>.json` | One read of a step by `provable sample`: how far it read and why it returned | `provable.sample` | [sample.rs](../crates/provable_observation/src/sample.rs) |
| `attempts/admission/<target>/<name>.began.json`, `….ended.json`, `….lock` | One try at admitting a commit, by `provable admit` or for a take: what it is to admit and move, how it ended, and the lock it and its pushes hold while they go on | `provable.attempt`, `provable.attempt_end` | [attempt.rs](../crates/provable_steps/src/attempt.rs), [admission.rs](../crates/provable_steps/src/admission.rs) |
| `attempts/admission/<target>/<name>.steps/<position>_<step>.json` | How each step of that try ended and how long it took: asking other machines, the checks, the builds, the gate, publishing | `provable.step` | [attempt.rs](../crates/provable_steps/src/attempt.rs) |
| `admissions/<target>/<commit>/<run>.json` | The gate's answer, and what each requirement stands on | `provable.admission` | [admission.rs](../crates/provable_judgement/src/admission.rs) |
| `claims/<commit>/<run>.json` | Whether the records bear out what an admitted commit claims | `provable.claims` | [claims.rs](../crates/provable_cli/src/claims.rs) |
| `red/<commit>/<run>.json` | How a fix's test ended against its parent's code | `provable.red` | [red.rs](../crates/provable_cli/src/red.rs) |
| `red/<commit>/state/`, `red/checkout` | The state folder of those runs, and the checkout they ran in, removed after | | [red.rs](../crates/provable_cli/src/red.rs) |
| `given/` | The state folder of runs that were given an input | | [inputs.rs](../crates/provable_cli/src/inputs.rs) |
| `parent/state/`, `parent/checkout` | The same, for runs of a parent's code that a claim's metrics are read from | | [due.rs](../crates/provable_cli/src/due.rs) |
| `locks/<commit>/<system>.json` | The store paths of every build entry of a commit | `provable.lock` | [build.rs](../crates/provable_cli/src/build.rs) |
| `holds/<target>/<commit>/<run>.json` | What came of telling the binary cache what a channel needs kept | `provable.holds_said` | [holds.rs](../crates/provable_cli/src/holds.rs) |
| `shared/passes/<key>.json` | Another machine's pass that a gate here took, as that machine signed it | `provable.shared_pass` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `shared/rechecks/<signer>/<key>/<run>.json` | That a recheck was shared, and where | `provable.shared_mark` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `landed/` | What `admit --due` found at each branch (`<branch>.json`, replaced; a `/` in the name is `%2F`), its lock, and its checkout while it looks | | [landed.rs](../crates/provable_cli/src/landed.rs) |
| `attempts/take/<input>/<time>-<pid>.began.json`, `….ended.json` | One take of an input: what it brings and the commit it made, and how it ended | `provable.attempt`, `provable.attempt_end` | [attempt.rs](../crates/provable_steps/src/attempt.rs), [take.rs](../crates/provable_steps/src/take.rs) |
| `take/<input>.git`, `.checkout`, `.lock` | The input's channel as it was read, the checkout a take is made in, and the lock that keeps takes to one at a time | | [take.rs](../crates/provable_cli/src/take.rs) |
| `taken_by/<target>/<commit>/<at>-<consumer>.json` | How another repository's take of this one's commit ended | `provable.taken_by` | [told.rs](../crates/provable_cli/src/told.rs) |
| `takers/<digest>.json` | The key first seen to sign another repository's word of its takes. Remove it to trust the key it signs with now | `provable.taker` | [change.rs](../crates/provable_cli/src/change.rs) |
| `recheck.log` | What the newest recheck behind a run said; replaced | | [recheck.rs](../crates/provable_cli/src/recheck.rs) |
| `.gitignore` | `*`, so the folder is never source | | |

`authorities.lock`, in the flake's folder and committed with it, holds the public key of
each authority the flake declares:
[authorities.rs](../crates/provable_cli/src/authorities.rs).

### The machine's cache folder

`<cache>` is `provable` in `XDG_CACHE_HOME`, or in `~/.cache`, or what `--cache` names. Every
checkout on the machine shares it.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `<slot>-<shell hash>-<flake hash>/` | A slot: what a check with `cache` keeps between runs | | [cache.rs](../crates/provable_computation/src/cache.rs) |
| `roots/shell-<hash>/` | A development shell, its environment, and the sessions that use it (`session.json`) | `provable.session` | [run.rs](../crates/provable_cli/src/run.rs) |
| `roots/provable-<hash>/` | A `provable` that sessions name | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `roots/check-<check>-<hash>/` | A check's shell, and what its `env` names in the store | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `roots/run-<run>/` | What a run's checks read, while it runs | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `roots/outputs-<check>-<flake hash>/` | A check's latest outputs, and their size | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `roots/lock-<system>-<hash>/` | The newest lock's outputs | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `roots/channel-<target>-<repository hash>/` | What a channel names now, and named before its last move | | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `roots/released.jsonl` | Every store path and root let go: when, by what, and why; its older half cut past 1 MiB | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `collections/<started>-<pid>-<number>.json` | One collection of the store | `provable.collection` | [collect.rs](../crates/provable_cli/src/collect.rs) |
| `collections/collected.jsonl` | Every store path a collection deleted; its older half cut past 32 MiB | | [collect.rs](../crates/provable_cli/src/collect.rs) |
| `collections/cache/<cache>/` | The same of a binary cache: a record for each collection, `collected.jsonl`, and what was learned of its paths (`narinfos.json`, replaced) | `provable.cache_collection` | [holds.rs](../crates/provable_cli/src/holds.rs) |
| `machine/` | The locks a step takes on the machine and on the store, with a note for each holder | | [locks.rs](../crates/provable_cli/src/locks.rs) |
| `turns/<key>` | Who is running what the key names now, in whichever checkout; removed when let go | | [locks.rs](../crates/provable_cli/src/locks.rs) |
| `locks/run-<flake hash>` | The lock of a checkout, held by its run | | [locks.rs](../crates/provable_cli/src/locks.rs) |
| `locks/recheck-<flake hash>` | The lock of a recheck, by which the next run stops it | | [recheck.rs](../crates/provable_cli/src/recheck.rs) |
| `locks/exclusive-<name>` | A lock checks name in `exclusive` | | [locks.rs](../crates/provable_cli/src/locks.rs) |
| `scratch/<check>-<flake hash>` | Where the scratch folder of a failed step was kept | | [scratch.rs](../crates/provable_computation/src/scratch.rs) |
| `status.json` | The status of every repository here, for a program that shows it; replaced | `provable.status` | [status.rs](../crates/provable_cli/src/status.rs) |
| `status/repositories/<id>` | One repository that has run checks here | | [status.rs](../crates/provable_cli/src/status.rs) |
| `root/pending/<host>.json` | What waits for root on another machine; replaced | | [root.rs](../crates/provable_cli/src/root.rs) |

A step's scratch folder is `$TMPDIR/provable-<run>/<check>/`, removed on a pass and kept on
a failure; `provable run`'s, `$TMPDIR/provable-run-<time>-<pid>/<check>/`, is kept.

### A binary cache

In the cache's folder or object store, beside the builds. All but the manifests and the
holds are signed.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `provable/passes/<key>.json` | A pass, as the machine that made it signed it | `provable.shared_pass` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/manifests/<sha256>.json` | The manifest of its outputs, named by its own hash | | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/rechecks/<key>/<run>.json` | A run of that pass again | `provable.shared_recheck` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/waiting/<target>/<commit>/<system>.json` | That a machine has the request for its system's part and waits for its turn | `provable.waiting` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/working/<target>/<commit>/<system>.json` | That a machine took the request for its system's part | `provable.working` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/answers/<target>/<commit>/<system>.json` | What that part came to. The next one after a refusal, and its taking, are `<system>.2.json` | `provable.answer` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/holds/<repository>/<target>.json` | What a channel needs kept in the cache; replaced | `provable.holds` | [holds.rs](../crates/provable_cli/src/holds.rs) |

### Git refs

No branch, so no push or branch listing carries them.

| Ref | Holds | Schema | Described in |
|---|---|---|---|
| `refs/provable/channel/<target>` | The channel: `channel.json`, a generated `flake.nix`, and the co-signature `channel.sig` | `provable.channel`, `provable.cosignature` | [channel.rs](../crates/provable_observation/src/channel.rs), [signed.rs](../crates/provable_observation/src/signed.rs) |
| `refs/provable/source/<target>` | The admitted commit the channel names | | [channel.rs](../crates/provable_observation/src/channel.rs) |
| `refs/provable/requests/<target>/<commit>` | A commit a gate asks other machines to prove | `provable.request` | [request.rs](../crates/provable_observation/src/request.rs) |
| `refs/provable/requests/<target>/<commit>.<checks>` | Checks of a commit that other machines are asked to prove, by a digest of their names. What a machine says of it is kept under the request's own id in the place of `<commit>` | `provable.request` | [request.rs](../crates/provable_observation/src/request.rs) |
| `refs/provable/verified/<target>/<deployment>` | What a deployment proved | `provable.verified` | [verified.rs](../crates/provable_observation/src/verified.rs) |
| `refs/provable/taken/<input>` | What a repository says of its takes of an input | `provable.took` | [taken.rs](../crates/provable_observation/src/taken.rs) |
| `refs/provable/seen/<digest>/<input>` | Another repository's taken ref, as last fetched | | [change.rs](../crates/provable_cli/src/change.rs) |
| `refs/provable/seen_channel/<digest>/<target>` | A remote's channel, as last fetched | | [change.rs](../crates/provable_cli/src/change.rs) |

A channel's ref is a flake that others take as an input
(`git+https://host/repository?ref=refs/provable/channel/<target>`):

| Its output | Is |
|---|---|
| `channel` | The record, `channel.json` |
| `packages.<system>.<offer>` | What was admitted, by its exact store path. It is never built again: when it is gone, using it fails and says so |
| `packages.<system>.<offer>.offered` | That path as text, for a deployment to fetch |
| `packages.<system>.<offer>.fromSource` | With `channelSource`: the package as the admitted source derives it, which a machine without the path can evaluate and build |
| every other output | With `channelSource`: the admitted commit's own, read from its source by hash |
| `sourceFrom URL` | With `channelSource`: the same outputs, with the source fetched from `URL` |

### The machine and its user

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `provable/machine.json` in `XDG_CONFIG_HOME`, or `~/.config` | What the machine knows of itself, for when no variable says; written by its configuration | `provable.machine` | [machine.rs](../crates/provable_cli/src/machine.rs) |
| `~/.local/state/provable-service/<name>.json` | A service a check may borrow; written by the machine's configuration | `provable.service` | [service.rs](../crates/provable_effect/src/service.rs) |
| `~/.local/state/provable-service/<label>.lock` | Who has the service's turn, or had it last | | [service.rs](../crates/provable_effect/src/service.rs) |
| `~/.local/state/provable-service/transactions/<name>/<time>-<pid>.began.json`, `….ended.json` | A check's stop of the service, a deployment's replacing it or a configuration's restart of it: recorded before it is done, and how it ended | `provable.attempt`, `provable.attempt_end` | [attempt.rs](../crates/provable_steps/src/attempt.rs), [service.rs](../crates/provable_steps/src/service.rs) |
| `~/.local/state/provable-turns/` | The machine's jobs that want a turn or have one, and the longest turn each had in the last two weeks; replaced | `provable.turn`, `provable.turn_took` | [turn.rs](../crates/provable_cli/src/turn.rs) |
| `~/.local/state/provable-prove/<name>.*` | What a machine that proves for a gate elsewhere keeps for a repository: the requests it answered and those it told to wait, and the records of what it ran | | [answer.rs](../crates/provable_cli/src/answer.rs) |
| `~/.local/state/provable-marks/<sha256>.json` | Where a marker was planted | `provable.marker` | [marks.rs](../crates/provable_observation/src/marks.rs) |
| `/etc/provable/root.json` | What the machine declares of root | | [root.rs](../crates/provable_cli/src/root.rs) |
| `/var/lib/provable-root/` | Each request for root, what authorized it, and how it ran; only root reads it | `provable.root_request`, `provable.root_approval`, `provable.root_grant`, `provable.root_revocation`, `provable.root_run` | [root.rs](../crates/provable_cli/src/root.rs) |

### A deployment's folder

`~/.local/state/provable-deploy/<name>/`. A folder that a newer provable wrote is refused.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `deployment.json` | What is wanted; replaced | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `pending` | There while there is something to try | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `fetched` | The wanted path, held in the Nix store, when it is fetched from a cache | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `channel.git/` | The channel's commits as last read, and the one last accepted. Remove it to start from whatever the channel names next | | [offered.rs](../crates/provable_cli/src/offered.rs) |
| `refused` | Why what the channel names was not accepted | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `attempts.json` | The newest attempts that ended alike; replaced | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `deployed.json` | The path last deployed; replaced | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `records/<run id>.json` | Each time the outcome changed | `provable.deploy` | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `verification.json` | What the verify command last said; replaced | | [verify.rs](../crates/provable_cli/src/deploy/verify.rs) |
| `verifications/<run id>.json` | Each time that changed | `provable.verify` | [verify.rs](../crates/provable_cli/src/deploy/verify.rs) |
| `verified`, `verified_before` | The last two paths that verified, held in the Nix store | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `undone.json` | The undo in force; removed when another path is wanted | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `undos/<run id>.json` | Each undo | `provable.deploy_undo` | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `held.json` | What the command holds until it is approved; replaced | | [hold.rs](../crates/provable_cli/src/hold.rs) |
| `approvals/`, `confirmations/`, `revocations/` | What was approved or blessed, confirmed, and revoked | `provable.deploy_approval`, `provable.deploy_confirmation`, `provable.deploy_revocation` | [hold.rs](../crates/provable_cli/src/hold.rs) |
| `runs/<run>/`, `samples/<run>/` | Each attempt, recorded as a check's run is, with one step, `deploy` or `verify`; the newest 20 that succeeded and 10 that did not are kept | `provable.attempt`, `provable.attempt_end`, `provable.run`, `provable.step` | [attempt.rs](../crates/provable_cli/src/deploy/attempt.rs), [runs.rs](../crates/provable_steps/src/runs.rs) |
| `report.json` | The command's report, while it runs | | [attempt.rs](../crates/provable_cli/src/deploy/attempt.rs) |
| `lock` | Held while a command runs | | [attempt.rs](../crates/provable_cli/src/deploy/attempt.rs) |

### The routes file

A machine may write down how it has each authority in one file, which `PROVABLE_AUTHORITIES`
names and which other programs that use `provable-trust` read too. It holds no secret, only
where each is, and is refused when others than its owner can write it.

```json
{
  "schema": "provable.routes.v1",
  "helper": "/path/to/the/hardware/key/program",
  "authorities": {
    "home-root":    { "domain": "home", "parent": null,        "form": "hardware", "source": "/path/to/handle" },
    "cache-writer": { "domain": "home", "parent": "home-root", "form": "file",     "source": "/path/to/credentials" }
  }
}
```

| Field | Meaning |
|---|---|
| `helper` | The program that speaks to the machine's hardware key store (`make-key`, `public`, `sign`, `seal`, `open`: for the Mac `provable-key` (also installed as `enclave-key`, its earlier name), from `hardware/enclave_key.swift`, the package `enclave-key`, and for a machine with a TPM 2.0 `tpm-key`, from `hardware/tpm_key.sh`, both packages of provable's flake); needed for the `sealed` and `hardware` forms. |
| `domain` | The party the authority belongs to; optional. Every authority of a chain has the same one. |
| `parent` | The authority it is had from; `null` or absent: a root. Its route must be in the file, and no authority is its own ancestor. |
| `form` | `file`: a key in a file only its owner can read (mode 600), or a folder that with everything in it is its owner's alone (what a tool keeps its configuration in). `hardware`: a key the machine's hardware holds, by its handle (`provable authority make-key`); it signs a channel (`channelAuthority`) and is never read. `sealed`: a secret sealed to the machine's hardware (`provable authority seal`), unsealed by the `helper` for the one run that has it, into a file in a folder only this user can enter, in memory on Linux, removed when the run ends. `vault`: a secret a vault keeps, had from the route's parent for the one use (below). |
| `source` | What the form keeps on this machine, by absolute path. |

The `vault` form: what a vault keeps, had from the route's `parent`, which must be a
`hardware` route, by an exchange for the one use. Its `source` is a file that says where it is
and holds no secret; its fields are described in
[vault.rs](../crates/provable_trust/src/vault.rs). A secret:

```json
{
  "schema": "provable.vault.v1",
  "kind": "gcp-secret-manager",
  "issuer": "https://machines.example",
  "subject": "machine-1",
  "audience": "//iam.googleapis.com/projects/<number>/locations/global/workloadIdentityPools/<pool>/providers/<provider>",
  "secret": "projects/<project>/secrets/<name>/versions/latest"
}
```

A token of a GitHub App, whose private key was imported into Cloud KMS
(`RSA_SIGN_PKCS1_2048_SHA256`) and is granted to the pool's subject to sign with, and only that
(`roles/cloudkms.signer`):

```json
{
  "schema": "provable.vault.v1",
  "kind": "gcp-kms",
  "issuer": "https://machines.example",
  "subject": "machine-1",
  "audience": "//iam.googleapis.com/projects/<number>/locations/global/workloadIdentityPools/<pool>/providers/<provider>",
  "app": {
    "client": "<the app's client ID>",
    "installation": 42,
    "key": "projects/<project>/locations/<place>/keyRings/<ring>/cryptoKeys/<key>/cryptoKeyVersions/1",
    "repositories": ["example"],
    "permissions": { "contents": "write" }
  }
}
```

What the use has is that token. It is good for an hour, so a longer run outlives it.

The parent's key signs a JSON Web Token (ES256) with that `issuer` and `subject`, for that
provider (`aud` is `https:` and the `audience`), good for five minutes. It is exchanged at
Google's Security Token Service for an access token (workload identity federation; the
provider is an OIDC one given the key by `provable authority jwk`, and the secret is
granted to the pool's subject), which reads the secret from Secret Manager into a private
file, removed when the run that has it ends. Each request is made once, by
`curl`, with the token on its standard input; one that fails is the refusal, with the step
and what the service answered. The file can name other addresses for the services, for a test.

A use on a record names the domain and the chain, root first: `home: home-root > cache-writer
(key file …)`. An `--authority NAME=FILE` stands over the file's route of that name.

## Nix helpers and modules

A project takes provable as a flake input. `nix flake init -t <provable>#cargo` starts a
Cargo project that is checked and gated from its first commit. There is no public binary
cache for provable yet, so the first use builds it.

### `provable.lib`

Each helper and its arguments are described in [nix/lib.nix](../nix/lib.nix).

| Helper | Gives |
|---|---|
| `check` | The same check, refused at evaluation when it has an attribute provable does not know, or no `command` or `inputs` |
| `cargo` | A Cargo workspace's checks: `fmt`, `clippy`, `compile`, and `tests`, a family with a member for each test binary that holds tests |
| `cargoPin` | A check that a source taken both as a flake input and as a Cargo dependency is one source: a crate may be at another commit only when it is the same there |
| `eventTools` | `provable-event` and `provable-nextest-events`, as a package |
| `pin` | An authority's public key, read from `authorities.lock` |
| `pytest` | A pytest suite's check |
| `routes` | A machine's routes file, from the authorities the flake declares |
| `rust` | The Rust toolchain every project uses, at provable's version unless `provable.differs.rust` says another |
| `xcode` | A check that this Mac's Xcode is the one a committed file names, which `provable update` writes |

A flake declares an authority as `provable.authorities.<name>`, with its `holder` (the
machine), `algorithm` and `presence` (whether the key asks for its holder at each
signature): [authorities.rs](../crates/provable_cli/src/authorities.rs).

### Modules

A machine's configuration imports `homeManagerModules.machine` (macOS) or
`nixosModules.machine` (NixOS). A NixOS machine may also import `nixosModules.root` and
`nixosModules.collector`. Each option's meaning and default are in its description, in the
file named, and the head of each file has an example.

| Under | Options | For | Described in |
|---|---|---|---|
| `provable` | `package`, `flake.path`, `routes`, `capacity`, `hint.listen`, `namedAgents` | The machine, on macOS | [nix/home_manager.nix](../nix/home_manager.nix) |
| `provable` | `package`, `user`, `flake.path`, `routes`, `observe`, `capacity`, `hint.listen` | The machine, on NixOS | [nix/nixos.nix](../nix/nixos.nix) |
| `provable.gate.<name>` | `path`, `inputs.<input>.signedBy`, `inputs.<input>.project`, `inputs.<input>.channel`, `inputs`, `target`, `branch`, `remote`, `binaryCache`, `wait`, `interval` | A repository this machine gates | [nix/gate_options.nix](../nix/gate_options.nix) |
| `provable.prove.<name>` | `url`, `project`, `target`, `signedBy`, `binaryCache`, `interval` | A repository it proves for when a gate elsewhere asks | [nix/prove_options.nix](../nix/prove_options.nix) |
| `provable.deploy.<name>` | `url`, `project`, `target`, `offer`, `signedBy`, `binaryCache`, `cacheAuthority`, `interval` | A deployment that asks a channel what it wants | [nix/deploy_channel_options.nix](../nix/deploy_channel_options.nix) |
| `provable.deployments.<name>` | `path`, `commit`, `target` | A deployment of the configuration's own content | [nix/deployment_options.nix](../nix/deployment_options.nix) |
| either kind of deployment | `command`, `timeout`, `retryInterval`, `verify`, `verifyDetached`, `verifyInterval`, `approvedBy`, `approveAuthority`, `service`, `service.label`, `service.agent`, `service.program`, `service.mayStop`, `service.running`, `service.settle`, `service.health`, `service.healthDelay`, `service.healthWithin` | What to run, how to verify it, who may approve it, and the service it replaces | [nix/deploy_options.nix](../nix/deploy_options.nix) |
| `provable.gc` | `binaryCache`, `cacheAuthority`, `interval` | A binary cache this machine collects | [nix/gc_options.nix](../nix/gc_options.nix) |
| `provable.root` | `enable`, `package`, `machine`, `approvedBy`, `scopes`, `grantLimit`, `users` | Root on this machine, approved by its owner | [nix/root.nix](../nix/root.nix) |
| `provable.collector` | `enable`, `package`, `users`, `bufferBytes` | What observes a run's processes | [nix/collector.nix](../nix/collector.nix) |

Each of the machine's jobs is a program and a background job of the same name, a launchd
agent or a systemd user unit:

| Program | What it does | Described in |
|---|---|---|
| `provable-look` | Asks each deployment's channel, and starts each `provable-prove-<name>` | [nix/look.nix](../nix/look.nix) |
| `provable-prove-<name>` | Proves for a repository what its gate elsewhere asked for | [nix/prove.nix](../nix/prove.nix) |
| `provable-gate-<name>` | One turn of a repository's gate | [nix/gate.nix](../nix/gate.nix) |
| `provable-deploy-<name>` | `provable deploy` for that deployment | [nix/deploy_program.nix](../nix/deploy_program.nix), [nix/deploy_channel.nix](../nix/deploy_channel.nix) |
| `provable-gc` | The collection of the store and of a binary cache | [nix/gc.nix](../nix/gc.nix) |
| `provable-taken` | `provable show taken`, over the repositories gated here (macOS) | [nix/home_manager.nix](../nix/home_manager.nix) |
| `provable-switch` | The one command a NixOS machine's user may run as root: switch to a built system | [nix/switch.nix](../nix/switch.nix) |

On macOS a job logs to `~/Library/Logs/<its name>.log`, and on NixOS to the user's journal.
