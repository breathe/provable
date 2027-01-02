# provable: design

provable builds, tests, lands, and deploys software with Nix so that every result can be
backed by evidence: each step leaves a record, each reused result names the pass it relies
on, and each use of a credential is recorded.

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
too, and it is treated exactly like one a person wrote.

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
asks for the same thing again. A run that was given an input this way is recorded separately:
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
- **By observing first.** What happened is observed, never assumed. provable then follows
  the deployment's own rule for settling: a service is started; an infrastructure change is
  planned again, and is neither reapplied nor undone without a decision. Anything that
  cannot be determined stays uncertain. It is held for a person unless the next use can
  safely start afresh ([What a check uses and gives back](#what-a-check-uses-and-gives-back)).
- **Only once the old work can no longer act.** Work that was already started may keep
  running after the process that started it dies, so the turn stays held until that work
  finishes. The work itself shares in holding the turn, so this does not depend on any
  process of provable's surviving. That the resource looks free, or is gone, says nothing
  about the work. While an already-sent request can still take effect, observing the
  resource only shows its state right now, not how the transaction ended.
- **Again, if needed.** Settling can be cut short too. If it is, the transaction remains
  open, so settling twice must do no more than settling once.
- **Whichever version of provable began it.** Projects and machines change version one at a
  time, while others are at work, so a change of a record's form never relies on there being
  no open transaction when it is adopted. A provable that finds one it could not have begun
  itself settles it, or says that it cannot. It never takes it for one that ended.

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
else, and any word in the command that is a path or derivation already stands for its content.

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
  remains valid even if the original checkout is deleted. The newest run under a key
  decides, in whichever checkout it was: after a failure, the pass is not taken in any of
  them until the check passes again.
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
  provable runs checks by. A timeout, a lock, a cache folder, and provable's own build are
  excluded, so a new provable reruns checks only when something a check can observe has
  changed.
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
  different bytes and rerun every test. provable's Cargo checks therefore turn off Cargo's
  incremental compilation unless a flake asks for it, and map paths to fixed ones. A
  developer's own builds stay incremental.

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
  prevents a single non-repeating failure from blocking later commits over an unrelated
  check.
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
  the build holds the machine. If provable is killed, a process left behind stops the
  check's command. The next check starts only once that command has ended, even if the
  process left behind was killed too.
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
  run either: if provable is killed, a process left behind waits for the check's command to
  end and starts the service again before anyone else gets its turn. What comes back is
  whichever version the machine has installed then.
- **On a device.** Installing onto a phone is an effect and testing on it is an
  observation, leaving a measurement of which build ran, on which device, with which
  system. Whether that measurement stands in for running again is declared explicitly,
  never an accident of a key.
- **On a schedule, or only when named.** A check may become due on a schedule, or be
  skipped until someone explicitly asks for its answer.

#### What a check uses and gives back

A check may need something others also use, or something made for it: the whole machine, a
service, a simulator, a phone. Each use is a [transaction](#transactions) with the same
steps:

1. **Reserve.** Take a turn, and record what is about to be done before doing it.
2. **Prepare.** Bring the resource to the state the check needs, without assuming that the
   last use cleaned up.
3. **Confirm.** Observe that state before the check starts, and again with the result if
   something could have changed it meanwhile.
4. **Use** it.
5. **Release.** Undo what was done, observe that, and record the end.

**A check that needs several things takes them all at once, or waits holding none of them.**
So one that waits for a phone does not keep an idle graphics processor from a check that
needs only that. A check that has the whole machine is the exception: it takes the machine
first and then waits for the rest, because otherwise a busy machine might never be free for
it.

The resource's owner supplies the commands that prepare, inspect, and release it, and says
how many may exist at once. provable owns the order, the turns, recovery, and the records.
An inspection can answer that it cannot tell. What release means depends on the resource:

- **Made for one use,** like a simulator. It has an identity of its own that is never used
  again, so work left over from one use cannot reach the next. Release deletes it. While a
  request to make one may still take effect, its transaction stays open and counts toward
  how many may exist. Finding nothing does not end it. Other uses go on in the places left.
- **Borrowed and put back,** like a service. The next use waits until the old work can no
  longer act.
- **Borrowed and left alone,** like a phone. A check changes only its own app. provable
  never resets, erases, or restarts the phone, or removes an app, unless its owner has said
  it may.

**Uncertainty costs a retry, not a person.** When a phone's last use ended unclearly, the
next one prepares it again and confirms, so it does not have to wait. A result whose
conditions did not hold to the end is discarded, and the check runs again. This is only
about the conditions: a check that fails under the right ones has failed, and is not
repeated until it passes. After a few attempts whose conditions did not hold, the check
fails and says which one.

A person is asked only for what only a person can do, such as unlocking the phone, or when
an effect cannot safely be repeated, such as a half-finished infrastructure change. They
are asked once per problem, not once per check, and work that does not need the resource
goes on. Recovery never does more than the check itself was allowed to do.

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

provable's Cargo checks use plain Cargo with a kept folder rather than one Nix derivation per
crate. Per-crate Nix derivations were tried: any edit rebuilt every crate in the workspace,
and tests that need the Nix daemon could not run.

### Stopping a check

A check has no terminal, whoever starts it and from where. A program that finds one may ask
it a question, or be suspended for touching it, so a check with its caller's terminal could
behave one way for a person and another for a machine.

A run ends by stopping every process its command started and confirming that they are gone.
Any process not confirmed gone makes the step uncertain, regardless of the command's exit
status. Because a process can leave its process group, provable follows descendants too. On
Linux a process of provable's own is above the command and becomes the parent of every
process orphaned below it. It ends when none is left, which confirms it, and until then it
keeps the command's locks. On macOS, a process that forks and exits immediately can still
escape tracking, so there "gone" means every observed process has exited.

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

An edit can break the shell that its author needs to repair it. The shell that last loaded
for that checkout can then be asked for by name, for one command at a time. It is never
used unasked, and the command says which shell it is. Once the repaired files load, the
next command has their shell.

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
mirrors them and can be deleted and rebuilt. A record in a newer version than a reader knows
is refused whole, never half understood. So when a version changes, every project that reads
such records is updated.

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
so. Some measurements are never compared: what a command cost when it found part of its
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
| [channel](../proofs/channel.lean) | Whatever is offered, in any order, by anyone who can write the ref, a channel never goes backward and names only commits that were good; and a single key that signs for every project leads nobody to another project's commit |
| [hold](../proofs/hold.lean) | A held act is released only by a pinned key, for exactly what was approved, within its time |
| [service](../proofs/service.lean) | A borrowed service comes back no matter what was killed, and at most one instance runs |
| [evidence](../proofs/evidence.lean) | What follows from a complete chain of records behind an admission |

These are proofs of the statements, not of the Rust code. `provable show evidence --lean`
narrows that gap for one of them: it writes a real admission's records as a Lean term so
Lean judges the exact same records the code did.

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
| Energy, Linux, when observed | Estimated: what the processor drew, shared out among processes by their running time | That some workloads draw more power than others |
| Network, when observed | Measured: bytes programs sent and received | Protocol overhead. Loopback is excluded |

- Estimates are recorded separately from direct measurements, along with what they were
  derived from.
- Anything not counted is omitted. A 0 means zero was actually counted. A number that may
  be incomplete says so.
- What earlier runs used is not evidence that a check passes, and is never part of a key.

Resource totals do not count work done by other processes on the step's behalf (such as a
build by the Nix daemon or a service it called), nor GPU time and energy. And numbers alone
do not explain causes: one run costing less than another does not prove a change caused it.

How busy the machine was meanwhile is recorded beside what the step used, so a slow time
can be read against what else was running:

- **Totals for the whole machine:** processor time of the step, of the rest of its run, and
  of everything else; memory in use and how short of it the machine was; what its disks and
  graphics processors did. The same is recorded on every system, as far as that system says it.
- **What else was busiest:** the few programs outside the run that used the most while the
  step ran, by name. Never their arguments, which can hold a secret, and never all of them.
- **Every run has it.** The system tells any user its totals, so they need no observer and
  are not limited to a run somebody chose to watch.
- **It says how much of the step it covers.** The rest is unknown, not quiet. What a system
  keeps from an ordinary user, such as what another user's process used, is said to be
  missing.
- **It is only context.** It never makes a measurement invalid or a check fail, and is part
  of no key. It is recorded only while a step runs: provable does not watch an idle machine.

Builds the Nix daemon does for a run count as outside it, so that number alone does not show
that something unrelated ran.

What each phase of a step added to or removed from the Nix store is also recorded by where
each path came from, so a step slowed by garbage collection can be told apart from a slow
step.

### An observer of what a step's processes do

Which files a step opened and which programs it started is evidence of what it depends on.
Observing this requires privileges, so the work is split by who needs them:

- **The collector** is a small per-OS program run under its own user with the single
  privilege of reading the kernel. It writes the events of each run's process tree as
  lines, for as many runs as ask. It judges nothing, keeps nothing, and reads nothing when
  no run is being watched.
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
- **Runs are watched independently.** A watched run may start another. Each is told
  everything its own processes did and nothing else, and a run that stops reading holds up
  no other.
- **Any run of steps can be watched**, whatever started it: a person's prove, the checks of
  an admission or a take, a deployment's command and verify, or what a machine starts on
  its own. Watching is never part of a key.
- **A run is watched unless it is told not to be**, wherever the machine has a collector that
  whoever starts the run may ask. A person says so for one run, and a machine's
  configuration for the machine's own work. The choice holds for everything the run starts:
  the commands of a gate's turn, and the recheck behind it. Watching each run, and not only
  those someone thought to watch, is what covers every check over time, and what has the
  evidence already there when a step fails.
- **Watching does not change how a run is scheduled.** Steps still run beside one another: a
  process belongs to the step whose command it descends from, not to whichever step was
  running when it started.
- **It costs little.** Each event is read once, as it comes, and only counts of it are kept,
  so what a run holds grows with how many different files its steps reach and not with how
  often.

What an observer sees audits a declaration and never decides reuse. The first watched runs
here showed why it is worth having: 47 of the 53 looked outside their key, mostly for files
that did not exist. No pass was wrong because of it, yet putting a configuration file at
one of those paths could have changed a step while leaving its key unchanged.

### Marked data

A marker is a random string of a known shape, planted where nothing declared should read
it: a variable named like a credential, or a file where a tool looks for one. Each step's
log and outputs are searched for that shape. One that turns up is evidence that something
outside the key reached what the step produced. It shows what flowed out, not everything
that was read, and misses any tool that hides it.

### Sampling a run

A reader can ask what one run planned, which steps began, what they waited for and
whose outputs or passes they used. It answers from that run's records alone. A later
change to the flake cannot alter the answer. A step whose record cannot be read says
why and leaves the other steps visible.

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

A commit message explains why in prose that nothing can check. A commit may therefore also
carry a claim in its trailers: what kind of change it is and what should be observed as a
result. A claim is a prediction, tested by steps that run anyway.

| Kind | What it predicts | What tests it |
|---|---|---|
| `fix` | A named rule was broken and now holds | The named test fails on the parent and passes on the commit |
| `feature` | New behaviour | The named tests are new, or newly pass |
| `refactor` | Nothing observable changes | Every check on both commits ended the same way, and no test was removed |
| `performance` | A named metric moves, by roughly how much | Readings on both sides, which differ by more than their own spread |
| `dependency` | Only an input moved | Only the lock file changed |
| `declaration` | What is declared to provable changed | The steps differ as claimed |

- **Claims are optional, and a kind exists only because provable can test it.** Each target
  chooses whether to refuse a contradicted claim, or to require every claim to be borne
  out.
- **A claim that is not read is reported.** Writing a claim where trailers are not read
  must not look like a commit that claims nothing.
- **A check that became slower is reported though no commit claimed it**, once, with the
  commit it began at. A busy machine also slows runs, for hours at a time, so what is
  compared is the processor time of runs made alike: every run since must use clearly more
  than was usual before it, for longer than the machine is ever busy. It refuses nothing,
  because the check may simply do more.
- **A refactor may move a test.** A test that is gone from one place counts as moved when
  exactly one test on each commit has its name, apart from the module and crate it is in,
  and both ended the same way. The verdict lists every move, because the records do not hold
  what a test says: a removed test replaced by an unrelated one of the same name looks like
  a move, and only a reader can tell.
- **Seeing a fix fail first** means running its test against the parent's code, so provable
  must be able to tell the test from the code and run one test alone. A repository that
  does not declare how is not refused: its fixes are judged with the first half unobserved,
  and the record says what about the repository keeps it that way.
- **A take gathers claims.** It lists the commits it brings in and what each claimed, so a
  check that fails after a take is shown beside the claims that may explain it. A refused
  take is a contradiction of something the input admitted, and is reported back to the
  input. A release is the same span of commits with release notes built from its claims.

### What a repository says of itself

A change starts from what a project is meant to do and how far its code is from that. An
agent that can read both can move toward the target without being told every step, in any
repository, if both are always kept the same way. provable therefore ships one short text
of rules for a repository's documents, printed by `provable guide docs`.

- **A repository follows it by naming it**, in one line of its agents' instructions. The
  text comes with the provable that the repository pins, so an improved rule arrives like
  any other update.
- **It says what each document is for, not what it must look like.** There is no template,
  and a repository keeps only the documents it needs.
- **Where a repository differs, it says so** beside that line.

### What several projects need

Projects that each solve the same problem drift apart: two toolchains pinned two ways, or
two scripts that check the same thing slightly differently.

- **Once two projects need the same thing, provable holds one version of it**, both use it,
  and their own copies are deleted. One project's need is not enough: until a second has it,
  nobody knows which part is common.
- **A project that has to differ declares the difference and why**, so a difference that
  is meant can be told from one that nobody noticed. It keeps nothing from being converged,
  and is listed whenever someone asks what is.
- **A new version of what is shared arrives as any new provable does**: with a take, which
  the project's own gate tries. One that breaks a project is held there and nowhere else.

### Builds

A build is identified by its content, and the binary cache is its evidence: when the cache
holds every path that a commit's evaluation names, signed by a trusted key, the commit is
built.

- **No build reads the revision.** A commit that changes nothing a build uses must rebuild
  nothing, so provable evaluates with and without a revision and refuses any entry that
  differs. Anything that needs the commit reads it from a stamp, a small path created for
  each deployment beside its build that no service depends on.
- **The cache is asked every time.** Nix remembers what a cache previously held, which goes
  stale once a cache has been emptied. Every push is confirmed by reading it back.
- **Only what is declared is built or pushed.**
- **`flake.lock` is read and never written** by a check, a build, or a gate. A missing lock
  file is an error, not something the run repairs. `provable take` is the only command that
  moves it. What a build does write is a build lock: a record, for one commit, of the exact
  store paths a deployment of it runs, so a deploy builds nothing.

### The gate

`provable admit TARGET` is the whole process of landing a commit, and its exit status is
the whole answer: it proves what is due and judges the commit; then it publishes, if the
target has a channel, and pushes the branch, if the target says where it lands. What the
person typing once had to know is declared instead: the wait, the recheck, and where it
lands.

- **The judgement runs nothing.** It evaluates the commit and looks for the passes and
  builds it names. Whatever was made earlier from the same content counts, and anything
  missing is named with the reason, both in words and as one of a fixed few: it failed, or
  nobody has run it, or the machine asked for it has not answered.
- **Every check is required unless the target says otherwise.** A target names the systems
  it covers, and requires every check declared for them, except those that run only when
  named or at an interval. Leaving any other check out is an exception the target declares
  by name, with its reason. If checks had to be listed instead, one that was forgotten could
  fail and nobody would hear of it. The systems are named because requiring one makes every
  commit wait for a machine of that kind. When a commit requires less than the last one
  admitted before it, the gate says which checks are no longer required. A target that
  declares anything provable does not know is refused, because a requirement that went
  unread would count as met.
- **A pass from another machine is accepted only when signed.** A gate shares the passes it
  read, signed by its machine's key, beside the builds. It accepts a pass it did not make
  only when a key its target pins signed it. A pass whose signature does not verify is a
  stated refusal, never a silent miss. Sharing happens at the gate because that is where a
  pass first matters to another machine, and most passes are of trees nobody commits. What a
  key no longer pinned signed is nobody's word, that a check passed or that it failed since,
  so a machine that has the same record writes its own over it: replacing a key runs no
  check again on the machine that has its pass.
- **Another system is asked, not logged in to.** The gate writes a signed request where its
  channel lives, and the machine that proves for it answers there (Executors). What the
  gate asked for is admitted when the answer arrives even if the branch has moved on since;
  otherwise a branch moving faster than a machine builds would admit nothing.
- **Machines work at the same time.** An admission asks at its start for the checks another
  system has no pass of, so that machine works while this one does. If the admission ends
  before its gate, because something failed here or it was interrupted, it withdraws the
  request it made. A request that already stood was somebody else's, and is left.
- **Both machines judge by one set of rules.** Keys are computed by provable, so a
  repository that builds provable has every machine use the provable that the commit
  builds. Otherwise a commit that changes how keys are made could never be admitted.
- **The channel and the branch move together**, or neither moves. A branch ahead of its
  channel shows commits nobody admitted. A channel ahead of a branch that moved elsewhere
  names a commit the branch never reaches, and nothing admitted later can follow it.
- **provable's own Git runs no hook of the repository's.** The gate has already judged the
  commit it pushes, and a hook that calls the gate would start a second landing inside the
  first. Hooks are for pushes people make.
- **What could not be published is reported before anything runs.** A commit off the line
  of its channel, or of the branch it lands on, cannot advance them no matter how its
  checks end. If the target lands commits, that ends the run at its start and names what to
  merge. If it does not, this is a warning and the commit is still judged. A gate that waits
  for another machine goes on asking, and ends its wait the same way once the branch has
  moved to another line or the channel has gone past the commit.
- **Each try is on record from its start.** An admission states what is true of a commit;
  an attempt records what became of trying—that it is still going, how it ended, or that it
  was cut short. Each run made for it names the attempt as the run begins, so its work can
  be followed while it runs and is not lost if it stops. Whoever starts an attempt names
  it, and can query it by that name even after both programs have exited. An attempt that
  was killed cannot tell whether it published, so the channel and the branch are checked
  where they are kept; provable then reports whether they have the commit, never that this
  attempt put it there.

### A target's channel

A channel is a Git ref that names the newest admitted commit and what it offers: exact
store paths along with the hash of what each holds. A target has one remote: its channel,
the branch its commits land on, and what its gate asks of other machines are all there.

- **Signed.** Being able to write the ref is not authority to move it. A consumer pins the
  keys it accepts and takes nothing else, wherever it read the ref.
- **It says whose it is.** The record names its project, and a consumer names the project
  it follows. A record for another project is refused, even if the same key signed it.
- **Forward only.** It moves only to a descendant of the commit it currently names.
  Admitting an older commit, or one on a different line of history, leaves the channel
  where it is. Going back is the consumer's act.
- **Exact bytes.** A consumer gets the exact store path that was admitted, never a rebuild
  of it. If the path is gone, fetching fails and says so.
- **It names no cache.** An address is one machine's name for a place; published, it sent
  strangers to a host they could not reach. A path is the same whichever cache holds it. A
  publisher with an address meant for everyone may declare that one.
- **It can provide the commit itself**, pinned by hash, for a consumer that needs its
  modules or a package that was not built. One input is then the whole project at an
  admitted commit.
- **It says what a move changes.** Most commits change nothing a given consumer uses, so a
  channel record carries a fingerprint of each package and of the code, and a take that
  would bring nothing new is not made.
- **A deployment is given a path as text**, so no machine needs another system's binaries
  to evaluate a configuration.

### A repository takes what an input's gate admitted

A take moves one input to what its channel names, in its own checkout, as a commit, and
puts that commit through the taking repository's own gate. If admitted, it is pushed; if
refused, the branch stays where it is. Either way, the outcome is recorded within minutes,
along with any checks that failed.

- **A refusal holds until something moves:** either the channel or the branch. Only a
  finding holds. A take that was interrupted, or was admitted but could not be pushed,
  learned nothing against the commit and is tried again; it needs a person once that
  happens twice in a row.
- **One commit takes the input whole.** When a repository names the input elsewhere too
  (such as a second lock file), it declares the command that updates that file, and both
  updates land in one commit.
- **What did not change does not move.** A crate coming from the input's repository that is
  unchanged at the new commit stays at its current revision. Moving it would rebuild it and
  everything built from it for nothing.
- **Nobody's work is touched.** The checkout a person works in is never written to.
- **An input with no gate** (someone's branch) is read as a timestamped observation: either
  its new revision becomes a commit that is judged, or a target asks to be tried against it
  and records that it stands on an observation.

### Deployments

A deployment says where its path comes from, a command that puts the path in place, and a
command that verifies it. What a place is, and how to tell that it runs the path, only those
commands know. The path comes from one of two places: it is what a project's channel
offers, or it is part of the machine's own configuration, which the switch to that
configuration names. A path of the second kind has been through no gate of its own, so its
command usually holds for a person. Everything after that is the same for both.

- **The command answers** done, not yet, failed, or held. provable retries the middle two
  when permitted. Each attempt records why the command was called, and the deployment's
  history groups consecutive attempts with the same answer and counts them.
- **A command states what may be done if it is cut short.** It is assumed to be safe to
  call again—doing no more than calling it once—unless it declares otherwise. It also
  declares whether its effect can be undone. Settling performs automatically only what this
  allows; an act that can be neither repeated nor undone is observed, and is held for a
  person if looking does not tell how it ended.
- **Verified is not the same as deployed.** The verify command runs after each deployment
  and again on an interval, because a running place can change. What it proved can be
  published, signed, and another deployment can follow that instead of the channel: one
  machine goes first, and the rest take only what ran there.
- **A failure stays where it can be inspected.** `provable deploy undo` reverts to the last
  path that verified, and the deployment stays there until the channel names another path.
  The machine keeps its last two verified paths, so there is one to go back to.
- **Some acts are held for a person.** A command that would change infrastructure describes
  exactly what it would do under an id, and stops. An approval covers that single id. A
  blessing covers a scope for some days, and each act within it still needs someone to
  confirm it. Both are signed by a pinned key. The command then computes again what it
  would do and acts only if the id matches, so what was approved is what gets done.

### Where one change stands

A change is proved, admitted, published, taken, and deployed. At each stage it is done,
waiting on something named, or held for a reason. `provable show change` reads all five
stages for one commit across repositories and machines, and `show board` does the same for
the newest changes.

- **"Not seen" and "could not look" are different answers.** The first is about the change;
  the second is about the attempt to look. A change with a part that could not be looked at
  is never reported as done.
- **The channel is read where it is published**, every time. The gate may live on another
  machine, so a checkout's local copy only shows what it last heard.
- **A machine running another repository's commit is read through that commit's lock**,
  which shows which commit of our repository it brings in.
- **Who takes a repository is not published by it**, because takers may be private. The
  machine asking specifies whom to ask and which keys to trust them by.

`provable status` says the same for a machine: what fails, what needs a look, and what is
running. It is a judgement with a versioned schema, written to a file whenever it may have
changed. A menu bar or dashboard displays that file, polls nothing, and never decides for
itself what counts as failing. A step that passes while still printing to standard error
after declaring silence appears as a notice there, because nobody opens the log of a pass.

### Converging

**Converged** is a state: every repository that takes a channel has taken its newest
admitted commit, and every deployment runs it. A repository that skipped a move changing
nothing it uses counts as having taken it. Reaching converged is ordinary work: where a
take is held, the fix is a commit in one repository or the other.

Getting there is a loop, and `provable converge` is one turn of it. It reports what stands
between here and converged, in dependency order. For each held item, it gives what is
needed to fix it: where it is, which check, what the take brought in, and who needs to act.
It asks whoever is to act to look now, and does none of their work. Its exit status reports
converged, held, or still moving. An agent told to bring everything up to date runs it,
commits the fixes, and runs it again.

## Machines

### Every action a step

Checks, builds, the gate, channel moves, takes, deployments and their verifiers, and
garbage collection are all scheduled as steps. A command asks for steps and has no loop of
its own.

- **The pipeline is what the flake already says.** A gate follows what its target requires,
  a consumer follows its producer, and a take follows its channel. What can be inferred is
  not written twice.
- **One account of the machine's capacity.** Queues may order work differently, but all
  draw on the same capacity and honour the same reservations. Given the steps, what has
  ended, what is running, what is held, and the rule for choosing among ready steps, the
  same scheduling decision can be made again. It says which step, resource, or limit keeps
  each step waiting. Independent steps run together whenever there is room.
- **What starts work** can be a commit, a channel moving, time passing, or a request with
  its own inputs. The reason work started says nothing about whether an earlier answer
  counts.
- **Work whose result should be evidence is declared**, so it is scheduled and recorded.
  What the machine does on its own is observed and treated as part of the outside world.

### Executors

A step runs where it was requested unless it cannot—for example, a check for another
system, a test on a device elsewhere, or a command that needs root. Whatever runs a step
for someone else is an **executor**, and all executors share one shape.

- **A request** names the steps and what they are given, and is signed by a key the
  executor pins. A request for an effect carries the judgement that allows it. A request
  stands until whoever asked withdraws it. That happens automatically once its commit, or a
  later one, is admitted, or after a week. No request replaces another.
- **Taking the request is reported**, followed by whether it is running or what it is
  waiting for and for how long at most. Whoever asked can then tell a request nobody has
  seen from one already in hand.
- **The answer** consists of records signed by the executor; reporting that it could not do
  the work is an answer too. Any answer ends the wait: what the executor made was shared
  before it answered, so if that is not found, the two machines do not mean the same thing
  by it, and whoever asked is told so.
- **A person can ask again after a gate's refusal**, since the machine may have failed
  rather than the commit. Running `admit` again, once it has read a refusal, asks anew. The
  new answer is kept beside the refusal, never in place of it, and the admission records
  that it came second. A gate never retries a failed test on its own, because doing so
  could turn an intermittent failure into a pass.
- **The transport carries no trust.** A Git ref, SSH, or a socket only moves bytes, and the
  signature is what counts. A new way to reach a machine changes no step, and a machine
  that only makes outbound requests needs no inbound access.
- **An executor can already be running.** It accounts for what it holds in the machine's
  schedule. A builder puts work someone is waiting for ahead of work nobody is waiting for.
- **What cannot run is known at once.** Each executor reports what it can run and when it
  last checked in. A step that no executor can run, or whose executor has gone quiet, is
  held and says why—nobody learns about it by letting a wait time out.

| Executor | Runs |
|---|---|
| A builder | The checks and builds a target requires for its system |
| A machine, of itself | What it runs, and where a change stands there |
| Root on a machine | An effect its owner approved |
| A device's holder | A check on that device |

A Nix builder is not one of these. It runs derivations for Nix, and provable records which
machine built what.

### Evidence gathered later

Several people or agents may work at once, each on their own branch and their own machine.
Each often checks what their own machine can show, and asks for the rest when it is worth
asking. What a commit is due does not depend on who works on it; what each of them chooses
is when and where each part is observed.

- **Asking and waiting are two different things.** A request may be made for any commit and
  for specific named checks, while whoever made it keeps working. Because the answer is a
  pass under its key, it serves every later commit whose key is the same.
- **What is outstanding is shown**, so putting evidence off is a visible choice. For each
  step a target requires, three things are kept separate, and no single word answers two of
  them:

  | | Question | Examples |
  |---|---|---|
  | Evidence | What do we know? | Passed; failed; nothing yet, and how many commits ago it last passed |
  | Attempt | What is happening? | Not asked for; asked for; waiting (and for what); running |
  | Place | Where, and in whose hands? | The system it needs; the machine that has it; what holds the lock it waits for |

  Each is reported by someone at a specific time. Anything that could not be read is
  unknown, never "no". A check may therefore have a pass while a run of it waits on another
  machine, and if that machine is not heard from, the wait is unknown while the pass
  stands.
- **Admission is not relaxed.** Putting evidence off changes when it is gathered, never
  what a target requires. A branch may move ahead on partial evidence, but cannot land on
  it.
- **A machine may be reserved.** A lock lasts for one command; a reservation lasts between
  commands. It names a resource, who holds it, why, and until when, and it lapses unless it
  is renewed, so an owner who is gone holds nothing. It lives in the machine's single
  schedule, where anyone can see it and stand in line. Work a gate is waiting on still gets
  its turn between the owner's commands: only a check that runs alone holds that off, for
  as long as it runs.

### What a machine is for

A flake says what a repository's steps are and what starts each. A machine's configuration
does not repeat that—it says which of three things the machine is for:

- It **gates** a repository: everything the repository starts on its own is handled here,
  in one job. The machine declares only what the repository cannot be trusted to say about
  itself: where the checkout is, and which project each of its inputs is.
- It **proves for** a repository gated elsewhere: running that repository's checks and
  builds for this machine's system when asked.
- It **deploys** a target: running the change and its verify whenever the channel moves.

**A machine declares each project it follows once:** where it is, and which keys sign for
it. Every gate, proof and deployment names the project and gets both from there, so they
cannot disagree, and replacing a key is one edit. What is true of the machine, such as its
binary cache and how it holds each authority, is also declared once. The commands a person
types there are told the same as its jobs.

**One machine gates a repository**, so nothing races to move its lock or its channel. If a
repository has work that starts on its own with no machine gating it, or if a gate's job
has stopped, `status` reports it rather than leaving it looking like a quiet branch.

A machine notices changes by polling on an interval. Looking only checks what is due: each
piece of work it finds runs as its own job, so one repository's long proving holds back
neither another's request nor a deployment. A remote gate may send a hint telling it to
look now. A hint carries nothing and decides nothing, so it needs no credential, and a lost
hint only costs one interval. These jobs yield to whoever is using the machine.

### A configuration several machines share

The configuration is what has a target and a channel; any number of machines may deploy it.

| Level | What it requires | Done by | What it moves |
|---|---|---|---|
| The take | Every configuration evaluates | The single machine gating the repository | The lock, via a commit |
| A target for each configuration | That configuration builds | One machine of its system | That configuration's channel |
| The deploy | The change, then its verify | Each machine running it | That machine |

A machine that is away or fails therefore holds back only itself, and a build runs once for
all machines that share it. A deploy is never part of a take: if it were, one machine's
failure would undo the others. Each machine asks its channel for its next system, because a
configuration cannot name the path it is itself built into.

### Restarting a service

Replacing a running program means stop, swap, start, and confirming that it stays running.
Written by hand, it goes wrong the same way each time: stop returns before the program has
exited, and the start right after fails. So it is written once, each stage waits until what
it did has taken effect, and deployments and checks both use it.

- One holder has a service at a time, and only the service manager starts it.
- Confirmed means a new process that is still running a short time later; the first real
  use reported success for a process that had already exited.
- A service may say that it cannot be stopped now. It is asked before the stop, since only
  a running service can know.
- A service that does not come back healthy is a failed deployment, and the previous path
  is put back. That rollback stop does not ask the service first, because the answer would
  come from the broken version.

### Root on a machine

An account that can become root without asking gives root to every process it runs,
including agents. The aim is that nothing runs as root except a command the owner approved
in person, by name.

- **A request is the exact command**, along with the machine, who is asking, and an expiry
  a few minutes away. The owner's hardware displays it and signs it on their touch. A small
  service checks the signature, runs the command once (and not through a shell), and
  records it.
- **Sudo is not the way in:** what it asks an agent to sign is a random challenge, which
  cannot show what command is being approved.
- **An agent's request waits** where the owner will see it, and lapses if they do not act.
- **One touch may cover a scope** declared by the machine, for at most a day. A scope is
  named and never "any command"—a shell, or `nix`, is root by another name.

## Trust

- Nothing is ambient. No step reads `~/.aws`, an application default, or an inherited
  environment variable. A step receives only the authorities it declares, and each reaches
  only its own process.
- **An authority is a name** for a credential. The flake says which authority a step needs,
  and each machine says how it obtains it. Reading both tells you who can act as what, and
  every use is recorded by name, never by value.
- **What an authority may do is granted where grants are kept:** the cloud or the network's
  policy. provable narrows access and records usage, and never grants permissions.
- No cloud CLI or SDK. They bring hidden credential chains and hidden retries, so provable
  talks to each service directly over the few endpoints it needs.

### Chains, roots and domains

Each authority comes from exactly one parent, or is a root, and a child can do less, or
lasts less long, than its parent. Roots are few, and each belongs to one party's domain, so
work for one party cannot act as another, and cutting a party off means revoking its roots.

**No key in a file.** What a machine keeps is useless on any other: a key held by its
hardware that will not leave it; a secret sealed to that hardware and opened only for the
single process that needs it; or the location of a secret in a vault, fetched with a token
the hardware signs. Where a service accepts a signature, the vault holds the key and signs
directly, so no machine that uses the key ever has it. Sealing protects the disk and its
backups, so what is opened is never written to a disk that may not be encrypted: it is opened
in memory, or not at all. Sealing does not protect against a process of the same user while
the secret is open; only a separate user does. Lost hardware means creating new keys, listed
beside the old ones until everything has moved over.

### A machine signs as itself

A machine has one signing key pair for each party it works for—one classical key and one
post-quantum key—and uses it to sign everything it says for that party's projects. A
separate key per project would look like more security without adding any, because anything
able to use one of a machine's keys can use them all. Two parties get two pairs so cutting
one off does not affect the other.

- **A statement says what it is:** its kind (admitted, passed here, asked for, ran here),
  its project, and what it is about. One statement can never stand in for another, no
  matter which key signed it. A pass names no project because its key already identifies
  everything that ran.
- **A project says which machine it trusts for what.** A machine pinned for passes cannot
  move a channel. Ending a machine's role in a project simply means removing it from the
  project's list. The list is all a project declares: every machine knows its own pair by
  the same two names, and signs with it wherever the project lists a key of that kind. The
  audit shows which key that comes to on each machine.
- **A project's name is declared** once, in its flake, rather than tied to its URL or Git
  history—a repository can move, and its history can be rewritten. Names only need to be
  unique among the projects one party's machines sign for.
- **A new project makes no key.** A new machine makes one pair.
- **A person's own commits are signed with a key of their own.** A channel's move is also a
  signed Git commit, so if the machine's key signed ordinary commits too, one of them could
  pass for a move. This key says that a commit was made in that person's account on that
  machine, and nothing about whether it was admitted.

### Who is trusted with what

Each credential is held where the thing it vouches for is done. None of them means "may
deploy".

| Credential | Held by | What it says or allows | Alone, a thief can |
|---|---|---|---|
| Cache read | Each machine that fetches | Fetch | Read the builds |
| Cache write | Each machine that builds | Add paths | Add paths nobody trusts |
| Build key | Each machine that builds | "I built this path" | Sign a path, which a gate must still admit |
| Machine pair, where pinned for passes | Each machine whose checks others rely on | "This check passed here" | Have a gate that pins it admit what did not pass |
| The same, where pinned for a channel | The machine that gates | "This gate admitted this commit of this project" | Move the channel of each project the machine gates, to paths a build key signed; or to any source, where consumers take the source |
| The same, where pinned for a deployment | The machine that deploys | "This ran here and verified" | Pass an admitted commit as proven |
| Approval key | A person | "Do exactly this" | Release what that deployment's command would do |
| Commit key | The machine a person commits on | "This commit was made in my account here" | Sign commits as that person; move no channel and admit nothing |
| Root approval key | A person | "Run this as root, once" | Nothing without the person's touch |
| Write access to the remote | Whoever may push | Carry the refs | Withhold a move, or offer an old one to a machine that never took the channel |

Consumers therefore pin keys, not places.

### Declared authorities

When a public key is copied by hand into every place that trusts it, copies go stale, or a
place ends up trusting a key nobody intended. Instead, the flake declares each key once
(who holds it, its algorithm, and whether it requires the holder's touch), the machine that
holds it generates
it, and `authorities.lock` records the public half read by every pin. A new or replaced key
counts only once a key already trusted in the lock endorses it with a person's touch. A
machine never puts its own new key into the lock, because it would be deciding its own
trust. Removing a key needs nothing.

### Algorithms do not last

Today's elliptic curves and RSA fall to a large quantum computer and carry dates after
which they should not be used. One table records how each algorithm stands and what can
replace it, and each judgement prints the next migration step for the keys its target pins
until none remain.

- **Moving never breaks what verifies today:** pin a new key beside the old one, sign with
  both, then drop the old one.
- **Both at once, where the hardware allows.** Hardware that holds an ML-DSA key cannot
  sign a commit the way Git does, so it co-signs: a channel or a request to prove that
  names both keys needs both signatures. What a path holds is verified by the hash under
  those signatures, so a forged cache signature can only make a fetch fail and nothing
  more.
- **Nix's own signatures are Ed25519** and cannot move until Nix does.
- **Refusal comes last and all at once**, after a check confirms that no replaceable key is
  still in use.

## Resources and cleanup

An agent should be able to work for a long time with what it leaves behind reclaimed
automatically, without anyone tending it. Everything provable makes has an owner, a bound,
and a rule for when it goes, so nothing large grows with each commit or run. Keep what is
expensive to make again; drop what is cheap.

| What | Rule |
|---|---|
| Records, passes, manifests | Kept. Small, and evidence. Anything a lock or a pin rests on is never removed. |
| What a run printed, and what was seen of it as it ran | 30 days, and 1 GiB per state folder: the oldest go first, and nothing from the last day |
| A failed check's scratch folder | One for each check, until its next step or 7 days. A passing check's folder goes at once. |
| Kept build folders | Gone with their checkout; after 7 days unused; emptied past a per-folder limit; and all within a budget that shrinks as the disk fills |
| A check's outputs | The newest set only, and 7 days unused. They go before a build folder does. |
| Shells, and anything else provable holds in the Nix store | 30 days unused. A session's own `provable`: 7 days. |
| A shader cache | With its check's other kept files |
| A channel's offers | What it names now and what it named before, until no gate has published for 30 days |
| The checkout of a take, a branch's admission, or a builder | One each, removed when it ends. The next one removes any left behind by a kill. |
| An observer's events | With the run, once each step has its part |
| A deployment's runs | The newest few of each outcome |
| What a deployment can go back to | The last two paths that verified |

- **Each removal is recorded, along with the rule that triggered it**, so anything missing
  can be explained.
- **provable collects the Nix store itself**, as a step, whenever something has been
  released since the last collection. It never collects during a run, because a path that
  was just made is protected only by a lock until something holds it. Low disk space is
  never a reason to collect: a collection at a moment nobody chose is one nobody can
  explain. Any other collector on the machine is reported, because nobody recorded what it
  deleted.
- **A step does not start when the disk is nearly full.** It is blocked, and says so.
- **A worktree holds what was made for it**, and removing it releases that.

### What the binary cache keeps

Every machine that builds writes to a binary cache, so no single machine knows everything
in it that is still wanted. The rule matches the Nix store's: what something holds is kept,
and the rest is collected.

- **A gate declares what it holds when it publishes:** the builds its channel names now and
  named before, and what each deployment last verified, along with everything they need. If
  not renewed for 30 days, a hold lapses. A channel that offers only a check's outputs
  holds nothing in the binary cache, because those are never pushed there.
- **Anything that is not held goes after 7 days.** That wait covers builds no channel names
  yet, taking the place of a lock the machines would otherwise have to share.
- **Nothing is collected until holds have been declared for 30 days**, so a channel that
  has not moved since does not lose what it offers. An unreadable hold stops collection.
- **One machine collects a cache**, and records every path it deletes. Records in the cache
  are kept.
- **Keeping more is another hold:** a tagged release holds its paths until the tag is
  removed.

## Crates

The crates are split by what the model allows each kind to do, turning rules of the model
into Cargo dependency rules. A test reads the workspace and rejects any disallowed edge
(`MAY_DEPEND_ON`, in `provable_judgement`'s tests), so the full table lives there.

| Crate | Does | May not |
|---|---|---|
| `provable-judgement` | Decides from records: keys, reuse, the gate, explain | Start a process, open a connection, hold a credential |
| `provable-computation` | Runs a check or a build, confined, against what it declares | Hold a credential |
| `provable-observation` | Reads one named resource | Change one |
| `provable-effect` | Changes one named resource | Act without a judgement: each entry point takes one, as a value that only `provable-judgement` can make |

They build on `provable-records` (records written once), `provable-steps` (the step and the
transaction), `provable-supervise` (the only crate that starts a process), `provable-trust`
(the only one that holds a credential), and `provable-observe` (what an observer's lines
mean). `provable-events` is what a checked program depends on to send events, and contains
nothing else from provable. `provable-cli` reads a command and calls the four core crates.

Two programs stand apart under their own users: `provable-collector`, whose sole privilege
is reading the kernel and which holds no code that runs, decides, or keeps a credential;
and `provable-broker`, which hands out credentials.

Planned later, needing no change to records: `provable-custody` (who holds a resource, and
settling it when they are gone) and `provable-control` (a durable store of requests and
runs that mirrors the files and is never needed to run a command).
