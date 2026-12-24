# provable: design

provable builds, tests, lands, and deploys software with Nix so that every result can be
verified from evidence: each step leaves a record, each reused result names the pass it
relies on, and each use of a credential is recorded.

This page is the target design: what provable is meant to do, along with the reasoning
behind non-obvious choices. [status.md](status.md) lists where the code falls short of this
design, and nothing here repeats that. How each part works is in its code, which is written
to be read; what each command, option, or attribute is called is in
[reference.md](reference.md). [how_it_works.md](how_it_works.md) follows a change from
commit to machine and is the easier place to start.

## The model

**provable runs declared work and decides from recorded evidence what may happen next.**
It can judge whether a change may land, whether a service needs a restart, or whether a
result already in hand answers a new request.

A **change** is a commit. Updating a dependency to a newer admitted version is a commit
too, and it is treated the exact same way as a commit a person wrote.

### Steps and resources

A **step** is one unit of work. Steps fall into three kinds, depending on how they interact
with the world outside what they declare:

| Kind | Relation to the world | What it leaves | Stale when |
|---|---|---|---|
| **Computation** (a check, a build) | None: it reads only its declared inputs. Its **key** is the digest of them. | A **pass** under its key | Never, while the key's prediction holds |
| **Observation** (a verify, a read of a channel) | It reads a named **resource** and changes nothing | A **measurement**: of what, when, and the value | It reaches its declared age limit, or an effect starts on its resource |
| **Effect** (moving a channel, committing a lock, switching a machine) | It changes one resource | An **act**: what it did, from, to, when, by whom, and on which judgement | It is never reused |

A **check** is work that a target can require. A **build** produces outputs that others
use. What a step can read and change determines its kind. A schedule only says when to ask:
counting the rows of a fixed input is a computation no matter how often it runs, whereas
asking how many rows have arrived is an observation. A check that reads the host or the
network reads state outside any key, so its pass stands in for running it again only as far
as the check declares.

A **resource** is a named thing in the world that has state: a machine, a service, a
channel, a repository's branch, or a cache. An effect is one action on one resource:
switching five machines is five separate effects, each with its own outcome and act.

### Evidence and decisions

Every record is one of four kinds:

| Record | What it says | Example |
|---|---|---|
| **Prediction** | What determines an outcome, stated before anything runs | A key: that its fields determine whether the check passes |
| **Measurement** | What a step observed: of what, when, and by whom | A pass; a verify's result; where a channel stood |
| **Judgement** | A decision read from records, running nothing | An admission |
| **Act** | What an effect did, and the judgement that allowed it | A channel's move; a switched machine |

A pass is a measurement that is predicted to repeat. Its key states which inputs must
match. The prediction itself is tested by running checks again in the background. A failed
recheck ends reuse of that pass.

A step is **due** when existing evidence falls short of what was asked for. A check may be
due because an input changed, a measurement is too old, or the caller needs a fresh
reading. Only what is due is waited for.

A **target** specifies what a change must have: which steps, on which systems, and whose
evidence counts. **Admitting** a commit to a target is a judgement: it reads the evidence
and either admits the commit or says what is missing. A target may have a **channel**, a
signed pointer that moves forward only, where admitted commits are published; moving it is
an effect.

Whatever depends on a channel **takes** it: it observes the channel and commits the move
of its lock, which is a change in that repository and goes through the same model. A
**deploy** brings a resource to an admitted commit: an effect, followed by the observation
that verifies it. What that effect actually does belongs to the deployment and not to
provable—switching a machine, applying an infrastructure plan, or restarting a service.

### One task model for CI and production

A **task** is the same thing as a check, whoever asks for it and whatever it is given: a
command, its environment, named inputs and outputs, and the authority it needs. Most inputs
are named by the commit, but an input can also be supplied when the task is requested. That
way, the same program a commit was admitted with can run on a fixture in CI and on a day's
data in production, without needing a new commit for new data. The key is computed as
always, from the program and the content of every input, so a result answers anyone who
asks for the same thing again. A run that was given external inputs is recorded separately:
it says nothing about the status of the commit's own checks.

A **request** asks for that work once. It has its own name, even though two requests may
ask for the exact same thing, and what it asks for does not change: a different program or a
different input is a new request. An **attempt** is one try at answering it. Its start is
recorded before work begins, and its end records what ran, what was reused, and what came
of it—so asking how a request stands starts nothing. A second try leaves its own attempt
record beside the first. If the first attempt left an effect open, that effect is settled
before a second attempt begins (Transactions).

Trying to admit a commit is an attempt. A take is a request of its own: moving to a given
commit of an input on a given commit of the branch. It makes the commit that moves the
lock, then requests admission of that commit.

For example, one task records answers to a set of questions and another scores them. A new
scorer reads the answers already recorded. Because its key holds their content, the same
answers recorded twice are scored once, and the score's record names the attempt that
produced them.

### Transactions

Both a take and a deploy are **transactions**: an effect, the observation that confirms it,
and its outcome—kept, undone, or uncertain. An effect on its own makes no such guarantee,
because it can stop halfway through. Borrowing a service is a transaction too: the service
is stopped, and the transaction ends once it is observed running again.

A transaction is **open** from the moment its start is recorded (before the effect runs)
until its end is recorded. The process carrying it out can be killed at any point in
between, or the machine can lose power, so closing a transaction is never left to that
process alone. An open transaction with no one holding its turn was cut short, and it is
due to be **settled**:

- **Before anything else.** Whoever next gets the turn on that resource settles the open
  transaction first, even if asked to retry the same effect.
- **By a run that happens anyway.** The machine's regular jobs and machine startup both
  check for open transactions. A separate process waiting alongside the effect can settle
  it immediately if the first process exits, making recovery faster, though nothing depends
  on it.
- **By observing first.** What happened is observed, never assumed. Provable then follows
  the deployment's own rule for settling: a service is started; an infrastructure change is
  planned again, and is neither reapplied nor undone without a decision. Anything that
  cannot be determined stays uncertain and is held for a person.
- **Only once the old work can no longer act.** Work that was already started may keep
  running after the process that started it dies, so the turn stays held until that work
  finishes. While an already-sent request can still take effect, observing the resource
  only shows its state right now, not how the transaction ended.
- **Again, if needed.** Settling can be cut short too. If it is, the transaction remains
  open, so settling twice must do no more than settling once.

### Observable tasks

A task states what must hold before it starts, while it runs, and when it ends. For
example, a deployment requires an admitted build, a progress report at least every 30
seconds while copying, and a healthy service running that build afterwards. A zero exit
code alone leaves the last question open.

A task also states what can be observed and how fast each quantity may change. That
determines how often to look, and is checked itself. A judgement about the whole run needs
evidence covering the whole interval; a gap in the recording can leave it unknown whether
progress stopped. The cost of looking is recorded too.

**What this design is for.** Fast feedback, because only what is due is waited for, and
failures that explain themselves, because each record answers one question. Why did a check
run again? Its key names the field that changed and the files behind it. Why was a change
refused? The judgement lists every requirement and what met it. What changed this machine?
An act names the judgement that allowed it. How long it takes to go from "it failed" to "I
can say why" from records alone is what the design is held to
([time_to_explain.md](time_to_explain.md)).

### The rules

1. A pass stands in for a run only when every input is the same. That is necessary, though
   not always enough: whoever asks may also require a run made since a given time.
2. Trust comes from signatures only. Nothing is trusted because of where it came from.
3. Deciding runs nothing. A judgement is a function of records.
4. Every state has a reason. A change is done, waiting on something named, or held with
   the cause recorded.
5. The world enters only through observations and leaves only through effects. Everything
   between is computation.
6. A result offered to others states how long its evidence will be kept. For that period,
   its records explain it even if the caller, checkout, and machine are gone.

**One example,** used below: a library X, an application Y that uses it, and a machine M.
Someone commits to X; two of its nine checks are due, and `provable prove` runs those two.
`provable admit main` finds all nine passes and moves X's channel. Y takes X: its lock
moves, its own due checks run, and its channel moves. M deploys Y: it switches to Y's
configuration, and its verify reads M and passes. `provable show change` shows where that
single commit of X stands at each point, and what holds it wherever it stops.

## Checks and reuse

A check is declared in the flake: a command, the store path of everything it reads, and the
development shell whose tools it uses. Declaring it in Nix pins it alongside everything
else, and any word in the command that is a path or derivation is already content-addressed.

### A run's subject

A run takes its source once, when it starts, and nothing that happens to the checkout
afterwards affects it—not an edit, a `git add`, a commit, or a branch moving. That way a
proof never holds up the next change, and the next change never spoils a proof in progress.

- **The source a run evaluates is a Git commit.** `provable prove` makes a commit from the
  tracked working tree, `--staged` from the index, and `admit` uses the commit `HEAD`
  names. Everything the run does evaluates that commit; nothing reads the checkout again.
- **A snapshot is not a commit anyone made.** A snapshot made from uncommitted work sits on
  no branch and is never pushed. Its author and dates are fixed, so the same tree on the
  same parent produces the same commit. It produces passes like any other run, but never a
  lock file, an admission, or a channel move.
- **The subject says what a run was of; the key says what may be reused.** A key holds no
  commit, branch, checkout, or timestamp of its own. So committing proven work, or
  rewording or squashing commits that produce the same tree, reuses every pass whose key
  still matches. That covers all of them, except a check whose flake passes it the
  revision, where the revision is an input like any other. A pass records the commit it was
  first made at as evidence, and never claims "this tree was proven".
- **What a run reads is held from garbage collection until it ends**, and that hold goes
  away with the process. A recheck that starts after a snapshot is gone says so and does
  nothing; it never falls back to `HEAD`.
- **A pass made in one checkout can be found from every other checkout on the machine.**
  The key describes everything that was run, so where it ran does not matter. A pass found
  this way is copied along with the manifests it names, records where its run lives, and
  remains valid even if the original checkout is deleted. A pass whose newest run in that
  checkout failed is not taken.
- **Two runs that can share a pass run the check once**, even across different checkouts on
  the same machine. The second run waits, says who it is waiting for, and reuses the pass.
  A failure is never reused: the next run tries again.

### Checks keyed by what they consume

One rule decides when a check runs again: **its key is the content of what it consumes, and
what it consumes is source or another check's outputs.** There is no hand-written list of
files per test and no test selection from a diff, because either of those can reuse a pass
whose inputs changed.

Suppose X has three independent crates, each with one test program. One check compiles the
programs as its **outputs**. Another runs them as a **family**: one member per program,
keyed by that program's bytes. The third program also reads a fixture, which its member
declares. All of them share one shell:

| What changed | Compile | First crate's tests | Second crate's tests | Third crate's tests (with fixture) |
|---|---|---|---|---|
| Nothing | reused | reused | reused | reused |
| A document | reused | reused | reused | reused |
| The first crate's code | runs | runs | reused | reused |
| An edit that leaves the programs' bytes unchanged | runs | reused | reused | reused |
| The fixture | reused | reused | reused | runs |
| The compiler, in the shell | runs | runs | runs | runs |

If the second crate depended on the first, its program would contain the first crate's
code, so editing the first would run the second's tests too.
[examples/reuse](../examples/reuse) is a small flake demonstrating this, and a test verifies
that its description matches the code.

The fourth row is **early cutoff**: an upstream step ran again and produced the exact same
bytes, so nothing downstream runs. That is why a check is keyed by its producer's outputs
rather than its producer's sources.

- **A key holds everything that can change the result, and nothing else:** the command, the
  shell, the inputs, what is consumed, the given variables, the system, whether the check
  declares a network, a graphics processor, or the host, and the version of the rules
  provable runs checks by. Nothing else enters the key. A timeout, a lock, a cache folder,
  and provable's own build are excluded, so a new provable reruns checks only when
  something a check can observe has changed.
- **A miss says why.** From records alone, provable names the field that differs from the
  nearest earlier pass and the files behind it. It keeps a list of each pass's inputs for
  this, so explaining a miss never requires the inputs themselves to still be in the store.
- **A family is never silently empty.** Its members are whatever its producer made. A
  producer that makes no items, or a member declaration naming an item that does not exist,
  fails.
- **A pass outlives its outputs.** It records that those outputs were made and passed,
  which stays true even after the outputs are deleted. They are built again only when their
  bytes are actually needed: a check that may run reads them, a channel offers them here,
  or someone names their producer. A target requiring the pass does not require the bytes.
  If rebuilt outputs come out different, that difference is recorded and downstream checks
  are keyed by the new bytes.
- **A test program must depend on its source alone.** It must not depend on what was built
  before it or where it was built, or switching checkouts and undoing edits would produce
  different bytes and rerun every test. provable's Cargo checks therefore build from clean
  unless a flake asks for incremental builds, and remap paths to fixed ones. A developer's
  own builds stay incremental.

### What reuse assumes

A check asks questions of the world it runs in: what a file holds, whether a path exists,
what time it is. If its key fixes the answer to every question it asked, then under the
same key it asks the same questions and ends the same way.
[proofs/reuse.lean](../proofs/reuse.lean) proves this, and proves that a single question
outside the key is enough to break it. The value of the proof is the explicit list of
assumptions it forces:

| Assumption | Held by |
|---|---|
| (A) The command's result follows from the answers it gets. | Nothing. A racy test passes sometimes, and its pass only means "passed once". |
| (B) The key fixes the answers for everything it covers. | Nix, for paths named by content. For a built tool, two machines agree only as far as its build is repeatable. |
| (C) The command asked nothing that the key does not cover. | Partly by confinement (What confines a check), and by running a check again when the machine's OS is updated. Not covered: the system's programs and libraries, on macOS the few machine settings shown to a check, the clock, random numbers, and the hardware. |

Because a pass can still be wrong, provable actively tests passes instead of assuming they
are right:

- **Passes are tried again.** A recheck runs a check that already has a pass and records
  whether it ended the same way. It runs behind other work using a small share of time, and
  stops whenever someone starts a run, so nobody waits for it. It is the one test of the
  conclusion itself, catching flaws that no confinement could prevent.
- **An updated system is tried once.** A confined check still calls the kernel, and on
  macOS the system's own libraries, whose version no store path names. Each pass therefore
  records the system version it was made on, and a run on a version the check has not
  passed on yet runs it once more. A host check already depends on much more of the machine
  than that, so it is not re-run for this. The version is kept out of the key because a
  gate computes keys for every system it judges: including it would force the gate to query
  each machine for its OS version, and a single OS update would make every existing pass
  unusable. A gate that runs nothing accepts a pass from an earlier version until a run on
  the new version fails.
- **The newest run under a key decides.** Using the newest run rather than any past failure
  prevents a single non-repeating failure from permanently blocking later commits over an
  unrelated check.
- **A pass made elsewhere is tried elsewhere.** Reruns are signed and shared just like
  passes.
- `provable show keys` tallies how often each check's key has turned out wrong.

| What happened under one key | Is the pass taken? |
|---|---|
| The check passed | Yes |
| It is being run again, that run was cut short, or nothing is heard of it | Yes |
| What another machine shared about such a run cannot be read | No: it may report that the check failed |
| It ran again and failed | No, for any later run or gate. What was admitted before stands |
| It ran once more and passed | Yes, and each admission resting on it notes the earlier failure |

[proofs/rebuild.lean](../proofs/rebuild.lean) proves on a model of a run that it ends as if
everything had run, while running each check at most once and only when something it needs
changed. [theory.md](theory.md) compares this with the published account of build systems.

### How far a key is from the narrowest that would do

The other way a key can be wrong is by including a file the command never reads, causing
the check to run again unnecessarily. provable measures this without acting on it:

- Each run records which of its inputs were read, using file system access times or an
  observer.
- When a key changes only in files that the last pass did not read, the run is *predicted*
  to end the same way, and then run anyway. Comparing seconds spent this way against wrong
  predictions shows where declaring a narrower key is worth the effort.
- "Not read" is weak evidence: asking whether a file exists does not read it, a copy that
  shares its blocks does not read the file, and a build that finds its work already done
  opens no source files. So nothing is predicted for a check that keeps a cache unless an
  observer saw what it asked about, and no pass is ever reused on a prediction alone. To
  allow that, the counts would first have to show, check by check, that the prediction
  holds.

### What confines a check

A check receives what it declares and as little else as the operating system can enforce.
It runs in a scratch copy of its inputs, with its shell's variables (and none of the
caller's), and with a home folder of its own.

| | macOS: sandbox profile | Linux: namespaces |
|---|---|---|
| **Writes and signals** | Only its own folders and processes | The same |
| **Network** | Cut off, except the machine's loopback: a service listening there can still answer | Cut off: it gets its own private loopback |
| **Unix sockets of the machine** | Refused, except the Nix daemon's | Absent, except the Nix daemon's |
| **Files of the machine** | Absent, except what is explicitly named | The same, and its machine settings are replaced |
| **Who it runs as** | Whoever runs provable | One fixed user, on a machine with one fixed name |

- **What is hidden appears absent, not refused.** A tool looking for config files in parent
  folders simply finds none. That gives the same answer on every machine, so the key covers
  it—whereas a machine's own answer would be in no key.
- **The allowlist is short:** the Nix store, plus the system's programs and libraries. A
  check that declares a network or a graphics processor also sees what goes with that.
- **Files no program can do without come from provable, not the machine:** who the check
  runs as, what loopback is called, and how Nix is configured. The rules a check runs by
  are in its key, so these files are too. A macOS sandbox profile cannot substitute one
  file for another, so on macOS a check reads the machine's files.
- **Loopback stays reachable** because tests start local servers there. The Nix daemon
  stays reachable because provable's own tests drive real Nix.
- **A refusal is explained.** When a failed check tries to reach the network, or a file
  that exists on the machine but is hidden from it, provable reports the block, quotes the
  line, and names the attribute that would allow it. The tool's own error message never
  says that provable was the cause.
- **A pass records how it was confined.** Inside an outer sandbox that forbids another,
  such as an agent's session, provable cannot apply its own confinement. A target can
  require passes made under provable's confinement, and a flake can refuse to run its
  checks without it, so that a weaker pass is never left under a key where a stronger one
  is needed.
- **Anything a check needs from the outside world must be declared**, and that declaration
  is part of its key: `network`, `gpu`, or `host` for a check that needs the machine as it
  is, such as a vendor toolchain that Nix cannot hold.

#### A graphics processor's shader cache

A graphics driver compiles a program's shaders once and caches them in the user's cache
folder, which a confined check may not write. Without a shader cache, a test that takes 13
seconds by hand took 290 seconds. So a check that declares `gpu` gets its own shader cache:
nothing it writes reaches the user's programs, and nothing from theirs reaches it. It lives
for as long as the check's other kept files do.

### Checks of the machine and of the world

- **Committed generated content.** A host check's key cannot hold the machine's toolchain.
  Instead, a check can write out what it derives (a toolchain version, a snapshot, or
  generated code) and pass only when that matches the file committed beside it. The commit
  then states what it expects, and the gate still observes no machine. If the key held an
  observed fact instead, the gate would have to probe whatever machine it runs on.
  `provable update` writes the generated file.
- **Alone on something.** A check can name a resource that only one check may use at a time
  (such as a screen or a port), or ask for the whole machine to itself, as a measurement
  does. provable handles the waiting rather than the check's script, so the wait is
  reported and does not count against the check's timeout. A check waiting for the whole
  machine is sure of its turn: what gives way is a build's download, which happens before
  the build holds the machine.
- **Not now.** A measurement may find the machine temporarily unfit for it, with no commit
  at fault. Calling that a failure would be false, and so would calling it a pass. A check
  declares the exit code that means this; nothing is recorded as observed, and it is tried
  again.
- **Started by the system.** macOS shows a program less of the machine (such as which ports
  are open) when it descends from a non-system binary. A check or verify that observes the
  machine can be started by the service manager instead, with nothing from provable between
  them.
- **Borrowing a service.** A check that needs a service stopped, or held running, declares
  so. provable stops it, returns it regardless of how the check ended, and confirms that it
  is healthy again. The check cannot do this from inside its confinement, and a check that
  tried would leave the service down if killed. Recovery does not depend on provable's own
  run either: if provable is killed, a process left behind starts the service again before
  anyone else gets its turn. What comes back is whichever version the machine has installed
  then.
- **On a device.** Installing onto a phone is an effect and testing on it is an
  observation, leaving a measurement of which build ran, on which device, with which
  system. Whether that measurement stands in for running again is declared explicitly,
  never an accident of a key. provable holds the device for one check at a time and records
  the result while the check drives it.
- **On a schedule, or only when named.** A check may become due on a schedule, or be
  skipped until someone explicitly asks for its answer.

### Assets outside the repository

The key question is whether the commit fixes what the asset holds.

| Shape | In the key as | Use it for |
|---|---|---|
| Pinned into the store | Its store path | The default: a model, a dataset, or a schema that changes with the code |
| Pinned by reference | The declared hash | What the store cannot hold; the check reads it in place through a reader that verifies its hash |
| Observed | What a read saw | What is live and controlled by no commit: a deployment or someone else's service |

A read is its own step that runs every time. Whatever consumes it is keyed by what was
seen, so an unchanged resource reuses the pass. A pass resting on an observation records
when the observation was made, and a target may refuse one that is too old.

### Kept folders

A check may keep a build folder and its working tree between runs so a miss only rebuilds
what changed. A kept folder makes a result faster and never different, so it is never part
of a key. Each checkout and each shell gets its own: two worktrees can build at once, and a
new toolchain starts empty instead of mixing builds. Only files that differ are written
into the kept tree, because Cargo decides what to rebuild by file modification times.
Crates named in a lock file are reached through a path that stays fixed, because Cargo
rebuilds everything if their folder moves.

provable's own checks use plain Cargo with a kept folder rather than one Nix derivation per
crate. Per-crate Nix derivations were tried: any edit rebuilt every crate in the workspace,
and tests that need the Nix daemon could not run.

### Stopping a check

A run ends by stopping every process its command started and confirming that they are gone.
Any process not confirmed gone makes the step uncertain, regardless of the command's exit
status. Because a process can leave its process group, provable follows descendants too. On
macOS, a process that forks and exits immediately can still escape tracking, so there
"gone" means every observed process has exited. On Linux, a control group holds every
descendant and can be confirmed empty.

### A session has the shell its project has now

An agent's session and a person's interactive shell get their environment by the same rule
as a check, so "works in my shell, fails as a check" has fewer causes. A flake whose shell
has a hook is refused: checks run no hook, so the two environments would differ.

The shell reloads before each command or prompt whenever the project's tracked files have
changed, and is held from garbage collection while a session uses it. Checking whether it
changed takes milliseconds. A command that waits for the right shell is slower than one
that runs immediately in the wrong shell, and that is the intended tradeoff: there is no
timeout and no stale fallback. If a shell cannot be loaded, that command says so.
`provable` itself, as referenced by a session, is held for that session so a newer session
never takes anything away from an older one.

## Evidence

### One evidence model

The four kinds of record (The model) impose these rules:

- A judgement reads records only, and can be reproduced from them.
- The only measurements a key holds are the outputs it consumes, each named, and the
  system.
- A measurement states its time span and its limits: what it could not see is part of the
  record. An absence is evidence only as far as the observer could have seen.
- An act names the judgement that allowed it and the single resource it changed. From the
  recorded start of a switch, an earlier health check can no longer say the service is
  healthy now. Even if the switch was cut short, a new observation is due. The old reading
  still shows what was true before the switch.
- A transaction's record names its act, the measurement that confirmed it, and how it ended.

Every record states its schema and kind, what it is about, which provable made it, where
and when, and which records it rests on, so a chain can be walked without knowing every
kind. Records are JSON files written once and never edited. Any database or index only
mirrors them and can be deleted and rebuilt. Readers always learn to accept a new record
version before writers emit it—a gate before the machines whose passes it reads.

**A measurement stands without what it was made from.** What an observer produces is a
**recording**: large, kept for a time, then deleted. A **projection** is a versioned
computation over a recording ("files read outside the key", "processor time at rest") whose
result is the measurement—small and kept. An improved projection can be run again while
the recording is still present. A measurement therefore says enough by itself:

- what it is of (a step or a resource, and which processes) and over what span;
- each value with its unit and spread, and whether it was counted, sampled, or estimated;
- what it could not see, which any judgement over it carries forward, noting where some
  readings saw less than others;
- the conditions: the machine, any services borrowed and how, and what else ran alongside;
- the projection and its version, and the recording it read.

A measurement is written down before the recording it is made from is deleted, and is
otherwise computed from the recording on demand, so nothing is stored twice.

Two measurements are compared only when their conditions agree and their unit, projection,
and measurement method are the same; a measurement whose conditions were not recorded says
so. Some measurements are compared with none: what a command cost when it found part of its
work already done in a kept folder shows only how much work was left, not what the whole
job costs. One run counts as one reading no matter how many samples it took internally,
because runs vary more than readings within a single run. A judgement keeps the readings it
compared, along with the runs and projection they came from. A number that moved after a
commit was not necessarily moved by it, so the judgement reports only the commit where the
shift was first seen, the last comparable commit before it, and what changed between their
keys.

No such measurement stands in for a run the way a pass does; a judgement may rest on one
that is recent enough for what it asks.

**What was found is recorded; what is done about it is up to each target.** A marker in a
log or a read outside a key is written down by whatever saw it and refuses nothing by
itself. A failed rerun is different: it ends reuse of that pass for every later run and
gate, though it does not undo what was admitted on it earlier.

**Evidence must not slow the answer.** A run answers from matching passes and runs checks
whose keys changed, reporting each result as it finishes. What a change claims to do is
tried first, then what failed last, then what most other work is waiting on. Assurance
(rechecks and watched runs) runs behind, and what it finds reaches the next judgement. A
contradiction found after a commit was admitted is recorded against that commit and shown
wherever it went; it rolls nothing back, because a channel does not move backward.
`provable show signal` reports how long runs take to answer and how much of that time is
provable's own.

### Explaining a result and running it again

A result names the attempt that produced it. From there, a reader can find the request, the
program and where it came from, the inputs, and what was observed. For a failure, provable
shows what changed since the nearest comparable success, if there is one.

Each input records who vouches for its content. It is **verified** if provable read every
byte, **vouched** if storage supplies its own checksum, or **declared** if nobody checked.
A target specifies the minimum level it accepts. By default, an input that is only declared
allows no reuse.

Keeping an input's identity gives nobody the right to keep or read the data. Before running
again, provable checks access and availability; if an input is gone, it names which one.
Substituting a fixture creates a new request naming both the original and the substitution.
Any effect still needs its own judgement.

### What is proved

Each decision below is a function of what it is given, stated in Lean alongside a function
in the code that is tested on the same cases. The `proofs` check verifies every file on
each commit.

| File | What is proved |
|---|---|
| [reuse](../proofs/reuse.lean), [rebuild](../proofs/rebuild.lean) | When a reused pass is right; that a run is correct and minimal |
| [admission](../proofs/admission.lean) | An admitted commit meets every requirement; a refusal names one that is not met |
| [channel](../proofs/channel.lean) | Whatever is offered, in any order, by anyone who can write the ref, a channel never goes backward and names only valid commits; and a single key that signs for every project leads nobody to another project's commit |
| [hold](../proofs/hold.lean) | A held act is released only by a pinned key, for exactly what was approved, within its time |
| [service](../proofs/service.lean) | A borrowed service comes back no matter what was killed, and at most one instance runs |
| [evidence](../proofs/evidence.lean) | What follows from a complete chain of records behind an admission |

These prove the abstract statements rather than the Rust code directly. `provable show
evidence --lean` narrows that gap for one of them: it writes a real admission's records as
a Lean term so Lean judges the exact same records the code did.

### What a step used

A step records what its command used of the machine so a person can see which check is
worth making cheaper, and so a check can declare a bound and start beside other steps when
it fits.

| What | How it is measured | What it can miss |
|---|---|---|
| Processor time | Measured once the command ends | A process that left the step and was waited on by nothing inside it |
| Disk | Measured | The same; plus on macOS, a process that started and exited between two readings |
| Memory | Sampled: the peak held by the processes at one reading | A peak between two readings. Memory shared by two processes is counted for each |
| Energy, macOS | The system's per-process energy counter | A process that started and exited between two readings |
| Energy, Linux, when observed | Estimated: total processor draw divided by running time | That some workloads draw more power than others |
| Network, when observed | Measured: bytes programs sent and received | Protocol overhead. Loopback is excluded |

- Estimates are recorded separately from direct measurements, along with what they were
  derived from.
- Anything not counted is omitted. A 0 means zero was actually counted. A number that may
  be incomplete says so.
- What earlier runs used is not evidence that a check passes, and is never part of a key.

Resource totals do not count work done by other processes on the step's behalf (such as a
build by the Nix daemon or a service it called), nor GPU time and energy. And numbers alone
do not explain causes: one run costing less than another does not prove a change caused it.

What each phase of a step added to or removed from the Nix store is also recorded by where
each path came from, so a step slowed by garbage collection can be told apart from a slow
step.

### An observer of what a step's processes do

Which files a step opened and which programs it started is evidence of what it depends on.
Observing this requires privileges, so the work is split by who needs them:

- **The collector** is a small per-OS program run under its own user with the single
  privilege of reading the kernel. It writes one process tree's events as lines. It judges
  nothing, keeps nothing, and reads nothing when no run is being watched.
- **The observer's logic** is ordinary provable code, identical across systems: which
  process belongs to a step, what each path means, and what fell outside the key.
- **A surface** (a menu bar or web page) displays what provable recorded and does no
  tracing of its own, so two surfaces never disagree.

Because the line format is the contract, a program outside provable can act as an observer
too.

- **Proven before it is believed.** provable first opens a file with a very long path and
  checks that the observer reports the whole path. An observer that truncates or misses it
  observes nothing for that run.
- **What it could not see is recorded:** lost events, an observer that fell behind or
  stopped, an open it could not attribute, a file lookup whose outcome it missed, or an
  event kind it does not cover. A step where it saw no process was not observed, because
  the command itself is a process. None of these ever reads as "opened nothing".
- **It lives no longer than the run.** The run holds a pipe open, and when the pipe closes
  the observer stops.
- **It has a cost**, so a run somebody waits for is watched only when they ask. A recheck
  running behind a run is watched whenever the machine has a collector: nobody waits for
  it, and over time it covers every check.

What an observer sees audits a declaration and never decides reuse. The first watched runs
here showed why it is worth having: 47 of 53 checks looked outside their key, mostly for
files that did not exist. No pass was wrong because of it, yet putting a configuration file
at one of those paths could have changed a step while leaving its key unchanged.

### Marked data

A marker is a random string of a known shape, planted where nothing declared should read
it: a variable named like a credential, or a file where a tool looks for one. Each step's
log and outputs are searched for that shape. One that turns up is evidence that something
outside the key reached what the step produced. It shows what flowed out, not everything
that was read, and misses any tool that hides it.

### Sampling a run

Whoever waits on a step needs evidence before it ends: what has happened so far, and
whether waiting longer will tell them anything. A shell loop over a log answers this badly:
it shows nothing until the end, mistakes printed words for signals, and cannot tell slow
from stuck. `provable sample` reads a run while it is going or after it finishes:

- **A command's output means nothing to provable.** State changes arrive on their own
  channel as typed events. When events were lines in standard output, buffering delayed
  them, wrappers swallowed them, and anything able to print could emit one.
- **The channel is a file**, not a socket: a sender never blocks, needs nobody listening,
  and does nothing at all outside provable. Only provable writes the record, noting when
  each event happened and where it sits in the log.
- **Silence is never the signal.** A reused step says it was reused and names the pass. A
  wait says what it is waiting for and who holds it. A run that died is told apart from one
  that is slow.
- **A wait is bounded by what is ordinary.** Earlier runs show how long each part usually
  takes: starting a run, running a command, running one test, and the gap between two
  events. Waiting past that wakes the reader with the comparison in plain words, and each
  wake doubles the bound for the next. With no earlier runs there is nothing to compare
  against, and the wait says so.
- **One reader for every step.** Checks, builds, deployments, and runs on other machines
  are read the same way, so nobody writes a remote polling loop. Any program showing
  runs reads them through the same library, `provable-steps`, and starts no command.
- **Unreadable records are reported**, with the reason, by whatever counts records: a
  record of a newer format is neither corruption nor nothing. Where a record would decide
  something, an unreadable record is no evidence.
- **Looking is recorded and changes nothing.** That makes the quality of watching a step
  measurable too: what was missed, what was polled needlessly, and how late each event was
  seen.

## A change on its way

### A change says what it is

A commit's message says why in prose that nothing can hold to account. So a commit may also
carry a claim, as trailers: what kind of change it is and what should be observed because of
it. A claim is a prediction, tested by steps that run anyway.

| Kind | It predicts | What tests it |
|---|---|---|
| `fix` | A named rule was broken and now holds | The named test fails on the parent and passes on the commit |
| `feature` | New behaviour | The named tests are new, or newly pass |
| `refactor` | Nothing observable changes | Every check on both ended the same, and no test was removed |
| `performance` | A named metric moves, by about how much | Readings on both sides, moved beyond their own spread |
| `dependency` | Only an input moved | Only the lock changed |
| `declaration` | What is declared to provable changed | The steps differ as said |

- **Claims are optional, and a kind exists only because provable can test it.** A target
  chooses whether to refuse a contradicted claim, or to require each to be borne out.
- **A claim that is not read is said.** One written where trailers are not read would look
  like a commit that claims nothing.
- **Seeing a fix fail first** means running its test on the parent's code, so provable must
  tell the test from the code and run one alone. A repository that does not declare how is
  not refused. Its fixes are judged with the first half unobserved, and the record says what
  about the repository keeps it so.
- **A take gathers claims.** It names the commits it brings and what each claimed, so a check
  that fails after a take is shown beside the claims that may explain it. A take that is
  refused is a contradiction of something the input admitted, and is told to the input. A
  release is the same span with notes made from its claims.

### What a repository says of itself

A change starts from what a project is meant to do and how far its code is from that. An
agent that can read both moves toward the target without being told each step, in any
repository, if they are always kept the same way. So provable holds one short text of rules
for a repository's documents, and `provable guide docs` prints it.

- **A repository follows it by naming it**, in one line of its agents' instructions. The text
  comes with the provable it has pinned, so a better rule arrives as any update does.
- **It says what each document is for, not what it must look like.** There is no template,
  and a repository has only the documents it needs.
- **Where a repository differs it says so**, beside that line.

### Builds

A build is named by its content, and the binary cache is its evidence: when the cache holds
every path a commit's evaluation names, signed by a trusted key, it is built.

- **No build reads the revision.** A commit that changes nothing must rebuild nothing, so
  provable evaluates with and without a revision and refuses an entry that differs. What
  needs the commit reads it from a stamp, a small path made for each deployment beside its
  build, that no service refers to.
- **The cache is asked every time.** Nix remembers what a cache held, which is wrong once
  one has been emptied. A push is confirmed by reading it back.
- **Only what is declared is built or pushed.**
- **`flake.lock` is read and never written** by a check, a build or a gate. A missing one is
  an error and not something the run repairs. `provable take` is the one thing that moves
  it. What a build does write is a build lock: a record, for one commit, of the exact store
  paths a deployment of it runs, so a deploy builds nothing.

### The gate

`provable admit TARGET` is the whole of landing a commit, and its exit status the whole
answer: it proves what is due and judges, then publishes where the target has a channel and
pushes the branch where the target says it lands. What the person typing once had to know is
declared: the wait, the recheck, where it lands.

- **The judgement runs nothing.** It evaluates the commit and looks for the passes and builds
  it names. Whatever was made earlier from the same content counts. Anything missing is
  named.
- **A pass from another machine is taken only signed.** A gate shares the passes it read,
  signed by its machine's key, beside the builds. It takes one it did not make only when a
  key its target pins signed it. One that does not verify is a stated refusal and never a
  silent miss. Sharing is done at the gate because that is where a pass first matters to
  another machine, and most passes are of trees nobody commits.
- **Another system is asked, not logged in to.** The gate writes a signed request where its
  channel is, and the machine that proves for it answers there (Executors). What it asked
  for is admitted when it comes, though the branch has moved on since: a branch that moves
  faster than a machine builds would otherwise admit nothing.
- **Both machines judge by one set of rules.** Keys are computed by provable, so a repository
  that builds provable has every machine use the one the commit builds. Otherwise a commit
  that changes how keys are made could never be admitted.
- **The channel and the branch move together**, or neither does. A branch ahead of its channel
  shows what nobody admitted. A channel ahead of a branch that then moved elsewhere names a
  commit the branch never reaches, and nothing admitted later can follow it.
- **provable's own Git runs no hook of the repository's.** The gate has judged the commit it
  pushes, and a hook that calls the gate would start a second landing inside the first.
  Hooks are for the pushes people make.
- **What could not be published is said before anything runs.** A commit off the line of its
  channel, or of the branch it lands on, cannot move them however its checks end. Where the
  commit is to land, that ends the run at its start and names what to merge. Where it lands
  nowhere, it is a warning and the commit is judged.
- **Each try is on record from its start.** An admission says what is true of a commit; an
  attempt says what became of trying: that it goes on, how it ended, or that it was cut
  short. Each run made for it names it as the run begins, so its work can be followed while
  it goes on and is not lost with it. Whoever starts one names it, and can ask by that name
  when both programs have stopped since. An attempt that was killed cannot say whether it
  published, so the channel and the branch are asked where they are kept, and are said to
  have the commit or not, never that this attempt put it there.

### A target's channel

A channel is a Git ref that names the newest admitted commit and what it offers: exact store
paths, with the hash of what each holds.

- **Signed.** Being able to write the ref is not authority to move it. A consumer pins the
  keys it accepts and takes nothing else, wherever it read the ref.
- **It says whose it is.** The record names its project, and a consumer names the project it
  follows. One of another project is refused, though the same key signed it.
- **Forward only.** It moves only to a descendant of the commit it names. Admitting an older
  commit, or one on another line of history, leaves it where it is. Going back is the
  consumer's act.
- **Exact bytes.** A consumer gets the path that was admitted, and never a rebuild of it. If
  it is gone, that fails and says so.
- **It names no cache.** An address is one machine's word for a place. Published, it sent
  strangers to a host they could not reach. A path is the same whichever cache holds it. A
  publisher with an address meant for everyone may declare that one.
- **It can give the commit itself**, pinned by hash, for a consumer that needs its modules or
  a package that was not built. One input is then the whole project at an admitted commit.
- **It says what a move changes.** Most commits change nothing a given consumer uses, so a
  record carries a fingerprint of each package and of the code, and a take that would bring
  nothing new is not made.
- **A deployment is told a path as text**, so no machine needs another system's binaries to
  evaluate a configuration.

### A repository takes what an input's gate admitted

A take moves one input to what its channel names, in a checkout of its own, as a commit, and
puts that through the taking repository's own gate. Admitted, it is pushed; refused, the
branch stays. Either way it is recorded within minutes, with the checks that failed.

- **A refusal holds until something moves**: the channel, or the branch. Only a finding
  holds. A take that was interrupted, or was admitted and could not be pushed, learnt nothing
  against the commit, and is tried again; it wants a person once that happens twice running.
- **One commit takes the input whole.** Where a repository names the input elsewhere too (a
  second lock file), it declares the command that moves that, and both are in one commit.
- **What did not change does not move.** A crate that comes from the input's repository, and
  is the same at the new commit, stays at the one it is at. Moved, it and everything built
  from it would be built again for nothing.
- **Nobody's work is touched.** The checkout someone works in is never written to.
- **An input with no gate** (someone's branch) is read as an observation with a time: either
  its new revision becomes a commit that is judged, or a target asks to be tried against it
  and says that it stands on an observation.

### Deployments

A deployment names the channel it follows, the keys it believes, a command that puts the
admitted path in place, and one that verifies it. What a place is, and how to tell that it
runs the commit, only those commands know.

- **The command answers** done, not yet, failed, or held. provable retries the middle two
  when permitted. Each attempt says why the command was called. The deployment's history
  groups consecutive attempts with the same answer and counts them.
- **A command says what may be done when it was cut short.** It is taken to be one that can
  be called again, doing no more than once, unless it says that it is not. It says too
  whether what it did can be undone. Settling does by itself only what was said; an act that
  can be neither repeated nor undone is looked at, and held for a person where that does not
  tell how it ended.
- **Verified is not deployed.** The verify looks again, after each deployment and on an
  interval, since a place can change. What it proved can be published, signed, and another
  deployment can follow that instead of the channel: one machine goes first and the rest
  take only what ran there.
- **A failure stays where it can be looked at.** `provable deploy undo` goes back to the last
  path that verified and stays there until the channel moves on.
- **Some acts are held for a person.** A command that would change infrastructure says
  exactly what it would do, under an id, and stops. An approval is of that one id. A
  blessing is of a scope for some days, and each act within it still needs someone to
  confirm it. Both are signed by a pinned key. The command then works out again what it would
  do and acts only if the id is the same, so what was approved is what is done.

### Where one change stands

A change is proved, admitted, published, taken and deployed. At each stage it is done,
waiting on something named, or held for a reason. `provable show change` reads all five for
one commit, across repositories and machines, and `show board` does so for the newest.

- **"Not seen" and "could not look" are different answers.** The first is about the change,
  the second about the looking. A change with a part that could not be looked at is never
  said to be done.
- **The channel is read where it is published**, each time. The gate may be on another
  machine, and a checkout's own copy says only what it last heard.
- **A machine that runs another repository's commit is read through that commit's lock**,
  which says what it brings of ours.
- **Who takes a repository is not published by it**, since takers may be private. The
  machine that asks says whom to ask, and by which keys to believe them.

`provable status` says the same of a machine: what fails, what wants a look, what runs. It is
a judgement with a versioned schema, written to a file whenever it may have changed. A menu
bar or dashboard shows that, polls nothing, and never decides for itself what counts as
failing. A step that passes and still prints to standard error where it declared silence is
a notice there, since nobody opens the log of a pass.

### Converging

**Converged** is a state: every repository that takes a channel has taken its newest admitted
commit, and every deployment runs it. One that left out a move which changes nothing it uses
counts as having taken it. Reaching it is ordinary work: where a take is held, the
fix is a commit, in one repository or the other.

`provable converge` is one turn of that loop. It says what stands between here and converged,
in the order things depend on one another. For each thing held it gives what is needed to fix
it: where, which check, what the take brought, and whose it is to act. It asks whoever is to
act to look now, and does none of their work. Its exit says converged, held, or still moving.
An agent told to bring everything up to date runs it, commits the fixes, and runs it again.

## Machines

### Every action a step

Checks, builds, the gate, a channel's move, a take, a deployment and its verify, and a
garbage collection are scheduled as steps. A command asks for steps and has no loop of
its own.

- **The pipeline is what the flake already says.** A gate follows what its target requires, a
  consumer its producer, a take its channel. What can be inferred is not written twice.
- **One account of the machine's capacity.** Queues may order work differently. All draw
  on the same capacity and honour the same reservations. Given the steps, what ended,
  what runs, what is held and the rule for choosing among ready steps, a scheduling
  decision can be made again. It says which step, resource or limit keeps each step
  waiting. Independent steps run together when there is room.
- **What starts work** can be a commit, a channel that moved, a time that passed or a
  request with its own inputs. The reason for starting says nothing about whether an
  earlier answer counts.
- **Work whose result should be evidence is declared**, and so is scheduled and recorded.
  What the machine does by itself is observed, and said to be the world's.

### Executors

A step runs where it was asked for, unless it cannot: a check of another system, a test on a
device elsewhere, a command that needs root. Whatever runs a step for someone else is an
**executor**, and all have one shape.

- **A request** names the steps and what they are given, and is signed by a key the executor
  pins. One for an effect carries the judgement that allows it. Each stands by itself until
  whoever asked withdraws it. No request replaces another.
- **Taking it is said**, then whether it runs or what it waits for and for how long at most.
  So whoever asked can tell a request nobody has seen from one in hand.
- **The answer** is records, signed by the executor. That it could not do it is an answer too.
  Any answer ends the wait: what the executor made was shared before it, so where that is not
  found, the two do not mean the same by it, and that is what whoever asked is told.
- **A person can ask again after a gate's refusal.** What failed may have been the machine and not
  the commit. Running `admit` again, once it has read a refusal, asks anew. The next answer is
  kept beside the refusal and never in place of it, and the admission says it came second.
  A gate never retries a failed test on its own. That could turn an intermittent failure
  into a pass.
- **The transport carries no trust.** A Git ref, SSH, a socket: each moves bytes, and the
  signature is what counts. A new way to reach a machine changes no step, and a machine that
  only asks outward needs no way in.
- **An executor can already be running.** It accounts for what it holds in the machine's
  schedule. A builder puts work someone waits for ahead of work nobody waits for.
- **What cannot run is known at once.** Each executor says what it can run and when it last
  said so. A step none can run, or whose executor has gone quiet, is held naming that. Nobody
  finds it out by a wait running out.

| Executor | Runs |
|---|---|
| A builder | The checks and builds a target requires of its system |
| A machine, of itself | What it runs, and where a change stands there |
| Root on a machine | An effect its owner approved |
| A device's holder | A check on that device |

A Nix builder is not one of these. It runs derivations for Nix, and provable records which
machine built what.

### Evidence gathered later

Several people or agents may work at once, each on a branch of its own and each on the
machine it has. One checks often what its own machine can show, and asks for the rest when
it is worth asking. What a commit is due does not change with who works on it. What each
chooses is when a part of it is observed, and where.

- **Asking and waiting are two things.** A request may be made for any commit and for the
  checks it names, and whoever made it goes on. It stands until it is answered or withdrawn.
  The answer is a pass under its key, so it serves every later commit whose key is the same.
- **What is outstanding is shown**, so that evidence put off is a choice that can be seen. Of
  each step a target requires, three things are told apart, and no word answers two of them:

  | | Question | Examples |
  |---|---|---|
  | Evidence | What do we know? | Passed; failed; nothing yet, and how many commits ago it last passed |
  | Attempt | What is happening? | Not asked for; asked for; waiting, and for what; running |
  | Place | Where, and in whose hands? | The system it needs; the machine that has it; what holds the lock it waits for |

  Each is said by someone, at a time. What could not be read is unknown, and never "no". So a
  check may have a pass while a run of it waits on another machine, and when that machine is
  not heard from the wait is unknown and the pass stands.
- **Admission is not relaxed.** Putting evidence off moves when it is gathered and never what
  a target requires. A branch may run ahead on part of its evidence and cannot land on it.
- **A machine may be reserved.** A lock lasts as long as one command. A reservation lasts
  between them: it names a resource, who has it, why, and until when, and it lapses unless it
  is renewed, so one whose owner is gone keeps nothing. It is in the machine's one schedule,
  where anyone can see it and stand in line. What a gate waits for still has its turn between
  the owner's commands: only a check that runs alone holds that off, for as long as it runs.

### What a machine is for

A flake says what a repository's steps are and what starts each. A machine's configuration
does not repeat that. It says which of three things the machine is for:

- It **gates** a repository: everything the repository starts of itself is answered here, in
  one job. The machine declares only what the repository cannot be trusted to say of itself:
  where the checkout is, and which keys each input's channel must carry.
- It **proves for** a repository gated elsewhere: its system's checks and builds, when asked.
- It **deploys** a target: the change and its verify, when the channel moves.

**One machine gates a repository**, so nothing races to move its lock or its channel. A
repository with work that starts of itself and no machine to gate it, or a gate whose job has
stopped, is said by `status` and is not left to look like a quiet branch.

A machine notices by looking on an interval. Looking only asks: what it finds to do is a job
of its own, so one repository's long proving holds back neither another's request nor a
deployment. A gate elsewhere may hint that it should look
now. A hint carries nothing and decides nothing, so it needs no credential, and a lost one
costs an interval. These jobs yield to whoever is using the machine.

### A configuration several machines share

What has a target and a channel is the configuration. Any number of machines may deploy one.

| Level | It requires | Done by | It moves |
|---|---|---|---|
| The take | Every configuration evaluates | The one machine that gates the repository | The lock, by a commit |
| A target for each configuration | That configuration builds | One machine of its system | That configuration's channel |
| The deploy | The change, then the verify | Each machine that runs it | That machine |

So a machine that is away or fails holds back only itself, and a build is made once for all
that share it. A deploy is never part of a take: were it, one machine's failure would undo the
others. A machine asks its channel for its next system, since a configuration cannot name the
path it is itself built into.

### Restarting a service

Replacing a running program is stop, swap, start, and know that it runs. Written by hand it
goes wrong the same way each time: the stop returns before the program has ended, and the
start after it fails. So it is written once, each stage waits until what it did is true, and
deployments and checks both use it.

- One holder has a service at a time, and only the service manager starts it.
- Confirmed means a new process that is still running a little later. The first real use
  reported success for one that had already exited.
- A service may say that it cannot be stopped now. It is asked before the stop, since only a
  running service can know.
- One that does not come back healthy is a failed deployment, and the path before is put
  back. That stop is not asked about: the answer would be the broken version's.

### Root on a machine

An account that may become root without asking gives root to every process it runs, an
agent's among them. The aim is that nothing runs as root but a command the owner approved in
person, by name.

- **A request is the exact command**, the machine, who asks, and an end some minutes away.
  The owner's hardware shows it and signs it on their touch. A small service checks the
  signature and runs that once, not through a shell, and records it.
- **Sudo is not the way in**: what it asks an agent to sign is a random challenge, which
  cannot say what is being approved.
- **An agent's request waits** where the owner will see it, and lapses if they do not act.
- **One touch may cover a scope** the machine declares, for at most a day. A scope is named
  and never "any command": a shell, or `nix`, is root by another name.

## Trust

- Nothing is ambient. No step reads `~/.aws`, an application default or an inherited
  variable. A step has the authorities it declares, and each reaches only its own process.
- **An authority is a name** for a credential. The flake says which a step needs, and each
  machine says how it has it. So who can act as what is answered by reading, and each use is
  recorded by name, never by value.
- **What it may do is granted where grants are kept**: the cloud, the network's policy.
  provable narrows and records, and never grants.
- No cloud command or library. They bring hidden credentials and hidden retries, so each
  service is spoken to over the few endpoints that are needed.

### Chains, roots and domains

Each authority is had from exactly one parent, or is a root, and a child is worth less than
its parent. Roots are few, and each belongs to one party's domain, so work for one party
cannot act as another, and cutting a party off is revoking its roots.

**No key in a file.** What a machine keeps is useless on any other: a key its hardware holds
and will not give up; a secret sealed to that hardware and opened for the one process that
needs it; or the place in a vault where the secret is, had by a token the hardware signs. Where
a service takes a signature, the vault holds the key and signs, and no machine that acts has it.
Sealing protects the disk and its backups. It does not protect against a process of the same
user while the secret is open; only a separate user does. Lost hardware means new keys, listed
beside the old until everything has moved.

### A machine signs as itself

A machine has one signing pair for each party it works for, a classical key and a
post-quantum one, and signs with it everything it says for that party's projects. A key for
each project would look like more and protect no more: whatever can use one of a machine's
keys can use them all. Two parties have two pairs, since cutting one off must not touch the
other.

- **A statement says what it is**: its kind (admitted, passed here, asked for, ran here), its
  project, and what it is about. So one stands for no other, whichever key made it. A pass
  names no project: its key already says all that was run.
- **A project says which machine it believes for what.** One pinned for passes moves no
  channel. Ending a machine's part in a project is taking it off the project's list.
- **A project's name is declared**, once, in its flake, and is not its address or its
  history: a repository moves, and its history can be rewritten. The names have to differ
  only among the projects one party's machines sign for.
- **A new project makes no key.** A new machine makes one pair.

### Who is trusted with what

Each credential is held where what it says is done. None means "may deploy".

| Credential | Held by | It says or allows | Alone, a thief can |
|---|---|---|---|
| Cache read | Each machine that fetches | Fetch | Read the builds |
| Cache write | Each machine that builds | Add paths | Add paths nobody trusts |
| Build key | Each machine that builds | "I built this path" | Sign a path, which a gate must still admit |
| Machine pair, where pinned for passes | Each machine whose checks others rely on | "This check passed here" | Have a gate that pins it admit what did not pass |
| The same, where pinned for a channel | The machine that gates | "This gate admitted this commit of this project" | Move the channel of each project the machine gates, to paths a build key signed; or to any source, where consumers take the source |
| The same, where pinned for a deployment | The machine that deploys | "This ran here and verified" | Pass an admitted commit as proven |
| Approval key | A person | "Do exactly this" | Release what that deployment's command would do |
| Root approval key | A person | "Run this as root, once" | Nothing without the person's touch |
| Write access to the remote | Whoever may push | Carry the refs | Withhold a move, or offer an old one to a machine that never took the channel |

So what a consumer pins is keys and not places.

### Declared authorities

A public key copied by hand into each place that trusts it goes stale, or trusts what nobody
meant to. So the flake declares each key once (who holds it, its algorithm, whether it asks
for its holder), the machine that holds it makes it, and `authorities.lock` records the public
half, which every pin reads. A new or replaced key counts only when a key the lock already
trusts has endorsed it, by a person's touch. A machine never puts its own new key in the lock:
it would be deciding its own trust. Taking a key away needs nothing.

### Algorithms do not last

Today's elliptic curves and RSA fall to a large quantum computer, and have dates after which
they are not to be used. So one table says how each algorithm stands and what can replace it,
and each judgement prints the next step for the keys its target pins, until there is none.

- **Moving never breaks what verifies today**: pin a new key beside the old, sign with both,
  then drop the old.
- **Both at once where hardware allows.** Hardware that holds an ML-DSA key cannot sign a
  commit as Git does, so it co-signs: a channel, or a request to prove, that names both keys
  needs both. What a path holds is checked by the hash under those signatures, so a forged
  cache signature can make a fetch fail and no more.
- **Nix's own signatures are Ed25519** and cannot move until Nix does.
- **Refusal comes last and all at once**, after a check has shown that nothing replaceable is
  still in use.

## Resources and cleanup

An agent can work for a long time and what it left be reclaimed without anyone tending it.
Everything provable makes has an owner, a bound, and a rule for when it goes, so nothing
large grows with each commit or run. Keep what is expensive to make again; drop what is cheap.

| What | Rule |
|---|---|
| Records, passes, manifests | Kept. Small, and evidence. One that a lock or a pin rests on is never removed. |
| What a run printed, and what was seen of it as it ran | 30 days, and 1 GiB for a state folder: the oldest go first, nothing of the last day |
| A failed check's scratch folder | One for each check, until its next step or 7 days. A passing one's goes at once. |
| Kept build folders | Gone with their checkout; after 7 days unused; emptied over a limit each; and all within a budget that shrinks as the disk fills |
| A check's outputs | The newest set only, and 7 days unused. They go before a build folder does. |
| Shells, and what else provable holds in the Nix store | 30 days unused. A session's own `provable`: 7. |
| A shader cache | With its check's other kept things |
| A channel's offers | What it names now and what it named before, until no gate has published for 30 days |
| The checkout of a take, a branch's admission or a builder | One each, gone when it ends. The next removes one left by a kill. |
| An observer's events | With the run, once each step has its part |
| A deployment's runs | The newest few of each outcome |

- **Each removal is recorded, with the rule that made it**, so a missing thing is explained.
- **provable collects the Nix store itself**, as a step, when something was let go since the
  last time. It never does so during a run, since between making a path and holding it only a
  lock protects it. It does not collect because the disk is low: a collection at a moment
  nobody chose is one nobody can explain. Another collector on the machine is reported, since
  what it deletes nobody recorded.
- **A step does not start when the disk is nearly full.** It is blocked, and says so.
- **A worktree holds what was made for it**, and removing it lets that go.

### What the binary cache keeps

Every machine that builds writes to a binary cache, so no one machine knows what in it is
still wanted. The rule is the store's: what something holds is kept, and the rest is
collected.

- **A gate says what it holds when it publishes**: the builds its channel names now and named
  before, and what each deployment last verified, with all they need. Not said again for 30
  days, it lapses. A channel that offers only a check's outputs holds nothing there, since
  no binary cache is given those.
- **What nothing holds goes after 7 days.** The wait is for a build no channel names yet, and
  it stands in for a lock that the machines would otherwise have to share.
- **Nothing goes until holds have been said for 30 days**, or a channel that has not moved
  since would lose what it offers. A hold that cannot be read stops the collection.
- **One machine collects a cache**, and records each path it deleted. Records in the cache
  are kept.
- **Keeping more is another hold**: a tagged release holds its paths until the tag goes.

## Crates

The crates are cut by what the model lets each kind do, so that a rule of the model is a fact
about which crate depends on which. A test reads the workspace and refuses an edge that is not
allowed (`MAY_DEPEND_ON`, in `provable_judgement`'s tests), so the full table is there.

| Crate | Does | May not |
|---|---|---|
| `provable-judgement` | Decides from records: keys, reuse, the gate, explain | Start a process, open a connection, hold a credential |
| `provable-computation` | Runs a check or a build, confined, against what it declares | Hold a credential |
| `provable-observation` | Reads one named resource | Change one |
| `provable-effect` | Changes one named resource | Act without a judgement: each entry point takes one, as a value only `provable-judgement` makes |

They stand on `provable-records` (records written once), `provable-steps` (the step and the
transaction), `provable-supervise` (the only crate that starts a process), `provable-trust`
(the only one that holds a credential) and `provable-observe` (what an observer's lines mean).
`provable-events` is what a checked program depends on to send events, and holds nothing else
of provable. `provable-cli` reads a command and calls the four.

Two programs stand apart with a user of their own: `provable-collector`, whose one privilege
is reading the kernel and which holds no code that runs, decides or keeps a credential; and
`provable-broker`, which hands out credentials.

Later, and needing no change to records: `provable-custody` (who holds a resource, and
settling it when they are gone) and `provable-control` (a durable store of requests and runs,
which mirrors the files and is never needed to run a command).
