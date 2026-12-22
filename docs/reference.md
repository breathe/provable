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
never read (`output.predicted`, under Files) says so in a `keys:` line: how many such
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

A machine's deployments: the first, machine-local slice of
the design's Deploy. The modules (`homeManagerModules.machine`, `nixosModules.machine`) declare them and run `want` and `run`
(see Deployments, below); `status`, `wait` and `run` are also for an operator or a script, so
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

| Path | Written by | Meaning |
|---|---|---|
| `<state>/verdicts/<key>.json` | `prove` | A pass, created once under its key (`provable.pass.v11`; a `provable.pass.v10` pass, which says nothing of marked data, is still read and reused): its key's fields (`provable.key.v9`), how the run that made it was confined (`confined`, `network`, as the step's `output.confined` and `output.network`), what the run left was scanned for marked data and what was in it (`marks`, as the step's `output.marks`), its run and step record, its inputs' manifest, its outputs if it declares any (their store path and their manifest), the commit it ran from and whether the tree differed from it, and the provable executable that ran it. |
| `<state>/turns/<key>` | `prove` | The turn to run the check a key is of: held by the step that runs it, from when it found no pass to its end, so another run in this state folder that needs the same pass waits and then reuses it. It says who holds it (`pid`, `purpose`, `since`), and is removed when it is let go; one a killed run left is taken over by the next. |
| `<state>/samples/<run>/<check>/<at>-<pid>-<n>.json` | `sample` | One read of a step (`provable.sample.v6`; earlier versions are still read by `--report`): the `run` and `check`, when it read (`at`), the `selector` (`kind`, `after`, `lines`, `wait`), how far it read (`log_bytes`, `log_events`), the places of the events it returned (`returned`), the step's state from its record if it had ended (`step_state`), why it returned (`woke`: `now`, `reused`, `event`, `end`, `gone`, `silence` or `time`), `waited_ms`, for a wait how much of it went before any run had the step (`run_awaited_ms`), what a wait compared the step's silence with (`policy`), and, when it woke on silence, `wake` (`reason`, `observed_ms`, `threshold_ms`, `from`, and for a test that ran too long, `test`). `--report` reads them. It holds positions and counts, not what was returned: the log is the source, so a sample can be replayed from it and judged against it. |
| `<state>/landed/<branch>.json` | `admit --due` | The commit of the branch last looked at, the targets that judge the branch and are settled there, and whether that is all of them. Replaced at each look. A `/` in the branch's name is written `%2F`. |
| `<state>/landed/checkout/`, `<state>/landed/lock` | `admit --due` | The checkout a look admits in, at the branch's commit, removed when the look ends (the next look removes one a killed look left); and the lock one look at a time holds. |
| `<state>/takes/<input>/<at>-<commit>.json` | `take` | One take of an input's admitted commit, as it ended (`provable.take.v5`; `v4`, which has no `differed`, `v3`, which has no `span`, and `v1` and `v2`, whose endings had other names, are still read): the `input`, the `commit` its gate admitted, the `channel_commit` that says so, the commit the lock named before (`from`), the `branch` and the commit it was at (`branch_at`), `at`, how it ended `said` in words, what the take brings (`span`: the source commits `from` and `to`, the `commits` between, oldest first, each with its `commit`, `subject` and the `claims` of its trailers, `changes`, `rules`, `tests`, `measures` and `unknown`, each left out when empty, and how many `more` there are than the newest 100), or why it could not be read (`span_unread`), the repository's checks that ended otherwise with the take than at `branch_at` (`differed`: each `check`, its state `before`, in the newest run here at `branch_at` with nothing changed in the tree, `run_before`, and `after`, in the take's run; passed or reused on one side and not on the other; a check with no run at `branch_at` is not said), which `said` names beside the claims of the span that might explain them (a `refactor`'s, that nothing ends otherwise, as contradicted), and how it `ended`, with what there was by then and no more. Before a commit was made: `lock_not_moved` (the input's source does not name the admitted commit), `companion_failed` (the repository's own command for what moves with the input did not succeed), `error` (the take could not be carried out). With the commit `made`, the files it changes (`moved`) and the `run` of the checks when any ran: `checks_failed` (with the checks that `failed`), `builds_failed`, `gate_refused` (the gate judged the commit and did not admit it), `channel_not_published` (it admitted the commit and could not publish its channel or land it), `admitted_not_pushed`, `admitted`, `interrupted`. The first two and `checks_failed`, `builds_failed` and `gate_refused` hold the commit; the others do not. The names before `v3` are read as `lock` → `lock_not_moved`, `also` → `companion_failed`, `checks` → `checks_failed`, `builds` → `builds_failed`, `refused` → `gate_refused`, `not_pushed` → `admitted_not_pushed`. |
| `<state>/take/<input>.git`, `<state>/take/<input>.checkout`, `<state>/take/<input>.lock` | `take` | The input's channel commits as they were read; the checkout a take is made in, removed when it ends; and the lock that keeps takes of an input to one at a time. |
| `<state>/taken_by/<target>/<commit>/<at>-<consumer>.json` | `take`, in another repository | A take of a commit this repository's gate admitted for `target`, as the consumer that took it told it (`provable.taken_by.v1`): the `consumer`'s checkout, the `input`'s name there, its `take` record's name, `target`, `commit`, `at`, how it `ended`, whether that `contradicts` the admission (its checks, builds or gate refused it), the checks that `failed`, and what it `said`. `<consumer>` is a digest of the consumer's checkout. Create-only, one for each take that says something of the commit; `provable status` reads each consumer's newest. |
| `<state>/reads/<check>.json` | `prove`, `due` | Which of its inputs' files the check's newest observed run read, when its command ended with 0 (`provable.reads.v2`: `check`, `pass`, the name of the pass under the run's key, `run`, how many `files` the inputs hold, those `read`, by path, and the `basis`, how they were seen: `reads_without_a_cache`, by access times, or `observed`, by the machine's observer, in a run given one, which then replaces what access times showed: every file of the inputs that the step's processes opened or asked about in the folder the command worked in, kept only when the observer saw all of the step, nothing lost, late, unread or unplaced there). Replaced in place by the check's next such run: it is what the next run predicts from, and no record. Read by a file's access time, which reading its contents moves and asking whether it exists does not. |
| `<state>/rechecks/<key>/<run>.json` | `prove --recheck`, and `prove` of a pass whose newest run failed | One observation of a pass (`provable.recheck.v2`; `v1`, which said nothing of an observer, is still read): what the machine's observer saw of the run when it had one (`observed`, as the step's `output.observed`), the `key`, the `check`, the run that made the pass (`pass_run`), the `run` that ran it again with its `state`, `agreed`, false when the command failed, and for a check with outputs that passed again `outputs_agreed`, false when it made outputs that are not the pass's (which are kept; the step names what it made under `output.outputs.made_again`). A run that was interrupted, timed out or could not start records none. The step says the same in `output.recheck`, and why it ran in `output.reuse` (`outcome`: `recheck`, or `contradicted` with the run that contradicted it, `by`). The gate reads these: a check whose newest run under its key failed is not met, and one that failed and has passed since is met, with the counts in its evidence. They are this machine's own and are not shared. |
| `<state>/remade/<key>/<run>.json` | `prove` | Outputs made under a key whose pass names others that the store no longer has, or that the check replaces every run (`provable.remade.v1`): `key`, `run`, `at` and the `outputs` (`path`, `manifest`). The newest stands for the pass's outputs wherever the pass is read. The step that wrote it names it in `output.outputs.remade` (`record`, and the `earlier` path). |
| `<state>/manifests/<sha256>.json` | `prove` | The manifest of a pass's inputs, or of its outputs (`provable.manifest.v1`): each path, and for a file its SHA-256 and executable bit, for a link its target. Named by the hash of its record, so passes of the same tree share one. |
| `<state>/runs/<run>/beginning.json` | `prove` | What a run says the moment its process starts on it, before it evaluates the flake (`provable.run_beginning.v1`): `run`, the `pid` of the process, when it `started` and the provable `command`. With it a sample finds a run that has not yet said what it runs, tells it from one that never started, and compares how long it has been beginning with how long the recorded runs took (from this record's `started` to `run.json`'s). |
| `<state>/runs/<run>/stopped.json` | `prove` | Why a run ended with no report (`provable.run_stopped.v1`): `run`, `at`, and `why`, the error it gave whoever started it (a flake that does not evaluate, a check that is not declared). A sample of that run says it. |
| `<state>/runs/<run>/run.json` | `prove` | What a run says of itself before any step (`provable.run.v2`; `v1`, which has no `subject`, is still read): `run`, the `pid` of the process running it, when it `started`, the provable `command` that made it (`prove`, `admit`, `recheck`, ...), the `checks` it means to run, by declared name, and the `subject` it is of, for a source in a Git repository: what was `asked` for (`working_tree`, `index` or `commit`), the `kind` it came to (`commit`, or `snapshot` for one provable made), its `commit` and `tree`, and a snapshot's `parent`. A build's run says the same. `provable sample` reads it to find the run a reader means. |
| `<state>/runs/<run>/steps/NN_<check>.json` | `prove`, `due` | One step record per check, or per member of a family (`NN_<check>.<item>.json`), reached or not (`provable.step.v1`); and, in a run of its own, a `provable prove --due` look's collection of the store (`01_gc.json`, `provable prove --due` above). `output.generated.files` lists the files a check with `generates` wrote, when all equal the committed ones; `output.host` is the home folder and `PATH` a host check was given; `output.borrows` says of the services a check borrowed which it held (`held`: `service`, `mode`, and `here`, whether this machine declares it) and what is wrong with any that was not given back as it was (`not_returned`); `output.exclusive` lists the machine-wide locks a check held (`name`, and when it waited for one, `waited_seconds` and the `holder` it waited for); `output.confined` is what kept any other check's command to its own folders (`provable`: provable's sandbox profile; `inherited`: the sandbox provable itself runs in, which forbids applying another; `provable` is a sandbox profile on macOS and namespaces made by bubblewrap on Linux; `none`: nothing, where provable was built without bubblewrap or on another system); `output.network` is that check's network (`cut`: provable's confinement cut it, on macOS but for the machine's loopback, the check's own sockets and the Nix daemon, on Linux to a loopback of the check's own; `declared`: the check declares `network`; `open`: it declares none and nothing of provable's cut it), and a failed check whose network was cut and whose log shows it reached for one lists the lines under `details.network_refused` of its cause; `output.reads` is what that check could read of the home folder of whoever ran provable (`home_hidden`: nothing but its own scratch and kept folders, hidden by provable's confinement; `open`: nothing of provable's hid it), and a failed check from which it was hidden and whose log names a path there that could not be read lists the lines under `details.home_refused`. `output.item` names a member's item (`variable`, `check`, `name`, `manifest`, `from`, where it is in the producer's outputs, and `step`, the producer's step in this run), and `output.reuse.item` the item that moved its key, with the `files` that differ. `output.turn` says for how long and for whom it waited then (`waited_seconds`, `waited_for`), or why the turn could not be taken (`untaken`). `output.phases` lists, in order, how long each part of the step took (`key`, `turn` when it waited for another run of the same check of the same inputs, `realise`, `manifest`, `explain`, `shell`, `env`, `copy` or `slot` and `sync`, `copy_consumed`, `item`, `exclusive`, `watch`, `command`, `marks`, `measure`, `evict`, `outputs`), as far as the step got; `output.cache`, for a check with a slot, is its `slot`, what the sync did (`synced`), the `bytes` it held when the command had ended, the `budget` and `slot_limit` in force, and what was `reset` or `evicted`; `output.consumes` names, by variable, the outputs the step consumed (`check`, `path`, `manifest`, and `step`, the record of the step that made or reused them in this run); `output.reuse.env` lists the declared variables that moved its key (`variable`, `earlier`, `now`; one is missing where it was not declared); `output.reuse`, when the outputs a check consumes moved its key, lists them under `consumed` (`variable`, `check`, `earlier`, `now`, and the `files` that differ); `output.outputs` names the outputs the step holds, made or reused (`path`, `manifest`, `root`), the outputs its root let go for them (`released`: `path`, whether `deleted`, and an `error` when Nix could not be asked), other checks' outputs let go for the budget (`evicted`: `root`, `last_used`, `bytes`, `released`), or, for a pass that stands without its outputs, `path`, `manifest` and `"held": false`, and, when a pass's collected outputs were made again and came out different, `differs_from_pass` (the pass, the path it names and the files that differ); `output.source` is the commit the flake was at and whether its tree differed from it, when it is in a Git repository; `output.evaluation_seconds` is the run's evaluation of the flake, before any step. `output.store`, for a step that was not reused, is what the Nix store registered while it ran, read from the store's database before its inputs were realised and after each phase: by phase (`realise`, its inputs; `prepare`, its shell and copies; `command`), how many `paths` and `bytes`, those `from` where they came (`built_here`, the name of the first key that signed one, or `unsigned`), and the `largest` 20 (`path`, `bytes`, `from`); what it `removed` (`paths` and `bytes`: what the store held before the phase, and gained in it, and does not hold after; which paths those were is not read), and what the store `held` after it (`paths`, `bytes`). It is everything the store registered then, for the step or anything else on the machine; or `unread`, with why, from where the store could no longer be read. It decides nothing. `output.usage` is what the command and the processes below it used of the machine: `user_seconds` and `system_seconds` of processor time; `memory_bytes`, what they held at the last reading, and `memory_peak_bytes`, the most at any one; `disk_read_bytes` and `disk_written_bytes`; on macOS `energy_joules`, of the processor; `processes`, how many were read; `whole`, whether the command was read once it had ended, so that the time is all of it (false only for a detached check whose end was not seen in time); and on macOS `covered`, the part of the time, from 0 to 1, of processes that were read, which the disk and the energy are of. Or `unobserved`, with why there are none. `output.quiet_seconds` is the longest the command went without adding to its log, timed by looking at the log's size a few times a second while it ran: what a later run's silence is compared with by a sample that waits. `output.inputs_read`, for a step whose command ran, is how many regular `files` its inputs hold and how many of them the command `read`, seen by each file's access time (given a time long past before the command, and looked at when it ended); or `unobserved`, with why, where the file system of the folder the command works in does not move a file's access time when it is read, which the step tries first on a file of its own, or a file could not be marked, or the check declares a `cache`: a command that finds its work done in a folder kept between runs reads less than it depends on, so its reads are not watched and nothing is predicted from them. In a run given an observer (`prove --observer`) that saw all of the step, it is what the observer saw in place of that: `files`, `read`, `"by": "observer"`, and `looks`, whether the observer covers files asked about and not opened; a check that declares a `cache` is said so only from an observer that does, since asking is all a build that is up to date does with its sources. `output.inputs_read_error` is why what was read could not be kept (`<state>/reads/`). `output.predicted`, said before the command runs, is that the step is predicted to end as the pass it is compared with did (`ends`: `same`; the `basis`, `reads_without_a_cache` or `observed`, as the reads it was made from were seen, without which a prediction is not counted; the `pass`; the `run` of it whose reads say so; and `unread`, the files that moved the key): its key moved by its inputs alone, every file that differs was there before and is there now, and that run read none of them. The step runs as any other, and how it ends is the observation. `output.stderr` is what a check that declares `silent` wrote to its standard error, when it wrote any (`lines`, `bytes`, `first`, `digest`; `silent` under Flake attributes). `output.waited_for_run_seconds` is how long the run waited for another run in the same checkout, when it did; `output.run_lock_error` is why that lock could not be taken, when the cache folder cannot be used. `output.machine`, for a quiet check or a step that waited for one, is the machine's lock as it held it: `quiet`, how long it `waited_seconds` and the steps it `waited_for` (each run, check and checkout); or `unheld`, with why, where the cache folder could not hold the lock. `output.scheduled` is how the step came to start when it did: `waited_seconds` from when it could be known (every check it follows had ended) to its start, `waited_for`, each reason it was given to wait (`{"for": "resource", "resource", "held_by"}` for something another step held alone, `capacity` with how many were `running`, `alone` with the step `beside` it), the steps that ran `beside` it when it started, and the run's `capacity`. `output.summary` is the line a check that declares `summary` wrote of what it found, and `output.summary_withheld` why it is not kept. `output.selected` lists the tests the step was told to run, when it ran only some (`selectTests`). `output.on`, for a check that runs of itself, is how often (`every`, seconds), so when it is next due can be judged from its records (`provable status`); for one that runs only when named, `named`. `output.event_error` is why the step's end could not be written to its log as an event (`provable sample`). `output.marks` is what the step left was scanned for marked data and what was in it, for a step whose command ran: what was `scanned` (`log`, `events`, and `outputs` for a check that declares them: every file of its outputs folder, read a part at a time, links not followed), how many `bytes`, each marker `seen` (`marker`, its SHA-256; `in`, which is `log`, `events` or `outputs/<file>`; `line`; `byte`), at most a hundred, and anything `unread`. It never holds a marker, and a step is not failed for one. The pass made from the step holds the same (`marks`). `output.observed`, in a run given an observer (`prove --observer`), is what it saw of the step's command: the `observer`, its `version` and the kinds of event it `covers`; which processes it said it `follows` and how many of the step's it followed other than by descent (`adopted`: started by the system while the step's command ran, with a program in a folder of the run's); the length of the path it reported whole when the run proved it (`proven_path_bytes`) and how many of the step's opens were of a `longer` path, which were not proven whole; how many `processes` descended from what provable started while the command ran, and how many `opens` they made, and how many files they asked about without opening (`looks`, where the observer covers that kind); of those, the opens of files outside the step's scratch folder, the cache folder, the Nix store and `/dev`, counted by the folder the file is in (`outside`, by its first two parts) and listed once each with how it was opened or asked about (`paths`: `r`, `w`; `s` for one asked about and there, without being opened; `-` for one looked for and not there, or `?` when its path is only the name as the program asked for it, links along it not followed), 200 at most with how many `more`; on macOS, the opens of files on the system's own sealed volume (`/System`, `/usr` but for `/usr/local`, `/bin`, `/sbin`), which are not among `outside` (`system`: the system's `build`, how many `opens`, and how many by folder in `folders`); how many its confinement `refused` (an open or a look that failed in the home folder, where the step's `reads` is `home_hidden`: not among `outside` or `paths`, since the answer is the same whatever is there); how many were `unresolved`, and those by what is known of each (`unplaced`: the `program` that made it, as the observer's `exec` lines say, the `path` as the kernel gave it, how many `opens` and how many of them `failed`; the 40 most frequent kinds, with how many `unplaced_more`); whether events were `lost` while the command ran; whether the observer was `behind` (had not written past the step's end within 2 seconds when the step was read); how many of its lines were `unread`; and, where the observer covers `usage`, what the step's processes `used`: `cpu_seconds` of processor time, `machine_cpu_seconds` that anything on the machine ran meanwhile, `energy_joules`, their part of the processor's energy reckoned from their part of the time, `drawn_joules`, all that was drawn over the same seconds, `energy_by`, what counted it (`cores`, `package`, or `none`, where neither is said), `received_bytes` and `sent_bytes`, what they had from other machines and gave them (an observer that does not count this says neither; what goes over the machine's loopback is not counted), and `whole`, whether it was counted to the step's end with nothing lost. Or `not_observed`, with why: the observer could not watch or was not proven, it stopped before the step's end, or it wrote no process that this run started while the step's command ran (a command is such a process, so that is a step it did not see and not one that opened nothing). It decides nothing. |
| `<state>/runs/<run>/observed.jsonl` | `prove --observe`, `prove --observer` | What the observer wrote, as it wrote it: the collector's lines, which the run writes here as they come, or a program's own. A program is started as `PROGRAM --root PID --out FILE --under DIR --under DIR`: `PID` is the provable that runs the checks, `FILE` is this file, and each `DIR` is a folder of the run's own (its scratch folder and the cache folder), where its steps make the programs they run. An observer that can follows a program under one of them that the system starts for a step, which descends from nothing of the run's: it writes that process's `fork` with `"adopted"` saying why, and its first line says which ways of following it has (`"follows"`). Removed when the run ends if it is over 1 MiB: each step holds its part. |
| `$HOME/.local/state/provable-marks/<sha256>.json` | `mark new`, `mark plant` | Where a marker was planted (`provable.marker.v1`): `marker` (its SHA-256, which is the file's name), `planted` (the planter's words), `file` (for one `mark plant` wrote) and `at`. The marker itself is not kept. |
| `<state>/runs/<run>/logs/<check>.log` | `prove` | The command's standard output and error, after one header line, and nothing else: no line of it means anything to provable. A step whose command never ran has none. |
| `<state>/runs/<run>/events/<check>.jsonl` | `prove` | The step's events, one JSON object to a line, added to and never rewritten, written only by provable: `at`, when the event happened; `log_bytes`, how many bytes the step's log held then, which is the event's place in the command's output; `by`, `provable` or `command`; and `event`, an object with a `kind`, or `unreadable`, what a command sent that is no event, with why. A command's event is placed by the sender's own word for when and where, when that can be so (a time not after now, a place not past the log's end), and otherwise where provable found it. `sample` reads it. |
| `<state>/runs/<run>/usage/<check>.jsonl` | `prove` | What the step's command had used of the machine as it ran, one JSON object to a line, added to and never rewritten: `at`, `seconds` (how long the command had run), and the fields of `output.usage` in the step's record. The first line is of its first second, then one a second, then each when the command has run a sixtieth longer: about three hundred for an hour. A command that ended within a second has none. `sample` reads it. |
| `<state>/runs/<run>/steps/NN_<entry>.json` | `build` | One step record per build entry (`provable.step.v1`, kind `build`, keyed by its derivation). When it builds, `output.built` lists each derivation Nix built and the machine that built it (`null`: this one), and `output.substituted` each path fetched instead and from where, read from Nix's machine-readable log; `processes` holds the one `nix build`, `output.fetched_first` what was fetched before the machine was held (the `derivations` whose outputs are named by their content, which Nix would have built for the entry, and the `seconds` that took; or `not`, why that could not be done, the build then fetching as it goes), and `output.quiet_seconds` the longest it went without adding to the log. A build's run has `run.json` too (its `command` `build`, its `checks` the entries' names), and each entry is read by `provable sample ENTRY` as a check's step is: `logs/<entry>.log` holds what the builders printed and what Nix said of the build, as it was said (none for an entry the cache held), and `events/<entry>.jsonl` the step's `started` and `ended`, `{"kind": "reused", "check", "from"}` for an entry the binary cache held, signed, and `{"kind": "build", "entry", "phase", …}` as each part is done: `cache_asked` (`binary_cache`, and how many outputs are `missing`), `building` (`drv`, `machine`) for each derivation Nix starts, `fetching` (`path`, `from`) for each path it fetches instead, `built` and `pushed` (`ok`, `seconds`). |
| `<state>/admissions/<target>/<commit>/<run>.json` | `admit` | The gate's answer (`provable.admission.v7`): the commit, the reference evaluated, whether it was admitted, and each requirement (a `check`, a `build`, a `channel` offer, or a `lock` that must contradict none already written) with its evidence or why it is not met. A check met by a pass names it: `pass`, the key the pass is under; `signed_by`, the pinned key that signed it when it was taken from another machine; `host`, when it is a host check. `require_confined` says the target takes only passes made under provable's own confinement, and `channel_keys` lists the keys the target pins for its channel, when it has one; `shared`, for a target that pins keys for shared passes, says where those were looked for (`url`, the binary cache) the keys one had to be signed by (`keys`), and the authority the cache was read as, by name, when it asks for one (`read_authority`). `waited`, for a gate that waited on machines of other systems, has one entry for each: the `system`, `what` it waited for (`passes` or `builds`), for how many `seconds`, the commit of the wanted ref that `asked` (or `not_asked`, why nothing was), when a machine there said it had `taken` the request, whether what was waited for was there at the end (`met`), and what that machine `said` was unmet when the wait ended on that. `admitted` is true exactly when every requirement is met. One per judgement, never overwritten. `evidence` reads it. |
| `<state>/claims/<commit>/<run>.json` | `admit` | What an admitted commit claims and whether its records bear it out (`provable.claims.v3`; `v1`, which has no `measures`, and `v2`, which has no `median` or `change`, are still read), when it claims anything: `target`, `commit`, `parent`, `claims` (as read from its trailers), the `admission` and `parent_admission` records read, and `verdicts`, one per kind claimed: `kind`, `bearing` (`borne_out`, `not_borne_out`, `unobserved`), `said`, `tests`, each named test's `at_commit` and `at_parent` outcome and, after red, `against_parent`, and `measures`, for a claim judged by them, each measure's `check`, `measure`, `unit`, its readings `at_parent` and `at_commit` (`n`, `low`, `high`, `median`), `same_inputs` when the check's key was the same at both, the way it `moved`, and by how much (`change`, when it moved and every reading at the parent is above zero, each a fraction of the parent's reading, negative for down: `about`, median to median; `least` and `most`, the nearest and farthest any reading at the commit is from any at the parent), which `said` gives as "down by about 46% (36–58%)". Create-only, one per admission (`provable admit --only-judge`), one more after red (`provable admit`), and one more each time a `check` at the commit changes a verdict on a claim judged by measures that was unobserved. |
| `<state>/holds/<target>/<commit>/<run>.json` | `admit` | What came of a gate saying, in the binary cache, what the channel it published holds (`provable.holds_said.v1`): the `target` and `commit`, and the `object` written with the `holds` it says (`provable/holds/…`, below), or `why` it was not. One for each gate that publishes, about a kilobyte; `show change` reads the newest. |
| `<state>/red/<commit>/<run>.json` | `admit` | What red found for a fix (`provable.red.v2`; `v1`, which has no `spliced`, is still read): `commit`, `parent`, `tree` (the commit of the parent's tree with the commit's test files, held by no ref), `taken` (those files), `spliced` (the Rust files whose test modules were taken into the parent's version), `run` (in `red/<commit>/state`), `tests` (each named test, the `check` that ran it, and its `outcome` against the parent's code: none when it did not run), and `said`: what was found, or what keeps red from being seen. Create-only. |
| `<state>/parent/state/` | `due` | The state folder of the runs `provable prove --due` makes on a parent's code for a claim's readings: runs, passes and records as any state folder holds, kept apart from the branch's, and read by the claims for their readings. Small records; it grows by one run per such look, at most six for each parent and check. `<state>/parent/checkout` is the parent's checkout for the run, a Git worktree added for it and removed after. |
| `<state>/red/<commit>/state/` | `admit` | The state folder of red's runs of the commit: runs, passes and records as any state folder holds (`runs/`, `verdicts/`), kept apart from the branch's. Small records; it grows by one run per red run. |
| `<state>/red/checkout` | `admit` | The checkout red runs in: a Git worktree of the commit it makes, added for the run and removed after it, at one place so that a check's cache slot, which is named by its checkout, is the same for every red run of the repository. |
| `provable/machine.json` in the user's configuration folder (`XDG_CONFIG_HOME`, else `~/.config`) | read by `build`, `admit`, `deploy`, `show` | What a machine knows of itself, for when no variable says (`provable.machine.v1`): `binary_cache`, as `PROVABLE_BINARY_CACHE` holds it; `authorities`, as `PROVABLE_AUTHORITIES` does (the routes, or the file they are in); `hints`, a list of `host:port`; and `takers`, the repositories that follow others as this machine knows them, each `{ "of", "repository", "signed_by" }`: `of` is the repository followed, as a checkout of it on this machine or an address one of its Git remotes has (compared without a trailing `/` or `.git`); `repository` is the one that takes, a folder or an address Git fetches; `signed_by` lists the SSH public keys one of which signs what it says of its takes (none: the key first seen). `show change` and `show board` ask those that follow the repository they are run in. Which repositories follow which is known where they are kept, and a repository that is taken may be public where those that take it are not, so the machine's file says and no flake attribute does. Each is optional. A variable that is set and not empty is taken over the file's word. provable does not write it: a machine's configuration does. |
| `provable/passes/<key>.json` in the binary cache's folder or object store | `admit` | A pass as it is shared between machines (`provable.shared_pass.v1`), when the target names `passKeys`: the key, the pass record byte for byte as the machine that made it keeps it (`record`), and that machine's signature (`algorithm`: `mldsa65`, `public`, `signature`, in base64), which is the ML-DSA-65 signature of three lines: `provable-pass-v1`, the key, and the SHA-256 of the record. Written once, by a gate with `passAuthority`; one that is there is left as it is. |
| `provable/rechecks/<key>/<run>.json` in the binary cache's folder or object store | `admit` | One run of a pass again as the machine that ran it saw it end (`provable.shared_recheck.v1`): the pass's `key`, the `run`, the recheck record byte for byte (`record`), and that machine's signature (`algorithm`, `public`, `signature`), the ML-DSA-65 signature of four lines: `provable-recheck-v1`, the key, the run, and the SHA-256 of the record. A gate with `passAuthority` shares each run of its own passes that it has not shared; `provable show evidence --shared` lists and reads them, and so does a gate, for each pass it takes from another machine: those runs and its own decide together, the newest of them all, so a pass whose newest run failed where it was made is not taken (the requirement's `why` names the run and says it was on another machine), and one that is there and cannot be read (not signed by a pinned key, changed, or of another pass) leaves the requirement unmet, saying why. |
| `<state>/shared/rechecks/<key>/<run>.json` | `admit` | That this machine shared that run, and in which cache (`provable.shared_mark.v1`: `url`), so a gate asks the cache only about runs that are new. |
| `provable/working/<target>/<commit>/<system>.json` in the binary cache's folder or object store | `gate --taking` | That a machine of that system took the request for its part of the commit, and when (`provable.working.v1`): `target`, `commit`, `system`, `at`, signed with ML-DSA-65 as a shared pass is (`algorithm`, `public`, `signature`, over five lines: `provable-working-v1`, the target, the commit, the system and the time). A gate that waits for that system reads it, and takes it only when a key in the target's `passKeys` signed it. The first for a commit stands. |
| `provable/answers/<target>/<commit>/<system>.json` in the binary cache's folder or object store | `gate --no-channel` | What the machine of that system says became of its part of the commit (`provable.answer.v1`): `target`, `commit`, `system`, `at`, and `unmet`, each requirement of that system the commit does not meet there (`kind`, `name`, `why`), signed with ML-DSA-65 as a shared pass is (`algorithm`, `public`, `signature`). A gate that waits for that system reads it, and takes it only when a key in the target's `passKeys` signed it. The first answer for a commit stands. |
| `provable/manifests/<sha256>.json` in the same place | `admit` | The manifest of a shared pass's outputs, unsigned: it is named by the SHA-256 of its bytes, which a gate that takes it checks. |
| `<state>/locks/<commit>/<system>.json` | `build`, `admit` | The lock (`provable.lock.v1`): for one commit and system, each entry's derivation and output paths, the source's store path and the binary cache. Created once; the same lock again is confirmed. |
| `<state>/.gitignore` | `prove`, `build`, `admit` | `*`, so the state folder is never source. |
| `<cache>/<slot>-<shell hash>-<flake hash>/` | `prove`, `run` | A slot, one per slot name, shell and checkout (the flake's folder): `lock`, `used` (last use), `checkout` (the flake's folder), `bytes` (its size, and after a space what `used` held when it was measured; the size alone, as it was before, from a use's start until that use measures it), `tree/` (the kept inputs) and `cache/<VARIABLE>/`. Removed whole when its checkout's folder no longer exists, when unused for 7 days, or by the budget; its `tree/` and `cache/` emptied when it holds more than its limit. Each is recorded in the step's `output.cache`. |
| `<cache>/roots/shell-<hash>/` | `shell-env` | Holds a development shell's environment from Nix's garbage collection: `shell` (a Nix profile) and its generations `shell-<n>-link`, each of which Nix registers as a root: the one the profile names and those the remembered sessions name, four at most (a check's shell root has the one), and `homes/<VARIABLE>/`, the session's tool homes (`provable.homes`). `session.json` (`provable.session.v2`) is the sessions of the four states of the tracked files used last, the one used last first, each with the key of the files it was evaluated from and the generation that holds its shell; written whole by an evaluation, and by a use of one that was not the last; `failed` is the key of the files a prompt last failed to load the shell from. `<hash>` names the flake's absolute path and the shell attribute. `used` is its last use. |
| `<cache>/roots/provable-<hash>/` | `shell-env --deferred`, `shell-hook` | Holds a `provable` in the store that a session's lines name (`provable`, a link Nix registers as a root): one folder for each such `provable`, `<hash>` naming its store path. `used` is when a session last called it. |
| `<cache>/roots/check-<check>-<hash>/` | `prove`, `run` | Holds a check's shell the same way (`shell`), and what its `env` names in the store (`env-<digest of the paths>`, `-1`, …; the last run's only). A family's shell is in the family's folder, and what a member's variables name in the member's own (`check-<check>.<item>-<hash>`). `<hash>` names the flake's absolute path. |
| `<cache>/roots/run-<run>/`, `<cache>/roots/runs.lock` | `prove`, `admit`, `due` | Holds what a run's checks read while it runs: the store paths of their `inputs`, from the run's evaluation to its end (`reads`, `reads-1`, …, links Nix registers as roots). The run holds the folder's `lock`, and removes the folder when it ends; one whose lock nobody holds was left by a run that was killed, and the next run removes it. `runs.lock` is held while a run makes its folder or looks for such ones. |
| `<cache>/roots/outputs-<check>-<flake hash>/` | `prove` | Holds the latest outputs of one check of one flake, or of one member of a family (`outputs`, a link Nix registers as a root). A pass or a hit points it at that pass's outputs; the outputs it held before are deleted from the store (`nix store delete`), unless another root holds them. When the store no longer has a pass's outputs, the pass still stands; the check runs to make them (`output.reuse.outcome` is `outputs_gone`) only when a check that consumes them may run or the check is named on the command line. |
| `<cache>/roots/lock-<system>-<hash>/` | `build` | Holds the newest lock's outputs (`lock-<commit>`, `lock-<commit>-1`, …); a later commit's lock replaces them. `<hash>` names the flake's absolute path. |
| `<cache>/roots/outputs-*/bytes` | `prove` | The size of the outputs that root holds, counted toward `--cache-budget`. |
| `<cache>/roots/released.jsonl` | `prove`, `admit`, `gc`, `due` | Every store path a root of provable's let go, one JSON object to a line, added under the file's lock: `at`, the `pid` and `command` of the process, the `path`, `why` (`replaced`: a check's newer outputs took its root; `evicted`: for the cache budget; `expired`: its root went unused past its time to live; `channel`: a channel no longer offers it), whether the store `deleted` it (not when another root still held it), and an `error` when Nix could not be asked; and every root folder let go for its time to live (`root`, with `at`, `pid`, `command` and `why`, `expired`), since what it held is then the store's to collect. Its older half is cut when it passes 1 MiB. A release newer than the newest collection covered makes a collection due (`provable machine gc`). A step that finds outputs it consumes gone from the store (a consumed copy, `scratch_failed`, or a family member's item, `item_unreadable`) says in its summary which process released them, when and why, from the newest line for that path, or that no root of provable's on this machine did, so something else deleted them, and which collection of provable's deleted them, when one did; and lists the lines under `details.gone` (`path`, `released`, `collected`). |
| `<cache>/collections/<started>-<pid>-<number>.json` | `gc`, `due` | One garbage collection of the store (`provable.collection.v1`), written create-only when it ends, numbered within its process (six digits) since two of one process may begin in one millisecond: `started`, `ended`, `seconds`, the `pid` and `command`, `why` (`first`: none had run here; `released`: roots were let go since the newest; `asked`: `provable machine gc`), how many releases it covered (`released`) and the newest one's time (`released_through`), the root folders it let go first (`expired`), how many paths it `deleted` and what Nix `said`, an `error` when Nix failed, and the bytes free where the store is before and after (`free_before`, `free_after`). Small, one for each collection. |
| `<cache>/collections/collected.jsonl` | `gc`, `due` | Every store path a collection deleted, one JSON object to a line (`at`, when the collection began; `pid`; `path`), written before its record, under the file's lock. Its older half is cut when it passes 32 MiB. |
| `<cache>/collections/cache/<cache>/<started>-<pid>-<number>.json` | `gc` | One collection of a binary cache (`provable.cache_collection.v1`), written create-only: the cache's `cache` URL, when it `started` and `ended`, its `pid` and `command`, each holds file read (`holds`: its `object`, `repository`, `target`, `written`, how many `paths`, and whether it `lapsed`), how many `paths` the cache has, how many are `held`, kept as `young`, or `collectable` (and their bytes, `collectable_bytes`), whether it was `deleting` or only saying, since when holds files were seen (`holds_since`), and what could not be done (`errors`). `<cache>` is a digest of the cache's URL. |
| `<cache>/collections/cache/<cache>/collected.jsonl` | `gc` | Every path a collection deleted from that cache, one JSON object to a line (`at`, `pid`, the store `path`, and the archive's `bytes`); its older half is cut when it passes 32 MiB. |
| `<cache>/collections/cache/<cache>/narinfos.json` | `gc` | What collections learned of the cache's records, which never change once written (each path's `store_path`, archive `url`, `references` and `file_size`), with when holds files were first seen and when the last collection ended: replaced at each, and an entry dropped when its path is gone from the cache. |
| `provable/holds/<repository>/<target>.json`, in a binary cache | `admit` | What a target's channel holds there (`provable.holds.v1`, above), replaced each time the gate publishes the channel; `<repository>` is a digest of where the channel is published. |
| `<cache>/machine/store/` | `prove`, `due`, `recheck`, `admit`, `take`, `build`, `shell-env`, `shell`, `run`, `deploy`, `gc` | The store's lock: `lock`, held shared by every run of provable's between what Nix makes for it and the root provable gives that, and alone by a collection, which takes it only when no run holds it; and `held/`, one small note per holder, removed when it lets go, which a collection that cannot run names. |
| `authorities.lock` in the flake's folder | `authority sync`, `authority endorse` | The flake's declared authorities, committed with it: `{"version": 1, "authorities": {NAME: {...}}}`, each with its `holder`, `algorithm`, `presence`, its `public` key line, and an `endorsement` when it has one (`by`, the endorsing authority's name in the lock, and its `signature`, base64, over `provable-authority-endorsement-v1`, NAME, `holder`, `algorithm` or `-`, `presence` and `public`, each on a line). Keys sorted, written whole. Read by `lib.pin`, the gate of a target that requires its authorities, and `provable status` (drift: a key held here, as the machine's routes have it, that is missing or is not the lock's, `machine.authority_drift`, which makes the status `attention`; never re-pinned by itself). |
| `<cache>/root/pending/<host>.json` | `root pending HOST`, `root approve` | What waits for root on `host`, as this machine last found it: `host`, `at` (when that last changed), and the `requests`. One small file for each machine asked, replaced whole (written beside it and renamed over it); `provable status` reads those not yet ended. |
| `/etc/provable/root.json` | `nixosModules.root` | What the machine declares of root (`provable root serve --config`): `machine`, `approvedBy`, `scopes`, `grantLimit`. |
| `/var/lib/provable-root/` (`provable root serve --state`) | `root serve` | The root service's records, create-only, readable by root alone: `requests/<id>.json` (`provable.root_request.v1`: `id`, the nonce; `machine`; `command`, its words; `asked_by`; `issued` and `expires`, seconds since 1970), `approvals/<id>.json` (`provable.root_approval.v1`: the `request`, `issued`, and the key's `algorithm`, `public` and `signature` over the request's fields and `issued`), `grants/<issued>-<digest>.json` (`provable.root_grant.v1`: `machine`, `scope`, `holder`, `issued`, `expires`, and the key's), `revocations/<issued>.json` (`provable.root_revocation.v1`), `runs/<id>.json` (`provable.root_run.v1`: the `request`, what `authorized_by` it, `approval` or `grant <record>`, `started`, `ended`, `exit_code` or `error`, its `log` and the end of it, `tail`), and `logs/<id>.log`, the command's output. One request runs once: its run record is what says it ran. Small records, one set for each request; nothing removes them. |
| `refs/provable/channel/<target>` in the flake's repository | `admit` | The target's channel: one commit for each move, holding `channel.json` (`provable.channel.v4`: the target, the commit, each system's offers, and with `channelSource` a `source`: `url`, `ref`, `nar_hash`, `code`, `outputs` and `packages`, each system's packages by name with their derivations. A build's offer names a `binary_cache` only when the flake declares one for those who follow. A record of `provable.channel.v5` also names, for each build's offer, the `nar_hash` of what its path holds, as the gate read it (from its own store for its own system, from the binary cache for another's); records are written as v5. Channels last published as `provable.channel.v4`, or as `provable.channel.v3` or `v2`, where every build's offer named the cache its gate read it at, with and without a source, or as `v1`, where every offer was a check's outputs, are still read and moved on from), the generated `flake.nix`, and with `channelCosigner` `channel.sig` (`provable.cosignature.v1`: `algorithm`, `public`, `moves` and `signature`). Written with Git's own commands; the working tree and the branches are not touched. |
| `refs/provable/wanted/<target>` in the flake's repository | `gate --wait` | The commit whose builds a gate is waiting on: a signed commit holding `wanted.json` (`provable.wanted.v1`: `target`, `commit`), after the commit to build, and, when the target names a `channelCosigner`, `wanted.sig` (`provable.cosignature.v1`, `moves` 0): the co-signature of that key over `provable-request-v1`, the target and the SHA-256 of `wanted.json`, which is no channel's message. A machine that proves for the gate builds it only when `provable machine request` accepts it. The newest request replaces the one before (the ref is pushed forced, and is no history). A gate that asks again for the commit its own request already names, asked as a builder requires, makes no other: nothing is signed or pushed. |
| `refs/provable/source/<target>` in the flake's repository | `admit` | With `channelSource`: the admitted commit the channel names, which the channel's flake fetches the source by. It moves with the channel, and is pushed to the channel's remote before the channel is. No branch. |
| `refs/provable/taken/<input>` in a repository that takes an input | `take` | What the repository says of its takes of the input: one commit for each take, after the one before, holding `took.json` (`provable.took.v1`): the `input`, the `commit` taken and the `channel_commit` that names it, the commit the lock named before (`from`), the `branch`, the commit it was at (`branch_at`) and the one `made` on it, `at`, how it `ended` (the name a take's record has for it), the checks that `failed`, and those that `differed` (each with its state before and after). It holds no words of a log, of an error or of the input's commits: names and commits only. Signed as the repository's channel is when its target has a key to sign with; pushed to the target's `channelRemote`, and written only when the target names one. |
| `<state>/takers/<digest>.json` | `show change --taker` | The key a repository's word about its takes is taken by (`provable.taker.v1`): its `address`, the SSH public `key` that signed its newest signed word when it was first read here with no key given, and `at`. Written once; while it is there only that key's word is read. Removing it has the next reading remember the key it finds then. `<digest>` is of the address. |
| `refs/provable/seen/<digest>/<input>` in a repository | `show change --taker` | Another repository's taken refs, as last fetched from the address the digest is of. Small, replaced by each fetch, and read only by that command. |
| `refs/provable/qualified/<target>/<deployment>` in the channel's repository | `deploy run`, `deploy verify` | What a deployment with a `--qualified-authority` proved: one signed commit for each commit of the target it qualified, holding the channel's `channel.json` and `flake.nix` for that commit and `qualification.json` (`provable.qualified.v1`: the target, the commit, the path, the deployment, its record of the proof, and the channel's commit). Its parents are the ref's commit before and the channel's commit. Forward only, and pushed to `--qualified-remote` before it moves, as a channel is. |
| `<cache>/roots/channel-<target>-<repository hash>/` | `admit` | Holds what a target's channel names now for this machine's system (`current-<system>-<offer>`) and named before its last move (`previous-…`), links Nix registers as roots, and `used`. Another system's offers are not in this store and are not held. When the channel moves, the offers it no longer holds are deleted from the store unless another root holds them. Removed, with its offers, when no gate has published to it for 30 days (`output.roots.expired`, with `offers`). |
| `<cache>/locks/run-<flake hash>` | `prove` | The lock of one checkout, held to its end by a run whose checks make or read outputs, so that no other run deletes outputs it reads; a second such run waits. It names the run that held it last (`<run> <pid>`). |
| `<state>/provable-service/<name>.json`, where `<state>` is `XDG_STATE_HOME` or `~/.local/state` | read by `prove` | A service as the machine declares it (`provable.service.v1`), written by whatever configures the machine: `name`; `label`, what its lock is named for; `stop` and `start`, each a command that does that and confirms it (for a launch agent, `provable machine service stop launchd … --holding` and `provable machine service restart launchd … --holding`); and optionally `health`, a command whose status 0 says it is healthy, `health_delay`, the seconds after a start before health is first asked, and `health_within`, for how many seconds it is asked again; and `may_stop`, a command asked while the service runs, before every stop for a deployment or a check: status 0 when it may be stopped now, 75 when not now, anything else when that could not be told (empty or absent: it always may). A check that borrows the service is given what this says. |
| `<state>/provable-turns/<name>.json`, `<name>.lock` and `deciding`, where `<state>` is `XDG_STATE_HOME` or `~/.local/state` | `machine turn` | A job that wants a turn or has one (`provable.turn.v1`: `name`, `asked`, `holds`, `since` when it first wanted this turn, `until` when that lapses if it does not ask again, and `waits`, why it could not start when it last asked). Replaced as it changes and removed when the job ends: the machine's state, not a record. The lock file is held by the job's process while it runs, so a job whose process is gone is not running whatever its file says. A job that neither runs nor wants a turn (its file lapsed, or it ended) has its file and its lock removed by the next job that decides, so a job the machine no longer keeps leaves nothing; `deciding` is held while one job decides. A handful of files of a few hundred bytes. |
| `<state>/provable-service/<label>.lock` | `service`, `prove`, `deploy run` | The turn of one service: held by a restart, a stop or a removal for as long as it takes, by a deployment that replaces the service, and by a check for as long as it borrows the service. Whoever takes it writes who it is in the file, one JSON object: `pid`, `purpose` (`deployment <name>`, `check <name> in run <run>`, `provable machine service`) and `since`. One that has to wait reads it and says who holds the turn, on standard error and, for a check, as a `wait` event in its step's log. The file keeps the last holder after it lets go: whether the turn is held is the lock's, not the file's. |
| `<cache>/locks/recheck-<flake hash>` | `recheck` | The lock a recheck of one checkout holds while it runs, naming its process: what a second recheck finds held, and what the next run in the checkout reads to stop the first. A process is signalled only while it holds the lock. |
| `<state>/recheck.log` | `prove --then-recheck`, `admit --then-recheck` | What the recheck started behind the last such run said; written anew each time. |
| `<cache>/locks/exclusive-<name>` | `prove`, `run` | The machine-wide lock a check names in `exclusive`, held while its command runs. It names who held it last (the run, the check and the checkout). |
| `<cache>/machine/` | `prove` | The machine's lock (`exclusive = true`): `machine`, held shared by every step whose command runs and alone by an exclusive check; `gate`, passed through by every step (shared, so steps starting together do not hold each other back or say they waited) and held alone by an exclusive check while it waits and runs, so that it is not kept waiting by steps that keep starting; and `held/`, one small note per holder (its run, check and checkout), removed when it lets go, which an exclusive check reads to say what it waited for; and `waiting/`, a note of the same kind from an exclusive check while it holds the gate and waits for the machine, removed when it holds the machine or gives up, so that a step held at the gate names the exclusive check first and then what that waits for. `provable status` reads both. |
| `<cache>/status.json` | `prove`, `admit`, `take`, `due`, `recheck` | The machine's status (`provable.status.v3`, as `provable status --json` says it) of every repository named under `status/repositories/`, replaced whole whenever it is published (`provable status`, Published). One file, of a size that grows with the repositories named and their checks. |
| `<cache>/status/repositories/<id>` | the same | One file for each repository a run of checks has happened in, holding its folder (the one whose `.provable` is the run's state folder; a run given another `--state` names none), named by the first 8 bytes of the folder's SHA-256 in hex. Removed when the folder's `.provable` is gone, at the next publish. |
| `<cache>/scratch/<check>-<flake hash>` | `prove`, `run` | Names the scratch folder a failed step of that check kept (`<check>+run-<flake hash>`: the one `provable run` kept). The check's next step, or `run`'s next run of it, removes the folder and the file; any check's step removes both once the file is 7 days old. The step says so in `output.scratch` (`removed`, `kept`, `expired`). |
| `<cache>/roots/*/used` | `prove`, `shell-env`, `run` | The root's last use. `prove` removes a root folder whose `used` is older than its time to live, 7 days for a check's outputs and for a `provable` that sessions name, and 30 days for the rest, naming it in that step's `output.roots.expired` (`root`, `last_used`, `unused_days`, and for outputs `released`: their `path` and whether they were `deleted`). Outputs are deleted from the store; Nix may collect the rest of what was held. |
| `$TMPDIR/provable-<run>/<check>/` | `prove` | Scratch: the check's `HOME`, `tmp/`, without a cache `inputs/`, and with `outputs` the folder `outputs/`. Removed on a pass, kept on a failure. |
| `$TMPDIR/provable-run-<time>-<pid>/<check>/` | `run` | Scratch, always kept. |

Files a repository may hold for agents, not read by provable: `.claude/settings.json`, whose
session hook writes the line `provable shell-env --deferred` prints, so every command loads the shell the project has then, and whose sandbox allows `~/.cache/nix` and
`~/.cache/provable`, which holds the session's tool homes.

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
| `helper` | The program that speaks to the machine's hardware key store (`make-key`, `public`, `sign`, `seal`, `open`: for the Mac `provable-key` (also installed as `enclave-key`, its earlier name), from `hardware/enclave_key.swift`, the package `enclave-key`, and for a machine with a TPM 2.0 `tpm-key`, from `hardware/tpm_key.sh`, both packages of provable's flake); needed for the `sealed` and `hardware` forms. |

A use on a record names the domain and the chain, root first: `home: home-root > cache-writer
(key file …)`. An `--authority NAME=FILE` stands over the file's route of that name.

## Nix helpers

provable's flake provides `templates.cargo` (also `templates.default`), a new Cargo project
checked and gated from its first commit (`nix flake init -t <provable>#cargo`), `lib`,
helpers for declaring checks in any flake (`nix/lib.nix`), `homeManagerModules.machine`, for what a machine does of provable's on macOS, and
`nixosModules.machine`, the same for a NixOS system (both below).
A project takes provable as a flake input and uses `provable.lib`.

| Helper | Gives |
|---|---|
| `lib.check { command; inputs; … }` | The same check, its attributes checked: one provable does not know (a misspelling such as `timout`) is an evaluation error, as is a missing `command` or `inputs`. |
| `lib.cargo { pkgs; src; shell; cargoLock ? src + "/Cargo.lock"; outputHashes ? { }; allowBuiltinFetchGit ? false; slot ? "workspace"; data ? src; env ? { }; members ? { }; timeout ? null; testFiles ? [ ]; apart ? { }; incremental ? false; }` | `incremental` says whether `clippy` and `compile` build incrementally; off (`CARGO_INCREMENTAL=0`), a test binary is the same for the same source whatever the slot built before, so its tests are reused, and an edited crate is compiled whole. Either way they build without debug information (`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`) and give rustc `--remap-path-prefix` from the working tree to `/provable/source` and from `CARGO_TARGET_DIR` to `/provable/target`, after every flag Cargo gives it, through a rustc wrapper (`RUSTC_WRAPPER`, which runs a `RUSTC_WRAPPER` the shell sets in turn, and reads `provable-rustc` in `CARGO_TARGET_DIR`; one named only in a Cargo configuration is not run); `compile` writes `binaries.json` and `cargo.json` at those paths too. So two slots of one source make the same binary. A test binary that still names a folder of its slot (a path taken in as text when it compiled, `env!("CARGO_MANIFEST_DIR")`) is said in `compile`'s log and by the event `names_slot` (`binary`, `path`): its tests' keys are of this checkout. | `apart` sets tests apart by name: each attribute is a nextest filter (`apart.slow = "test(/slow_/)"`), and its tests are a family of their own, `tests-<name>` (`tests-<name>.<binary>`), declared as `tests` is, which then runs every test but those; a binary with none of a family's tests passes having run none. An attribute may instead be `{ filter; data; }`, for tests that read other files when they run than the rest do: that family's members then run in a copy of its own `data` and not the workspace's, so each family runs again only for the files its own tests read. A test given less than it reads fails for the missing file. `env` is variables every test is given beside the shell's, `members` those one test binary alone is given, by its name (`members."app.reads_corpus".env.CORPUS = corpus`), in every family (Flake attributes: `env`, `members`), and `{ filter; env; }` those one family set apart is given; a dataset named so, and not in `shell`, runs again only the binaries that declare it, and is fetched only when one runs. A test must fail without a variable it needs: one that returns early has passed. `apart` is for tests much slower than the rest, so that the others' answer does not wait for them (`provable show costs` says which they are); a target that requires `tests` requires `tests-<name>` too, or those tests gate nothing. The checks of a Cargo workspace: `fmt` (`cargo fmt --check`: from a workspace's root, every member), `clippy` (`cargo clippy --all-targets`, warnings denied), `compile` (`cargo nextest run --no-run`) and the family `tests`, run offline in `shell` (which provides cargo, rustfmt, clippy, cargo-nextest and a linker) on the crates `cargoLock` names, vendored by Nix (`outputHashes` for git dependencies). `clippy` and `compile` share the kept slot `slot`, with `CARGO_TARGET_DIR` kept; `fmt` builds nothing and keeps nothing. `compile`'s outputs hold one folder for each test binary: the binary, the binaries and build-script outputs of its package, and nextest's and Cargo's descriptions of it. `tests` has one member for each (`tests.<binary>`, where the name is nextest's id for the binary with `::` written `.` and `/` written `-`), which runs that binary alone with nextest in a copy of `data`, so it runs again only when its binary or `data` changes. `data` is what the tests read when they run, laid out as the workspace is and holding its root `Cargo.toml`; a test finds it through `CARGO_MANIFEST_DIR` read at run time, since `env!("CARGO_MANIFEST_DIR")` names the folder the binary was compiled in. `testFiles` is the family's `testFiles`: the files that hold only tests, for red. Where its tests send their results (`lib` from provable's flake), the family declares `selectTests` (`SELECT_TESTS`): a test named `<binary>$<test>`, as its event names it, is run alone by the nextest filter `test(=<test>)`, the names joined with `\|`. |
| `lib.pytest { pkgs; python; src; testFiles ? [ ]; args ? [ ]; timeout ? null; }` | A pytest suite's check, `tests`: `python` (an interpreter with pytest, `pkgs.python3.withPackages (p: [ p.pytest ])`) runs `python -m pytest` with `args` in a copy of `src`, the check's `inputs`, with provable's plugin (`nix/provable_pytest.py`, on `PYTHONPATH`) and pytest's cache off. The plugin sends each test's start and end as an event (`test_started`, `test`), named by pytest's node id (`tests/test_calc.py::test_negative`), and runs only the node ids listed in the file `PYTEST_SELECT` names when it is set (`selectTests`), so a fix's red runs its named test alone; `testFiles` is passed on as the check's. The project writes nothing for provable in its suite, and a `conftest.py` of its own still runs. |
| `lib.eventTools pkgs` | The event tools as a package: `bin/provable-event` and `bin/provable-nextest-events` (above). Built from provable's two event crates alone, in a workspace of their own with its own lock file (`nix/event_tools`), so it is built again only when they change. `lib.cargo` uses it for its tests: each test binary runs under `provable-nextest-events`, with cargo-nextest told to report as libtest does (`NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1`, `--message-format libtest-json-plus`, a format nextest calls experimental), so every test's result is an event. A flake whose scripts send events puts the package in the shell its checks use. `lib` taken from provable's flake has it; `nix/lib.nix` imported alone, without provable's crates, has none, and its `cargo` runs tests without sending their results. |
| `lib.pin LOCK NAME` | The public key line (`mldsa65 <base64>`) of the authority `NAME` in the lock file `LOCK` (`./authorities.lock`), for a pin (`signedBy`, `approvedBy`, `provable.root.approvedBy`): no key copied by hand. A name the lock does not have is an evaluation error. The flake declares its authorities as `provable.authorities.<name> = { holder = "<machine>"; algorithm = "mldsa65"; presence = true; }` (`holder`, the machine that holds the key, as `provable authority sync --machine` names it; `algorithm`, none for the hardware's first kind; `presence`, a key that asks for its holder at each signature), which `provable authority sync` reads. |
| `lib.routes { authorities; machine; helper; keys; extra ? { }; }` | A machine's routes file, as an attribute set to write with `builtins.toJSON` (`provable.routes.v1`): a `hardware` route for each of the flake's declared `authorities` that `machine` holds, its handle at `<keys>/<name>.handle`, where `provable authority sync` makes it; none for a key another machine holds. `helper` is the machine's hardware key program, and `extra` its other routes (a sealed secret, one a vault keeps), which replace a generated one of the same name. |
| `lib.cargoPin { pkgs; src; input; }` | A check that every crate `Cargo.lock` takes from the repository of the flake input `input` is at the commit `flake.lock` has for that input: a source taken both as a flake input and as a Cargo git dependency has two pins, and this fails, naming both commits, when they differ or when no such crate is locked. `src` holds both lock files. |

### `homeManagerModules.machine`

A home-manager module (`nix/home_manager.nix`) for what a machine does of provable's, as its
user, on macOS: it deploys what channels name and what its own configuration holds
(Deployments, below), builds what a gate elsewhere asks it for, takes the newest admitted
commit of each input a repository here takes, and runs what is due. It moves no lock file
of the configuration it is part of, and builds no configuration.

| Option | Default | Meaning |
|---|---|---|
| `provable.package` | provable's flake's `provable` | The provable command the switch and the agents run. |
| `provable.flake.path` | | The checkout of the flake holding the home configuration: the repository its own deployments (`provable.deployments`) are recorded as being of. Needed only with one. |
| `provable.routes` | `null` | The machine's routes file (The routes file): a background service has no login shell to name it in `PROVABLE_AUTHORITIES`, so the programs the module installs are told here. |
| `provable.capacity` | `2` | How many of the machine's jobs that run a repository's checks (a build for a gate elsewhere, a take, a run of what is due) run at a time (`provable machine turn`). A build goes before the others whatever the count. |
| `provable.hint.listen` | `null` | Where this machine listens to be told to look (`HOST:PORT`): the machine's service manager owns the socket (launchd's `Sockets` on the looking agent itself, with `inetdCompatibility`; a systemd user socket unit `provable-look.socket`, bound with `FreeBind`, which each run of the unit starts as it ends, since systemd starts no socket while its unit runs; one whose address changed listens at the new one once it is started again, at the next login) and starts the machine's look (`provable-look`) on a connection, at once. No process of provable's waits: the program takes the hints that are waiting as it starts (`provable machine hint drain`), and one that comes while it runs starts it once more. launchd binds when the agent is loaded, so an address that is not there at login gets no hints until the agent is loaded again: give a Mac one that always is (`127.0.0.1`, with whatever the machine uses to make that port reachable). `null`: the interval alone. |
| `provable.namedAgents` | `false` | Whether provable installs its background agents itself where this home-manager would start them through `/bin/sh`, so that macOS shows each under its own name and not as "sh" (below). With a home-manager that names agents itself it changes nothing. |

The machine's jobs are programs in the profile, each with a launchd agent of its name that
runs when it loads and every `interval` seconds of its own, one run of each at a time, and
logs to `~/Library/Logs/<its name>.log`:

| Program | Each run | Interval |
|---|---|---|
| `provable-look` (`nix/look.nix`) | asks the channel of each deployment that has one (`provable-deploy-<name> want`), then proves what is asked of the machine (`provable-prove-<name>`); also runs at once when the machine is told to look | the smallest a deployment or a repository proved for names |
| `provable-gate-<name>` | one turn of the repository's gate (`provable gate`): its takes, what is due, what its branch brings | `provable.gate.<name>.interval` |
| `provable-gc` (`nix/gc.nix`) | the machine's collection (`provable machine gc --binary-cache`): its store, and the binary cache it collects | `provable.gc.interval` |

Proving for a gate elsewhere and a turn of a gate here each run a repository's checks, so
each asks for its turn before its work (`provable machine turn`, `nix/turn.nix`): at most
`provable.capacity` of them run at a time, and what a gate on another machine waits for
goes before the others. Proving asks once it has seen that something is asked for; a gate
asks each time, and a turn that finds nothing new ends at once. A job whose turn it is not says
why in its log and asks again at its next interval. A machine that declares nothing for a
job has no program or agent for it. For a NixOS machine, see `nixosModules.machine`, below.

macOS names a background item by the file its agent starts. Where home-manager has the
agent option `waitForNixStore`, the module turns it off, so the agent starts through
home-manager's launcher and is shown under its own name; started at login before the Nix
store is there, that agent fails once and runs again at its next interval. With an
older home-manager an agent starts through `/bin/sh` and is shown as "sh", which tells a
person nothing. `provable.namedAgents = true` has provable install its agents itself there
(`nix/named_agents.nix`): each is `provable.<name>` in `~/Library/LaunchAgents` and starts
`~/Library/Application Support/provable/agents/<name>`, a small file named after the agent
that waits for the Nix store and runs the agent's program, so macOS shows `provable-look`, `provable-gate-<name>`
and `provable-deploy-<name>`. An activation step
(`provableAgents`) unloads and removes those no longer declared, then installs the rest
and brings to what is declared only those that changed, through `provable machine service` (`…/provable/installed` lists what it installed); no
`launchd.agents.provable-*` is then declared.

#### Deployments

A deployment puts a store path into place, wherever it runs (its places: an application
copied to its folder, an app installed on each of some phones, a machine switched to a
system). What it wants comes from a channel or from the configuration itself.

`provable.deploy.<name>`, in both modules, asks a channel what it wants, with no flake
input that names the channel and no lock file to move. This is also how a machine deploys
its own configuration, which cannot name the system it is built into: the configuration's
repository has a target for it that requires its build and offers it, and each machine of
that configuration deploys what that target's channel names.

| Option | Default | Meaning |
|---|---|---|
| `provable.deploy.<name>.url` | | The Git repository the channel is published in, as Git reaches it from this machine: the publisher's own, or where its gate pushes the channel (`channelRemote`). |
| `provable.deploy.<name>.target` | `"main"` | The target whose channel says what is deployed: `refs/provable/channel/<target>`. |
| `provable.deploy.<name>.offer` | the name | The offer's name in the channel's record, for this machine's system. |
| `provable.deploy.<name>.signedBy` | `[ ]` | The keys the channel's commit must carry the signatures of: SSH public keys, one of which must have signed it, and co-signing keys (`mldsa65 …`), one of which must have co-signed it. Empty: any commit the ref names is deployed. |
| `provable.deploy.<name>.binaryCache` | `null` | The binary cache the offer's path is fetched from when it is not in this machine's store, as this machine reaches it. `null`: the address the channel's record gives; with none there, the path is expected to be here. |
| `provable.deploy.<name>.cacheAuthority` | `null` | The name of the authority that binary cache is read as, as the machine's routes file (`provable.routes`) has it. `null`: the cache is asked with no credentials of provable's giving. |
| `provable.deploy.<name>.interval` | `30` | Seconds between looks at the channel; the machine looks at the smallest interval anything it does names. |
| `provable.deploy.<name>.command` | | The deploy command: an executable called with the path (see `provable deploy`). |
| `provable.deploy.<name>.timeout` | `3600` | Seconds the command may run before its processes are stopped and the attempt is failed. |
| `provable.deploy.<name>.retryInterval` | `60` | Seconds the agent leaves between attempts at the same path and command while the deploy command does not succeed. Another path or command is attempted at once. |
| `provable.deploy.<name>.verify` | none | The verify command: an executable called with the path once it is deployed, to prove it (see `provable deploy`). |
| `provable.deploy.<name>.verifyDetached` | `false` | `true`: the verify command is started by the machine's service manager, apart from provable's processes (`--verify-detached`), for a verify that observes the machine: on macOS a process below provable is shown less of it (`netstat` lists no other process's sockets). macOS only: the NixOS module refuses it, as the home-manager module does on another system. |
| `provable.deploy.<name>.verifyInterval` | `3600` | Seconds between runs of the verify command once the path is deployed. |
| `provable.deploy.<name>.approvedBy` | `[ ]` | The public keys that may approve what the deploy command holds, each `mldsa65 <base64>` (see `provable deploy`). With none, nothing can authorize a hold. provable checks an approval's signature itself. |
| `provable.deploy.<name>.approveAuthority` | `null` | The name of the authority whose key signs an approval or a blessing made on this machine, as the machine's routes file (`provable.routes`) has it: an `mldsa65` key the hardware holds, one of `approvedBy`. |
| `provable.deploy.<name>.service` | `null` | The long-lived program the deployment replaces, when it is one (home-manager on macOS; the NixOS module refuses it). provable then does the replacing: before `command` it stops the program through its launch agent, after it starts it and asks its health, and it puts back the path deployed before when the program does not come back healthy. The module declares the service to the machine under the deployment's name (`<state>/provable-service/<name>.json`), which is what a check borrows (`borrows`), and loads its property list again when that changed and the service was deployed before. |
| `provable.deploy.<name>.service.label` | | The launch agent's label, which is also what the service's turn is named for. |
| `provable.deploy.<name>.service.agent` | | The launch agent's configuration, as launchd reads it (`ProgramArguments`, `KeepAlive`, `AssociatedBundleIdentifiers` and the rest); `Label` is `label`. The agent is the only thing that starts the program. |
| `provable.deploy.<name>.service.program` | `null` | The program the agent runs, by its place. With it, a stop also ends a copy of it that something else opened, and a start is not confirmed while one runs beside the agent's. A copy is a process of that program started with no arguments, as opening the application starts it: the same program run with arguments (a command of its own, from a terminal) is left alone. |
| `provable.deploy.<name>.service.mayStop` | `[ ]` | A command that says whether the service may be stopped now: status 0 when it may, 75 when not now (it is doing something a stop would cut short), anything else when that could not be told. Asked while the service still runs, before every stop for a deployment or for a check that borrows it stopped. Not now leaves the service untouched: the deployment is not yet, and is tried again after `retryInterval`; the check does not start (`service_not_ready`). Empty: it may always be stopped. |
| `provable.deploy.<name>.service.running` | `true` | Whether the program stays running once started; `false` for one started when something asks. |
| `provable.deploy.<name>.service.settle` | `2` | Seconds after it starts that the program must still be running as the process it started as. |
| `provable.deploy.<name>.service.health` | `[ ]` | A command that says whether the service is healthy: status 0 when it is. Asked after every deployment, and before and after every check that borrows the service. Empty: not asked. |
| `provable.deploy.<name>.service.healthDelay` | `0` | Seconds after a start before health is first asked. |
| `provable.deploy.<name>.service.healthWithin` | `0` | For how many seconds health is asked again, once a second, before the service is not healthy. |

Each time the machine looks it runs `provable-deploy-<name> want`: `provable deploy want
<name> --channel …`, which asks the channel and records what it offers.
`provable-deploy-<name> undo` is refused: going back to an earlier commit of the channel is
not built.

`provable.deployments.<name>`, in both modules, is a deployment of the configuration's own
content: something its flake holds or builds, wanted by the configuration's own commit,
with no channel underneath and no gate's judgement of it. What decides whether it acts is
its command, which may hold until what it would do is approved.

| Option | Default | Meaning |
|---|---|---|
| `provable.deployments.<name>.path` | | The store path to deploy: a folder of the flake (`"${./stacks/dns}"`) or a package it builds. |
| `provable.deployments.<name>.commit` | `null` | The configuration's own commit, which wants the path. `null`: the commit the switch was told it switches to (`PROVABLE_DEPLOY_COMMIT`, which a deployment's command is given), and `unknown` for a switch made by hand. A configuration that names its own commit here (`self.rev`) is a different build at every commit, which a target that requires its build refuses. |
| `provable.deployments.<name>.target` | `"main"` | What the deployment's records and approvals name as its target. |
| `provable.deployments.<name>.command`, `timeout`, `retryInterval`, `verify`, `verifyDetached`, `verifyInterval`, `approvedBy`, `approveAuthority`, `service` | as above | As for `provable.deploy.<name>`. |

Each switch runs `provable deploy want <name>` for each of these (activation entry
`provableDeploy`, before `setupLaunchAgents`), with the path, the commit, the target, the
command and the log. Its repository is the configuration's checkout (`provable.flake.path`),
so `provable deploy wait --commit` asks there which commit came first.
`provable-deploy-<name> undo` is refused: there is no channel to go back on, and going back
is reverting the configuration's commit. A name is declared one way or the other, not both.

For each deployment of either kind the module adds the program `provable-deploy-<name>` to
the profile, which runs `provable.package` as
`provable deploy <run|verify|status|wait|approve|bless|confirm|revoke> <name> …` (`run` when
no word is given), with `/nix/var/nix/profiles/default/bin` after the `PATH` it is given
(launchd's has no Nix, which a deployment that fetches its path calls), and a launchd agent
of the same name, named as above, which runs `provable-deploy-<name> run --agent` at login
and, while the deployment is pending (`pending` exists), again every `retryInterval`
seconds. launchd starts the agent whenever `pending` exists (`KeepAlive.PathState`), and the
pause is `run --agent`'s own, so that a new want and each verify start without it. With a
verify command it also runs every `verifyInterval` seconds (`StartInterval`), when it finds
the path deployed and only verifies it. provable itself is not added to the profile, so a
`provable` the configuration installs does not collide with it. It logs to
`~/Library/Logs/provable-deploy-<name>.log`, which `run` keeps under 1 MiB.

There is no public binary cache for provable yet: a consumer builds `provable.package` with
provable's toolchain on first use and on each update of its provable input.

| File (under `~/.local/state/provable-deploy/<name>/`) | Written by | Meaning |
|---|---|---|
| `deployment.json` | `want` | What is wanted: `name`, `repository`, `target`, `commit`, `path`, `command`, `log`, `timeout`, `retry_interval`, `verify`, `qualified_authority`, `routes`, `qualified_remote`, `approved_by`, `approve_authority`, `from`, `from_authority`, and `state`, the version of this folder's files (1): every command refuses a folder with a later one, which a newer provable wrote. Replaced whole. |
| `fetched` | `run` | For a deployment told where its path is fetched from (`--from`): a link to the wanted path's place in the Nix store, registered as a root of the garbage collector's, so the path stays while it is wanted. One for the deployment: it moves to each path that is fetched, and what it named before is let go. |
| `pending` | `want`, `run`, `approve`, `bless`, `confirm` | Present while the wanted path is not known to be deployed and there is something to try: absent while the command holds and nothing new authorizes it. |
| `held.json` | `run` | What the command holds for the wanted path and command: `id`, `summary`, `scope`, `within_scope`, `path`, `command`, `commit`, `since` (when it first named this id) and `record`. Replaced whole; removed when the path is deployed or another path or command is wanted. |
| `approvals/<run id>.json` | `approve`, `bless` | One `provable.deploy_approval.v1` record: `kind` (`approval` or `blessing`), `deployment`, `target`, `path` (an approval's wanted store path; none for a blessing), `covers` (the held id, or the scope), `issued` and `expires` (seconds since 1970), `algorithm` (`mldsa65`), `public`, and `signature`: the ML-DSA-65 signature over the line `provable-deploy-approval-v1` and then the kind, deployment, target, path (`-` for none), what it covers, and the two times, each on a line. Create-only. |
| `confirmations/<run id>.json` | `confirm` | One `provable.deploy_confirmation.v1` record: `deployment`, `id`, `by`, `at`. Create-only. |
| `revocations/<run id>.json` | `revoke` | One `provable.deploy_revocation.v1` record: `deployment`, `at` (seconds since 1970: every approval and blessing issued up to then is void), `by`. Create-only. |
| `attempts.json` | `run` | The current run of identical outcomes for the wanted path (as in `status`). Replaced on each attempt. `reason`, when the latest attempt said one as such: the string its command reported under `reason` in `PROVABLE_DEPLOY_REPORT`, else the last line provable itself said in the output (`provable: …`); its first line, at most 200 bytes. What the command printed otherwise is its own, and no reason. |
| `channel.git/` | `want --channel` | For a deployment that asks a channel what it wants: a bare Git repository holding the channel's commits (each a record and its small flake, never what they name), with `refs/provable/accepted` at the commit last accepted. A move of the channel is accepted only when it comes after that one. Removing the folder starts the deployment from whatever the channel names next. |
| `refused` | `want --channel` | Why what the channel names now was not accepted, or could not be read, in one line; removed when a `want` accepts. `status` gives it as `refused`, and `wait` ends with it when the commit it waits for is not wanted. |
| `deployed.json` | `run` | The path and commit the command last succeeded with, and the record that says so. |
| `records/<run id>.json` | `run` | One `provable.deploy.v2` record each time the outcome for the wanted path changes, a hold names another id (and for each `--force`): `deployment`, `commit`, `path`, `command`, `outcome` (`deployed`, `not_yet`, `held`, `failed`), `held` (what the command said it holds: `id`, `summary`, `scope`, `within_scope`), `authorized` (what authorized the id the command was given to act on, as `by` in `status`; none when it was given none), `exit` (none for a signal or a command that could not start), `stopped` (`timed_out` when its processes were stopped), `attempts` for this path so far and `first_attempt`, `started`, `finished`, `by` (`agent` or `hand`), `forced`, `places` (what the command reported, up to 16 KiB of JSON) and `places_cut` (a report over that, or not JSON, left out), `output_tail` (its last 40 lines, split at newlines and carriage returns, each cut to 400 bytes and all to 8 KiB) and `output_cut` (something was left out). Create-only. |
| `qualification.json` | `qualify` | What the verify command last said (as in `status`). Replaced each time it runs. |
| `qualifications/<run id>.json` | `qualify` | One `provable.qualify.v1` record each time the verify command's answer for the wanted path changes: `deployment`, `commit` (the one that wanted the path then), `path`, `command` (the verify command), `deployed_by` (the deploy record, under `records/`, that put the path into place), `outcome` (`qualified`, `not_yet`, `failed`), `exit`, `stopped`, `attempts` and `first_attempt`, `started`, `finished`, `by`, `places` and `places_cut`, `output_tail` and `output_cut`, as in a deploy record. Create-only. |
| `runs/<run>/` | `run`, `qualify` | One attempt, as a run of one step (`deploy` for `run`, `verify` for `qualify`), laid out as a check's run: `run.json` (`provable.run.v2`, its `command` `deploy`), `logs/<step>.log` (the standard output and error of the commands called, and nothing else), `events/<step>.jsonl` (what provable did and what the commands sent on `PROVABLE_EVENTS`, as for a check), and, when it ends, `steps/01_<step>.json` (`provable.deploy_step.v1`: `name`, `deployment`, `state`, `outcome`, `exit`, `started`, `ended`, `processes` (each command called: `command`, `path`, `started`, `ended`, `exit_code`), and `output.quiet_seconds`, the longest the first command went without output, `output.usage`, what it used of the machine (as for a check, with its history in `usage/<step>.jsonl`), `output.log_cut` when the log was over 1 MiB and keeps its newest half, and, for `verify`, `output.stderr` when the first command wrote to its standard error: `lines`, `bytes`, the `first` five lines and the SHA-256 `digest` of all of it, which `provable status` says as a notice when the path qualified. A verify command is predicted to write nothing there, with nothing to declare: one that has something to say on a pass says it on its standard output). No attempt is made, and no run, when nothing is wanted, the wanted path is deployed, or the agent leaves a hold be. Of each step the newest 20 runs that succeeded and the newest 10 that did not are kept; an older one is removed when an attempt ends, with its samples. `.provable/events.jsonl` in it is the commands' channel while they run. |
| `samples/<run>/<step>/…` | `provable sample --deployment` | The samples taken of an attempt, as of a check's step; removed with the run. |
| `report.json` | either command | `PROVABLE_DEPLOY_REPORT` or `PROVABLE_QUALIFY_REPORT` while the command runs; removed after. |
| `lock` | `run`, `qualify` | Held while either command runs. |

#### Proving for a gate elsewhere

`provable.prove.<name>` (both modules) makes the machine prove for a repository whose gate
asks (`provable admit --only-judge --wait`): the builds for this machine's system that another machine's
gate requires and cannot make.

| Option | Default | Meaning |
|---|---|---|
| `provable.prove.<name>.url` | | The Git repository the requests are published in, as Git reaches it from this machine: where the target's channel is pushed. |
| `provable.prove.<name>.target` | `main` | The target whose requests are built: `refs/provable/wanted/<target>`. |
| `provable.prove.<name>.signedBy` | | The keys a request must be signed by: the target's channel keys. A request no named SSH key signed is refused, and, when a co-signing key (`mldsa65 …`) is named, one it did not co-sign; a list with no SSH key is an evaluation error. |
| `provable.prove.<name>.binaryCache` | `null` | This machine's binary cache for these builds (`PROVABLE_BINARY_CACHE`), over the one the repository's flake declares. |
| `provable.prove.<name>.interval` | `30` | Seconds between looks; the machine looks at the smallest interval anything it does names. |

It adds the program `provable-prove-<name>` (`nix/prove.nix`), which is run each time
the machine looks. The program asks the repository
what `refs/provable/wanted/<target>` names and stops when that is a request it has
answered. Otherwise it fetches the request into `~/.local/state/provable-prove/<name>.git`,
refuses one `provable machine request` does not accept (not signed by a named key, not co-signed by a named co-signing key, or whose record does not name its parent), checks
that parent out into `~/.local/state/provable-prove/<name>.checkout` (made for the build
and removed after it), says that it took the request (`provable admit --only-judge --rev <commit> --taking
<target>`, which the gate that asked reads while it waits), and runs `provable.package` there as `provable prove --builds --flake
<checkout> --state ~/.local/state/provable-prove/<name>.records`, with `provable.routes`
as `PROVABLE_AUTHORITIES`. When that succeeds it runs `provable prove --target <target>` in the same checkout and state (with the provable the commit builds, where the repository's flake says so: `provable.checkedBy`), for the checks the target requires of this machine's system, and then `provable admit --only-judge --rev <commit> --no-channel <target>`, which shares the passes it read, signed by the target's `passAuthority` as this machine has it, and moves no channel; what that gate said is in `<name>.judged`, and that it did not admit the commit is no failure. The gate runs whether or not the build and the checks succeeded, since it also answers the gate that asked. One build of a repository runs at a time (`<name>.lock`): a run that finds another building leaves it to that one. It records the request in `<name>.built`, or, when the build
or a check failed or the request was refused, in `<name>.failed` with the reason in `<name>.refused`:
a failed request is not tried again until another is made. Only the newest request is
ever built.

#### Gating a repository

`provable.gate.<name>` (both modules) says that this machine gates a repository: its
checkout is here, and everything the repository starts of itself is done here, by one job.
One machine gates a repository.

| Option | Default | Meaning |
|---|---|---|
| `provable.gate.<name>.path` | | The repository's checkout on this machine: asked for its remote and its objects, never written to. Its state folder holds the records. |
| `provable.gate.<name>.inputs.<input>.signedBy` | `[ ]` | SSH public keys, one of which must have signed the channel commit of this flake input for it to be taken. The repository cannot say this of itself. `[ ]`: any commit the ref names is. |
| `provable.gate.<name>.inputs.<input>.channel` | `main` | The input's target, whose channel says what its gate admitted. |
| `provable.gate.<name>.target` | `main` | The repository's own target, which a commit that moves the lock is admitted to. |
| `provable.gate.<name>.branch` | `main` | The branch the gate is of: a take moves the lock on it, and each target of the repository that judges it (`provable.targets.<name>.on.branch`) is admitted at each commit that lands on it. |
| `provable.gate.<name>.remote` | `origin` | The Git remote of the checkout that has the branch. |
| `provable.gate.<name>.binaryCache` | `null` | This machine's binary cache for the repository's gate (`PROVABLE_BINARY_CACHE`). `null`: the flake's. |
| `provable.gate.<name>.wait` | `900` | Seconds the gate waits for what a machine of another system must make. An admission that waited in vain is asked again at a later turn. |
| `provable.gate.<name>.interval` | `60` | Seconds between turns: how soon a channel that moved, a branch that moved or a check whose time has come is seen. A check runs no sooner than its `every`, and up to this much later. |

It adds the program `provable-gate-<name>` (`nix/gate.nix`) and a job of that name. Each
run asks for its turn among the machine's jobs, holding the checkout
(`provable machine turn gate-<name> --holds <path>`), and then runs `provable.package` as
`provable gate --flake <path> --remote <remote> --branch <branch> --target <target> --wait
<wait>` with `--input`, `--channel` and `--signed-by` for each input, and `provable.routes`
as `PROVABLE_AUTHORITIES`. What it says goes to the job's log; what became of each take,
check and admission is in the repository's records.

With any input it also adds `provable-taken [INPUT]`: `provable show taken INPUT` over the
checkouts of the repositories gated here that take that input. `INPUT` may be left out
when they all take one input.

#### Collecting a binary cache

| Option | Default | Meaning |
|---|---|---|
| `provable.gc.binaryCache` | `null` | A binary cache this machine collects (`provable machine gc --binary-cache`): what no gate's holds file holds and has been there for 7 days is deleted, once holds files have been seen there for 30 days. One machine collects a cache. `null`: none. |
| `provable.gc.cacheAuthority` | `null` | The authority the cache is collected as, by its name in `provable.routes`: one the cache lets delete. `null`: no credentials. |
| `provable.gc.interval` | `3600` | Seconds between runs of the collection's job; the cache's part is due once a day. |

It adds the program `provable-gc` (`nix/gc.nix`) and a job of that name. Each run asks for
its turn among the machine's jobs (`provable machine turn gc`), and then runs
`provable.package` as `provable machine gc --binary-cache <binaryCache>
[--cache-authority <cacheAuthority>] [--routes <provable.routes>]`, which collects the
machine's store too. What it says goes to the job's log; each collection's record is in
the cache folder (Files).

### `nixosModules.root`

A NixOS module (`nix/root.nix`): root on the machine through provable's root service
(`provable root`, above), approved by its owner's presence. It writes what is declared to
`/etc/provable/root.json`, runs the service as root (`provable-root`, a systemd service, its
records in `/var/lib/provable-root`, mode 0700), and gives its socket,
`/run/provable/root.sock`, to the group `provable-root`, of which `users` are members.

| Option | Default | Meaning |
|---|---|---|
| `provable.root.enable` | `false` | Serve root here. |
| `provable.root.package` | the flake's `provable` | The provable that serves. |
| `provable.root.machine` | `networking.hostName` | This machine's name, as a request for it names it. |
| `provable.root.approvedBy` | | The public keys (`mldsa65 <base64>`, from `provable authority make-key --algorithm mldsa65 --presence`) whose signatures authorize root here; any other kind is refused. |
| `provable.root.scopes` | `{ }` | What a grant may cover, by name: command patterns, word by word (`*` any one word, a last `**` any number). Name no shell and no tool that runs what it is given. |
| `provable.root.grantLimit` | `86400` | The longest a grant lasts here, in seconds: 1 to a day. |
| `provable.root.users` | `[ ]` | Who may ask: members of the group that may reach the socket. Asking authorizes nothing. |

### `nixosModules.collector`

A NixOS module (`nix/collector.nix`): the machine's collector, which `prove --observe` asks
to watch a run. It is a systemd service, `provable-collector`, that runs as a user of its
own with `CAP_BPF` and `CAP_PERFMON` and no other privilege, and listens on
`/run/provable-collector/collector.sock`, which the group `provable-collector` may reach.
A member may have a process of their own watched, and root any. The kernel runs none of its
programs while no run is watched. It needs a kernel that describes its own types
(`/sys/kernel/btf/vmlinux`), as NixOS's do; on one that refuses its programs it runs, and
tells each run why it cannot watch.

| Option | Default | Meaning |
|---|---|---|
| `provable.collector.enable` | `false` | Run the collector here. |
| `provable.collector.package` | the flake's `collector` | The collector that runs. |
| `provable.collector.users` | `[ ]` | Who may ask: members of the group that may reach the socket. |
| `provable.collector.bufferBytes` | `67108864` | The size of the buffer the kernel's records wait in, a power of two, held while the collector runs. Records that find it full are dropped, and the step they were of says so (`lost`). |

The program is `provable-collector [--socket PATH] [--buffer BYTES]`, with those as its
defaults. It holds a lock beside its socket, so a second one on the same socket does not start.

### `nixosModules.machine`

A NixOS module (`nix/nixos.nix`): what the home-manager module does, for a NixOS machine
and its own configuration. It takes `provable.deploy.<name>`, `provable.deployments.<name>`,
`provable.prove.<name>`, `provable.gate.<name>`, `provable.capacity`, `provable.routes`
and `provable.hint.listen` as that module does (above), and these:

| Option | Default | Meaning |
|---|---|---|
| `provable.user` | | The machine's user for all of this: runs each look and the deployments, and may run `provable-switch` as root. |
| `provable.flake.path` | | The checkout of the flake holding this machine's configuration: the repository its own deployments (`provable.deployments`) are recorded as being of. Needed only with one. |

Everything runs as `provable.user`, in systemd user units that only that user's manager
starts (`ConditionUser`), each starting its program through `/run/current-system/sw/bin` so
that a switch does not change the unit it runs under:

| Unit | Starts | When |
|---|---|---|
| `provable-look.service` | `provable-look`, the machine's look (as above) | a few seconds after the user's manager starts and every `interval` seconds (`.timer`); on a hint (`.socket`) |
| `provable-gate-<name>.service` | `provable-gate-<name>`, a turn of the repository's gate (as above) | a few seconds after the user's manager starts and every `interval` seconds of its own (`.timer`) |
| `provable-deploy-<name>.service` | `provable-deploy-<name> run --agent` | a few seconds after the user's manager starts (`.timer`); while `~/.local/state/provable-deploy/<name>/pending` exists (`.path`); every `verifyInterval` seconds with a `verify` command (the timer) |
| `provable-deploy-want.service` | `provable-deploy-want`: `provable deploy want` for each of `provable.deployments` | at login; a deployment's command that switches the machine runs it after the switch |

A machine deploys its own system with a deployment that asks its configuration's channel
(`provable.deploy.<name>`), whose command hands the path it is given to `provable-switch`.
The output of each is in the user's journal (`journalctl --user --unit provable-look`, or
the unit of a gate).

`provable-switch SYSTEM` (`nix/switch.nix`) is the one command the module lets the user run
as root, without a password (a `sudo` rule naming that program alone). It takes the store
path of a built NixOS system, exactly as Nix names it (no link, nothing after it), with a
`bin/switch-to-configuration`; makes it the system profile's generation; and switches to
it in a unit of the system's own (`systemd-run`, as `nixos-rebuild` does), since a switch
restarts and waits on the managers of the users logged in and must not be a child of one.
A system that is already the running one is not switched to again. For the same reason no
look or deployment is part of the user's `default.target`, which a switch waits for:
they are started by their timers, path units and socket only. It reads no checkout and
evaluates nothing. Whoever may run it can make the machine any system they can build: that
is what deploying a system unattended means, and no narrower rule does it. Exit status: 2
when it refuses its argument, else the switch's.
