# provable: design

provable builds, tests, lands and deploys with Nix so that every result can be shown: each
step leaves a record, each reused result names the pass it stands on, and each use of a
credential is recorded.

This page is the target: what provable is meant to do, and why where the reason is not
plain. [status.md](status.md) lists where the code falls short of it, and nothing here says
so again. How a part works is in its code, which is written to be read; what a command,
option or attribute is called is in [reference.md](reference.md).
[how_it_works.md](how_it_works.md) follows a change from commit to machine and is the
easier place to start.

## The model

**provable runs declared work and decides from recorded evidence what may happen next.**
It can judge whether a change may land, whether a service needs a restart, or whether a
result already in hand answers a new request.

A **change** is a commit. An update of a dependency to a newer admitted version is a
commit too, and is treated exactly as one a person wrote.

### Steps and resources

A **step** is one unit of work. Steps are of three kinds, by their relation to the world
outside what they declare:

| Kind | Relation to the world | What it leaves | Stale when |
|---|---|---|---|
| **Computation** (a check, a build) | None: it reads only its declared inputs. Its **key** is the digest of them. | A **pass** under its key | Never, while the key's prediction holds |
| **Observation** (a verify, a read of a channel) | It reads a named **resource** and changes nothing | A **measurement**: of what, when, the value | It reaches its declared age limit, or an effect starts on its resource |
| **Effect** (a channel's move, a commit of a lock, a switch of a machine) | It changes one resource | An **act**: what it did, from, to, when, by whom, on which judgement | It is never reused |

A **check** is work a target can require. A **build** makes outputs others use. What a
step can read and change decides its kind. A schedule says only when to ask: counting the
rows of a fixed input is a computation however often it runs, and asking how many rows have
arrived is an observation. A check that reads the host or the network reads what is in no
key, so its pass stands in for running it again only as far as the check declares.

A **resource** is a named thing in the world that has state: a machine, a service, a
channel, a repository's branch, a cache. An effect is one action on one resource:
switching five machines is five effects, each with its own outcome and act.

### Evidence and decisions

Every record is one of four kinds:

| Record | What it says | Example |
|---|---|---|
| **Prediction** | What decides an outcome, said before anything runs | A key: that its fields decide whether the check passes |
| **Measurement** | What a step saw: of what, when, by whom | A pass; a verify's result; where a channel stood |
| **Judgement** | A decision read from records, running nothing | An admission |
| **Act** | What an effect did, and the judgement that allowed it | A channel's move; a machine switched |

A pass is a measurement that is predicted to repeat. Its key says which inputs must agree.
The prediction itself is tested by running checks again in the background. A failed
recheck ends reuse of that pass.

A step is **due** when the evidence falls short of what was asked. A check may be due
because an input changed, a measurement is too old or the caller needs a fresh reading.
Only what is due is waited for.

A **target** names what a change must have: which steps, on which systems, and whose
evidence counts. **Admitting** a commit to a target is a judgement: it reads the evidence
and admits the commit, or says what is missing. A target may have a **channel**, a signed
pointer that only moves forward, where admitted commits are published; moving it is an
effect.

Whatever depends on a channel **takes** it: it observes the channel and commits the move
of its lock, which is a change there and goes through the same model. A **deploy** brings a
resource to an admitted commit: an effect, then the observation that verifies it. What the
effect is belongs to the deployment and not to provable: a machine switched, a plan of
infrastructure applied, a service restarted.

### One task model for CI and production

A **task** is what a check is, whoever asks for it and whatever it is given: a command, its
environment, named inputs and outputs, and the authority it needs. Most inputs are named by
the commit. One can also be given when the task is asked for. So the program that a commit
was admitted with runs on a fixture in CI and on a day's data in production, and new data
needs no new commit. The key is made as ever, from the program and the content of every
input, so a result answers whoever asks the same again. A run that was given something is
recorded apart: it says nothing of how the commit's own checks stand.

A **request** asks for that work once. It has a name of its own, though two may ask for
exactly the same, and what it asks for does not change: another program or another input is
another request. An **attempt** is one try at answering it. Its start is recorded before the
work and its end says what ran, what was reused and what came of it, so asking how a request
stands starts nothing. A second try leaves its own attempt beside the first. Where the first
left an effect open, that is settled before there is a second (Transactions).

A try at admitting one commit is an attempt. A take is a request of its own: this commit of
the input, on this commit of the branch. It makes the commit that moves the lock, then
requests that commit's admission.

For example, one task records answers to a set of questions and another scores them. A new
scorer reads the answers already recorded. Its key holds their content, so the same answers
recorded twice are scored once, and its record names the attempt that made them.

### Transactions

A take and a deploy are each a **transaction**: an effect, the observation that confirms
it, and how it ended, which is one of kept, undone, or uncertain. An effect alone promises
nothing of the kind, since it can end half done. Borrowing a service is one too: it is
stopped, and the transaction ends when it is seen to run again.

A transaction is **open** from its beginning, recorded before the effect, until its end is
recorded. What carries it out may be killed anywhere between, or the machine may lose
power, so an end is never left to that process alone. An open transaction whose turn nobody
holds was cut short, and to **settle** it is due:

- **Before anything else.** Whoever next has the turn on that resource settles the open
  transaction first, even when asked to retry the same effect.
- **By a run that comes anyway.** The machine's regular jobs, and its start, look for what
  is open. A process that waits beside the effect, and settles it at once when the other is
  gone, makes this sooner; nothing depends on it.
- **By looking first.** What was done is observed, never assumed. Then the deployment's own
  way to settle is followed: a service is started; an infrastructure change is planned
  again, and neither repeated nor undone without a decision. What cannot be told stays
  uncertain, and is held for a person.
- **Once it can no longer act.** What was started may go on after whoever started it is
  gone, so the turn is held for as long as it runs. Where something already asked for may
  still arrive, looking tells what is so now and not how it ended.
- **Again, if need be.** Settling can be cut short as well. The transaction is then still
  open, so settling twice must do no more than settling once.

### Observable tasks

A task says what must hold before it starts, while it runs and when it ends. For example,
a deployment requires an admitted build, a progress report at least every 30 seconds
while copying, and a healthy service running that build afterwards. A successful exit
alone leaves the last question open.

A task says what can be observed and how fast each quantity may change. That sets how
often to look and is itself checked. A judgement about the whole run needs evidence over
the whole interval. A gap in the recording can leave it unknown whether progress stopped.
The cost of looking is recorded too.

**What the shape is for.** Feedback that is fast, since only what is due is waited for, and a
failure that explains itself, since each record answers one question. Why did a check run
again? Its key names the field that moved and the files behind it. Why was a change
refused? The judgement lists every requirement and what met it. What changed this machine? An act names the judgement that
allowed it. How long it takes to go from "it failed" to "I can say why", from records
alone, is what the design is held to ([time_to_explain.md](time_to_explain.md)).

### The rules

1. A pass stands in for a run only when every input is the same. That is needed and not
   always enough: whoever asks may require a run made since a given time.
2. Trust is by signature only. Nothing is believed for where it came from.
3. Deciding runs nothing. A judgement is a function of records.
4. Every state has a reason. A change is done, waiting on something named, or held with
   the cause recorded.
5. The world enters only through observations and leaves only through effects. Everything
   between is computation.
6. A result offered to others says how long its evidence will be kept. For that time
   its records explain it even if the caller, checkout and machine are gone.

**One example,** used below. A library X, an application Y that uses it, a machine M.
Someone commits to X: two of its nine checks are due, and `provable prove` runs those two.
`provable admit main` finds nine passes and moves X's channel. Y takes X: its lock moves,
its own due checks run, and its channel moves. M deploys Y: it switches to Y's
configuration, and its verify reads M and passes. `provable show change` says where that
one commit of X stands at each point, and what holds it where it stops.

## Checks and reuse

A check is declared in the flake: a command, the store path of everything it reads, and
the development shell whose tools it uses. Declaring it in Nix pins it with everything
else, and a word of the command that is a path or a derivation is already content.

### A run's subject

A run takes its source once, when it starts, and nothing that happens to the checkout
afterwards reaches it: not an edit, a `git add`, a commit, or a branch that moves. So a
proof never holds up the next change, and the next change never spoils a proof.

- **The source a run evaluates is a Git commit.** `provable prove` makes one of the tracked
  working tree, `--staged` of the index, and `admit` takes the commit `HEAD` names. Everything
  the run does evaluates that commit. Nothing reads the checkout again.
- **A snapshot is not a commit anyone made.** One made of uncommitted work is on no branch
  and is never pushed. Its author and dates are fixed, so the same tree on the same parent
  is the same commit. It makes passes as any run does, and never a lock, an admission or a
  channel's move.
- **The subject says what a run was of; the key says what may be reused.** A key holds no
  commit, branch, checkout or time of its own. So a commit of what was proven, or one
  reworded or squashed to the same tree, reuses each pass whose key still matches. That is
  all of them, but for a check whose flake gives it the revision: there the revision is an
  input like any other. A pass names the commit it was first made at as evidence, and never
  says "this tree was proven".
- **What a run reads is held from garbage collection until it ends**, and the hold goes with
  the process. A recheck that starts after a snapshot is gone says so and does nothing. It
  never takes `HEAD` instead.
- **A pass made in one checkout is found from every other on the machine.** The key says all
  that was run, so where that was does not matter. What is found is copied with the manifests
  it names, says where its run is recorded, and stands when that checkout is gone. One whose
  newest run there failed is not taken.
- **Two runs that can share a pass run the check once**, even in different checkouts on
  the same machine.
  The second waits, says for whom, and reuses the pass. A failure is not reused: the next run
  makes its own.

### Checks keyed by what they consume

One rule decides when a check runs again: **its key is the content of what it consumes, and
what it consumes is source or another check's outputs.** There is no hand-written list of
files per test and no selection of tests from a diff. Each of those can reuse a pass whose
inputs changed.

Say X has three crates that do not use one another, with one test program each. One check
compiles the programs, which are its **outputs**. Another runs them, as a **family**: a
member for each program, keyed by that program's bytes. The third program also reads a
fixture, which its member declares. All use one shell:

| What changed | Compile | First crate's tests | Second crate's tests | Third's, with the fixture |
|---|---|---|---|---|
| Nothing | reused | reused | reused | reused |
| A document | reused | reused | reused | reused |
| The first crate's code | runs | runs | reused | reused |
| An edit that leaves the programs' bytes alike | runs | reused | reused | reused |
| The fixture | reused | reused | reused | runs |
| The compiler, in the shell | runs | runs | runs | runs |

Had the second crate used the first, its program would hold the first's code, and an edit to
the first would run its tests too. [examples/reuse](../examples/reuse) is a small flake to
watch this on, and a test holds what it says to the code.

The fourth row is **early cutoff**: a step above ran again and made the same bytes, so
nothing below it runs. It is why a check is keyed by its producer's outputs and not by its
producer's sources.

- **A key holds what can change the result, and all of it**: the command, the shell, the
  inputs, what is consumed, the variables given, the system, whether the check declares a
  network, a graphics processor or the host, and the version of the rules provable runs
  checks by. It holds nothing else. A timeout, a lock, a cache folder and provable's own
  build are not in it: a new provable reruns checks only when something a check can observe
  has changed.
- **A miss says why.** From records alone, provable names the field that differs from the
  nearest earlier pass and the files behind it. It keeps a list of each pass's inputs for
  this, so explaining never needs the inputs themselves to be still in the store.
- **A family is never empty in silence.** Its members are what its producer made. A producer
  that makes none, or a declaration for a member that is not there, fails.
- **A pass outlives its outputs.** It says that they were made and passed, which stays true
  after they are deleted. They are made again only when the bytes are needed: a check that
  may run reads them, a channel offers them here, or someone names their producer. That a
  target requires the pass is not a need for the bytes. If they come out different, that is
  recorded and what consumes them is keyed by the new ones.
- **A test program is of its source alone.** It must not depend on what was built before it
  or where, or each checkout and each edit undone gives new bytes and reruns every test. So
  provable's Cargo checks build whole unless a flake asks for incremental builds, and map
  paths to fixed ones. A person's own builds stay incremental.

### What reuse assumes

A check asks questions of the world it runs in: what a file holds, whether a path exists,
what time it is. If its key fixes the answer to each question it asked, then under the same
key it asks the same questions and ends the same way.
[proofs/reuse.lean](../proofs/reuse.lean) proves that, and proves that one question outside
the key is enough to break it. What the proof is for is the list it forces:

| Assumption | Held by |
|---|---|
| (A) The command's result follows from the answers it gets. | Nothing. A test that races passes sometimes, and its pass means "passed once". |
| (B) The key fixes the answers to what it covers. | Nix, for a path named by content. For a built tool, two machines agree only as far as its build repeats. |
| (C) The command asked nothing the key does not cover. | In part, by confinement (What confines a check), and by running a check again when the machine's system is updated. Not covered: the system's programs and libraries, on macOS the few settings of the machine a check is shown, the clock, random numbers and the hardware. |

So a pass can be wrong, and provable looks for it rather than assuming not:

- **Passes are tried again.** A recheck runs a check that has a pass and records whether it
  ended the same. It runs behind other work, in a small share of the time, and stops when
  someone starts a run: nobody waits for it. It is the one test of the conclusion itself,
  so it finds what no confinement would.
- **An updated system is tried once.** A confined check asks the kernel, and on macOS the
  system's own libraries, whose version no path names. So a pass says which version it was
  made on, and a run on a version the check has not passed on runs it once more. A host
  check asks far more of the machine than that, and is not run again for it. The version is
  not in the key, because a gate works out the keys of every system it judges: with it, a
  gate would have to ask each machine what it runs, and one update there would leave every
  pass unfound. A gate that runs nothing takes a pass made on an earlier version, until a
  run on the new one fails.
- **The newest run under a key decides.** Why the newest and not any: one failure that did
  not repeat would otherwise hold up whoever commits next, over a check that has nothing to
  do with their change.
- **A pass made elsewhere is tried elsewhere.** Reruns are shared, signed, as passes are.
- `provable show keys` adds up how often each check's key has been wrong.

| What happened, under one key | Is the pass taken? |
|---|---|
| The check passed | Yes |
| It is being run again, or that run was cut short, or nothing is heard of it | Yes |
| What another machine shared of such a run cannot be read | No: it may say that the check failed |
| It ran again and failed | No, by any run or gate from then on. What was admitted before stands |
| It ran once more and passed | Yes, and each admission resting on it states the failure |

[proofs/rebuild.lean](../proofs/rebuild.lean) proves of a model of a run that it ends as if
everything had run, and runs each check at most once and only if something it needs changed.
[theory.md](theory.md) sets this beside the published account of build systems.

### How far a key is from the narrowest that would do

The other way a key can be wrong is to hold a file the command never reads. The check then
runs again for nothing. provable measures that and does not act on it:

- Each run records which of its inputs were read, from the file system's access times or
  from an observer.
- When a key moves only by files the last pass did not read, the run is *predicted* to end
  the same, and then run. The counts of seconds spent this way, and of predictions that were
  wrong, say where a narrower key is worth declaring.
- "Not read" is weak evidence: asking whether a file exists does not read it, nor does a
  copy that shares its blocks, and a build that finds its work done opens no source. So
  nothing is predicted for a check that keeps a cache unless an observer saw what it asked about, and no pass is ever reused on a
  prediction alone. That would need the counts to show the prediction holds, check by check.

### What confines a check

A check gets what it declares and as little else as the system can enforce. It runs in a
scratch copy of its inputs, with the shell's variables and none of the caller's, and with a
home folder of its own.

| | macOS: a sandbox profile | Linux: namespaces |
|---|---|---|
| **Writes and signals** | Only its own folders and processes | The same |
| **Network** | Cut, but for the machine's loopback: a service listening there can answer | Cut: its loopback is its own |
| **Unix sockets of the machine** | Refused, but for the Nix daemon's | Not there, but for the Nix daemon's |
| **Files of the machine** | Not there, but for what is named | The same, and its settings are replaced |
| **Who it runs as** | Whoever runs provable | One user, on a machine of one name |

- **What is hidden is absent, not refused.** A tool looks for its settings in every folder
  above the one it works in, and finds none. That is one answer on every machine, so the
  key covers it, where a machine's own answer would be in no key.
- **What is named is short**: the Nix store, and the system's programs and libraries. A
  check that declares a network or a graphics processor sees what goes with that.
- **A file no program does without is provable's, not the machine's**: who the check runs
  as, what the loopback is called, how Nix's command is set. The rules a check runs by are
  in its key, so these are too. A sandbox profile cannot put one file in another's place, so
  on macOS a check reads the machine's.
- **Loopback stays** because tests start servers there. The Nix daemon stays because
  provable's own tests drive real Nix.
- **A refusal is explained.** A failed check that reached for the network, or for a file the
  machine has and it is not shown, says so, quotes the line, and names the attribute that
  would allow it. The tool's own message never says that provable was the cause.
- **A pass says how it was confined.** Inside a sandbox that forbids another, such as an
  agent's session, provable cannot apply its own. A target can require passes made under
  provable's confinement, and a flake can refuse to run its checks without it, so that a
  weaker pass is never left under a key where a stronger one is needed.
- **What a check needs of the world it declares**, and the declaration is in its key:
  `network`, `gpu`, or `host` for a check that needs the machine as it is, such as a
  vendor's toolchain that Nix cannot hold.

#### A graphics processor's shader cache

A driver compiles a program's shaders once and keeps them in the user's cache folder, which
a confined check may not write. Without one, a test that takes 13 seconds by hand took 290.
So a check that declares `gpu` has a shader cache of its own: nothing it writes reaches the
user's programs and nothing of theirs reaches it. It lives as long as the check's other
kept things do.

### Checks of the machine and of the world

- **Committed generated content.** A host check's key cannot hold the machine's toolchain.
  So a check may write down what it derives (a toolchain's version, a snapshot, generated
  code) and pass only when that equals the file committed beside it. The commit then states
  what it expects, and the gate still observes no machine. The alternative, a key that
  holds an observed fact, would have the gate probe whatever machine it runs on.
  `provable update` writes the file.
- **Alone on something.** A check names what only one may use at a time (a screen, a port),
  or asks for the machine to itself, as a measurement does. provable does the waiting, not
  the check's script, so the wait is said, and is not taken from the check's timeout. A check
  waiting for the whole machine is sure of its turn: what gives way is a build's download,
  which is made before the build holds the machine.
- **Not now.** A measurement may find the machine unfit for it, with no commit at fault.
  Calling that a failure would be false, and so would calling it a pass. A check declares
  the exit code that means it; nothing is recorded as observed, and it is tried again.
- **Started by the system.** macOS shows a program less of the machine (which ports are
  open, for one) when it descends from a program that is not the system's. A check or a
  verify that observes the machine can be started by the service manager instead, with
  nothing of provable's between them.
- **Borrowing a service.** A check that needs a service stopped, or left running, says so.
  provable stops it, gives it back whatever became of the check, and confirms that it is
  healthy again. The check cannot do that from inside its confinement, and one that tried
  would leave the service down when it was killed. Nor does it hang on provable's own run:
  if that is killed, the service is started by a process left to do so, before anyone else
  has its turn. What comes back is the version the machine has then.
- **On a device.** Installing on a phone is an effect and the test an observation, so it
  leaves a measurement: of which build, on which device, with which system. Whether that
  stands in for running again is declared, never an accident of a key. provable holds the
  device for one check at a time and records; the check drives it.
- **On a schedule, or only when named.** A check may be due by time, or be left out until
  someone asks for its answer.

### Assets outside the repository

The question is whether the commit fixes what the asset holds.

| Shape | In the key as | Use it for |
|---|---|---|
| Pinned into the store | Its store path | The default: a model, a dataset, a schema that changes with the code |
| Pinned by reference | The declared hash | What the store cannot hold; the check reads it in place through a reader that verifies it |
| Observed | What a read saw | What is live and no commit controls: a deployment, someone else's service |

A read is a step of its own that runs every time. What consumes it is keyed by what was
seen, so an unchanged resource reuses the pass. A pass that stands on an observation says
when it was made, and a target may refuse one that is too old.

### Kept folders

A check may keep a build folder and its working tree between runs, so that a miss builds
what changed. A kept folder makes a result faster and never different, so it is in no key.
Each checkout and each shell has its own: two worktrees build at once, and a new toolchain
starts empty rather than mixing builds. Only files that differ are written into the kept
tree, since Cargo decides by file times. The crates a lock names are reached through a path
that stays, since Cargo rebuilds everything when their folder moves.

provable's checks use plain Cargo with a kept folder, not a Nix derivation for each crate.
That was tried: any edit rebuilt every crate of the workspace, and tests that need the Nix
daemon could not run.

### Stopping a check

A run ends by stopping every process its command started and showing that they are gone.
Anything not shown to be gone makes the step uncertain, whatever the command's exit. A
process can leave its group, so provable follows descendants too. On macOS one that forks
and exits at once can still escape, so there "gone" means that everything seen is gone. On
Linux a control group holds every descendant and can be shown empty.

### A session has the shell its project has now

An agent's session and a person's shell get their environment by the rule a check does, so
"works in my shell, fails as a check" has fewer causes. A flake whose shell has a hook is
refused: a check runs no hook, so the two would differ.

The shell is loaded again before each command or prompt whenever the project's tracked files
changed, and is held from garbage collection while a session uses it. Asking whether it
changed costs milliseconds. A command that waits for the right shell is slower than one that
runs at once in the wrong one, and that is the intended trade: there is no timeout and no
stale fallback. A shell that cannot be loaded is said so on that command. `provable` itself,
as a session names it, is held for that session, and a newer session takes nothing from it.

## Evidence

### One evidence model

The four kinds of record (The model) impose rules:

- A judgement reads records only, and can be made again from them.
- A key holds no measurement but the outputs it consumes, each named, and the system.
- A measurement states its span and its limits: what it could not see is part of it. An
  absence is evidence only as far as the observer could have seen.
- An act names the judgement that allowed it and the one resource it changed. From the
  recorded start of a switch, an earlier health check cannot say the service is healthy
  now. Even if the switch was cut short, a new observation is due. The old reading still
  says what was true before the switch.
- A transaction's record names its act, the measurement that confirmed it, and how it ended.

Every record says its schema and kind, what it is about, which provable made it, where and
when, and which records it rests on, so a chain can be walked without knowing each kind.
Records are JSON files written once and never edited. A database or an index only mirrors
them and can be deleted and made again. Whoever reads a record takes a new version of its
form before whoever writes it: a gate before the machines whose passes it reads.

**A measurement stands without what it was made from.** What an observer sent is a
**recording**: large, kept for a time, then deleted. A **projection** is a versioned
computation over one ("files read outside the key", "processor time at rest") whose result
is the measurement, small and kept. A better projection is run again while the recording is
there. So a measurement says enough by itself:

- what it is of (a step or a resource, and which processes), and over what span;
- each value with its unit and spread, and whether it was counted, sampled or estimated;
- what it could not see, which a judgement over it carries on, saying where some saw less
  than others;
- the conditions: the machine, the services borrowed and how, and what else ran;
- the projection and its version, and the recording it read.

A measurement is written down when what it is made from will go, and otherwise made from
that when it is asked for, so nothing is kept twice.

Two measurements are compared only where their conditions agree and their unit, projection
and way of reading are the same, and one whose conditions were not recorded says so. Some
are compared with none: what a command cost that found part of its work done in a kept
folder says how much was left to do, not what the work costs. One run is one reading, however
often it read, since runs differ more than readings within one do. A judgement keeps the
readings it compared, with the runs and projection they are of. That a number moved after a
commit is not that the commit moved it: what is said is the commit it was first seen at, the
last comparable one before, and what changed between their keys.

None stands in for a run, as a pass does; a judgement may rest on one that is recent enough
for what it asks.

**What was found is recorded; what is done about it is a target's to ask.** A marker in a
log, a read outside a key: each is written down by whatever saw it and refuses nothing by
itself. A failed rerun is different. It ends the reuse of that pass, for every later run and
gate, but does not undo what was admitted on it before.

**Evidence must not slow the answer.** A run answers from the passes whose keys match and the
checks whose keys moved, saying each as it ends. What a change claims to do is tried
first, then what failed last, then what most work waits on. Assurance (rechecks, watched
runs) goes behind, and what it finds reaches the next judgement. A contradiction found after
a commit was admitted is recorded against it and shown wherever that commit went. It rolls
nothing back, since a channel does not move back. `provable show signal` reports how long
runs take to say something, and how much of that is provable's own.

### Explaining a result and running it again

The result names the attempt that made it. From there a reader can find the request, the
program and where it came from, the inputs and what was observed. For a failure, provable
shows what changed since the nearest comparable success, if there is one.

Each input says who vouches for its content. It is **verified** if provable read every
byte, **vouched** if the storage supplies its own checksum, or **declared** if nobody
checked. A target says the least it accepts. A declaration alone allows no reuse by default.

Keeping an input's identity gives nobody the right to keep or read the data. Before
running again, provable checks access and availability. If an input has gone, it says
which one. Substituting a fixture makes a new request, which names the original and the
substitution. Any effect needs its own judgement.

### What is proved

Each decision below is a function of what it is given, stated in Lean beside a function in
the code that is tested on the same cases. The `proofs` check holds every file to each
commit.

| File | What is proved |
|---|---|
| [reuse](../proofs/reuse.lean), [rebuild](../proofs/rebuild.lean) | When a reused pass is right; that a run is correct and minimal |
| [admission](../proofs/admission.lean) | An admitted commit meets each requirement; a refusal names one that is not met |
| [channel](../proofs/channel.lean) | Whatever is offered, in any order, by whoever can write the ref, a channel never goes back and names only what was good; and one key that signs for every project leads nobody to another project's commit |
| [hold](../proofs/hold.lean) | A held act is released only by a pinned key, for exactly what was approved, within its time |
| [service](../proofs/service.lean) | A borrowed service comes back, whoever was killed, and at most one instance runs |
| [evidence](../proofs/evidence.lean) | What follows from a complete chain of records behind an admission |

These are proofs of the statements and not of the Rust. `provable show evidence --lean`
narrows that gap for one of them: it writes a real admission's records as a term, so Lean
judges the same records the code did.

### What a step used

A step says what its command used of the machine, so that a person can see which check is
worth making cheaper, and so that a check can declare a bound and a step can start beside
others when it fits.

| What | How it is known | What it can miss |
|---|---|---|
| Processor time | Measured, once the command has ended | A process that left the step and was waited for by no one in it |
| Disk | Measured | The same; and on macOS, a process that came and went between two readings |
| Memory | Sampled: the most the processes held at one reading | A peak between two readings. What two share is counted for each |
| Energy, macOS | The system's count for each process | A process that came and went between two readings |
| Energy, Linux, when observed | Estimated: what the processor drew, divided by running time | That some work draws more than other work |
| Network, when observed | Measured: what programs sent and were sent | What the protocols add. Loopback is left out |

- An estimate is recorded apart from what was measured, with what it was divided from.
- What was not counted is left out. A 0 was counted. A number that may be short says so.
- What earlier runs used is no evidence that a check passes, and is in no key.

It does not count what others did for the step (a build by Nix's daemon, a service it
asked), nor the graphics processor's time and energy. And it does not say why: one run
costing less than another does not show that a change made it so.

What a step's phases added to the Nix store, and lost from it, is recorded too, by where each
path came from. A step slowed by a garbage collection is then told from a slow step.

### An observer of what a step's processes do

Which files a step opened and which programs it started is evidence of what it depends on.
Seeing it takes a privilege, so the work is split by who needs one:

- **The collector** is a small program for each system, run as its own user with the one
  privilege of reading the kernel. It writes one process tree's events as lines. It judges
  nothing and keeps nothing, and reads nothing while no run is watched.
- **The observer's logic** is ordinary code of provable's, the same on every system: which
  process belongs to a step, what a path means, what was outside the key.
- **A surface** (a menu bar, a page) shows what provable recorded and has no tracing of its
  own, so two surfaces never disagree.

The lines are the contract, so a program outside provable may answer as an observer too.

- **Proven before it is believed.** provable first opens a file with a very long path and
  looks for that open, whole. An observer that cuts it short or misses it observes nothing
  for the run.
- **What it could not see is said**: events lost, an observer that fell behind or stopped,
  an open it could not place, a file asked for whose outcome it missed, a kind it does not
  cover. A step in which it saw no process was not observed, since the command was one. None
  of these ever reads as "opened nothing".
- **It lives no longer than the run.** The run holds a pipe, and when that closes the
  observer stops.
- **It costs something**, so a run somebody waits for is watched only when they ask. A
  recheck behind a run is watched wherever the machine has a collector: nobody waits for
  it, and in time it comes to every check.

What an observer sees audits a declaration and never decides reuse. The first watched runs
here showed why it is worth having: 47 of 53 looked outside their key, mostly for files
that were not there. No pass was wrong for it, and a configuration file put at one of those
paths could have changed the step and left its key as it was.

### Marked data

A marker is a random string of a known shape, planted where nothing declared should read it:
a variable named like a credential, a file where a tool looks for one. Each step's log and
outputs are searched for the shape. One that turns up is evidence that something no key
holds reached what the step made. It shows what flowed, not what was read, and nothing of a
tool that hides it.

### Sampling a run

Whoever waits on a step needs its evidence before the end: what has happened, and whether
waiting longer will tell them anything. A shell loop over a log answers badly. It shows
nothing until the end, takes a printed word for a signal, and cannot tell slow from stuck.
`provable sample` reads a run while it goes, or after:

- **A command's output means nothing to provable.** What changed is said on a channel of its
  own as a typed event. When events were lines of the output, buffering delayed them,
  wrappers swallowed them, and anything that could print could send one.
- **The channel is a file**, not a socket: a sender never waits, needs nobody listening, and
  does nothing at all outside provable. Only provable writes the record, with when each
  event happened and where in the log.
- **Silence is never the signal.** A reused step says it was reused and by which pass. A
  wait says what it waits for and who holds it. A run that died is told from one that is
  slow.
- **A wait is bounded by what is ordinary.** Earlier runs say how long each part takes: a
  run beginning, a command, one test, the gap between two events. A wait past that wakes
  the reader with the comparison in words, and each wake doubles the bound for the next.
  With no earlier runs there is nothing to compare with, and the wait says so.
- **One reader for every step.** A check, a build, a deployment and a run on another machine
  are read the same way, so nobody writes a remote loop. A program that shows runs reads
  them through the same library, `provable-steps`, and starts no command.
- **A record that cannot be read is said**, with why, by whatever counts records: one of a
  later form is neither damage nor nothing. Where a record would decide something, one that
  cannot be read is no evidence.
- **Looking is recorded and changes nothing.** So how well a step was watched is itself
  measurable: what was missed, what was asked for nothing, how late each event was seen.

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
