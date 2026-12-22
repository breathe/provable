# provable: reference

Every command-line option, environment variable, flake attribute and file provable reads or
writes, and what each means. A change to any of them changes this page in the same commit;
the test `the_reference_names_every_option_variable_and_attribute` holds the option, variable
and attribute lists to the code. provable has no configuration file of its own: what a
project declares is in its flake, and what one run does is in its flags.

## Commands and options

Every command that evaluates a flake does so without changing its `flake.lock` (Nix's
`no-update-lock-file` flag): a missing lock, or one that does not lock every input, is an
error that says to run `nix flake lock`, and the command exits 2. provable never writes the
lock.

The commands follow the stages a change goes through: `prove`, `admit`, `take`, `deploy`,
and `show` to read. What a machine's jobs run are these with options a person seldom gives
(`prove --due`, `prove --recheck --budget`, `prove --builds`, `admit --only-judge`). What
is left is a machine's upkeep, under the word `machine`: `gc`, `hint`, `service` and `turn`.
`provable machine` with a word that is none of them exits 2.

### `provable prove [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--recheck] [--then-recheck] [--observe | --observer PROGRAM] [--jobs N] [--target TARGET | CHECK ...]`

A run takes its source once, at its start, and is of that subject to its end: the tracked working tree by default, the index with `--staged`, or a commit with `--rev`. The working tree and the index are made a commit as they are taken (a copy of the index is brought up to the tracked files, written as a tree, and given a commit on `HEAD` with a fixed author, committer and date, so the same tree on the same parent is the same commit; the checkout's own index is not touched), and a tree that is `HEAD`'s is `HEAD`. Every evaluation of the run is of that commit (`git+file:…?rev=<commit>`), so an edit, a change to the index, a commit or a branch that moves while it runs does not reach it. A tree whose tracked files changed while they were being read is taken again, up to three times. The run's first line says what it is of: "of commit 9f8e…", or "of the working tree, as snapshot 1a2b… on 9f8e…". A snapshot's passes are kept as any run's, under their keys, so a commit of the same tree reuses them; its step records say it is of its parent, changed (`source`: `revision` the parent, `dirty` true), and the run's own record says what was asked for and what that came to (`run.json`, `subject`). An index that holds just what `HEAD` does is said as "the index, which is commit 9f8e…".

Runs the flake's checks each after the checks whose outputs it `consumes` or is made from
(`each`), one recorded step each, reusing stored passes. Of the checks that may run next,
one that observes what the commit's claims predict runs first: when the checkout's HEAD
has nothing changed, a check one of whose last 20 runs here sent a test event for a test
its `Test:` trailers name (by its full name, or one ending `::NAME` or `$NAME`, each word of
a trailer tried) or a measure event for a measure its `Measure:` trailers name, or a check
a trailer names itself; and each check those follow. Then the one that failed in the
newest of the last 20 runs in the state folder that ran it, then the one with the longest chain of checks after it (those that consume from it,
are made from it or need it), by how long their commands took there, then the one whose
command took least there, all by whole seconds and under 10 seconds as none (so that checks
that quick keep their order by name whatever their timing), then by name; a check no
recorded run ran counts as taking none. A check that declares
`each` is a family: one step for each item of its producer's outputs, named
`<check>.<item>`.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The flake whose `provable.checks.<system>` to run. |
| `--staged` | off | What the run is of is the index, exactly, a partly staged file as staged, not the working tree (docs/design.md, A run's subject). |
| `--rev REV` | the working tree | What the run is of is the commit `REV` names (`HEAD`, a branch, a commit id): resolved once, at the start. A snapshot named by its id is still a snapshot; one Git no longer has is an error that names it. |
| `--state DIR` | `<flake>/.provable` | Where passes, step records and logs are kept. |
| `--cache DIR` | `$XDG_CACHE_HOME/provable`, else `$HOME/.cache/provable` | Where checks that declare `cache` keep their slots, and where garbage-collection roots are kept (`roots/`, outside the budget). |
| `--cache-budget SIZE` | the smaller of `20G` and a quarter of the free space on the cache's volume | The most the slots and the outputs checks hold in the Nix store may take together. When it is passed, the least recently used outputs of other checks are deleted first (`output.outputs.evicted`), but for those of another checkout in which a run is going on (its run lock is held), which that run reads; then the least recently used slots; bytes, or a number with `K`, `M`, `G` or `T` (powers of 1024). |
| `--cache-slot-limit SIZE` | `8G` | The most one slot may hold; a slot over it is emptied before its next run. A size as for `--cache-budget`. |
| `--recheck` | off | Run each named check though a pass is stored under its key, and record whether it ends as the pass says (`rechecks/`). A check with no pass runs as it would anyway. When the command fails, the step is `Failed`, its summary says it contradicts a pass under the same key, and that pass is not taken, by `prove` or by the gate, until the check passes under the key again: the newest run decides. The run ends by saying how many passes it ran again, how many failed and how many passed with other outputs, for this run and for every run recorded in the state folder. |
| `--target TARGET` | | Run the checks that target requires of this machine's system, as `admit` does, and no others. A required check whose pass stands is reused though the store no longer has its outputs, unless a check that may run consumes them or the target's `channel` offers them on this system. A target that requires none of this system: nothing runs, and the exit status is 0. Not with checks named. |
| `--jobs N` | the machine's processors, at most 4 | How many steps may run at once (also for `admit` and `take`). Steps that need nothing of each other start together, in the order checks run, as long as fewer than `N` run; two that hold one thing alone never run at once: a machine-wide lock they name (`exclusive`), a service they borrow, or a cache slot. A run given an observer runs one at a time, since the observer says what a step did by when it did it. `1` runs them one after another. Each step says what it waited for and what ran beside it (`output.scheduled`, Files). |
| `--then-recheck` | off | Once the run has reported, start `provable prove --recheck` behind it, given a tenth of the time the run took and 30 seconds at least, and do not wait for it. Not after an interrupt. |
| `--observe` | off | Have the machine's collector (`nixosModules.collector`) watch what the run's processes do. The run asks it over its socket, `/run/provable-collector/collector.sock`, which only the machine's `provable.collector.users` may reach, and it writes the same lines as a program given with `--observer`, `look` and `usage` among the kinds it covers, so each step says what its processes used of the processor's time and energy and of the network (`output.observed.used`, Files); the run takes and proves them the same way. It watches one run at a time: asked by a second, it says so and that run goes on unobserved, as one goes on where no collector can be reached. On Linux only; refused elsewhere, and beside `--observer`. |
| `--observer PROGRAM` | none | A program of the machine's that watches what the run's processes do, started once before any step with a pipe on its standard input and told two things (how is under Files, `observed.jsonl`): the process whose descendants it follows, which is this provable, and the file it writes to. The pipe is its lease: when it closes, it stops watching, writes its last line and exits. It writes one JSON object to a line as things happen: first `{"kind":"observer","name","version","ready":true,"covers":[…]}` (or `"ready":false` with `"why"`, where it cannot watch); `{"kind":"fork","at_ms","pid","ppid"}` for every new process, `exec` and `exit`; `{"kind":"open","at_ms","pid","path","mode"}` with `mode` `r`, `w` or `rw`, `"ok":false` for an open that failed, `"resolved":false` for a path it could not make whole, and `"as_asked":true` for a path that is only the name as the program gave it, from the folder it started at, with no file opened to ask the kernel where that led (a link along the name was not followed, so the file meant may be another: a failed open on a system that can say no more); `{"kind":"look","at_ms","pid","path"}`, with `ok`, `resolved` and `as_asked` as an open has them, for a file asked about and not opened (`stat`, `access`, a link read), which is how a program that finds its work done depends on a file; `{"kind":"lost","at_ms"}` when events were dropped; `{"kind":"mark","at_ms"}` when everything before that time has been written, which an observer that writes one tree's events alone says so that a step that ended quietly is known to be written to its end; `{"kind":"usage","at_ms","cpu_us","machine_cpu_us","pids":[[PID,US],…]}`, from one that covers `usage`, for what the processes it follows used since the last such line: processor time in microseconds, in all, of the whole machine and by process, and, where the processor counts energy, their part of it (`energy_uj`, in microjoules) and what that is a part of (`cores_uj` or `package_uj`), with how it is reckoned in its first line (`"usage":{"every_ms","energy":"cores"\|"package"\|"none","network":true}`), and, from one whose first line says `network`, `"network":[[PID,RECEIVED,SENT],…]`, the bytes each process had from other machines and gave them, for those that had or gave any; such an observer says it every so often, and at once when the run writes `{"count":true}` and a newline on the pipe, which it does as each step's command ends; last `{"kind":"observed",…}`, with `"ended"` saying why it stopped (`lease` when its lease closed). An observer may stop of its own accord after a time; the run writes `{"renew":true}` and a newline on the pipe every 60 seconds for as long as it lives, which moves that time on, and an observer may say that the time is near (`{"kind":"expiring",…}`), which the run does not need. One that says its last while the run still holds its lease has stopped watching: each step that ends after that says it was not observed and gives what `ended` said. `at_ms` is milliseconds since 1970. It writes the opens of the provable that started it as well as of what descends from it. The run waits up to 10 seconds for the first line, then proves the observer: it opens a file beside the one the observer writes to, named `probe_` and 234 letters, and looks for up to 2 seconds for that open with the path whole, holding the file open meanwhile. An observer that reports it cut short, or not at all, does not observe the run, and why says what was opened and what it wrote. The run says on standard error who observes and how long it took to be ready, or why the run is not observed. Each step that ran a command then says what was observed of it (`output.observed`, Files). An observer that cannot watch, or that ends, does not fail the run. |
| `--brief` | off | Say only what needs attention: each check that did not pass, with the end of its log, then how many passed and how many of those were reused. Also for `recheck`, `gate` and `admit`: a gate then lists only the requirements not met, a lock only when it is refused, and no `trust:` line. What the channel holds in the binary cache is said either way (`holds:`), since nothing said would read as a gate that never tried. The exit status says the rest, so no one need filter the output through another program to shorten it. |
| `CHECK ...` | all | Only these checks, and the checks whose outputs they consume or that they need. A family's name is all its members; `<check>.<item>` is one member. A check named here makes the outputs of its pass again when the store no longer has them. An unknown name is refused; an item the producer's outputs do not hold is a failed step (`no_such_item`). |

When the run was at a commit with nothing changed in its tree, and that commit's newest
judgement of its claims here left a claim judged by measures unobserved (`Measure:`, under
`provable admit --only-judge`), the run judges the commit's claims again, from what every run here has
read, and prints a `claims:` line for each; a judgement whose verdicts changed is recorded
(`claims/<commit>/<run>.json`, Files). A check that measures runs of itself after the gate
(`on.every`), so this is how what it reads reaches the claim.

A run in which a check ran because its key moved only by files the run of its last pass
never read (`output.predicted` of its step) says so in a `keys:` line: how many such
checks, the seconds their commands took and how many did not pass, for this run and for
the state folder's newest 500 runs. Those are the runs a narrower key would have saved,
and how often that prediction was wrong.

Exit status: 0 when every check `Succeeded` or was `Reused`, 75 when every one that did not
said it could not observe now (`notNow`), 1 when any other did not, 2 when the
checks could not be evaluated, or name outputs to consume that no check makes, or the options are wrong, 130 when interrupted.

### `provable prove --due [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--jobs N]`

Runs the flake's checks that run of themselves (`on.every`, Flake attributes) and are due: a
check is due when no step of it has passed (succeeded or been reused) in a run recorded in
the state folder, or when the newest one that did ended longer ago than its `every`. That is
read from the step records (`runs/<run>/steps/`). A run in which it failed or did not start
does not hold the schedule: what it was to do is not done, so it is due again at the next
look.
What is due runs as `provable prove CHECK ...` runs it, with its records. When nothing is
due, it says when each such check next is. A machine that gates the repository runs it at
each turn of the gate (`provable gate`, `provable.gate`). Exit status: as `prove`, but 0 when every check
that did not pass said it could not observe now (`notNow`), since it is due again at the
next look, and 0 when nothing was due.

After its checks, unless it was interrupted, each look gives a claim judged by measures
the readings it lacks on the parent's side. When HEAD (with nothing changed in the
checkout) has a claim whose newest judgement is unobserved, and a measure it names has
fewer than three readings on the parent's inputs (and the commit changed what that check
reads), the check that sends it runs once on the parent's code: the parent checked out at
`<state>/parent/checkout` (removed after), run in a state folder apart
(`<state>/parent/state`), its pass there run again so it reads. The claims, which read
those runs as they read the branch's, are then judged again. One run per check per look,
and at most six on one parent (counting every run that started), so a check that cannot
read there is not run for ever. Each is said in a line.

Then each look looks at the store as `provable machine gc`
does, but collects only when a collection is due: when none has run with this cache folder,
or when the release log has a release newer than the newest collection covered. What that
came to is one line; it does not change the exit status.

The three are steps of one schedule (`crate::schedule`): the checks, then the readings,
then the collection, which follows both and holds the store; once the look is
interrupted, nothing more starts. A collection that does something is a step of a run in
the state folder (`runs/<run>/steps/01_gc.json`, `provable.step.v1`, step `gc`, kind
`change`): `Succeeded` with the collection's record as `output.collection`, `Failed`
(`collection_failed`) when Nix did not collect, or `NotStarted` (`store_held`) with the
runs that held the store as `output.held_by`; and, as a check's step says it, what the store
registered and removed while it ran (`output.store`, phase `collect`). A look that found
nothing due makes no run.

### `provable machine gc [--cache DIR] [--binary-cache URL --cache-authority NAME [--routes FILE]]`

Collects the Nix store (`nix store gc`): deletes every path no root holds. First, roots
unused for their time to live are let go (as a check's step does). It runs only while no
run of provable's holds the store: `prove`, `due`, `recheck`, `admit` and `take` hold it
shared from before they evaluate the flake until their run ends, `build` from its
evaluation until the lock's outputs are held, a shell from its evaluation until its
environment is held, and a deployment from fetching its wanted path until it is held
(`<cache>/machine/store/`, Files). When one does, it waits for none: it says which hold it
and exits 75, and the next look collects. A run that begins while a collection runs waits
for it to end, saying so. `--cache` is the cache folder whose roots, records and lock are
used (the default cache folder otherwise). Each collection writes a record and the paths
it deleted (`<cache>/collections/`, Files). Says why it ran, how long it took, what Nix said
it deleted and freed, and the free space where the store is before and after. Exit status:
0 when it collected, 75 when runs held the store, 1 when Nix failed or the cache folder
could not be used. Nix's own store (`/nix/store`) is one for the machine, so it is collected only with the machine's cache folder (the default one), whose lock every run holds, and never inside a step of provable's (`PROVABLE_EVENTS` is set): with another `--cache`, or there, it is refused, and exits 1.

With `--binary-cache`, it then collects that binary cache when its collection is due: when
none has run, or a day after the last (docs/design.md, What the binary cache keeps). It
reads every holds file a gate wrote there (`provable/holds/<repository>/<target>.json`,
`provable.holds.v1`: `repository`, `target`, the channel's commit `at`, `written`, and the
store `paths` it holds), lets one not written for 30 days lapse, follows each held path's
references through the cache's records (`<hash>.narinfo`), and deletes each record that
nothing holds and that is older than 7 days, then the archive it names (`URL`). It deletes
nothing until holds files have been seen in the cache for 30 days, nor when there is none
or one cannot be read: it says what it would have deleted and how much. `--cache-authority`
names the authority it reads, lists and deletes as, as the routes file (`--routes`, or
what `PROVABLE_AUTHORITIES` holds or names) has it; with none, no credentials (a folder).
It says how many holds files it read and how many lapsed, how many of the cache's paths
are held, how many are kept as younger than the grace, and what it deleted or would have.
Each collection of a cache writes a record and the paths it deleted
(`<cache>/collections/cache/<cache>/`, Files). Exit status: the store's, or 1 when the
cache could not be collected or something of it could not be read or deleted.

### `provable root serve --config FILE --state DIR [--socket PATH]`, `provable root ask [--socket PATH] [--as WHO] -- COMMAND ...`, `provable root pending|declared|show ID|status ID|submit [--socket PATH]`, `provable root approve HOST ID|grant HOST SCOPE [--for SECONDS] [--holder WHO]|revoke HOST|pending HOST [--authority NAME] [--routes FILE]`

Root on a machine, approved by its owner's presence (design: Root on a machine). On the
machine, a service of the system's holds root (`nixosModules.root`, Nix helpers); on the
owner's machine, a key its hardware holds that asks for them at each signature
(`provable authority make-key --algorithm mldsa65 --presence`), whose public key the machine
pins.

- `serve`: the root service. Reads what the machine declares (`--config`, JSON:
  `machine`, `approvedBy`, the `mldsa65 <base64>` keys whose signatures authorize root
  there, `scopes`, each a name and its command patterns, and `grantLimit`, the longest a
  grant lasts in seconds), keeps its records in `--state` (Files, `provable-root`), and
  listens on `--socket` (`/run/provable/root.sock` by default): one JSON message to a line
  from each connection, one answer back. A request runs, once, without a shell and with
  nothing on its standard input, its output to its log, when a pinned key signed for it
  after the newest revocation: an approval of that request, or a live grant that covers it
  (its scope is declared, one of its patterns matches the command, word by word, `*` any
  one word and a last `**` any number, and it names the asker or no one), lasting no more
  than `grantLimit`. A request for another machine, one past its end or lasting more than
  ten minutes, or one that already ran is refused; any other waits.
- `ask`: asks the service here to run `COMMAND` as root, as `--as` (else `USER`): a request
  with a new nonce, ending in ten minutes. It waits, saying how the owner approves it,
  until it ran, was refused or ended; then prints the end of its output and where its log
  is. Exit status: the command's, 1 when refused or it could not start, 2 when the service
  could not be asked.
- `pending`, `declared`, `show ID`, `status ID`: ask the service here for the requests that
  wait, what the machine declares, one request, or what became of one (deciding it again,
  and running it when it is authorized now). `submit`: one message on standard input,
  passed to the service here, its answer printed as JSON: how the owner's machine reaches
  it, over `ssh`.
- From the owner's machine, each over `ssh HOST provable root submit`: `approve HOST ID`
  reads the request and signs its approval, the prompt saying `run `COMMAND` as root on
  MACHINE (asked by WHO)`, and the service runs it then; `grant HOST SCOPE` signs a grant of
  that declared scope for `--for` seconds (a day by default, at most the machine's
  `grantLimit`) to `--holder` (any asker without it), the prompt naming the scope's
  patterns; `revoke HOST` signs a revocation, which voids every approval and grant signed
  for that machine before it; `pending HOST` lists what waits there, and leaves it where
  this machine's `provable status` reads it (`<cache>/root/pending/<HOST>.json`, Files), so
  run at an interval it is how a waiting request reaches what shows the status; a request
  approved from here is taken out of it at once. The file is written, and the machine's
  published status (`<cache>/status.json`) written again, only when what waits changed, so a
  look that finds the same wakes nothing that watches. The key is the
  authority `--authority` (`root` by default) as the machine's routes have it (`--routes`,
  else `PROVABLE_AUTHORITIES`): a hardware key of `mldsa65` made with `--presence`; any
  other is refused before anything is signed.

### `provable prove --recheck --budget SECONDS [--flake DIR] [--state DIR] [--cache DIR] [--brief]`

Tries passes again where nothing waits on them: what `prove --then-recheck` and `admit
--then-recheck` start behind themselves, and a command of its own. Each check that has a
pass under its key runs, as with `prove --recheck`, in this order: checks whose pass
failed a recheck before, then checks never tried again, then the rest, the least tried
first. A check with no pass does not run (`not_rechecked`), and none starts once the time
is up. A check that took longer when it passed than the time left is passed over; with
time still left at the end, one such check is started, the first reached. It says each run as `prove` does, and ends with the count.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The flake. |
| `--state DIR` | `<flake>/.provable` | Where passes are read and what is observed is recorded (`rechecks/`). |
| `--cache DIR` | as for `prove` | The cache folder. |
| `--budget SECONDS` | `30` | How long it may go on starting checks. One that has started is not cut short, and the one longer check started last may end after it. |

One recheck of a checkout runs at a time: a second ends at once and says so. The next
`provable prove` in the checkout stops a running one first, as an interrupt would, and
waits up to 30 seconds for it; what it had not finished records nothing. Exit status: 0,
or 2 when it could not be tried.

### `provable run [--flake DIR] [--state DIR] [--cache DIR] CHECK [-- COMMAND ...]`

Runs the check's command, or `COMMAND`, in exactly the check's environment and working
directory, with the terminal attached. Records nothing; keeps the scratch folder and prints
its path, and removes the one its last run of that check kept. A check that declares `outputs` gets its empty folder there; nothing is added to
the store. A family is run one member at a time, as `<check>.<item>`; its bare name is refused
with the members' names. A check that declares `consumes` or `each` gets the outputs its producers' passes name, read
from `--state`; when a producer has no pass as it is now, or the store no longer has its
outputs, nothing starts and the error says which check to run with `provable prove` first. `--flake`, `--state`
and `--cache` are as for `prove`. Exit status: the command's (128 plus
the signal when a signal ended it), or 2 when it could not start.

### `provable update [--flake DIR] [--state DIR] [--cache DIR] [CHECK ...]`

Runs each check that declares `generates`, as `provable run` would, and writes the files it
generated into the flake's working tree, at the same places; a file already the same is left
alone. It prints each file and whether it was written. This is the one command that writes
into a source tree. It records nothing: commit what it wrote, and `provable prove` judges it.
`CHECK ...` are the checks to update, all that declare `generates` when none is given; a
check that does not declare it is refused. `--flake`, `--state` and `--cache` are as for
`prove`. Exit status: 0, or 2 when a check could not be run, ended with a failure, or
generated no file, in which case nothing of it is written.

### `provable shell-env [--flake DIR] [--cache DIR] [--format FORMAT] [--within DIR ...] [--deferred] [SHELL]`

Prints a development shell's variables as POSIX `export` lines, by the rule a check's
environment uses, with `PATH` put before the caller's, then `NIX_BUILD_TOP` (the session's own,
else its `TMPDIR`, else `/tmp`, as compiler wrappers expect), then each tool home the flake
declares (`provable.homes`) set to a folder of the session's own, and then `PROVABLE_SHELL`. `SHELL` is
an attribute path in the flake, `devShells.<system>.default` by default. Before printing, it
holds the shell's environment by a garbage-collection root under `--cache` (as for
`check`); when the root cannot be made it prints nothing and fails, naming the root folder. Exit
status: 0, or 2 when the shell cannot be evaluated, has a `shellHook`, or cannot be held by its
root.

A flake in a Git repository is evaluated once for each state of its tracked files. The
shell's root remembers the session (`session.json`) with a key of what Git says of those
files: the commit, each tracked file that differs from it, and that file's size and time of
change. While the key is the same the session is read from the root and Nix is asked only its
system, or nothing when `SHELL` is given; a changed, staged or committed file evaluates again.
The root remembers the four states used last, each with its shell held, so going back to one
(another branch and back) evaluates nothing; a fifth forgets the one used longest ago.
A flake in no repository is evaluated every time.

| Option | Meaning |
|---|---|
| `--format FORMAT` | `posix` or `fish`: the lines' language. With it every value is written out over the caller's environment (`PATH` with the caller's after it), as `export NAME='value'` or `set -gx NAME 'value'`. |
| `--within DIR` | A prompt: print what the caller's shell evaluates to have the shell of the project it is in, when that project is in a `DIR` (repeatable). The project is the nearest folder at or above the current directory holding a `flake.nix`; `--flake` is not read. Nothing is printed while the session has that project's shell as it is now. Otherwise the lines load it, load it again over what was there before when it changed, or put back what was there before on leaving the project; one line on standard error says which. A shell loaded another way (no `PROVABLE_SHELL_BEFORE`) is left alone. A shell that cannot be loaded leaves the session as it is and is said once for each state of the project's files. Always exits 0. |
| `--deferred` | Print one line for a POSIX shell, `eval "$(<provable> shell-env --flake <DIR> --cache <DIR> <SHELL>)"`, with each written out. A harness that evaluates a file before every command keeps this line there: each command then gets the shell the project has at that moment, and the file does not grow. A `provable` in the Nix store is first held by a root of its own (`<cache>/roots/provable-<hash>/`), which each call marks used, until no session has called it for 7 days. Takes neither `--format` nor `--within`. |

### `provable shell-hook bash|fish|zsh [--cache DIR] DIR ...`

Prints lines for a person's shell to evaluate once, in its startup file: `provable shell-hook
fish ~/work | source`, or `eval "$(provable shell-hook zsh ~/work)"`. They make the shell
evaluate `provable shell-env --within DIR ...` before each prompt, with this `provable`, the
cache folder and the default shell attribute written out, so a prompt starts one program and
one `git status`. A project outside every `DIR` is never loaded: a shell's programs run in
place of the person's own, so the folders are named by the person. A `provable` in the Nix
store is held as `shell-env --deferred` holds it. Exit status: 0, or 2 when a `DIR` does not
exist, Nix cannot say its system or `provable` cannot be held.

### `provable shell [--flake DIR] [--cache DIR] [SHELL] [-- COMMAND ...]`

Starts `COMMAND` in the current directory with the variables `shell-env` prints, set over
the caller's own environment, the terminal attached: a development shell without `nix
develop`, built by the rule a check's environment uses. Without a command it starts the
caller's own shell (`SHELL`, else `/bin/sh`). `SHELL` (the attribute), `--flake` and `--cache`
are as for `shell-env`. It records nothing. Exit status: the command's (128 plus the signal
when a signal ended it), or 2 when the shell cannot be used or the command cannot start.

### `provable prove --builds [--flake DIR] [--state DIR] [--staged | --rev REV] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [ENTRY ...]`

Builds the flake's `provable.builds.<system>` entries in name order, one recorded step
each, from one snapshot of its source, and pushes them to its `provable.binaryCache`.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The flake whose entries to build. |
| `--state DIR` | `<flake>/.provable` | Where step records and locks are kept. |
| `--binary-cache URL` | `PROVABLE_BINARY_CACHE`, else `provable.binaryCache.url` | The binary cache for this run, over the flake's: a cache's folder belongs to a machine. A URL with a `secret-key` parameter is refused: a key that signs is had by name (`signAuthority`). Required when nothing else names a cache. |
| `--public-key KEY` | `provable.binaryCache.publicKeys`, and the URL's key's public key | A public key (`name:base64`) to read back with; repeatable. Given, these replace the others. |
| `--authority NAME=FILE` | `PROVABLE_AUTHORITIES` | How this machine has an authority the cache needs (`provable.binaryCache.readAuthority`, `writeAuthority`): the file that holds its key, a shared credentials file that only its owner can read (mode 600), by absolute path. Repeatable; a flag stands over the variable for its name. The cache is read as the read authority and pushed to as the write authority, each `nix` call given that file as its only credentials; a name with no route, a file that is not there, or one others can read is refused, saying which. An entry that must be pushed without the write authority is `Failed` with `no_authority`. |
| `ENTRY ...` | all | Only these entries. An unknown name is refused; no lock is written. |

An entry whose derivation changes when the source is given another revision and time is
`Failed` with `reads_revision`, and not built. An entry whose outputs the cache holds, every
path of their closure signed by a declared key, is `Reused` with nothing built. Otherwise it
is built, pushed (`push_failed`), and read back (`read_back_failed`); `Succeeded` means the
cache holds it, signed. A push writes only what the cache lacks, so a path of the closure
that another writer left there has not this machine's signature: when the read-back fails,
the signing key signs the closure where the cache holds it (`nix store sign`, recorded as
`signed_in_place`) and it is read back once more before the entry fails. A build is of a subject as `prove` is (`--staged`, `--rev`, the working tree by default). When every entry succeeded and the subject is a commit of the repository's history, the
lock is written, or confirmed if the same one is there (a snapshot of the working tree or the index has none, however its entries ended: what it built is in the cache for the commit that holds the same content); a different one for that commit is
refused. Exit status: 0 when every entry `Succeeded` or was `Reused` and no lock was
refused, 1 otherwise, 2 when the entries could not be evaluated or the options are wrong.

### `provable admit --only-judge [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--rev COMMIT] [--no-channel] [--taking] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] TARGET`

Judges whether a commit meets a target, from evidence alone: it evaluates the flake at the
commit and runs and builds nothing.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The flake, in a Git repository. |
| `--state DIR` | `<flake>/.provable` | Where passes are read and admissions and locks written. |
| `--rev COMMIT` | the repository's HEAD | The commit to judge, by any name Git has for it (a branch, a commit id), resolved once, at the start. A snapshot provable made is refused, by its id too. |
| `--taking` | off | Judge nothing: say only that this machine has taken the request for its system's part of the commit and is working on it, as a signed note where its passes are shared (`provable/working/`, below), once for a commit. A machine that proves for a gate elsewhere says it first (`provable.prove` does). The gate that waits reads it, says on standard error when it sees it, and says at the end which silence it met: no machine took the request, or one took it and had not answered. It does nothing for a target that names no one to sign shared passes. Exit 0 when it was said or there was nothing to say, 2 when it could not be said. |
| `--no-channel` | off | Judge, record and share passes as ever, and never move the target's channel: for a machine that makes its system's part of the evidence for a gate elsewhere. Such a gate never waits for another system's part and never asks for it, whatever `--wait` or the target's `wait` says: the gate that publishes is the one that waits, and two that waited for each other's passes would each share its own only when the other had given up. Where the target names who signs shared passes, it also answers for its system (`provable/answers/`, below): what the commit does not meet there, or that nothing is unmet. |
| `--brief` | off | As for `check`. |
| `--hint HOST:PORT` | `PROVABLE_HINTS` | A machine to tell to look, when this gate asks for a build (`--wait`) or moves the channel: it connects to that address, where the machine listens (the modules' `provable.hint.listen`), and the machine looks at once, not at its next interval. Repeatable; given, these stand in place of the variable's. A hint that cannot be delivered is printed and changes nothing: the machine looks by itself on its interval. |
| `--wait SECONDS` | `0` | How long to wait for what a machine of another system must make: a required build the binary cache lacks, or a required check of that system with no pass, this machine's or shared (where the target pins `passKeys`). The gate first asks for it where the target's channel is published (`channelRemote`): it pushes, forced, a commit to `refs/provable/wanted/<TARGET>` that holds `wanted.json` (`provable.wanted.v1`: the target and the commit), has the commit to build as its parent, and is signed as the channel's commits are; a machine that proves for that repository (`provable.prove`, below) answers it. It then looks every 5 seconds for the passes under the keys its own evaluation names, and at the cache for the output paths it names, and judges when they are there or the time is up, which is one length for both. It also looks for that machine's answer: one that says a check is not met there ends the wait for its system at once, and the requirement says what that machine said. A pass that is shared and cannot be read here (a signature that does not verify, or one this machine could not check) also ends the wait for its system, once three looks running found the same: it is there, and waiting reads the same thing. A target with no `channelRemote`, or that pins no SSH key in `channelKeys`, asks no one, and the gate still waits. The record's `build` requirement says that it waited, how long and for which system; a check's says where its pass was made; the gate says on standard error when a wait begins, and prints a `waited:` line with its verdict. `0`, or not given: as the target's `wait` says, and without one, judge at once. |
| `--cache DIR` | as for `prove` | Where the roots that hold a channel's offers are. |
| `PROVABLE_HINTS` | Unset or empty: the machine's file says (`hints` of `provable/machine.json`, below). The machines `admit` tells to look when `--hint` is not given: `HOST:PORT`, several separated by commas. Which machines follow or build for what this one gates, and where they listen, is this machine's knowledge of its network, so no flake attribute names it. Unset or empty: none. |
| `PROVABLE_AUTHORITIES` | Unset or empty: the machine's file says (`authorities`). How this machine has each authority, when `--authority` does not say: `NAME=FILE`, several separated by commas, or the absolute path of the machine's routes file (below). A machine's own, like its cache, so no flake attribute names it; no file is looked for that it does not name. Unset or empty: none. |
| `--binary-cache URL`, `--public-key KEY` | as declared | As for `build`: the cache the required builds are looked for in, and the keys they must be signed by. |
| `TARGET` | | A name in `provable.targets`. |

A required check is met by a pass under the key it has at the commit, whenever and from
whatever tree that pass was made; otherwise the reason says which key field and which files
differ from its nearest pass. A required build is met when the binary cache holds its
outputs, every path signed by a declared key; an entry that reads the revision is not.
When the cache holds every declared entry of a system, the commit's lock is written or
confirmed, as `build` writes it.

A pass is read from the gate's own state folder. When the target pins keys for shared
passes (`passKeys`), one that is not there is taken from those other machines shared
beside the builds, and with `passAuthority` the gate shares the ones it read from its own
folder. It then prints `passes:` lines: how many it read were made on another machine, and
how many of its own it shared now and how many were there already, or why none was shared.

A target has a channel when it offers something for a system (`channel.<system>`) or gives
its source (`channelSource`); with the source alone the channel has no offers, and every
package it gives is built from the admitted source. A target that names a channel's keys,
who signs it or where it goes (`channelKeys`, `channelAuthority`, `channelCosigner`,
`channelRemote`) and has none publishes nothing, and an admitted commit's gate says so:
`channel: none published:`, with the attributes it names.

A target that declares a channel requires each offer too. An offer of a check's outputs:
the check is one the target requires on that system, has a pass at the commit with outputs,
and those outputs are in the Nix store. An offer of a build entry: the entry is one the
target requires on that system, the binary cache holds it, signed, it has an output named
`out`, and, when the system is this machine's, that output is in this machine's Nix store
(the gate copies nothing; `provable prove --builds` leaves the output there when it builds it). An
entry for another system is offered on the cache's word alone: a machine of that system
built and pushed it, and the offer's record names the cache a machine of that system
fetches it from. When the commit is admitted the gate publishes it to the Git ref
`refs/provable/channel/<TARGET>` of the flake's repository, unless the ref already names it
or names a commit that this one is not after: the channel moves only forward. A channel
names it already when its record has this target, commit and offers and its commit is
signed (and co-signed) by keys the target pins, whichever machine's: a second machine
that gates the same commit leaves it, though it would have written the binary cache's or
the source's URL another way. When the
target names a remote (`channelRemote`), the gate first pushes that one ref to it (`git
push <remote> <commit>:refs/provable/channel/<TARGET>`, never forced, with Git's own
credentials) and moves the repository's ref only once the push succeeded, so the
repository's ref never names what the remote lacks; a channel that already names the
commit is pushed again, which does nothing when the remote has it. A push that fails
leaves the channel where it was: gate the commit again. With a channel
authority (`channelAuthority`), the channel's commit is signed with its key; a channel that already names the
commit but is not signed by that key is published again, signed. The ref is
no branch, so no push or branch listing carries it. Its tree is `channel.json` (the commit
and, for each system and offer, the store path and what names it: `of` is `check`, with the
check, the hash of the path's archive and the pass, or `build`, with the build entry, its
derivation and the binary cache that holds it) and a generated `flake.nix` whose `channel`
is the record and whose `packages.<system>.<offer>` is the admitted store path: for a
check's outputs a fixed-output derivation with that path as its output, for a build entry
the path itself by name, as a package with no derivation of its own (a consumer installs
it or writes its path into its own derivations; `nix build` of the offer alone has nothing
to build and refuses it). With `channelSource` the flake also gives every output of the
admitted commit's own flake, by the names the record lists: each is read from that commit's
source, fetched from `source.url` at `source.ref` by the commit and refused unless its hash is `nar_hash`
(`builtins.getFlake`, with the commit's own lock file for its inputs), and
`packages.<system>` holds every package the commit's flake has for the system, the offers
lying over those of their names, and an offered build over every name the flake gives its
derivation (the record names each package's derivation and each offer's): where `default`
and `tool` are one package and `tool` is offered, both are the offer, so which name a
consumer writes does not decide whether it uses what was admitted. An offer needs no source, so nothing is fetched until
another output is used; a package that is not offered is built from the admitted source.
An offered build's path must be in the store of the machine that evaluates what names it,
or in a store it fetches from. Two attributes of the offer ask nothing of that machine:
`offered`, the path as text, for a deployment that fetches it (`provable deploy want
--from`); and, with `channelSource`, `fromSource`, the package as the admitted source
derives it, refused unless its derivation is the one the record names (`drv`). Something
built from `fromSource` takes the path from the store or from a cache Nix is told of, and
builds it where neither has it, so its bytes are then that machine's own and not the ones
the gate found.
`sourceFrom URL` gives the same outputs with the source fetched from `URL`, for a machine
that reaches the repository another way than the gate pushes to it (the hash still pins
what is read). Following the channel builds and copies nothing while the path is
in the store; if it is gone, building from it fails, naming the commit and check for a
check's outputs and the path for a build entry. A consumer names the ref as a flake
input (`git+file:///path/to/repository?ref=refs/provable/channel/<TARGET>`) and moves to the
newest admitted commit by updating that input.

After its judgement, admitted or not, the gate prints one `trust:` line for each list of
pinned keys that is not yet all post-quantum (the target's `channelKeys`, the cache's
`publicKeys`): the next step of its migration, as `provable authority audit` gives it.

Before it publishes, the gate takes what the channel's remote names when that is ahead of
what this checkout has (another machine that gates may have moved it), forward only and,
where the target pins keys, only to a commit one of them signed: nobody fetches the
channel by hand first.

A target that says where an admitted commit lands (`land`) has the commit pushed to that
branch once its channel names it, never forced, and the gate prints a `landed:` line.

An admitted commit whose message claims something (trailers in its last paragraph:
`Change:` and `Test:`, Take) has each claim judged from records, nothing run, and the
judgement written beside the admission (`claims/<commit>/<run>.json`, Files); the gate
prints a `claims:` line for each, `<kind>: <borne out|not borne out|unobserved>: <why>`.
What is read: the passes the admission stands on, each naming the run that made it, whose
events say how each test ended; and the same of the parent's newest admission here, when
the parent was admitted. A named test is a test whose name is it or ends with `::` and
it.
- `fix`: its named tests passed (green), and failed on the parent (red). A test new with the
  fix, or one the fix may have changed, has not run as the commit has it against the
  parent's code, so the gate leaves its red unobserved and `provable admit` runs it there
  (red, step 4 of `admit`); a named test that did not run is not borne out.
- `feature`: its named tests passed, and one of them was not seen passing on the parent.
- `refactor`: every check the parent met was met, and every test the parent's passes saw
  ended the same.
- `dependency`: what changed from the parent is lock files (`*.lock`), and lines of other
  files that differ only in the 40-digit commit they name (a manifest's pinned revision).
- `performance`, and a `fix` that names a measure (`Measure:`) and no test: by the readings
  of each measure named, which checks send as events (`measure`, under The event tools). A
  check's inputs at a commit are the keys of its steps that ran at that commit with nothing
  changed in the tree, and every step under one of those keys, at any commit or none, read
  them; a step reused or not started read nothing. `Measure:` names a measure, the check that
  sends it (each of its measures), or `<check>.<measure>`, and may end with the way it moves
  (`down`, `lower`, `less`, `fewer`; `up`, `higher`, `more`); with none, either way is the
  claim. A measure moved when it has 3 readings at least on each side and every reading on
  the commit's inputs is below every reading on the parent's (`down`), or above (`up`).
  Borne out when one named moved the way claimed; not borne out when one moved the other
  way, or when each was read enough and none moved (the readings overlap, or the check read
  the same inputs at both, so the commit changed nothing it measures); otherwise
  unobserved, saying what is missing (too few readings, a check that ran and sent none, no
  check that read it). The line says each measure's lowest and highest reading and how
  many, on either side. Readings come after the gate, so `provable prove` judges again
  (above).
- `declaration`: not judged yet.

Tests seen only on another machine (passes it shared) leave what needs them unobserved.
Nothing is refused for a claim: a verdict is said and recorded.

Exit status: 0 admitted, 1 refused or the channel could not be published or the commit
not landed, 2 when the commit
could not be judged (not a Git repository, an unknown target, an evaluation error).

### `provable admit [--flake DIR] [--state DIR] [--cache DIR] [--rev REV] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--jobs N] [--then-recheck] TARGET`

Takes the repository's HEAD to a target in one step: what `prove`, `build` and `admit --only-judge` do,
with their options, their records and their output.

1. `provable prove` of the checks the target requires on this machine's system (none: no
   check runs);
2. `provable prove --builds` of every declared entry, when the target requires one on this system;
3. `provable admit --only-judge TARGET` of HEAD, which also publishes the target's channel, after both.

The first two need nothing of each other: with `--jobs` above 1 they run at once, and the
gate after both. A build begun beside checks that fail runs to its end, and what it made
stays in the binary cache; nothing is judged. With `--jobs 1` they run in the order above.

With `--then-recheck`, a recheck is started behind it once the gate has answered, as for
`prove`.

4. Red, when the gate admitted a commit claiming a `fix` whose named tests passed and whose
   red it could not see in the parent's passes: the test, as the commit has it, run
   against the parent's code. The check that ran the named tests at the commit (from its
   admission's passes) declares which files are tests (`testFiles`); a commit of the
   parent's tree with the commit's versions of the test files it changed is made (held by
   no ref), and in it each Rust file the commit changed that is not a test file and that
   the parent had is the parent's version with the commit's test modules in place of its
   own (`#[cfg(test)] mod NAME { … }` at the file's top level, each by its name; one the
   commit added put at the end, one it removed taken out), so a test written beside its
   code is taken without the code; that commit is checked out at `<state>/red/checkout`, and that one check runs there, in a
   state folder of its own (`<state>/red/<commit>/state`), so it is never read as how the
   branch's checks ended and none of its passes stands for one of the branch. With
   `selectTests`, only the named tests run, by their full names as the check reported
   them. What each named test came to against the parent's code is recorded
   (`<state>/red/<commit>/<run>.json`), the claims judged again with it, and that judgement
   recorded beside the gate's and printed as the `claims:` lines: a test that failed there
   is red, then green; one that passed there too does not show what was broken. Where red
   cannot be observed the record says what in the repository's shape keeps it from being
   seen (no `testFiles` and no Rust test module changed; the test in a file declared as
   code; a test that needs what the
   fix added, so the check failed before it ran; the named tests in more than one check;
   no `selectTests`, so every test ran), as the way to have it seen. It never refuses, and
   red runs of one repository are one at a time.

The first step that does not succeed ends it. What is admitted is the commit `HEAD` names when it starts (or `--rev`), and its checks, builds and judgement are all of that commit, whatever the
checkout does meanwhile: edits not committed are no part of it, and need not wait. The gate judges a
commit, and refuses a snapshot provable made, by its id too. What the target requires on another system is not made here; the gate says what is
missing. Exit status: 0 admitted, 1 when a check, a build or the gate did not let it be, 2
when it could not be tried, 130 when it was interrupted.

When one of the newest 50 runs of the state folder was of the commit's tree under another
commit (a staged tree that was proven, then committed), the gate says so after its record, on a
line `tree:`: that the tree was proven before, when every check the target requires on this
machine's system passed in that run under the commit's own key, and otherwise how many of them
did. It decides nothing and is in no record.

### `provable admit --due [--flake DIR] [--state DIR] [--remote REMOTE] [--branch BRANCH] [the options of admit]`

Admits each target that judges a branch (`provable.targets.<name>.on.branch`), at the
commit the branch names now, with nobody asking: what a configuration's target needs, which
is to say of each commit that lands whether the configuration builds. It asks `REMOTE`
(default `origin`) what `BRANCH` (default `main`) names, makes a checkout of its own at that
commit (`<state>/landed/checkout`, removed when the look ends; the checkout `--flake` names
is asked for its remote and objects and never written to), reads the targets the flake
declares there, and admits each that says the branch, as `provable admit TARGET` does, with
this repository's records. No commit is made and no lock file moves.

What it found is kept in `<state>/landed/<branch>.json`, replaced at each look: the commit
and the targets settled there. A target is settled when asking again would end the same:
admitted, or not admitted for what only another commit changes (a check failed, a build
failed, the gate refused it for this system's part, or for another system's part that no
machine could make or that one answered it could not). It is not settled, and is asked again
at the next look, when what it lacked may still come: everything the gate found wanting was
another system's to make, was waited for and did not come; its channel could not be
published or the commit landed; it was
interrupted, or it could not be judged at all. It is asked again no sooner than a minute
after it was asked, then twice as long after each asking, up to a quarter of an hour, since
each asking evaluates the flake; the request for another system's build is made once and
stands. A look that finds the same commit with every such target settled, or none yet to be
asked again, does nothing, not even an evaluation.

Exit status: 0 when every target asked was admitted or nothing was due, 1 when one was not,
2 when the look could not be made.

### `provable take [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--branch BRANCH] [--remote REMOTE] [--channel TARGET] [--signed-by KEY ...] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] [--jobs N] INPUT TARGET`

Takes the newest commit of the flake input `INPUT` that the input's own gate admitted,
through this repository's target `TARGET`.

It fetches `BRANCH` from `REMOTE`, reads from that commit's `flake.lock` the Git source the
input is locked to, and asks that source what `refs/provable/channel/<channel>` names. It
fetches that commit into `<state>/take/<INPUT>.git`, refuses one that no key given with
`--signed-by` signed (when any is given), and reads the admitted commit from its
`channel.json`. When the lock names that commit, or the channel's own commit, there is
nothing to take. Otherwise it checks the branch out, as the remote has it, into
`<state>/take/<INPUT>.checkout`, has Nix move the input there to what its source names now,
fetched now. When that is still the commit the lock had, the input's source has not moved
yet: a publisher's branch lands after its channel moves, and a take that looks between the
two finds this. It says so, records nothing and takes nothing, and the next look tries
again (exit 0). When it is some other commit than the one admitted, the take ends
`lock_not_moved`, which is held. Otherwise it runs there what the repository says moves with the input
(`provable.takes.<INPUT>.also`, when it says any), commits what changed (`flake.lock`
alone, without such a command), and admits that commit as `provable admit TARGET` does, with
this repository's state folder. Admitted, the commit is pushed to `BRANCH` of `REMOTE`,
never forced. The checkout is removed however it ends. The checkout `--flake` names is
never written to.

Before it commits, it reads what the take brings: the input's commits after the one the lock
named, up to the one taken (the newest 100, oldest first, and how many more), each with its
subject and what its trailers claim. A commit's trailers are its message's last paragraph
when every line of it is `Key: value`. A claim is `Change:` (`fix`, `feature`, `refactor`,
`performance`, `dependency`, `declaration`; several separated by commas, and a word that is
none of them is kept apart as `unknown`), with `Rule:`, `Test:` and `Measure:` naming what it
claims of; keys are read whatever their case. A `Test:` names one test or several separated
by commas, a comma inside brackets being part of a name (`test_sum[1, 2]`). A lock or channel commit the take's repository
does not hold is fetched from the input's source by its hash. The commit that moves the
lock says what it brings (each commit that claims something, and how many claim nothing),
and claims `Change: dependency` itself. What it brings is said after how the take ended,
one line to each claiming commit, and in its record (`span`); one that could not be read is
said as that (`span_unread`), and the take goes on.

Every take that was tried writes a record (Files, `takes/`). A commit of the input that
was tried from the commit the branch is at, and ended in a finding about the two together
(the lock could not be moved to it, the repository's own command failed, its checks or
builds failed, its gate refused it), is not tried again: it is held until the channel
names another commit or the branch moves. A take that was interrupted, or could not be
carried out, or was admitted and could not be published or pushed, learnt nothing of the
commit and is tried again; an error that comes back word for word is not written again.

A take that says something of the input's commit (admitted, or refused for it: its checks
or builds failed, or its gate refused it) is also told to the input: each repository a run
has happened in on this machine (the status registry under `--cache`) whose gate admitted
that commit for the channel's target gets a record of it (Files, `taken_by/`), said as
`told:` with its path. A refusal is a contradiction of what that gate admitted, and the
input's `provable status` says so until the consumer's newer take of the commit is
admitted (`refused_by`).

And it is said where the repository's own channel is published, when its target names a
`channelRemote`: one commit on `refs/provable/taken/<INPUT>` of the repository (Files),
holding how the take ended in commits and the names of the repository's checks, signed as
its channel is when the target has a key to sign with, and pushed to that remote. Printed
as `said:` with the ref; when it could not be said, as `not said where its channel is
published:` with why, and the take stands as it ended. Whoever can read the repository
reads it there (`provable show change --taker`), on whatever machine the take ran.

| Option | Default | Meaning |
|---|---|---|
| `--branch BRANCH` | `main` | The branch the lock is moved on. |
| `--remote REMOTE` | `origin` | The Git remote of the checkout that has the branch, by name or URL. |
| `--channel TARGET` | `main` | The input's target, whose channel says what its gate admitted. |
| `--signed-by KEY` | none | A key the input's channel must be signed by; repeatable. With any SSH key, a commit none of them signed is not taken; with a co-signing key (`mldsa65 …`), a commit whose record that key did not co-sign (`channel.sig`) is not taken either, as a deployment that asks the channel requires (`provable deploy want --signed-by`). |

The other options are `provable admit`'s. Exit status: 0 when the input is at the admitted
commit, taken now or already there, or its source has no channel yet; 1 when the commit was
tried and did not end admitted and pushed, now or before (held); 2 when it could not be
started (the branch, the lock or the channel could not be read, or the channel's commit is
not signed by a named key).

### `provable show taken|costs|keys|signal|evidence ...`

One name for the reports that read records and change nothing: how takes ended (`show
taken`), where time goes (`show costs`), how right the keys are (`show keys`), how long
runs take to answer (`show signal`) and the chain behind an admission (`show evidence`),
each with its own options and exit status, which follow. A view is typed after `show`
and nowhere else: by its bare name it is no command. Asked for another view, or none,
`show` says which there are and exits 2.

`provable --help` prints what a person types (`prove`, `admit`, `take`, `status`, `show`,
`shell`)
and how to see the rest. `provable --help all` lists every command with its options: most
of those are run by the jobs a machine keeps (its look, a gate, a deployment) and
by provable itself, and are seldom typed. `provable --help COMMAND`, `provable COMMAND
--help` and a command given wrongly print that command's own lines, after what was wrong.
Each exits 2.

### `provable show change [--flake DIR] [--state DIR] [--cache DIR] [--target TARGET] [--machine HOST ...] [--wait SECONDS] [--json] [COMMIT]`

Says where one commit stands, stage by stage, from what was recorded of it: it runs
nothing and judges nothing again. `COMMIT` is any name Git resolves in the repository,
`HEAD` when none is given. Each stage is `done`, `waiting` (not there yet, and nothing has
refused it), `held` (something said no, and says why), `not seen` (no record here says, and
all that was asked answered) or `could not look` (`unread` in the document: something asked
gave no answer, said with why, which is no answer about the change):

- `proved`: each system's checks, as the commit's newest admission found them: how many
  are met, how many of those were taken signed from another machine, and what any gate of
  this commit waited for from that system (the admission's `waited`).
- `admitted`: the newest gate's answer, when it was given, and what the commit's claims
  came to; `waiting` when no gate here has judged the commit, `held` when the newest did
  not admit it, with what is unmet.
- `published`: the move of the target's channel that names the commit, read from the
  channel's newest 500 moves; `waiting` with the commit the channel names instead. It is
  `done` too when the channel passed over this commit for a later one, and `held` when the
  commit is not after the one the channel names (the branch was rewritten, say): a channel
  only moves forward, so it would never come to it. With the move,
  what a gate here said the channel holds in the binary cache, or why it could not (`holds/`,
  Files).
- `taken`: each repository that has run on this machine (the cache folder's registry)
  and takes this repository's commits, by its own take records: its take of this commit
  and how it ended, or that it stands on a later commit, or is still at an earlier one.
  A take that did not end admitted is `held`, with what it said.
- `deployed`: each of this machine's deployments (the deployments' folder) that wants a
  commit the target's channel has named: it runs this commit or a later one (`done`),
  wants it and waits, or still wants an earlier one (`waiting`), or holds it for approval
  or failed to put it in place (`held`, with what its command said). A deployment that
  asks another target of this repository is read the same way and named with its target.
  One that wants another repository's commit stands by the commit of this repository that
  one's `flake.lock` names for an input of its own (the commit itself, or the move of the
  channel that names it), and says so: `runs it, by <repository> at <commit>`. The lock is
  read in a checkout that has run on this machine (the cache folder's registry); when none
  has the commit, those that take this repository are asked to fetch it, by commit, writing
  none of their refs. A commit none of them has then is said, by the deployments that want
  it, as `not seen`; one that could not be fetched is `could not look`.

A take is recorded where it ran, and a deployment's state where it runs, so those two
stages are this machine's view. `--machine HOST` adds another machine's: it is asked for
its own `provable status --json` over `ssh HOST` (as `provable root pending HOST` asks its
root service), and its deployments (`machine.deploying`) and its repositories' newest
takes are read from that as its word, each named with the machine. One that gives no
status could not be looked at, and is said so with why.

`--taker REPOSITORY` asks a repository itself, wherever its takes ran: a folder, or an
address Git fetches. Its taken refs (`refs/provable/taken/*`, which `provable take`
writes) are fetched into this repository under `refs/provable/seen/<digest of the
address>/`, and its newest word for this commit is read from them: admitted, or how it
ended otherwise with the checks that did not pass, or that it stands on a later commit or
is still at an earlier one. With `--signed-by KEY`, only what one of the keys given signed
is read: whoever can push to a repository can write its taken ref, and only who holds the
key can sign what is on it. What is unsigned, or signed by another key, is counted and not
read, and the repository is named `as it says, signed`. A repository the machine's file
names as following this one (`takers` of `provable/machine.json`, Files) is asked with
nobody naming it, and, when the file gives keys for it, only what one of those signed is
read: `signed by a key this machine names for it`. That stands over a key first seen, and
`--signed-by` stands over both. With no key given by either, the key is the
one this state folder remembers for the repository (`takers/`, Files): the key that signed
its newest signed word the first time it was read here, named then `signed by a key first
seen now` and after that `signed by the key first seen`. What another key signed is then
not read, and the message names the file to remove to take another key as the
repository's. A repository that has signed nothing is read as fetched and named `as it
says, unchecked`. One that says nothing of this repository's commits is `not seen`, and
one whose refs cannot be fetched `could not look`; both say why.

The change `stands` held when any stage is, else waiting when any is, else not known when
part of any could not be looked at, else done.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The repository. |
| `--state DIR` | `.provable` in it | The state folder whose admissions and claims are read. |
| `--cache DIR` | as for `prove` | The machine's cache folder, which names the repositories that have run here. |
| `--target TARGET` | the one target the state folder has admissions of | The target. |
| `--machine HOST` | none | Another machine to ask, as `ssh` reaches it. Repeatable. |
| `--taker REPOSITORY` | those the machine's file names | A repository to ask what it says of its own takes: a folder, or an address Git fetches. Repeatable, and added to those the machine's file names as following this repository. |
| `--signed-by KEY` | the keys the machine's file names, else the key first seen | An SSH public key that must have signed what a repository asked says, for it to be read: the key its channel is signed by. Repeatable. |
| `--wait SECONDS` | `0` | While the change waits, or part of it could not be looked at, look again every 5 seconds for this long: until it is done or held, or the time is up. What each look sees is said on standard error, with the time: all of it at first, then the lines that changed, a look that failed among them. |
| `--json` | off | One document (`provable.change.v2`): `target`, `commit`, `subject`, `stands`, and `stages`, each with its `stage`, `state`, `said` and `parts` (`who`, `state`, `at`, `said`). |

Exit status: 0 when the change stands done; 1 when it does not; 2 when the commit
or the target cannot be told.

### `provable show board [--flake DIR] [--state DIR] [--cache DIR] [--target TARGET] [--changes N] [--machine HOST ...] [--taker REPOSITORY ...] [--signed-by KEY ...] [--json]`

Writes, on standard output, a page that shows where each of the repository's newest
changes stands: one row a change, newest first, and the five stages of `show change` in
columns, each with whether it is done, waits or is held, what was said of it, and its
parts. It reads each change as `show change` does, with the same options and the same
meaning, asking each machine once for all of them, and runs nothing.

The page is one HTML file that needs nothing else: no script, nothing it loads, light or
dark as the reader's system is. `provable show board > board.html`, and open it.

| Option | Default | Meaning |
|---|---|---|
| `--changes N` | 10 | How many changes: the newest commits from the one checked out, by first parent. |
| `--json` | off | The changes as a list of `provable.change.v2` documents, in place of the page. |

The other options are those of `show change`. Exit status: 0; 2 when the target cannot be
told.

### `provable show costs [--state DIR] [--runs N] [--json]`

Says where the time of a repository's checks goes, from its records: it runs nothing and
measures nothing anew. It reads the newest runs of the state folder and says each check
whose command ran in them, the one that took most in all first: how many runs it ran in
and how many a pass stood in for it, and its command's seconds in all, on the mean and at
most, with the processor time of a run, its energy and what it received and sent where a
record says them, and the most memory one held. For a check whose
command says how each of its tests ended (a `test` event with
`seconds`, as `lib.cargo` and `lib.pytest` send), it says how many tests a run of it runs,
what they take in all, and the longest of them: tests run beside one another, so the sum
is the work and the longest is what no run of the check is shorter than. Then the slowest
tests, by their mean over the runs that ran them, with their most and how many runs that
was: the slowest 20 for a person, all of them with `--json`.

| Option | Default | Meaning |
|---|---|---|
| `--state DIR` | `.provable` | The state folder whose runs are read. |
| `--runs N` | 50 | How many of the newest runs are read. |
| `--json` | off | One document (`provable.costs.v1`): `runs`, how many were read; `checks`, each with `check`, `ran`, `reused`, `seconds`, `mean_seconds`, `max_seconds`, `processor_seconds` (the processor time of one run, as a mean) and `memory_peak_bytes` (the most any run held) and `energy_joules` (the processor's for one run, as a mean: the system's own count on macOS, and on Linux what the machine's collector reckoned in a run it watched), `received_bytes` and `sent_bytes` (what one run had from other machines and gave them, as a mean, from runs whose observer counted it), each over the runs whose records say it, and, when its command said its tests, `tests` (`count`, `seconds`, `longest`, `longest_seconds`, each the mean of a run's); and `tests`, each with `test`, `check`, `ran`, `mean_seconds`, `max_seconds`. |

Exit status: 0; 2 when the options are wrong.

### `provable show keys [--state DIR] [--runs N] [--json]`

Says how right each check's key has been, from the state folder's records: it runs
nothing and measures nothing anew. A key can be wrong two ways, and it says what was seen
of each, in all and for each check by name.

Too narrow, so that a reused pass could be wrong: every run of a pass again that the
state folder keeps (`rechecks/`, whichever run made it) and how many did not end as the
pass did; and, in the runs read, the steps an observer watched (`prove --observe`), how
many of those opened or asked about a file outside the step's own folders, the Nix store
and the devices, how many such opens, and the folders they were in, the most first (five
for a person, all with `--json`). The opens of files the operating system shipped are
counted apart, and so are the reads a step's confinement refused in the home folder it
hides, which no key need hold. A step the observer wrote no process of was not watched.

Too wide, so that a check ran again for nothing: in the runs read, the steps that ran
predicted to end as their last pass did (`output.predicted`), how many did not, and the
seconds their commands took.

And, in the runs read, how many steps ran their command and how many a pass stood in for.

| Option | Default | Meaning |
|---|---|---|
| `--state DIR` | `.provable` | The state folder whose records are read. |
| `--runs N` | 500 | How many of the newest runs are read for what ran, was watched and was predicted. |
| `--json` | off | One document (`provable.keys.v1`): `runs`, how many were read; `all`, the counts added up; and `checks`, each with its `check` and the same counts: `ran`, `reused`, `again`, `ended_otherwise`, `watched`, `reached_outside`, `outside_opens`, `outside` (opens by folder), `system_opens`, `refused`, `predicted`, `predicted_otherwise` and `predicted_seconds`. |

Exit status: 0; 2 when the options are wrong.

### `provable status [--json] [--cache DIR] [DIR ...]`

Says where each repository in `DIR ...` (the current folder, with none) stands, and who
holds the machine, from records alone: it runs nothing, asks no remote and evaluates no
flake, so a program that shows it (a menu bar) may ask often. It reads each one's
`.provable/` and the machine's notes under `<cache>/machine/` (`--cache`, else the default
cache folder).

For each repository: each check's newest outcome among its newest 200 runs, but for runs a
take made (those are of a commit not on the branch, and are the take's); for a check that
runs of itself, as its step says (`output.on`), when it `last_passed` and the seconds until
it is due; each input's newest take, how it ended and what it brought (`brings`, from its
`span`); and the runs whose process lives. Each check, take and repository has a level:
- `failing`: a check's newest outcome is `Failed`, `Uncertain` or `Blocked`;
- `attention`: a take that did not end `admitted`; a check that runs of itself and has not
  passed for more than one interval past when it was due, or never here, whatever its
  runs said (each "not now" is right, and together they say nothing was observed); a
  folder that is not there;
- `ok`: otherwise, including a check that said it could not observe now and is not
  overdue, and a folder where nothing has run.

For the machine: provable's garbage collection of the store (`provable machine gc`), from its
records, and what else on the machine collects the store, from the machine's own files:
Determinate's daemon (its launch daemon, program or `/etc/determinate` is there) unless
`/etc/determinate/config.json` sets `garbageCollector.strategy` to `"disabled"`; a systemd
timer `nix-gc.timer` under `/etc/systemd/system` (NixOS's `nix.gc.automatic`); and a
`min-free` other than 0 in `/etc/nix/nix.conf` or `/etc/nix/nix.custom.conf`, by which Nix
collects as it builds. Each of those, and a newest collection that failed, makes the
machine `attention`: a collection not provable's deletes what no record says was let go.

The status's own level is the highest of its repositories' and the machine's. Said for a
person: that level, then each repository's and what in it is not `ok`, the runs going on,
the machine's holders, its garbage collection and what else collects, and last each notice
(`notice: …`). With `--json`, one
document a program can rely on (`provable.status.v3`): `at`, `level`, `reasons` (one line
for each thing not `ok`, naming its repository by its folder's name, or `machine`),
`notices` (one line for each step that passed and wrote to its standard error where it was
predicted to write nothing, a check that declares `silent` or a deployment's verify
command, naming its repository or deployment and quoting the first 100 characters of its
first line; never part of any level, and left out when there are none),
`machine` (`held` and `waiting`, each holder as it wrote itself: while an exclusive check is among `waiting`, the machine is `attention`, with a reason naming it, that every step that starts now waits behind it, and what it waits for, since nothing of provable's starts on the machine until it has run; `noise`, each deployment
here whose verify command, at its newest run, qualified and wrote to its standard error:
`deployment`, how many `lines`, its `first` five, the `digest` of all of it, the `runs` in a
row, among those kept, that wrote the same, `since` the oldest of them ended, and the `log`
that holds it; `collection`: the newest
collection's end, `last`, how many paths it `deleted` and its `error`, and why one is
`due`; `outside_collectors`, each a line naming the file to change; and
`authority_drift`, each key held here, as the machine's routes have it, that a repository's
`authorities.lock` has and is missing or another here, which makes the machine
`attention`; and `root_pending`, each request for root that waits on another machine for
this one's approval and has not ended, as `provable root pending HOST` last left it: its
`host`, `id`, `command`, who it was `asked_by`, when it `expires`, and the command that
`approve`s it, which also makes the machine `attention`), and
`repositories`, each with its `folder`, `level`, `updated_at` (when its newest run
started), `checks` (`check`, `level`, `state`, `cause` with `code` and `summary`, `run`, the
`command` that made it, `ended`, the step `record` it is read from, and `every`,
`last_passed`, `due_in_seconds`, `why` and, for a failing check, `failing_since` (the end of
the oldest of the failures it has had in a row, among the runs read), `summary` (the
line it wrote of what it found, `summary` under Flake attributes) and `noise` (what a check
that declares `silent` wrote to its standard error when it passed, as a deployment's above
without `deployment`: the newest pass that ran, since a reuse ran nothing, with the runs
before it that passed and wrote the same) where they apply),
`takes` (`input`, `level`, `commit`, `ended`, `at`, `said`, `brings`), `running` (`run`,
`command`, `started`, `checks`), `targets` and, for a folder that could not be read,
`unread`.

**What the machine runs.** `targets` are each target's newest admitted commit
(`admissions/<target>/`: `target`, `level`, `commit`, `at`), with the machine's
deployments that have put it in place (`deployed_by`), those that want it and have not
(`waiting`: `deployment`, `outcome` of its latest attempts, `attempts`, `since` the first,
`why`, the summary of what its command holds for or the last line the first of those
attempts wrote, and `reason`, the reason alone in words for a person when one was said as
such: what it holds for, else its latest attempt's `reason` (`attempts.json`)), and
those that have an earlier commit this repository admitted (`behind`), and the consumers
here whose newest take of it was refused for it (`refused_by`, each the consumer's
checkout, from `taken_by/`), which makes the target `attention`. The deployments are read
from `~/.local/state/provable-deploy` (`provable deploy status`'s files: a deployment's
`deployment.json` names the target and commit it wants; it is in place when its wanted
path is `deployed.json`'s, nothing is `pending` and nothing is `held.json`). A deployment
of a configuration's own content names its repository. One that asks a channel names
none, and is a target's when the commit it wants is one this repository admitted for that
target (`admissions/<target>/<commit>/`), so no list of which deployment asks which
repository is kept. A deployment wanted more than a day before the newest one was is no
longer declared, and is left out. `machine.deploying` lists every deployment read (`name`,
`target`, `commit`, `in_place`, `wanted`, when it was last told what it wants, `waiting`
as above, and `repository` for one of a configuration's own content): it is what another
machine's `show change --machine` reads. A target is `attention` when something is `behind`
it and it was admitted more than 10 minutes before, when a deployment waiting for it is
held or failed, or has not tried it 10 minutes after it was admitted (`why` names them). A
deployment whose command said not now (`not_yet`) is waiting as it should: said, and not
judged. The published
document reads the deployments only for the machine's own cache folder (the default one). A check
none of the 200 runs ran (one since removed) is not shown. Exit status: 0 `ok`, 75
`attention`, 1 `failing`.

**Published.** The same document, of every repository a run has happened in on this
machine, is written to `<cache>/status.json` (Files) for a program that watches the file
rather than asks: when a run of checks starts (beside it, so its steps do not wait) and
ends, which `prove`, `admit`, `take`, `due` and `recheck` all make; when `admit` has gated
and `take` has written its record; at each `provable prove --due` look that finds nothing due,
so that what depends on the time is said as it passes; and when `provable root pending HOST`
or `approve` finds that what waits for root on a machine changed. It is written beside the file and
renamed over it, so a reader sees one whole document; a watcher watches the folder, or
opens the file again after each change. One that could not be written is said on standard
error and fails nothing.

### `provable show taken [--json] INPUT [DIR ...]`

Says where each repository in `DIR ...` (the current folder, with none) is with the flake
input `INPUT`, from the records of takes in each one's `.provable/takes/INPUT/`. It reads
those records and nothing else: no remote is asked and no lock file is read, so it says
what each take found when it ran.

The first line names the newest commit of the input that a take in any of the folders is
of. Then one line for each folder, by the newest record it has of that commit: `at` it
(admitted and pushed), `held` (it ended in a finding, with the ending and what the record
said), `not yet at` it (the take was cut short or could not be carried out, and is tried
again), or with no take of it (and what its newest take is of, when it has one). A
repository whose lock was moved to the commit by hand has no take of it. Exit status: 0
when every folder is at the commit, 1 otherwise.

| Option | Default | Meaning |
|---|---|---|
| `--json` | off | Say it as one JSON document, for a program (`provable.taken.v1`): the `input`, the `newest` commit (or null), and `repositories`, each with its `folder`, where it `stands` (`at`, `held`, `unsettled` for one that tries again, `behind` for one with no take of it) and the `take` record that says so, as the record has it (for `behind`, its newest take of another commit, or null). |

### `provable show signal [--flake DIR] [--state DIR] [--runs N] [--json]`

Says how long the newest runs took to say something of a change (time to signal,
docs/design.md, One evidence model), and where that time went. It reads the runs' records
(`runs/<run>/beginning.json`, else `run.json`; `stopped.json`; `steps/`) and changes and
records nothing. A folder under `runs/` with neither beginning record is not counted.

A run's time to signal runs from its beginning to the `ended` of its first step that
failed, or, when none did, of its last step. Runs are counted by class: `ran` (something
ran and every step ended), `reused` (every step was reused), `cut_short` (the run was
stopped, or with no failure a step did not start or end, so what it did not reach recorded
nothing) and `behind` (a `recheck`). Runs are reported apart by the provable command that
made them (`prove`, `admit`, `build`, `recheck`, …), so that one command's runs do not hide
another's. For each, each class has its count, median and 90th percentile, and for the
runs that ran, the time is split into `evaluation` (`output.evaluation_seconds`),
`waited` (`output.waited_for_run_seconds` and the `turn` and `exclusive` phases), `command` (the
`command` phase), `provable` (every other phase of `output.phases`) and `unaccounted` (the
rest, never below zero), counting only steps that ended by the signal; steps that ran at
once each count their own time, so the parts can add up to more than the run took, and
`overlapped` says by how much; and the five checks whose commands,
and the five of provable's phases, took most; and the five slowest tests, by the median of
their passing runs, where a step's command said its tests as events (`test`, under
`provable-event`): the slowest test is the least its step can take. Exit status: 0, or 2 when the runs folder
cannot be read.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The flake whose state folder is read. |
| `--state DIR` | `<flake>/.provable` | The state folder whose runs are read. |
| `--runs N` | `100` | How many of the newest runs to read. |
| `--json` | off | Say it as one JSON document (`provable.signal.v1`): `state`; `by_command`, one for each command, with its `command`, its `classes`, each with `runs`, `median_seconds` and `p90_seconds`, and `ran`, with its `split`, `commands` and `phases` (each `name` and `seconds`) and `tests` (each `step`, `name`, `runs`, `median_seconds` and `longest_seconds`); and `runs`, newest first, each with `run`, `command`, `started`, `class`, `said` (`failed` with its `step`, or `passed`; null when no step ended), `seconds` and `split`. |

### `provable show evidence [--flake DIR] [--state DIR] [--rev COMMIT] [--shared] [--lean FILE] [--json] TARGET`

Reads together the records behind a commit of a target, as they are now, and says whether
the chain is complete. It runs nothing and evaluates nothing, and without `--shared` it
reaches no other machine: it reads this machine's state folder and the repository's
channel ref.

The chain is: the newest admission of the commit that admitted it (with none, the newest);
for each check that admission says is met, the pass it names, read under that key, with
how its run was confined and what has been seen of it since (how often it ran again, how
often that failed, whether the newest failed, and what an observer saw of the newest of
those runs it watched: a line for the pass, and a count of the passes that have such a
run, which is no part of whether the chain is complete); and, for a target with a channel, the move
of the channel that named the commit, wherever the channel is now, and whether a key the
admission says the target pins signed it (and co-signed it, where a co-signing key is
pinned). It is complete when the admission is of this target and commit and admitted it,
every requirement is met, every pass read here is under the key the admission names, did
not fail the last time it ran again and was made under provable's own confinement where
the target takes only such passes (`requireConfined`; a host check's pass aside), and the
channel named the commit signed by a pinned key. A pass another machine made is not read
here: the chain says it was taken signed, and by which key, on the admission's word. With
`--shared` each such pass is read from where the admission says passes were shared
(`shared.url`, the binary cache) and its signature checked here against the keys the
admission pinned (`shared.keys`); it is then judged as a pass read here is (its own key,
how its run was confined), and one that cannot be read so, or whose signature does not
verify, does not hold. The cache is read as the authority the gate read it as, by name
(`shared.read_authority`), which this machine has by its own routes for that reading
(`PROVABLE_AUTHORITIES`, or the machine's file), and with none where the gate used none. What other
machines saw of a pass since is read too, for every pass of the chain: each run of it
again that a machine shared (`provable/rechecks/<key>/`, Files) is counted once with
this machine's own, in the order the runs began, when a pinned key signed it, so a pass
that last failed on any machine does not hold. A shared run that cannot be read or is
not so signed is said on the pass's line and not counted. A build, a channel offer and a lock are the admission's word,
with what it said they stand on.

Each link is printed, and each that does not hold with why. `proofs/evidence.lean` states
the same chain and judgement and proves what a complete chain means. With `--json` the
same is one JSON document instead, for a program (`provable.evidence.v1`): whether it is
`complete`, the `gaps` in words, and the `chain` as it was read (the admission, each
requirement with the pass it rests on and all that is known of that pass, the channel).
The exit status is the same.

Marked data is printed with the chain and is no part of whether it is complete. Under a
pass that says what its step was scanned for, each marker that was in what the step left:
the start of its hash, what it was in (the log, the events, or a file of the outputs) and
on which line, and where this machine wrote down that it was planted. And one line for
all of them: how many markers were seen in how many steps scanned, over how many bytes,
and how many passes say nothing of it (not read here without `--shared`, or made before
steps were scanned). A pass carries what was seen where it was made, so with `--shared`
another machine's are read too.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | A folder of the Git repository whose channel ref is read. |
| `--state DIR` | `<flake>/.provable` | Where the admissions, passes and rechecks are read. |
| `--rev COMMIT` | the repository's HEAD | The commit whose chain to read. |
| `--shared` | off | Read each pass another machine made from where the admission says passes were shared, and check its signature here. |
| `--lean FILE` | none | Also write the chain to FILE as a term of `proofs/evidence.lean`, with what provable judged of it as a statement Lean decides. The file imports `evidence`, so it is checked with that file compiled where Lean looks: `lean -o DIR/evidence.olean proofs/evidence.lean`, then `LEAN_PATH=DIR lean FILE`, which succeeds only if Lean's `Chain.complete` says of these records what provable said. |
| `--json` | off | Say the chain as one JSON document (`provable.evidence.v1`) instead of lines: `complete`, `gaps`, and the `chain` as it was read. |

An admission written before it said where shared passes were looked for
(`provable.admission.v4`) is read as one that does not say, so `--shared` has nothing to
ask for it; one that says where and not as which authority (`provable.admission.v5`) is
asked with no credentials; one written before admissions kept what the gate waited for
(`provable.admission.v6`) is read as one that waited for nothing. An admission written before admissions named their passes (`provable.admission.v3` and
earlier) cannot be read as a chain: `provable admit --only-judge --rev COMMIT TARGET` judges the commit
again from the passes there are, runs nothing, and writes one that can.

Exit status: 0 when the chain is complete, 1 when a link does not hold, 2 when it could not
be gathered (no admission of the commit, not a Git repository).

### `provable sample [--machine HOST] [--flake DIR] [--state DIR] [--deployment NAME] [--run RUN] [--kind KIND] [--after N] [--lines N] [--wait SECONDS] CHECK`

Reads a check's step, while it runs or after it ends, and prints what it found as JSON. It
changes nothing it reads; it records itself (`<state>/samples/…`, below). See
docs/design.md, Sampling a run, and when to look.

With `--deployment NAME` it reads a deployment's attempt on this machine instead, and
`CHECK` is the attempt's step: `deploy` (the deploy command, and what provable did around
it) or `verify` (the verify command). An attempt is a run of that one step, kept in the
deployment's folder as a check's run is kept in a state folder (Files, below), so
everything said here of a check's step holds of it: its events, its log, the waits and
what wakes them, and the report. `--state` is then not given. `provable deploy run` says
of a `deploy` step, beside `step` `started` and `ended` (its `ended` also has `outcome`,
as the deployment's records say it, and `exit`): `{"kind": "fetch", "from", "path", "ok",
"seconds", "why"}` for a path fetched from a store; for a deployment that replaces a
service, `{"kind": "wait", "for": "service", "service", "holder"}` while it waits its
turn, and `{"kind": "service", "service", "phase", …}` as each part is done (`may_stop`
with `answer` `yes`, `not_now` or `unknown`; `stopped`, `started`, `health` and
`went_back` with `ok`, `seconds` and `why`); and `{"kind": "command", "phase": "ended",
"path", "exit", "stopped"}` when a command it called ends (`started` too, for one called
after the first). The step's `state` is `Succeeded` (deployed, or qualified),
`NotStarted` (no command was called), `NotYet`, `Held` or `Failed`.

With `--machine HOST` the run is one on another machine, read by that machine's own
`provable sample` over `ssh HOST` with the other options as given, `--report` too: what it
prints, what it records (there, beside the run) and its exit status are that machine's.
`--flake` and `--state` are then folders of that machine's, and one of them or
`--deployment` is given, since nothing else says what to read there. A machine that is not
reached, or is lost before it answers, is said to be, with exit status 255, which no sample
ends with: it says nothing of the run.

A step's *events* are what changed while it ran, each an object whose `kind` names what
changed, recorded by provable in `<state>/runs/<run>/events/<check>.jsonl` (see Files). A
step's command sends its own on the channel it is given (`PROVABLE_EVENTS`): from Rust with
the `provable_events` crate, from a script with `provable-event`, and a test runner's
results through `provable-nextest-events` (The event tools, below). Nothing a
command prints is an event. What was sent that is no event is recorded and returned as
`unreadable`.

`provable prove` says the step's own: `{"kind": "step", "check": CHECK, "phase":
"started"}` as its command starts, and `{"kind": "step", "check": CHECK, "phase": "ended",
"state": STATE, "seconds": SECONDS}` for every step, after everything its command sent and
before the step's record is written (when that cannot be recorded, the step record says why
in `output.event_error`). A step that is reused runs nothing and says so: `{"kind":
"reused", "check": CHECK, "pass": PASS, "run": RUN}`, naming the pass that stands in for it
and the run that made that pass, then its end with `"state": "Reused"`; it has no log. A
step that borrows a service (`borrows`) and has to wait for its turn says `{"kind": "wait",
"check": CHECK, "for": "service", "service": NAME, "holder": {"pid", "purpose", "since"}}`
before its command starts, while it waits, so a sample shows whom it waits for. One that
waits for another run of the same check of the same inputs says the same with `"for":
"pass"` and no `service`: it reuses the pass that run makes, or runs when it makes none.

- `--run RUN`: the run to read. Without it: the newest run still running (its `run.json`
  names a live process) that means to run the check and was not made by `provable prove --recheck`,
  even before the check's step has started (its log is then read as empty); and when none
  is, the newest run with a log for the check.
- `--kind KIND`: only events whose `kind` is this (events that could not be read are always
  returned).
- `--after N`: only events after the N-th, so a reader asks only for what is new to it.
  Default 0.
- `--lines N`: how many of the log's last lines to print (`tail`). Default 20.
- `--wait SECONDS`: wait for an event the selector chooses, the step's end, the step's word
  that it was reused (whatever the selector chooses), or the run's process ending with the
  step unfinished, and return at the first; at most this long. Without it, the sample
  returns at once. A wait that begins before any run has the step (no state folder, no
  run, or none that means to run it) waits for one to begin, looking five times a second,
  for the same time at most: nothing recorded says how long a run takes to begin, so the
  reader's own time is the only bound. It says how much of the wait that was
  (`run_awaited_ms`). When the time is up with none, it fails and says how long it waited
  and what was there instead: that the folder or its runs do not exist, or how many runs
  there are, the newest with its command, when it started and whether its process is still
  running, and the steps the newest twenty mean to run; so a wrong folder, a wrong name, a
  run that never began and one that began without the step read differently. A wait on a
  run named with `--run` ends at once when that run has said what it is, does not mean to
  run the step, and its process is gone. A run that is beginning (it has written
  `beginning.json` and not yet `run.json`) is the run read, before an earlier run that has
  the step: the step is `not started` and the first line says the run is beginning. The
  wait then ends as `gone` if that run's process ends first, saying why it stopped; fails
  at once if the run goes on to say what it runs and that is not this step; and ends on
  silence (`beginning_overdue`) when it has been beginning for more than twice the longest
  the newest twenty recorded runs took to, and no less than ten seconds. A wait on a
  running step also ends on silence, when the check's recorded
  runs in this state folder say it is past what is normal: its command has run longer than
  half again the longest of them and five seconds (`overdue`), has added nothing to its
  log for twice the longest silence any of them measured (`quiet`), or has sent no event
  for twice the longest any of them went between two events, where their command sent any
  (`eventless`), the last two no less than ten seconds. And where its command says when
  each test starts and ends, on one test: it has run longer than twice the longest that
  test took in those runs, and no less than ten seconds (`test_overdue`, which names the
  test and is looked for first). The runs compared with are the
  newest twenty that ran the command and passed;
  each earlier wake of this step on silence doubles the thresholds; and with no such run
  the wait ends only on the rest, and says so.

Before the JSON, on standard error, it says in one line what it read: the check, the run
chosen for it, and the step's state there (`not started`, `running`, `ended (STATE)`, or
`reused:` with the run whose pass stands in); `--report` says the same line. A step that
ended a minute or more before the read says how long before (`ended (STATE) 3 h before
this read`): without `--run` a sample reads the newest run that has the step, and a
reader that looks before its own run has begun is shown an earlier run's. Where the
step's command said its tests, the line goes on: how many are running and the one running
longest, with for how long, or, the step being over, which never finished. Last, what the
step used of the machine, or has so far.

It prints `run`, `check`, `tests` (where the step's command said its tests, else null: how
many `ended`, which `failed`, how many test events were `unread` as one, and the tests
that started and have not ended, as `running`, each with its `name` and `running_ms`,
longest first, while the step runs, or as `unfinished`, their names, once it is over),
`step` (`not started`, `running`, `ended` or `reused`), `reused`
(for a reused step: the `run` that made its pass, the `pass`, when that run's step `ended`,
`said`, the sentence that nothing ran in this run and where the evidence is, and `events`,
that run's events, each with `from_run`, when its log is on this machine; otherwise null),
`running` (true while the step has no record of its end and was not reused), `state`
(the step record's), `woke` (`now`, `reused`, `event`, `end`, `gone`, `silence` or `time`),
`wake` (for `silence`: the `reason`, `test_overdue`, `overdue`, `quiet`, `eventless` or
`beginning_overdue`; for
`test_overdue`, the `test`; `observed_ms`; `threshold_ms`;
and `from`, where the threshold came from, in words), `policy` (for a wait: what its
silence was compared with, or `none: …` and why with nothing), `waited_ms`,
`run_awaited_ms` (for a wait: how much of that went before any run had the step),
`run_beginning` (whether the run has not yet said what it runs), `run_stopped` (why the
run ended with no report, when it did), `at`
(when it read), `ended_at` (when the step ended, from its record), `usage` (what its
command used of the machine, as `output.usage` of its record has it once it has ended;
while it runs, the newest line of its history, with `at` and `seconds`, how long it had
run; null before its first second, and for a step whose command did not run), `log`,
`log_bytes`, `log_events` (all events so far), `events` (each chosen: `index`, its place
among the step's events from 1; `at`, when it happened; `log_bytes`, how much of the log
there was then; `by`, `provable` or `command`; and `event`, or `unreadable`),
`tail` and `record`, the sample record it wrote. Exit 0 when it read the step, 1 when there
is none to read.

With `--report`, it takes no sample and says how well the step was looked at, from its
events and the samples taken of it, as JSON. A reused step is not scored, since nothing ran to be
watched: it gives `run`, `check`, `step` (`reused`), `state`, `scored` (false), `why`
(`nothing ran in this run; reused from run RUN at TIME`), `reused` as a sample gives it,
and how many `samples` were taken. Any other gives `scored` (true), `run`, `check`, `step`, `state`, `samples`, `events`;
`recall`, of the events of the kinds any sample asked for (`wanted`), how many some sample
returned (`seen`) and which none did (`missed`: `index`, `kind`); `precision`, of the
`samples`, how many returned an event or the step's end or its run's end (`useful`), and the
records of those that did not (`empty`); `staleness`, for each event seen, when it
happened (`at`), the sample that first returned it (`seen_by`) and when that read
(`seen_at`), and how long the event waited to be seen, the one time less the other
(`staleness_ms`); the largest of those, `staleness_ms_max`; and `wakes`, each sample that woke on
silence (`sample`, `reason`, `observed_ms`, `threshold_ms`, `from`), judged by what became
of the step: `found` is false when the step then passed (it was slow, and the threshold
early) and true when it ended any other way or has not ended, with `then` saying which. A
wake that found counts among `precision`'s `useful`.

### The event tools: `provable-event KIND [NAME=TEXT | NAME:=JSON] ...`, `provable-nextest-events -- COMMAND ...`

Two small programs that send events for what cannot send its own, built as a package of
their own (`provable.lib.eventTools pkgs`, under Nix helpers) and no part of the `provable`
command. A check's command reaches them as it reaches any tool: the package in the shell
the check uses, or the program named by its store path.

`provable-event` sends one event on the channel the calling process was given
(`PROVABLE_EVENTS`): for a script, which has words and no types. The event is an object
with `kind` KIND and a field for each word after it: `NAME=TEXT` is that text, whatever it
looks like; `NAME:=JSON` is a JSON value (a number, `true`, a list, an object).

```
provable-event progress done:=3 of:=10
provable-event phase name=linking
```

It says when the event happened and, when its standard output is the step's log, how much
of that output there was, so the event has its place among what the command printed. With
no channel it sends nothing, so a script runs the same by hand. Exit 0 when the event was
sent or there is no channel, 2 when it could not be made from the words (a word that is not
`NAME=…`, JSON that does not parse, a name given twice or `kind`) or the channel could not
be added to.

A kind whose type it knows is read into that type, and refused when it is no value of it,
channel or not: today a test's result (`test`, `tests`, as `provable-nextest-events` sends
them) and a measurement's reading (`measure`: `name`, the measure's name, the same in every
run; `value`, a number; `unit`, optionally, for a reader: `provable-event measure
name=wakeups_per_second value=6.4 unit=/s`), which is what a claim that a measure moves is
judged by (`Measure:`, under `provable admit --only-judge`), so `provable-event test name=adds outcome=exploded` ends with 2 and `unknown variant
'exploded', expected one of 'passed', 'failed', 'ignored'`. For such a kind `NAME=3` is the
number where the type wants a number. Any other kind is sent as the words say. A project
holds its own kinds to its own type with a sender of its own: a Rust program whose whole
`main` is `provable_events::sender::<E>()`, for an enum `E` of its events, takes the same
arguments and reads them into `E`.

`provable-nextest-events` runs a cargo-nextest command that reports on its standard output
as libtest does in JSON (nextest's `libtest-json-plus` message format, which is what this
program reads; another runner's results would be sent by a program of its own, as the same
kinds of event), and sends each
start and result as it is reported: `{"kind": "test_started", "name": NAME}` when a test
starts, `{"kind": "test", "name": NAME, "outcome": "passed" | "failed" |
"ignored", "seconds": SECONDS}` when it ends, and `{"kind": "tests", "binary": BINARY,
"passed": N, "failed": N, "ignored": N, "seconds": SECONDS}` when a binary's tests have all
ended. What the command prints there that is not its report is passed on; its standard
error is its own. With no channel it sends nothing; a channel that cannot be added to is
said once and the run goes on. It ends with the command's status, 1 when a signal ended it,
2 when the command could not be run. `provable.lib.cargo` runs each test binary under it,
so `provable sample tests.<binary> --kind test --wait SECONDS` returns when a test ends, a
sample says which tests are running and for how long, a wait ends on one that has run too
long, by name, and a step that did not pass names the tests that failed and the ones that
never finished, in its cause (`details.tests`: `failed`, `unfinished`) and in a gate's
answer to another machine.

### `provable gate [--flake DIR] [--remote REMOTE] [--branch BRANCH] [--target TARGET] [--wait SECONDS] [--input INPUT [--channel TARGET] [--signed-by KEY ...]] ...`

One turn of a repository's gate: everything the repository starts of itself, done once, in
this order.

1. **Each input named is taken** (`provable take INPUT TARGET`, with the branch, the remote,
   the input's channel and its keys): a channel that has not moved is one question of the
   remote and nothing else.
2. **What is due is proved** (`provable prove --due`): the checks that run of themselves
   and whose time has come.
3. **What the branch brings is admitted** (`provable admit --due`): each target of the
   repository that judges the branch (`on.branch`), at the commit the branch names now. A
   take in step 1 may have moved it.

It is what the job of a machine that gates the repository runs (`provable.gate.<name>`,
below), and what a person types in a checkout to do whatever the repository is waiting
for. Each part is the command of its own name, started by this one, and says what it does
as it does when typed. A part that cannot be done does not stop those after it: the turn
says which (`provable gate: provable take INPUT could not be done (exit N)`) and goes on.

Exit status: 0 when every part was done or had nothing to do; 1 when a take is held, a
check that was due did not pass or a target was not admitted, which the repository's
records explain; 2 when a part could not be tried at all, or the command was given
wrongly.

| Option | Default | Meaning |
|---|---|---|
| `--flake DIR` | `.` | The repository's checkout. |
| `--remote REMOTE` | `origin` | The Git remote that has the branch. |
| `--branch BRANCH` | `main` | The branch the gate is of: a take moves the lock on it, and the targets that judge it are admitted at what it names. |
| `--target TARGET` | `main` | The repository's own target, which a commit that moves the lock is admitted to. |
| `--wait SECONDS` | each command's own | How long a take's gate and an admission wait for what a machine of another system must make. |
| `--input INPUT` | none | A flake input to take. Repeatable; `--channel` and `--signed-by` after it say of that input. With none, nothing is taken. |
| `--channel TARGET` | `main` | The input's target, whose channel is asked. |
| `--signed-by KEY` | none | A key the input's channel commit must be signed by. Repeatable. |

### `provable deploy want|run|verify|status|wait|approve|bless|confirm|revoke NAME …`

A machine's deployments. The machine's configuration declares them and its jobs run `want`
and `run` (Modules, below); `status`, `wait` and `run` are also for an operator or a script, so
whatever depends on a deployment can confirm it first. A deployment's state is under
`~/.local/state/provable-deploy/<NAME>/` (from `HOME`), where `want` is its one writer of what
is wanted.

The deploy command (`--command`) is called with the wanted store path as its one argument.
Its exit status is its answer: 0 deployed everywhere it runs (its places), 75 not yet (a place
out of reach, an application that must not be interrupted now), anything else failed. It may
write a JSON value describing each place to the file `PROVABLE_DEPLOY_REPORT` names; the record
keeps it. An object there with a `reason` string says, in words for a person, why it did
what it did (why not yet, say): `provable status` shows it for a deployment that waits. It
must be safe to run again.

A deployment may also have a verify command (`--verify`), the first slice of the design's
Qualify: it proves a deployed path by looking at each place. It is called as the deploy
command is, with the same time limit, and its exit status is its answer: 0 every place runs
the path (it qualifies), 75 it cannot tell now, anything else some place does not. It may
write what each place runs to the file `PROVABLE_QUALIFY_REPORT` names. It must change
nothing. provable records its answer and undoes nothing when it fails. With
`--verify-detached` it is started by the machine's service manager, apart from provable's
processes, as a `detached` check's command is: on macOS a job of the user's launchd
(`provable.deploy.<name>.<run>`), the command itself, in the deployment's folder (`~/.local/state/provable-deploy/<name>`) with
only the variables above and what launchd gives every job of the user's, never the caller's, its standard input `/dev/null`, writing to the step's log, and its exit status read from launchd; its time up,
the job is removed. Its standard error is not counted apart. The command itself must be the system's (a `/bin/sh` script), since a program from the Nix store between launchd and what observes the machine hides it as provable does. On another system the verify
fails, saying why.

A deploy command that will not act on its own (it would change something a person should
see first) **holds**: it exits 77 and writes, in the file `PROVABLE_DEPLOY_REPORT` names, a
JSON object with a `held` member: `id`, exactly what it would do, as only it can read (1 to
200 letters, digits or `. _ : -`); `summary`, one line for a person (kept to 400 bytes); and
optionally `scope`, the bounds it judged that against (as an `id`), with `within_scope`,
whether it is within them. Exit 77 without that is failed. The deployment is then held: not
pending, not done, and the agent does not call the command again until something authorizes
that id (a run by hand does call it, and the command says afresh what it would do). What
authorizes it is an approval of that id, or a blessing of that `scope` when the command
said `within_scope` and someone confirmed the id; each signed by an `mldsa65` key the
deployment pins (`--approved-by`), unexpired when the command is started, and not revoked.
The next run then calls the command with `PROVABLE_DEPLOY_APPROVED` set to the id. The
command must work out again what it would do and act only if that still has the id;
otherwise it holds for the new one. Holding for the very id it was given is failed.

| Invocation | Does |
|---|---|
| `provable deploy want NAME [--repository DIR] --target TARGET --commit COMMIT --path PATH --command PROGRAM [--verify PROGRAM [--verify-detached]] [--qualified-authority NAME] [--routes FILE] [--qualified-remote REMOTE] [--approved-by KEY ...] [--approve-authority NAME] [--service NAME] [--from STORE] [--cache-authority NAME] [--log FILE] [--timeout SECONDS] [--retry-interval SECONDS]` | Records what a switch wants (with `--from`, also the Nix store the path is fetched from, a binary cache: `run` then brings the path into this machine's store when it is not there, with Nix checking it against the keys the machine trusts, and holds it by a root of the garbage collector's in the deployment's folder, before the command is called; with `--cache-authority`, the store is read as that authority, as the routes file `--routes` names has it, given to the one copy and no longer; a path that cannot be fetched is not yet, with the command not called. Without it the path is expected to be here, brought by whatever wants it; with `--service`, also the service of the machine the deployment replaces, by the name the machine declares it under: `run` then holds its turn, stops it, calls the command, starts it and asks its health, and puts back the path deployed before when it does not come back healthy): the store path, the channel's admitted commit that offered it, the repository and target of that channel, the command, the verify command if any, the authority whose key signs what it qualifies (`--qualified-authority`, as the routes file `--routes` names has it, or what `PROVABLE_AUTHORITIES` holds or names: a key the hardware holds, a sealed SSH key, or one in a file) and the remote that is pushed to (`--qualified-remote`) if any, the keys that may approve what the command holds (`--approved-by`, each `mldsa65 <base64>`) and the authority whose key signs an approval made on this machine (`--approve-authority`), the agent's log, how long either command may run (default 3600 seconds), and how long the agent leaves between attempts (`--retry-interval`; none: no pause). Marks the deployment pending only when the path or the command changed, before the new want is written, so `status` never says done in between; a newer commit offering the same path is recorded and deploys nothing. A changed path or command also ends a hold, which was for the ones wanted then. |
| `provable deploy want NAME --channel URL --target TARGET --offer OFFER --system SYSTEM [--signed-by KEY ...] --command PROGRAM […]` | As above, with what is wanted read from a channel and not told: it takes every other option of `want` but `--commit` and `--path`. It asks the Git repository `URL` what `refs/provable/channel/TARGET` names, and wants the path the record there offers `SYSTEM` as `OFFER`, for the admitted commit the record names; fetched, when it is not here, from `--from` or else from the binary cache the record names for it. The channel's commit is accepted only when it carries the signatures `--signed-by` pins (an SSH public key: one of them signed the commit; a co-signing key, `mldsa65 …`: one of them co-signed its record and flake; none: any commit is accepted) and comes after the commit last accepted, by Git's history and, where both hold a co-signature, by its count of the channel's moves. One that is not accepted changes nothing that is wanted, exits 1, and leaves its reason in the deployment's folder (`refused`), which `status` and `wait` give; so does a channel that offers the system no such offer, saying what it offers. No channel published yet is said and is no failure. What was accepted is kept in `channel.git` in the deployment's folder. |
| `provable deploy run NAME [--force] [--agent]` | Converges: calls the command with the wanted path, unless it is deployed and nothing is pending (`--force`: call it anyway, after a place was reset). A path fetched (`--from`) whose channel record names what it holds (`nar_hash`) is deployed only when this machine's store records that hash for it: otherwise the attempt is failed, the command is not called, and its output says both hashes. The command runs as a check's command does, in its own process group: past its timeout every process of it is stopped and the attempt is failed (`stopped: timed_out`). Exit 0 marks it deployed; otherwise it stays pending. One run of a deployment at a time. A record is written only when the outcome for the wanted path changes (see Files), so retries do not add records. It first cuts the log over 1 MiB to its newest half (a log that cannot be cut is reported, not fatal). `--agent` is how the launchd agent runs it: it first waits until the next attempt is due (`--retry-interval` seconds after the last one ended, when that one was for the path and command still wanted and did not succeed; a new want ends the wait), prints only when a record is written, and exits 0. Its standard output is the deployment's log; a run without `--agent` (by hand, or by a configuration's activation) says what it did on its own standard output and appends the same to that log, so the log holds every run. For a deployment that replaces a service, the line that says what became of the service ends with how long each part took (`stop`, `command`, `start`, `health`). When the path is deployed at its end, whether it called the command or found it deployed, it then does what `qualify` does; its exit status still says only whether the path is deployed. A held deployment: when something authorizes the held id, the command is called with `PROVABLE_DEPLOY_APPROVED`; when nothing does, `--agent` does not call it (and says nothing), and a run by hand calls it without. |
| `provable deploy approve NAME --id ID [--for SECONDS] [--authority NAME] [--routes FILE]` | Approves what the deployment is held for. `--id` must be the id held now; otherwise it is refused, saying what is held. It signs the deployment's name and target, the wanted store path, the id and the times it is signed and ends (`--for`, at most and by default 86400 seconds) with the key of `--authority` (default: the deployment's `--approve-authority`), which must be an `mldsa65` key the machine's hardware holds, as the routes file has it (`--routes`, default the deployment's, then what `PROVABLE_AUTHORITIES` holds or names), and one of the deployment's `--approved-by`. Writes the approval (see Files) and marks the deployment pending, so its agent runs. |
| `provable deploy bless NAME --scope SCOPE [--for SECONDS] [--authority NAME] [--routes FILE]` | Blesses whatever the deployment's command says is within the scope `SCOPE`, signed as an approval is, for `--for` seconds (at most and by default 604800, seven days). A blessing covers a held id only when the command reported that `scope` with `within_scope` true and the id was confirmed. |
| `provable deploy confirm NAME --id ID [--by WHO]` | Records that someone looked at what the held id would do: `--by` (default the `USER` variable), and when. Not signed: by itself it authorizes nothing, and with a blessing it is what lets the held id through. `--id` must be the id held now. |
| `provable deploy revoke NAME [--by WHO]` | Voids every approval and blessing of the deployment signed so far (to the second). Not signed, since it only takes authority away. |
| `provable deploy verify NAME [--agent]` | Calls the verify command with the wanted path, when one is declared and that path is deployed; otherwise it says why not. It calls it every time, since a place can change after it was proven, and writes a record only when the answer for the path changes (see Files). Never while the deploy command runs. `--agent`: print only when a record is written, and exit 0. |
| `provable deploy status NAME` | One JSON line: `name`, `wanted` (what `want` recorded), `deployed` (`path`, `commit`, `record`), `pending`, `attempts` (the current run of identical outcomes: `path`, `command`, `commit`, `outcome`, `exit`, `attempts`, `first_attempt`, `last_attempt`, `record`), `done`: the wanted path is deployed and nothing is pending, `qualification` (what the verify command last said: `path`, `commit`, `command`, `outcome`, `exit`, `attempts`, `first_attempt`, `last_attempt`, `record`), `qualified`: `done`, and that last answer was for the wanted path and was `qualified`, and `held`, when the command holds for what is wanted now: `id`, `summary`, `scope`, `within_scope`, `path`, `command`, `commit`, `since`, `record`, `by` (what authorizes it: `kind`, `token`, `key`, `expires`, `confirmation`, `confirmed_by`; none when nothing does) and `not` (why each unexpired, unrevoked approval or blessing does not, or why none can). A held deployment is not `done`. And `turn`, when the deployment replaces a service whose turn another holds now: `label`, `holder` (`pid`, `purpose`, `since`, as the lock file says) or `error`. |
| `provable deploy wait NAME [--commit COMMIT] [--qualified] [--timeout SECONDS]` | Returns once the wanted path is deployed; with `--qualified`, once it is also qualified, ending early when the verify command failed for it or none is declared, and waiting on while it cannot tell. With `--commit`, once what is wanted comes from that commit or a later one (Git, in the channel's repository) and is deployed; for a deployment with no repository on the machine, once what is wanted comes from exactly that commit. It ends early when the command failed for the wanted path, when the command holds and nothing authorizes what it holds (saying the id, the summary and the command that approves it), or, with `--commit`, when what the deployment's channel names is not accepted (`refused`). `--timeout` defaults to 900 seconds. |

Exit status: `run` 0 when deployed (or nothing is wanted), 1 when not yet, held or failed, and with
`--agent` always 0; `approve`, `bless`, `confirm` and `revoke` 0 when their record was written; `qualify` 0 when it qualifies, 1 when not (or nothing was verified), and
with `--agent` always 0; `status` and `wait` 0 when deployed (`wait --qualified`: and
qualified), 1 when not; every `deploy` 2 when it could not be done (no `HOME`, a bad name or
option, an unreadable state file, a state folder a newer provable wrote).

`-h` and `--help` print the usage of every command.

### `provable authority seal|make-key [--helper PROGRAM] [--algorithm NAME [--presence]] --out FILE`, `provable authority with NAME [--routes FILE] -- COMMAND ...`, `provable authority audit [--routes FILE] [--flake DIR] [--state DIR] [--check]`, `provable authority jwk NAME [--routes FILE]`, `provable authority sync --machine NAME [--keys-only] [--flake DIR] [--routes FILE]`, `provable authority endorse NAME --by AUTHORITY [--flake DIR] [--routes FILE]`

Makes what a route keeps on this machine (see The routes file), with the machine's helper
program: `--helper`, or the `helper` of the routes file `PROVABLE_AUTHORITIES` names.

| Word | Does |
|---|---|
| `seal` | Seals the secret on standard input to this machine's hardware and writes the sealed box to `--out`. |
| `make-key` | Makes a key the hardware holds, writes its handle to `--out`, and prints its SSH public key line (for `channelKeys` and `signedBy`). With `--algorithm mldsa65`, an ML-DSA-65 key, which co-signs a channel (`channelCosigner`); its public key line is `mldsa65 <base64>`. A Secure Enclave holds such a key itself (from macOS 26). A TPM 2.0 has no such algorithm: `tpm-key` makes the key with OpenSSL and keeps it sealed to the TPM, opened for each signature. With `--presence` too, a key that signs only once its holder is present, at each signature: a Secure Enclave key that asks for Touch ID (any finger enrolled, then or later), the prompt saying what the signature approves, which the system writes after the program's name (`provable-key is trying to approve <id> for deployment <name> (<target>)`, or `… to bless <scope> …`); its handle begins `mldsa65-presence:`, and its public key line is as any ML-DSA-65 key's. Pinned as a deployment's `approvedBy`, it makes an approval something no process in the holder's account can sign alone. `tpm-key` makes no such key and says so. |

`--out` is a new file that only its owner can read; one that is there is not written over.
The last line printed is the route's `form` and `source` as JSON, to put in the routes file
under the authority's name with its `domain` and `parent`. The secret itself is written
nowhere but into the box. Exit status: 0 when the file was made, 2 when not.

`with` runs `COMMAND` as the authority `NAME`, as the machine's routes have it (`--routes`,
or what `PROVABLE_AUTHORITIES` holds or names): the command gets it as its only credentials
for an S3-compatible store, as provable's own calls to a binary cache do, and a sealed
secret is there for as long as the command runs. A deployment that asks a channel fetches its path this
way (`cacheAuthority`). Exit status: the command's, or 2 when the authority is not had.

`audit` reports what this machine can act as, beside what the flake asks for and what its
records say was used, and changes nothing. Its routes are `--routes`, or what
`PROVABLE_AUTHORITIES` holds or names; the flake is `--flake` (default `.`), and the steps
read are those under `--state` (default `<flake>/.provable`). It prints:

- each authority the machine has a route for: its form, the algorithm it signs with where
  that can be told (a hardware key's own type, asked of the helper for the key's public half
  only; for another form what its use says: a build's signing key is a Nix key, Ed25519),
  its domain and chain, what in the flake names it (`provable.binaryCache.readAuthority`,
  `writeAuthority`, `signAuthority`, a target's `channelAuthority`), and when it was last
  used: by the newest step whose record names it, or, for a channel's authority, by the
  channel's newest commit when its key signed that;
- each key the flake pins (`channelKeys`, `binaryCache.publicKeys`): its algorithm, and the
  hardware key of this machine that it is, if one is. A sealed key is not opened to compare;
- for each pinned key, where its algorithm stands against a quantum computer
  (`post-quantum`, `quantum-vulnerable`, `unknown`), and among the findings the next step
  of each list's migration: with only vulnerable keys pinned, to pin a post-quantum key
  beside them (for a channel `ssh-mldsa44-ed25519`, which OpenSSH 10.6 and later make and
  verify) or, where nothing can replace them yet (a build's key: Nix signs with Ed25519
  alone), to wait, saying why; with both pinned, to sign with the new one and then drop
  the others; with only post-quantum keys, nothing;
- findings, one line each: an authority that cannot be had and why, a key in a file, a
  route nothing in this flake names, an authority the flake names that the machine has no
  route for, a channel's hardware signer whose public key is in no `channelKeys`, and a
  variable set in the environment through which a family of tools would find credentials
  no route names.

`jwk` prints the public half of the hardware key the authority `NAME` is, as a set of one
JSON Web Key (`{"keys": [...]}`, P-256, with the `kid` its tokens name): what a vault's
provider is given once, to know this machine's tokens by (The routes file, the `vault`
form). Exit status: 0, or 2 when the authority is not a hardware key this machine has.

Its last line counts the findings that are a mechanism still in use which has a
replacement that is built: a key in a file, pinned keys with a step of their migration
left (not those waiting on a replacement nobody has built), and a channel that pins no
key at all, which is published unsigned. With `--check` the
command exits 1 while there is any. That is the question refusal waits on: a system where
`--check` passes for every flake uses nothing that a provable which refuses the
replaceable would refuse.

It knows one flake: a route another project on the machine uses is reported as named by
nothing here. Exit status: 0 when the report was made, whatever it found; 2 when it could
not be (the routes or the flake could not be read). With `--check`: 1 when a replaceable mechanism is still in use.

**Declared authorities.** A flake may declare the keys its trust rests on
(`provable.authorities`, Nix helpers), and keep their public keys beside it in
`authorities.lock` (Files), from which its pins are read (`lib.pin`).
- `sync`: for each authority declared as held by `--machine` (the name the declarations
  give this machine), makes its key where this machine's routes say it is kept
  (`--routes`, else `PROVABLE_AUTHORITIES`; a `hardware` route), when nothing is there,
  of the declared algorithm and asking for its holder's presence when declared so; and
  puts its public key in the flake's lock (`--flake`, the current folder by default). One
  already there is adopted; one whose key differs from the lock's, or which asks for its
  holder otherwise than declared, is said and the lock left as it is. Prints, for each,
  `made`, `adopted`, `unchanged` or `differs`, and its public key line. Commit the lock as
  any file; a new key in it is not trusted until it is endorsed. With `--keys-only` the lock
  is left as it is: missing keys are made, and one here that the lock does not have is said
  as `unlocked`. That is what a machine's activation may run unattended: making a key is the
  machine's, and putting it in the lock is a commit someone endorses. Exit status: 0; 1 when one
  differs; 2 when it could not be done (an authority held here that the routes do not name,
  no helper).
- `endorse NAME --by AUTHORITY`: signs that NAME's entry in the lock is trusted, with the
  key of `AUTHORITY` as this machine's routes have it, which the lock must have as one that
  asks for its holder (`mldsa65`, `presence`); the prompt says `trust <key> as NAME, held by
  <holder>`. The endorsement is written into NAME's entry. A target that requires its
  authorities (`provable.targets.<name>.authorities`) admits a lock whose new or replaced
  keys each carry one, from a key its parent's lock trusted. Exit status: 0 when written, 2
  when not.

### `provable mark new|plant|list|scan [--marks DIR] [--planted WORDS] [FILE ...]`

Marked data (see the design, Marked data): a marker is a random string of one shape,
`pvmark_` and twenty-six characters of `a`–`z` and `2`–`7`, planted where nothing a flake
declares should consume it. A step's log and events are scanned for any when its command
ends, and its record says what was scanned and which were in it (`output.marks`, under
Files); `provable show evidence` says the same of the passes it reads. These commands make
markers and look for them by hand.

| Command | What it does |
|---|---|
| `provable mark new [--planted WORDS]` | Prints a new marker, for a person to plant where a command cannot (a variable of their shell, a line of a file that exists), and writes down its hash with where they say it goes. The marker is printed once and kept nowhere. |
| `provable mark plant [--planted WORDS] FILE` | Makes `FILE`, which must not exist, holding a new marker, and writes down its hash, the file, and where it is said to be (the file's path, without `--planted`). |
| `provable mark list` | Each marker written down: the start of its hash, when, where, and for one planted in a file whether the file still holds it. |
| `provable mark scan FILE ...` | Looks through each file and prints, as JSON, what was `scanned`, how many `bytes`, each marker `seen` (`marker`, its hash; `in`, the file; `line`; `byte`; and `planted`, where this machine wrote down that it was planted, or null) and what was `unread`. Exit 0 when none was seen, 1 when one was, 2 when a file could not be read. |

- `--marks DIR`: where markers are written down. Default `$HOME/.local/state/provable-marks`.
- `--planted WORDS`: where the marker is planted, in the planter's words.

### `provable machine hint send HOST:PORT ...`, `provable machine hint drain`

Being told to look. `send` connects to each address, prints what
became of each hint, and exits 0 when all were delivered, 1 otherwise. `drain` is for a
machine whose service manager owns the socket and starts the machine's look (`provable-look`) on a connection
(the modules' `provable.hint.listen`): it takes every hint waiting on the listening socket
it was started with as its standard input, closes each, says how many when there were
any, and exits 0; a standard input that is no listening socket has none. A hint is the
connection alone: it carries no data and no credential, so what listens should be
reachable only by machines trusted to make this one look (a private network's address).
What is then done is what the interval does: a ref is read, and only what a named key
signed is acted on.

### `provable machine request --repository DIR --target TARGET --at COMMIT [--signed-by KEY ...]`

Whether the request `COMMIT`, on `refs/provable/wanted/TARGET` in the Git repository `DIR`,
was asked by a key named for it, as a machine that proves for a gate elsewhere checks it
before building (`nix/prove.nix`): its commit signed by one of the SSH keys among
`--signed-by`; where a co-signing key (`mldsa65 …`) is among them, `wanted.sig` that key's
co-signature over its record; and its record naming `TARGET` and the request's parent. It
prints that parent, the commit to build, and exits 0; otherwise it says why and exits 1.
With no SSH key among `--signed-by`, nothing is accepted.

### `provable machine turn NAME [--asked] [--holds NAME ...] [--capacity COUNT] [--interval SECONDS] [--turns DIR] -- COMMAND ...`

Runs `COMMAND` when it is the job `NAME`'s turn among the machine's jobs, and says why not
when it is not. A machine's jobs (a build for a gate elsewhere, each take, each run of
what is due) are separate programs, each started on its own interval by the machine's
service manager, and each asks here before its work: the modules' programs do, and nobody
types it. The answer is the one schedule's (`crate::schedule`), over every job that wants a
turn, those running and the capacity:

- at most `--capacity` jobs run at a time;
- a job another machine waits for (`--asked`) goes before one nobody waits for, and among
  each the one that has wanted a turn longest goes first;
- a job that wants a turn counts toward the capacity of those after it, so a place that
  comes free is kept for the first in that order;
- two jobs that hold the same thing (`--holds`, and a job's own name) never run at once.

Exit status: the command's own when it ran; 75 when it is not the job's turn, with the
reason on standard error (the job asks again at its next interval, and nothing waits in a
process); 2 when the folder could not be used or the command could not be started.

| Option | Default | Meaning |
|---|---|---|
| `--asked` | off | The job does what another machine was told is taken: it goes before every job that is not. |
| `--holds NAME` | none | Something the job holds alone while it runs, such as a checkout's folder. Repeatable. |
| `--capacity COUNT` | `2` | How many jobs the machine runs at a time (the modules' `provable.capacity`). |
| `--interval SECONDS` | `60` | How long until the job asks again. One that wanted a turn and has not asked for twice that long no longer wants one, and no place is kept for it. |
| `--turns DIR` | `$XDG_STATE_HOME/provable-turns`, else `~/.local/state/provable-turns` | The machine's folder of turns (Files). |

### `provable machine service restart launchd LABEL --plist FILE [--installed FILE] [--domain DOMAIN] [--running] [--settle SECONDS] [--if-running] [--program PATH] [--within SECONDS] [-- COMMAND ...]`, `provable machine service remove launchd LABEL [--installed FILE] [--domain DOMAIN] [--within SECONDS]`, `provable machine service stop launchd LABEL [--domain DOMAIN] [--program PATH] [--within SECONDS] [--holding]`

Brings a long-lived program to what is declared of it, in stages that are each confirmed,
so that no project writes the stop, the swap and the start itself. A stage that does not
get there in its time ends the command with status 1, saying which stage (`stop`, `swap`,
`start`, `confirm`) and why; nothing is carried on past it. One restart of a label runs at
a time: a second waits for the first (`<state>/provable-service/<LABEL>.lock`, where
`<state>` is `XDG_STATE_HOME` or `~/.local/state`).

`restart launchd`:
1. **Stop**, when `FILE` differs from the installed property list or a `COMMAND` is given,
   and launchd has the agent: it is unloaded, and waited for until launchd no longer has
   it. With `--program`, any process that runs that program and that the agent did not
   start (one a person opened) is then asked to end and waited for too: the agent's stop
   does not reach it, and what is swapped would be swapped under it.
2. **Swap**: the installed list is replaced whole, kept as `FILE` is (who may read and
   write it); then `COMMAND` runs, with nothing running the agent. It is what replaces the
   program the agent runs, which must not be swapped under it. A `COMMAND` that fails
   leaves the agent stopped, and that is said.
3. **Start**: an agent that was stopped, or was found unloaded, is loaded; one whose list
   is the same and that was not stopped is restarted in place (`kickstart -k`).
4. **Confirm**: launchd has the agent. With `--running`, it runs as a process that is not
   the one from before, and is still that process `--settle` seconds later: a program that
   starts and exits at once, because a copy of it already runs outside the agent, was
   started and restarted nothing, and the failure says what launchd last said of it.

It prints what it did, the process before and now, and how long each stage took.

`stop launchd`: the agent is unloaded and waited for, a copy of `--program` running
outside it is ended and waited for, and it is left stopped, its property list where it
is; `restart` starts it again. It is what stops a service a check borrows.

`remove launchd`: the agent is unloaded, waited for, and its installed property list
removed; when neither was there it says there was nothing to take away.

| Option | Default | Meaning |
|---|---|---|
| `--plist FILE` | | The property list the agent should be loaded from, as it was made. |
| `--installed FILE` | `~/Library/LaunchAgents/<LABEL>.plist` | Where the property list the agent is loaded from is kept. |
| `--domain DOMAIN` | `gui/<this user's id>` | The launchd domain the agent is loaded into. |
| `--running` | off | The agent should be running once started: a program that stays. Without it, an agent that is loaded is confirmed, since one that is started when something asks, or does its work and exits, has no process to show. |
| `--settle SECONDS` | `2` | With `--running`: how long after it starts the agent must still be running as the process it started as. |
| `--program PATH` | | The program the agent runs, by its place. A stop then also ends a copy of it running outside the agent, and with `--running` the confirm fails when another process runs it beside the agent's. A copy is a process of that program started with no arguments, as opening an application starts it; the same program started with arguments (a command of its own, run from a terminal) is no copy, and is left running. |
| `--if-running` | off | Leave alone an agent that is loaded, whose list is the same, and that is not running: one an interval or a socket starts is not started for having a new program to start. |
| `-- COMMAND ...` | | Run the command while the agent is stopped. |
| `--within SECONDS` | `30` | How long each stage may take. |
| `--holding` | off | Whoever calls already holds the service's turn, so the command does not wait for it: for the stop and start commands a machine declares for a service, which provable runs while a check that borrowed the service holds its turn. |

Exit status: 0 done and confirmed, 1 a stage did not get there, 2 when the command line
is wrong or the label's lock cannot be had.

## Environment variables

provable reads few variables and sets as few as it can. Anything not listed here is neither
read nor set by provable itself; the `nix` it runs reads its own (`NIX_*`) from provable's
environment.

### Read by provable

| Variable | Meaning |
|---|---|
| `PROVABLE_SHELL` | The shell this session loaded, as `provable shell-env` wrote it: `<store path> <flake directory>#<attribute>`. `prove` and `run` warn when that attribute now evaluates to another path. Unset or malformed: no warning. |
| `PROVABLE_SHELL_BEFORE` | What the session had before `provable shell-env --within` loaded a shell into it: a JSON object of each variable the shell set and the value it had, `null` for none. A prompt puts these back on leaving the project or before loading a changed shell, and replaces or removes only a shell that has it. It is a variable so that a shell started from the session can do the same; `--within` sets it and nothing else does. |
| `PROVABLE_BINARY_CACHE` | Unset or empty: the machine's file says (`binary_cache`). This machine's binary cache for `build` and `admit` when `--binary-cache` is not given: a Nix store URL, over the flake's `provable.binaryCache.url`. It names where the cache is and nothing else: a URL that carries a `secret-key`, as Nix store URLs may, is refused, since the key that signs is the flake's `signAuthority`, had by a route. Unset or empty: none. |
| `XDG_CACHE_HOME` | The cache folder's parent, when set and not empty. |
| `HOME` | The cache folder's parent (`$HOME/.cache`) when `XDG_CACHE_HOME` is not set. `provable deploy` keeps its state under `$HOME/.local/state/provable-deploy`. |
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

| Variable | Meaning |
|---|---|
| `PROVABLE_DEPLOY_REPORT` | A file the command may write one JSON value to, describing each place (for example `{"phone-1": "installed 42"}`); `provable deploy run` keeps it in the record as `places` and removes the file. A command that exits 77 names there what it holds, under `held` (see `provable deploy`). |
| `PROVABLE_DEPLOY_APPROVED` | Set only when the deployment is held and something authorizes what it holds: the held `id`. The command acts only if what it would do now has that id. Removed from the environment otherwise, so one the caller set does not reach the command. |
| `PROVABLE_DEPLOY_COMMIT` | The commit that wants the path the command is given, for a deploy command and a verify command alike. A command that switches a machine to a configuration passes it on: the switch records what that configuration's own deployments want (`provable.deployments.<name>` with no `commit`) as wanted by this commit, so the configuration does not hold its own commit and is the same build at every commit that changes nothing in it. |
| `PROVABLE_QUALIFY_REPORT` | The same for a verify command: what each place runs (for example `{"phone-1": "runs 42"}`), kept in the qualify record as `places`. |

The command otherwise inherits `provable deploy run`'s environment: the launchd agent's, or the
caller's.

### provable's own development

| Variable | Meaning |
|---|---|
| `PROVABLE_TEST_NIXPKGS` | Set by provable's development shell to its nixpkgs source; its tests build a fixture flake's shell from it. Nothing else reads it. |
| `PROVABLE_TEST_HOME_MANAGER` | Set by provable's development shell to the home-manager source its flake locks; its tests evaluate `homeManagerModules.machine` in it. Nothing else reads it. |
| `PROVABLE_TEST_RECHECK_LOCK` | Set by one of provable's tests for a copy of the test program it starts, which then holds that lock file as a recheck does. Nothing else sets or reads it. |
| `PROVABLE_BWRAP` | Read when provable is compiled, not when it runs: the place of bubblewrap (`bwrap`), with which a provable for Linux confines a check in namespaces. provable's package and its development shell set it on Linux. Built without it, a provable for Linux confines nothing and says so (`output.confined`: `none`). |
| `PROVABLE_BPF_CLANG` | Read when the collector is compiled for Linux: the clang that compiles its programs for the kernel, one not wrapped for the machine's own target. The collector's package and provable's development shell set it on Linux; `clang` without it. |
| `PROVABLE_BPF_INCLUDE` | Read when the collector is compiled for Linux: the folders of the kernel's and libbpf's headers, with `:` between. Set where `PROVABLE_BPF_CLANG` is. |

## Flake attributes

### Checks

`provable.checks.<system>.<name>`, where `<name>` is ASCII letters, digits, `.`, `_` and `-`,
not starting with `.`:

| Attribute | Required | Meaning | In the key |
|---|---|---|---|
| `command` | yes | The program and its arguments. Each word is interpolated: a path is copied to the store, a derivation becomes its output path and is built first. The program is a store path, or with `shell` a name on the shell's `PATH`, or with `host` an absolute path on the machine. | yes |
| `inputs` | yes | A store path holding everything the check reads; its copy is the working directory, so it is a folder. `lib.check` refuses a path given here that is a file. | yes |
| `shell` | no | A development shell whose variables the command runs with. Refused if it has a `shellHook`. | yes, its store path |
| `env` | no | Variables the command is given beside its shell's: an attribute set from an upper-case name to a string, a path (copied to the store) or a derivation (its output path), for example `{ CORPUS = corpus; }`. What a value names in the store is built or fetched when the check runs, and held from garbage collection by the check's root. A path outside the store is only its name: nothing keys what is there. A name provable sets (`HOME`, `TMPDIR`, `PATH`, `NIX_BUILD_TOP`, `PROVABLE_EVENTS`), one the shell sets, or one the check uses for something else is refused (`env_refused`). | yes, each name and value; a miss names those that differ, with both values (`output.reuse.env`) |
| `cache` | no | Upper-case variable names provable sets to kept folders; with any, the working directory is a kept copy of the inputs. Not `HOME`, `TMPDIR` or `PATH`. | no |
| `timeout` | no | Seconds the command may run before its processes are stopped: its process group and, on macOS, every process followed from it. | no |
| `detached` | no | `true` for a host check whose command the machine's service manager starts, apart from provable's own processes: on macOS a job of the user's launchd (`provable.check.<run>.<check>`, defined in the step's scratch folder), which is the command itself, run in the check's folder with its environment and standard input `/dev/null`, writing to its log, with its exit status read from launchd. On macOS a process below one that is not the system's own (provable, or a program from the Nix store) is shown less of the machine: `netstat` lists no other process's sockets, which it does when launchd started it. Its time up or the run interrupted, the job is removed, which ends it. Its record says so (`output.supervision.containment`: `service_manager`). Its processes are not provable's, so the run's observer does not follow them. Only a host check may be (`lib.check` refuses another); on another system the step fails, saying why. | no |
| `silent` | no | `true` for a check predicted to write nothing to its standard error. Its command is then given a pipe for it: what comes through is copied to the step's log as it arrives, so the log holds it with the standard output (the order of the two is as they arrived, which may differ by a moment from the order written), and counted. When any was written, the step's record says so (`output.stderr`: how many `lines` and `bytes`, the `first` five lines that say anything, without control characters and cut to 200 bytes each, and the SHA-256 `digest` of all of it), whatever the step's outcome. The step is not failed for it. `provable status` says a pass that wrote any as a notice, once for the same words however many runs wrote them, until a run writes none. It is watched from the check's next run: a pass made before it was declared says nothing of it. A `detached` check cannot be (`lib.check` refuses it), since its output is written by the machine's service manager. | no |
| `quiet` | no | The older name for `exclusive = true`, read as the same. | no |
| `notNow` | no | An exit code (1 to 255) by which the command says it could not observe now: what it needs of the machine is not so at the moment (a display asleep for a measurement at rest, say), and that is no fault of the commit. Exiting with it, the step is `NotStarted` with the cause `not_now`, and the end of its log: no pass is stored, nothing failed, and it holds no schedule, so `provable prove --due` runs it again at the next look. Any other code fails as it would; the same code from a check that does not declare it is a failure. 75 is the usual one ("try again later"). A shell script's exit status is its last command's, an `EXIT` trap's included: a trap that ends in a test that fails (`[[ … ]] && …` under `set -e`) turns 75 into 1. | no |
| `summary` | no | An upper-case variable that provable sets to a file in the step's scratch folder, to which the command may write a line saying what it found in a few words (a measurement's numbers, say). After the command, whatever the step's outcome (a pass, a failure, `not_now`, a time out), its first line is recorded (`output.summary`): without control characters, cut to 200 bytes at a character's end. One that holds marked data is not kept (`output.summary_withheld`). No file, or an empty line, records nothing. `provable status` shows it. A variable provable sets, or that the check uses for anything else (`cache`, `outputs`, `generates`, what it consumes), is refused (`summary_refused`). | no |
| `testFiles` | no | Which of the repository's files are the check's tests: patterns from the repository's root, as Git matches them with `:(glob)` (`tests/**`, `**/test_*.py`). Red (`provable admit`) takes a fix's changes to these files, and only these, onto the parent's tree, and the test modules a fix changed in a Rust file of the parent's, whether or not it declares any. Without it, red is not observed for tests in files of their own, and says so. It runs nothing and is not part of the key. | no |
| `selectTests` | no | An upper-case variable that provable sets, when it runs only some of the check's tests (red), to a file naming them one to a line, by their full names as the check's events name them; unset, the command runs them all. The command reads it and runs those (a pytest plugin keeping only those node ids, a nextest filter). The names are part of the key, and recorded (`output.selected`), so such a run never stands for the whole check. A variable provable sets, or that the check uses for anything else (`summary`, `cache`, `outputs`, `generates`, what it consumes), is refused (`select_tests_refused`). | yes, when set |
| `on` | no | When the check runs of itself: `on = { every = SECONDS; }`, due that long after its newest run here (`provable prove --due`). Such a check is left out of a run of every check, unless a check that runs follows it, and runs when it is due or named. Or `on = { named = true; }`: it runs only when named (`provable prove NAME`, or a member by its name), for a check that costs too much to run but when someone asks for its answer. It is left out of a run of every check, unless a check that runs follows it, and is never due; its pass is reused as any check's, its step says so (`output.on.named`), and `provable status` says when it last passed and never finds it overdue. A target may still require it, and its gate then waits for someone to run it. `lib.check` refuses any other shape. | no |
| `gpu` | no | `true` for a check that uses the machine's graphics processor. Without it, where provable confines a check on Linux, the check's `/dev` is its own and holds no render device, so a program that asks for one finds none or a software one. With it, the machine's render devices (`/dev/dri`) are put there, where the machine has any. On macOS the profile denies no such device; there the check is given a shader cache of its own (`DIRHELPER_USER_DIR_SUFFIX` set to `provable-<digest of its root folder>`, which names its per-user cache folder `<the user's>/<that>`), whose Metal folders (`com.apple.metal`, `com.apple.metalfe`) it may write and nothing else of it, kept between runs and removed when the check's root expires; the step says where (`output.gpu.shader_cache`). Which processor the check found is outside its key: the step says which (`output.gpu.devices`, each render device's vendor and device as the system names them, `1002:1586`; empty on macOS and on a machine with none), so a pass names the processor it was made on, and a pass made on one machine is reused there whatever it holds, as a host check's is. A host check is not confined, so it needs none. | yes: that it declares one |
| `exclusive` | no | What the check has to itself while its command runs: `true`, the whole machine, or a list of names, the machine-wide locks it holds. **`exclusive = true`**, for a measurement say: while its command runs, no other step of provable's runs its command on this machine, of any run or repository whose cache folder is this one (`<cache>/machine/`, Files). Every step whose command runs holds the machine shared, and so does every `build` step while Nix builds (`output.machine` when it waited); an exclusive one waits until none does and holds it alone, and no step starts while it waits, so it is for a check run when named (`on.named`). In its own run it runs with no other step beside it. It records what it waited for (`output.machine`, with `exclusive: true`). What else runs on the machine, provable does not hold back. Where the lock cannot be made, it fails (`machine_lock_failed`) and another check runs as it would. **A list of names**, for what only one check on the machine may use at a time (the screen, an installed application, a port): `exclusive = [ "idle-measure" ]`. A name is ASCII letters, digits, `.`, `_` and `-` (`exclusive_refused`). The locks are taken in sorted order just before the command starts and held to the end of the step; a check that finds one held waits, says who holds it, and records the wait (`output.exclusive`). Waiting is no part of `timeout`, and an interrupt ends it. The locks are files under `--cache`, so they are machine-wide for the runs that share a cache folder. `provable run` takes them too. Checks that each load a large model onto the graphics processor name one lock between them (`exclusive = [ "gpu" ]`), so that two never hold its memory at once; `gpu = true` alone does not say so, since most checks that use one can share it. | no |
| `borrows` | no | Services of the machine the check holds while its command runs, by name, each `"stopped"` or `"running"`: `borrows = { app = "running"; }`. A service is what the machine declares under that name (`<state>/provable-service/<name>.json`, below). Just before the command, provable takes the service's turn (the lock its restarts and deployments take), asks its health, and with `stopped` stops it; one that is not healthy, or will not stop, means the check does not start (`service_not_ready`), which is the machine's fault and not the commit's. Whatever becomes of the command, the service is then given back: started again when it was stopped, and asked its health. One that is not as it was fails the step (`service_not_returned`) though the command passed. With `running` nothing stops or starts it: it is held, so that nothing swaps it under the check, and its health is asked before and after. A machine that declares no such service runs the check as it is, and the step says so. Any other word is `borrows_refused`. The step records it (`output.borrows`). | no |
| `cacheSlot` | no | The slot whose kept tree and folders the check uses, the check's name by default. Checks of one checkout naming the same slot share it, so one can build what the next uses (checks run in name order, a consumer after its producers). Needs `cache`; a name as for a check. | no |
| `outputs` | no | One upper-case variable name, for example `"OUT"`, that provable sets to a new, empty folder the command fills (`outputs/` in the scratch folder). When the command passes, the folder is added to the Nix store under `<name>-outputs`, addressed by its content, held by a garbage-collection root, and named in the pass. A folder the command removed, or outputs that cannot be stored and held, fail the check with no pass. Not a variable provable sets, nor one of the check's `cache` variables. | yes, the variable's name |
| `consumes` | no | Other checks' outputs the check reads: an attribute set from an upper-case variable name to a check's name, for example `{ OBJECTS = "compile"; }`. The check runs after each check it names, with the variable set to the store path of that check's outputs; when one of them did not pass, it does not start (`producer_not_passed`). Each named check must be declared, declare `outputs`, and not consume from this one in turn. A variable is not one provable sets, nor one of the check's `cache` variables, nor its `outputs` variable. | yes: each variable, the check it names, and the store path and manifest of those outputs |
| `copies` | no | Variables of `consumes` to give as a writable copy, for example `[ "BUILD" ]`, for a command that writes beside what it reads. Each is then set to a copy in the scratch folder (`consumed/<VARIABLE>`) and not to the store path; the copy goes with the scratch folder. A name that is not a `consumes` variable is refused (`consumes_refused`). | yes |
| `needs` | no | Names of checks that must have passed in this run before this one starts, for example `[ "toolchain" ]`. The check runs after them, and when one did not pass it does not start, whether or not it has a pass (`needed_not_passed`). Each must be declared. `needs` gives the check nothing to read. | no |
| `always` | no | `true` when the check reads something its key does not hold, such as the machine's installed tools. `provable prove` then runs it every time and never reuses its pass. A pass is still stored, and `provable admit --only-judge`, which runs nothing, reads it. | no |
| `generates` | no | One upper-case variable name, for example `"GENERATED"`, that provable sets to a new, empty folder. The command writes there each file it generates, at the path the committed file has in `inputs`. The check passes only when every file it wrote equals the committed one; otherwise it fails (`generated_differs`), naming each file and, for small text files, the lines that differ, and `provable update` writes them into the working tree. A check that writes no file fails (`generated_nothing`), and so does one that writes a symbolic link (`generated_refused`). The variable follows the rule for the `outputs` variable. | yes: the variable; the committed files are in `inputs` |
| `host` | no | `true` for a check that takes its tools from the machine. Its command's program may then be an absolute path outside the Nix store, `HOME` is the caller's home folder, and `PATH` is the system's (see `PATH` above). It is not confined: every other check may write only in its scratch folder and its slot, and signal only processes it started (macOS; `output.confined`). What it reads of the machine is outside its key; the step records the home folder and `PATH` it was given (`output.host`). A host check declares no `shell` (`host_refused`). To notice a machine that changed, pin what matters in a committed file with `generates` and `always`, and name that check in `needs`. | yes: that it is a host check |
| `network` | no | `true` for a check that must reach a network. Without it, where provable confines a check, its network is cut. On macOS it reaches this machine's loopback, unix sockets under its own scratch and kept folders, and the Nix daemon, and nothing else, not even name resolution. On Linux it has a loopback of its own and no other network. A check whose network is cut is given `NIX_CONFIG` beginning with `substitute = true`, so that the Nix daemon still fetches what it asks Nix for; what its shell sets there comes after and still decides. The step says which (`output.network`). A host check is not confined, so it needs none. | yes: that it declares one |
| `each` | no | Makes the check a family: an attribute set with one upper-case variable name and a check's name, for example `{ BINARY = "compile"; }`. The check is then one step for each entry (file, link or folder) at the top of that check's outputs, named `<check>.<item>`, in name order, with the variable set to a copy of that entry. The named check must be declared and declare `outputs`; nothing may consume a family's outputs. Outputs that hold nothing (`no_items`), an entry whose name cannot name a step, or a member named as a declared check is (`item_refused`), leave one failed step under the check's own name. A target that requires the check requires every member. The variable follows the rule for a `consumes` variable and is not one of them. | yes: the variable, the check it names, the item's name and the manifest of the item alone, so a member's key does not move when another item does |
| `members` | no | For a family (`each`), what single members are given that the others are not, by the item's name: `{ "app.reads_corpus".env = { CORPUS = corpus; }; }`. A member's `env` is as a check's, beside the family's own; it is all a member may declare. It is built or fetched only when that member runs. A name that is no item of the outputs (`no_such_item`), or a variable the family's `env` has too (`env_refused`), leaves one failed step under the family's name. | yes, in that member's key alone, as `env` |

### Builds

| Attribute | Required | Meaning |
|---|---|---|
| `provable.builds.<system>.<name>` | no | A derivation `provable prove --builds` builds, pushes and locks; `<name>` as for a check. It must not read the flake's revision or time (`self.rev`, `self.dirtyRev`, `self.shortRev`, `self.lastModified`, `self.revCount`, …): an entry that does is refused. |
| `provable.binaryCache.url` | for `build`, unless `--binary-cache` or `PROVABLE_BINARY_CACHE` gives one; a flake may declare `publicKeys` alone | The Nix store URL entries are pushed to and read back from, for example `file:///path/to/nix-cache` (an absolute path to a writable folder; on macOS not under `/`, which is read-only). |
| `provable.binaryCache.publicKeys` | for `build`, unless `--public-key` is given | Public keys (`name:base64`); every path read back must be signed by one of them. |
| `provable.binaryCache.substituter` | no | The URL the same cache is read from by those who follow a channel, when it differs from the one it is pushed to: an object store pushed to as `s3://…` with credentials and read as `http://…` with none. A channel's record names it as the `binary_cache` of each build entry it offers. Without it the record names no cache: where a gate read the cache is that machine's own word for it, and a machine that follows says where it fetches from (`provable.follow.<name>.binaryCache`). |
| `provable.binaryCache.readAuthority` | no | The name of the authority that reading the cache needs (`build`, `admit`). A machine gives its route with `--authority`. Without it, and without `writeAuthority`, the cache is reached with no credentials. A cache given for a run as a folder (`file://…`) asks for no credentials, so neither this nor `writeAuthority` is had for it: a machine with no route for them still builds into a folder of its own. |
| `provable.binaryCache.writeAuthority` | no | The name of the authority that pushing to the cache needs (`build`). One of the two alone serves for both. |
| `provable.binaryCache.signAuthority` | no | The name of the authority whose key signs what `build` pushes: a Nix secret key as this machine has it: a `sealed` route, a `vault` one, or a `file` one (`--authority NAME=FILE`, for a machine with no hardware to seal to). It is the only way a build is given its key, so each signature has a name, a route and a line on the step's record. It is had only by `build`, for that run, and gone with it; its public key is one of `publicKeys`. Without it an entry the cache lacks fails with `no_signing_key`, and on a machine with no route for it with `no_authority`; one the cache holds is still `Reused`. |
| `provable.binaryCache.uncompressed` | no | The names of the build entries whose outputs `build` pushes as they are, not compressed: `[ "weights" ]`. For what does not compress (a model's weights, an archive already compressed): Nix compresses what it pushes on one processor, so gigabytes that will not shrink cost that time at every push, and the time to undo it at every fetch. Such an entry is pushed with the store's own setting for it (`compression=none` on the cache's address, in place of whatever compression the address names for everything else), and its step's `pushed` event says `compressed: false`. Nix writes a path's whole closure the same way, so what the entry depends on and the cache lacks goes uncompressed with it; what the cache already holds is not written again. Reading is unchanged: a cache says of each path how it was written. Apart from this, every push to an `s3://` address is made with `multipart-upload=true&multipart-chunk-size=67108864` added to it, so a file over 100 MiB goes up in parts of 64 MiB and one over 5 GiB can go up at all; an address that already says `multipart-upload` is left as it is. |

### Targets

| Attribute | Required | Meaning |
|---|---|---|
| `provable.targets.<name>.checks.<system>` | no | Check names that must have passed at the commit, on that system. A family's name requires every member, listed from its producer's pass; `<check>.<item>` requires one. |
| `provable.targets.<name>.builds.<system>` | no | Build entries the binary cache must hold for the commit, on that system. |
| `provable.targets.<name>.channel.<system>` | no | What the target's channel offers on that system: an attribute set of an offer's name and what it is. `"<check>"` is the outputs of a check, for example `{ app = "release"; }`: the check is one the target requires there, and declares `outputs`. `{ build = "<entry>"; }` is the output `out` of a build entry, for example `{ tool = { build = "tool"; }; }`: the entry is one the target requires there. See `provable admit --only-judge`. |
| `provable.targets.<name>.channelRemote` | no | A Git remote of the gating checkout, by name (`"origin"`) or URL, that the channel's ref is pushed to before it moves. Consumers may then fetch the channel from there (`git+https://host/owner/repository?ref=refs/provable/channel/<name>`). Only the ref and the channel's own commits are pushed, no branch; the offers' store paths are not, so the channel still installs only where they are. |
| `provable.targets.<name>.channelKeys` | no | SSH public keys (`ssh-ed25519 AAAA…`, a comment after it is ignored). With any, the gate signs the channel's commit with one of them (the key of its `channelAuthority`) or does not publish it, so a channel is never moved unsigned by a machine that has no key for it. A consumer pins the same keys (`provable.follow.<name>.signedBy`). |
| `provable.targets.<name>.channelAuthority` | no | The name of the authority that signs the channel's commits; the machine's routes (`PROVABLE_AUTHORITIES`) say how it has it. A `hardware` route signs with a key the machine's hardware holds, through the routes' `helper`: Git makes the commit, the helper signs it, and provable writes the signed commit as Git would (an SSH signature by an `ecdsa-sha2-nistp256` key, which `git verify-commit` and a `signedBy` accept as any other). A `file` route signs with the SSH secret key in its file, without a passphrase, as Git signs a commit with one, and so does a `sealed` one, unsealed for the one publication: how a key of an algorithm no hardware holds as an SSH key (`ssh-mldsa44-ed25519`) signs a channel. What verifies it, the Git of whoever takes the channel, needs an OpenSSH that knows the key's type. There is no other way to give a channel its key: a key signs by name, so every signature has an authority, a route and a line in the audit. |
| `provable.targets.<name>.channelCosigner` | no | The name of the authority that co-signs the channel: a post-quantum key the machine's hardware holds (`provable authority make-key --algorithm mldsa65`, a `hardware` route), whose public key (`mldsa65 <base64>`) is one of `channelKeys`. The gate then adds `channel.sig` to the channel's commit: the ML-DSA-65 signature, by that key, of the target's name, the count of the channel's moves, and the SHA-256 of `channel.json` and of `flake.nix`. With such a key in `channelKeys` and no co-signer this machine has, the channel is not published. Whoever takes the channel and names the key (`signedBy`) requires that signature as well as the commit's own. |
| `provable.targets.<name>.channelSource` | no | With it, the channel also gives, or with no offer (`channel`) gives only, the admitted commit's own flake outputs (its modules, its library, the packages the channel does not offer), read from the commit's source: `{ }`, or `{ code = <store path>; }`. The gate then names in the channel's record where the source is fetched from (the `channelRemote`, by its URL, or without one the repository on this machine), the hash of its archive, the name of every output, the derivation of each package, and what stands for the outputs other than packages: `code`, a store path holding everything they are made of (for example `lib.fileset.toSource` of the flake's own files and its Nix helpers), or without it the whole source, which is different at every commit. The commit is pushed to `refs/provable/source/<name>` of the remote before the channel names it, so its source is there whether or not its branch was pushed: with `channelSource`, the remote receives the repository's history up to that commit. The record says what each commit gives a system (its offers, packages and `code`), so `code` must name every file those outputs read. |
| `provable.targets.<name>.wait` | no | Seconds a gate of this target waits for what a machine of another system must make, when its command line gives no `--wait`. |
| `provable.targets.<name>.recheckAfter` | no | `true`: `admit` starts a recheck behind itself once the gate has answered, as `--then-recheck` does. |
| `provable.targets.<name>.land` | no | Where an admitted commit lands: `{ remote = "origin"; branch = "main"; }`, a Git remote of the gating checkout by name or URL and a branch of it. Once the channel names the commit (or at once, for a target with no channel), the gate pushes the commit to that branch, never forced; a gate with `--no-channel` lands nothing. |
| `provable.targets.<name>.on.branch` | no | A branch the target judges of itself: the machine that gates the repository on that branch (`provable.gate.<name>.branch`, `provable gate`) admits the target at each commit that lands on it, with nobody asking. For a configuration's target, which requires the configuration's build and offers it. Which remote has the branch is the machine's to say. |
| `provable.targets.<name>.requireConfined` | no | `true`: for a check of this target the gate takes only a pass made under provable's own confinement (the pass's `confined` is `provable`), a host check's aside. A pass made inside a sandbox around provable, or where nothing confines, is then not met, and the gate says where it was made. |
| `provable.targets.<name>.authorities` | no | `true`: the commit's `authorities.lock` (Files) must stand on its parent's: each key new in it, or replaced, carries an endorsement (`provable authority endorse`) that verifies, by a key the parent's lock has as one that asks for its holder (`mldsa65`, `presence`). A requirement of kind `authorities` (`name` the file, `why` the first key that fails it); unmet, the commit is refused. A lock whose parent's trusts no key to endorse (none yet, the first) stands as committed: that commit is the step a person takes by hand. Removing a key needs nothing. Read from the commit and its parent with Git; a lock that cannot be read fails it. |
| `provable.targets.<name>.claims` | no | What the commit's claims (its `Change:` trailers, judged as `provable.claims.v3` says) must come to for the gate to admit it: `"uncontradicted"`, no claim's verdict is `not_borne_out`; `"borne_out"`, every claim's is `borne_out`. The gate that publishes judges them before it decides, from the admission as it would be written, and adds a requirement of kind `claims` (`name` the value, and `why`, the first claim that fails it and what was said of it); unmet, the commit is refused like any other. A gate that only answers for its system (`--no-channel`) leaves them to the gate that publishes. When the commit claims a `fix` and names its test, `admit` runs red before that gate decides: it gates once without publishing, runs red, and gates again with red's finding and publishes. The first gate does not wait for another system's passes and may not admit; red runs when it admitted and left the fix's red unobserved, or when it did not admit and every check of this system is met. Any other value is refused when the targets are read. |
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
| `provable.recheckAfter` | no | `true`: every `provable prove` and `provable admit` of this flake starts a recheck behind itself once it has reported, as `--then-recheck` does, whatever the run came to (but an interrupt, and a `prove --recheck`, which is one). The flake is asked once the run has reported. The same name on a target (`provable.targets.<name>.recheckAfter`) asks it of an `admit` of that target only. |

## Files

Each file is described by the code that defines it: a record's fields and its schema's
version are the Rust type's. A record is JSON, written once and never changed. A file that
is replaced or added to, and so is no record, says so. How long each large thing is kept
is in [design.md](design.md), Resources and cleanup.

### A repository's state folder

`<state>` is `.provable` in the flake's folder, or what `--state` names.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `verdicts/<key>.json` | A pass, under its key | `provable.pass`, with its `provable.key` | [provable_judgement](../crates/provable_judgement/src/lib.rs) |
| `remade/<key>/<run>.json` | The outputs that stand for a pass's from that run on | `provable.remade` | [provable_judgement](../crates/provable_judgement/src/lib.rs) |
| `manifests/<sha256>.json` | What a tree of inputs or outputs holds, shared by the passes that name it | `provable.manifest` | [manifest.rs](../crates/provable_judgement/src/manifest.rs) |
| `rechecks/<key>/<run>.json` | A pass run again, and whether it agreed | `provable.recheck` | [check.rs](../crates/provable_cli/src/check.rs) |
| `reads/<check>.json` | What the check's newest observed run read of its inputs; replaced | `provable.reads` | [reads.rs](../crates/provable_cli/src/reads.rs) |
| `turns/<key>` | Who is running what the key names now; removed when let go | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `runs/<run>/beginning.json` | That a run's process began, before it evaluated the flake | `provable.run_beginning` | [sample.rs](../crates/provable_cli/src/sample.rs) |
| `runs/<run>/run.json` | What the run is of, and the checks or builds it means to run | `provable.run` | [sample.rs](../crates/provable_cli/src/sample.rs) |
| `runs/<run>/stopped.json` | Why a run ended with no report | `provable.run_stopped` | [sample.rs](../crates/provable_cli/src/sample.rs) |
| `runs/<run>/steps/NN_<check>.json` | How one check, family member, build entry or collection of the store ended, and what was observed of it | `provable.step` | [provable_steps](../crates/provable_steps/src/lib.rs) |
| `runs/<run>/logs/<check>.log` | What the command printed, after one header line, and nothing else | | [events.rs](../crates/provable_cli/src/events.rs) |
| `runs/<run>/events/<check>.jsonl` | What changed while the step ran, a line for each; added to | | [events.rs](../crates/provable_cli/src/events.rs) |
| `runs/<run>/usage/<check>.jsonl` | What the command had used of the machine as it ran; added to | | [usage.rs](../crates/provable_cli/src/usage.rs) |
| `runs/<run>/observed.jsonl` | What the observer wrote, removed after the run when over 1 MiB | | [provable_observe](../crates/provable_observe/src/run.rs) |
| `samples/<run>/<check>/<at>-<pid>-<n>.json` | One read of a step by `provable sample`: how far it read and why it returned | `provable.sample` | [sample.rs](../crates/provable_cli/src/sample.rs) |
| `admissions/<target>/<commit>/<run>.json` | The gate's answer, and what each requirement stands on | `provable.admission` | [admission.rs](../crates/provable_judgement/src/admission.rs) |
| `claims/<commit>/<run>.json` | Whether the records bear out what an admitted commit claims | `provable.claims` | [claims.rs](../crates/provable_cli/src/claims.rs) |
| `red/<commit>/<run>.json` | How a fix's test ended against its parent's code | `provable.red` | [red.rs](../crates/provable_cli/src/red.rs) |
| `red/<commit>/state/`, `red/checkout` | The state folder of those runs, and the checkout they ran in, removed after | | [red.rs](../crates/provable_cli/src/red.rs) |
| `parent/state/`, `parent/checkout` | The same, for runs of a parent's code that a claim's measures are read from | | [due.rs](../crates/provable_cli/src/due.rs) |
| `locks/<commit>/<system>.json` | The store paths of every build entry of a commit | `provable.lock` | [build.rs](../crates/provable_cli/src/build.rs) |
| `holds/<target>/<commit>/<run>.json` | What came of telling the binary cache what a channel needs kept | `provable.holds_said` | [holds.rs](../crates/provable_cli/src/holds.rs) |
| `shared/rechecks/<key>/<run>.json` | That a recheck was shared, and where | `provable.shared_mark` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `landed/` | What `admit --due` found at each branch (`<branch>.json`, replaced; a `/` in the name is `%2F`), its lock, and its checkout while it looks | | [landed.rs](../crates/provable_cli/src/landed.rs) |
| `takes/<input>/<at>-<commit>.json` | One take of an input, as it ended | `provable.take` | [take.rs](../crates/provable_cli/src/take.rs) |
| `take/<input>.git`, `.checkout`, `.lock` | The input's channel as it was read, the checkout a take is made in, and the lock that keeps takes to one at a time | | [take.rs](../crates/provable_cli/src/take.rs) |
| `taken_by/<target>/<commit>/<at>-<consumer>.json` | How another repository's take of this one's commit ended | `provable.taken_by` | [take.rs](../crates/provable_cli/src/take.rs) |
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
| `<slot>-<shell hash>-<flake hash>/` | A slot: what a check with `cache` keeps between runs | | [cache.rs](../crates/provable_cli/src/cache.rs) |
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
| `machine/` | The locks a step takes on the machine and on the store, with a note for each holder | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `locks/run-<flake hash>` | The lock of a checkout, held by its run | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `locks/recheck-<flake hash>` | The lock of a recheck, by which the next run stops it | | [recheck.rs](../crates/provable_cli/src/recheck.rs) |
| `locks/exclusive-<name>` | A lock checks name in `exclusive` | | [roots.rs](../crates/provable_cli/src/roots.rs) |
| `scratch/<check>-<flake hash>` | Where the scratch folder of a failed step was kept | | [scratch.rs](../crates/provable_cli/src/scratch.rs) |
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
| `provable/working/<target>/<commit>/<system>.json` | That a machine took the request for its system's part | `provable.working` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/answers/<target>/<commit>/<system>.json` | What that part came to | `provable.answer` | [shared.rs](../crates/provable_cli/src/shared.rs) |
| `provable/holds/<repository>/<target>.json` | What a channel needs kept in the cache; replaced | `provable.holds` | [holds.rs](../crates/provable_cli/src/holds.rs) |

### Git refs

No branch, so no push or branch listing carries them.

| Ref | Holds | Schema | Described in |
|---|---|---|---|
| `refs/provable/channel/<target>` | The channel: `channel.json`, a generated `flake.nix`, and the co-signature `channel.sig` | `provable.channel`, `provable.cosignature` | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `refs/provable/source/<target>` | The admitted commit the channel names | | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `refs/provable/wanted/<target>` | The commit a gate asks other machines to build | `provable.wanted` | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `refs/provable/qualified/<target>/<deployment>` | What a deployment proved | `provable.qualified` | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `refs/provable/taken/<input>` | What a repository says of its takes of an input | `provable.took` | [channel.rs](../crates/provable_cli/src/channel.rs) |
| `refs/provable/seen/<digest>/<input>` | Another repository's taken ref, as last fetched | | [change.rs](../crates/provable_cli/src/change.rs) |

### The machine and its user

`<user>` is `XDG_STATE_HOME`, or `~/.local/state`.

| Path | Holds | Schema | Described in |
|---|---|---|---|
| `provable/machine.json` in `XDG_CONFIG_HOME`, or `~/.config` | What the machine knows of itself, for when no variable says; written by its configuration | `provable.machine` | [machine.rs](../crates/provable_cli/src/machine.rs) |
| `<user>/provable-service/<name>.json` | A service a check may borrow; written by the machine's configuration | `provable.service` | [service.rs](../crates/provable_cli/src/service.rs) |
| `<user>/provable-service/<label>.lock` | Who has the service's turn, or had it last | | [service.rs](../crates/provable_cli/src/service.rs) |
| `<user>/provable-turns/` | The machine's jobs that want a turn or have one; replaced | `provable.turn` | [turn.rs](../crates/provable_cli/src/turn.rs) |
| `~/.local/state/provable-marks/<sha256>.json` | Where a marker was planted | `provable.marker` | [marks.rs](../crates/provable_cli/src/marks.rs) |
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
| `qualification.json` | What the verify command last said; replaced | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `qualifications/<run id>.json` | Each time that changed | `provable.qualify` | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `held.json` | What the command holds until it is approved; replaced | | [hold.rs](../crates/provable_cli/src/hold.rs) |
| `approvals/`, `confirmations/`, `revocations/` | What was approved or blessed, confirmed, and revoked | `provable.deploy_approval`, `provable.deploy_confirmation`, `provable.deploy_revocation` | [hold.rs](../crates/provable_cli/src/hold.rs) |
| `runs/<run>/`, `samples/<run>/` | Each attempt, laid out as a check's run; the newest 20 that succeeded and 10 that did not are kept | `provable.deploy_step` | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `report.json` | The command's report, while it runs | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |
| `lock` | Held while a command runs | | [deploy.rs](../crates/provable_cli/src/deploy.rs) |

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
| `form` | `file`: a key in a file only its owner can read (mode 600), or a folder that with everything in it is its owner's alone (what a tool keeps its configuration in). `hardware`: a key the machine's hardware holds, by its handle (`provable authority make-key`); it signs a channel (`channelAuthority`) and is never read. `sealed`: a secret sealed to the machine's hardware (`provable authority seal`), unsealed by the `helper` for the one run that has it, into a file in a folder only this user can enter, removed when the run ends. `vault`: a secret a vault keeps, had from the route's parent for the one use (below). |
| `source` | What the form keeps on this machine, by absolute path. |

The `vault` form: a secret a vault keeps, had from the route's `parent`, which must be a
`hardware` route, by an exchange for the one use. Its `source` is a file that says where
the secret is and holds none:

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

The parent's key signs a JSON Web Token (ES256) with that `issuer` and `subject`, for that
provider (`aud` is `https:` and the `audience`), good for five minutes. It is exchanged at
Google's Security Token Service for an access token (workload identity federation; the
provider is an OIDC one given the key by `provable authority jwk`, and the secret is
granted to the pool's subject), which reads the secret from Secret Manager into a private
file, removed when the run that has it ends. Each of the two requests is made once, by
`curl`, with the token on its standard input; one that fails is the refusal, with the step
and what the service answered. `token_endpoint` and `secrets_endpoint` name other addresses
for the two services, for a test.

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
| `cargo` | A Cargo workspace's checks: `fmt`, `clippy`, `compile`, and `tests`, a family with a member for each test binary |
| `cargoPin` | A check that a source taken both as a flake input and as a Cargo dependency is at one commit |
| `eventTools` | `provable-event` and `provable-nextest-events`, as a package |
| `pin` | An authority's public key, read from `authorities.lock` |
| `pytest` | A pytest suite's check |
| `routes` | A machine's routes file, from the authorities the flake declares |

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
| `provable` | `package`, `user`, `flake.path`, `routes`, `capacity`, `hint.listen` | The machine, on NixOS | [nix/nixos.nix](../nix/nixos.nix) |
| `provable.gate.<name>` | `path`, `inputs.<input>.signedBy`, `inputs.<input>.channel`, `inputs`, `target`, `branch`, `remote`, `binaryCache`, `wait`, `interval` | A repository this machine gates | [nix/gate_options.nix](../nix/gate_options.nix) |
| `provable.prove.<name>` | `url`, `target`, `signedBy`, `binaryCache`, `interval` | A repository it proves for when a gate elsewhere asks | [nix/prove_options.nix](../nix/prove_options.nix) |
| `provable.deploy.<name>` | `url`, `target`, `offer`, `signedBy`, `binaryCache`, `cacheAuthority`, `interval` | A deployment that asks a channel what it wants | [nix/deploy_channel_options.nix](../nix/deploy_channel_options.nix) |
| `provable.deployments.<name>` | `path`, `commit`, `target` | A deployment of the configuration's own content | [nix/deployment_options.nix](../nix/deployment_options.nix) |
| either kind of deployment | `command`, `timeout`, `retryInterval`, `verify`, `verifyDetached`, `verifyInterval`, `approvedBy`, `approveAuthority`, `service`, `service.label`, `service.agent`, `service.program`, `service.mayStop`, `service.running`, `service.settle`, `service.health`, `service.healthDelay`, `service.healthWithin` | What to run, how to verify it, who may approve it, and the service it replaces | [nix/deploy_options.nix](../nix/deploy_options.nix) |
| `provable.gc` | `binaryCache`, `cacheAuthority`, `interval` | A binary cache this machine collects | [nix/gc_options.nix](../nix/gc_options.nix) |
| `provable.root` | `enable`, `package`, `machine`, `approvedBy`, `scopes`, `grantLimit`, `users` | Root on this machine, approved by its owner | [nix/root.nix](../nix/root.nix) |
| `provable.collector` | `enable`, `package`, `users`, `bufferBytes` | What observes a run's processes | [nix/collector.nix](../nix/collector.nix) |

Each of the machine's jobs is a program and a background job of the same name, a launchd
agent or a systemd user unit:

| Program | What it does | Described in |
|---|---|---|
| `provable-look` | Asks each deployment's channel, and proves what a gate elsewhere asked for | [nix/look.nix](../nix/look.nix), [nix/prove.nix](../nix/prove.nix) |
| `provable-gate-<name>` | One turn of a repository's gate | [nix/gate.nix](../nix/gate.nix) |
| `provable-deploy-<name>` | `provable deploy` for that deployment | [nix/deploy_program.nix](../nix/deploy_program.nix), [nix/deploy_channel.nix](../nix/deploy_channel.nix) |
| `provable-gc` | The collection of the store and of a binary cache | [nix/gc.nix](../nix/gc.nix) |
| `provable-taken` | `provable show taken`, over the repositories gated here (macOS) | [nix/home_manager.nix](../nix/home_manager.nix) |
| `provable-switch` | The one command a NixOS machine's user may run as root: switch to a built system | [nix/switch.nix](../nix/switch.nix) |

On macOS a job logs to `~/Library/Logs/<its name>.log`, and on NixOS to the user's journal.
