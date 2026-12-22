# provable: design

provable builds, tests, lands and deploys with Nix so that every result can be shown: each
step leaves a record, each reused result names the pass it stands on, and each credential
use is audited. This document is the target: the shape provable is meant to have, so that
work can move toward it. Where the code falls short of it is said in
[status.md](status.md), and is being moved there from the sections below, which still say
it in places.

## The model

**provable decides whether a change is good from recorded evidence, and reruns only what
the change could have affected.**

A **change** is a commit: the one thing provable decides about. An update of a dependency
to a newer admitted version is a commit too, and is treated exactly as one a person wrote.

A **step** is one unit of work. Steps are of three kinds, by their relation to the world
outside what they declare:

| Kind | Relation to the world | What it leaves | Stale when |
|---|---|---|---|
| **Computation** (a check, a build) | None: it reads only its declared inputs. Its **key** is the digest of them. | A **pass** under its key | Never, while the key's prediction holds |
| **Observation** (a verify, a read of a channel, a check on a schedule) | It reads a named **resource** and changes nothing | A **measurement**: of what, when, the value | Time passes, or an effect touches its resource |
| **Effect** (a channel's move, a commit of a lock, a switch of a machine) | It changes one resource | An **act**: what it did, from, to, when, by whom, on which judgement | It is never reused |

What a person declares is a **check** or a **build**, not a kind. A check is a step a
target can require: something that can fail a change. A build is a step whose outputs
others use. The kind follows from what each declares. A check that declares nothing of the
world is a computation, as a build is. One that declares a network, or runs on a schedule,
is an observation. One on a device is a transaction (below). So a person says what a check
runs and what it touches, and provable works out what its evidence is worth.

A **resource** is a named thing in the world that has state: a machine, a service, a
channel, a repository's branch, a cache. An effect is one action applied to one resource:
switching five machines is five effects, each with its own holder, outcome and act.

The step kinds name what is done, and the record kinds what is left. Every record is one
of four kinds (One evidence model, below):

| Record | What it says | Example |
|---|---|---|
| **Prediction** | What decides an outcome, said before anything runs | A key: that its fields decide whether the check passes |
| **Measurement** | What a step saw: of what, when, by whom | A pass; a verify's result; where a channel stood |
| **Judgement** | A decision read from records, running nothing | An admission |
| **Act** | What an effect did, and the judgement that allowed it | A channel's move; a machine switched |

A pass is a measurement the theory predicts will repeat: the key says the same inputs give
the same outcome. So while a check's key is unchanged, its pass stands in for running it.
The prediction is itself tested: provable runs passes again in the background, under the
same key, and when such a run fails the newest run decides and the pass is no longer
reused. Of a resource nothing is predicted, so a measurement of it is of that moment.

A step is **due** when the recorded evidence does not cover the present: no pass under the
current key, no measurement fresh enough, a resource not at what it should be. Nothing
runs for any other reason.

A **target** names what a change must have: which steps, on which systems, and whose
evidence counts. **Admitting** a commit to a target is a judgement: it reads the evidence
and admits the commit, or says what is missing. An admitted commit is published on the
target's **channel**, a signed pointer that only moves forward; moving it is an effect.

Whatever depends on a channel **takes** it: it observes the channel and commits the move
of its lock, which is a change there and goes through the same model. A **deploy** brings
a resource to an admitted commit: an effect, then the observation that verifies it. What
the effect is belongs to the deployment and not to provable: a machine switched to a
configuration, a plan of infrastructure applied, a service restarted. Where the effect
depends on what the world holds now, as a plan does, the same kinds come before it: an
observation of the resource, a computation of what would change, and a judgement that
allows it.

A take and a deploy are each a **transaction**: an effect, the observation that confirms
it, and how it ended, which is one of kept, undone, or uncertain. An effect alone promises
nothing of the kind, since it can end half done. A take's move of the lock is kept if the
repository's gate admits it, and otherwise the repository stays where it was.

**What the shape is for.** Feedback that is fast, and a failure that explains itself.
Fast, because only what is due runs, and a key says what a change can reach. Explained,
because each record carries the one thing that answers the question asked of it. A check
ran again: its key names the field that moved and the files behind it. Something that was
true is not now: a measurement says of what and when, and an act since then says who
changed it. A change was admitted, or was not: the judgement lists every requirement and
the record that met it. Something changed the world: its act names the judgement that
allowed it. How long it takes to go from "it failed" to "I can say why", from records
alone, is the metric the design is held to (Practice).

**The rules.**

1. Reuse is by key only. A pass stands in for a run only when every input is the same.
2. Trust is by signature only. Nothing is believed for where it came from.
3. Deciding runs nothing. A judgement is a function of records.
4. Every state has a reason. A change is done, waiting on something named, or held with
   the cause recorded.
5. The world enters only through observations and leaves only through effects. Everything
   between is computation.

**One example.** A library X, an application Y, a machine M. Someone commits to X: two of
its nine checks are due, and `provable prove` runs those two. `provable admit main` finds
nine passes and moves X's channel. Y takes X: it observes the channel, its lock moves, its
own due checks run, and its channel moves. M deploys Y: it switches to Y's configuration,
and its verify reads M and passes. `provable show change` says where that one commit of X stands at each point,
and what holds it where it stops.

## Further terms

| Term | Meaning |
|---|---|
| **Source** | A repository, read at a pinned commit from its remote or from a checkout named explicitly; never from a working tree. |
| **Catalogue** | What a source's flake declares: buildable entries, checks, targets, deployments, authorities. |
| **Record** | A typed, versioned JSON document, written create-only: the same bytes again are confirmed, other bytes are refused. Files come first; a database only mirrors them. |
| **State** | How a step ended: `Succeeded`, `Failed`, `Reused`, `Blocked`, `NotStarted`, `Uncertain`. A state that is not a success has a cause holding the original error. |
| **Run** | Steps run in order or as a graph, sharing one evidence directory. |
| **Key, in full** | For a check: the check, its command, the shell it runs in, one store path holding everything it reads, the variable naming its outputs if it declares any, the outputs of other checks it consumes, for a member of a family its item, the variable naming what it generates, whether it is a host check, whether it declares a network or a graphics processor, and the runner contract. |
| **Metric** | A quantity computed from many records: how often a predicted reuse held, how long a run takes to say something. A measurement is one observation's; a metric is over many. |
| **Explain** | Why a key missed: the nearest earlier pass of the same check, which key field differs, and which files changed since which commit, from records alone. |
| **Event** | Something that changed while a step ran, said as a typed value with a `kind`: by provable (the step started, was reused, waits, ended) or by the step's command, on the channel it is given. Recorded by provable beside the step's log, with when it happened and where in the command's output; nothing the command prints is one. |
| **Sample** | A read of a step's records, during the step or after it, aimed by a selector at what the reader wants to know. It changes nothing and is itself recorded. |
| **Wake** | Telling a waiting reader to look: when an event it selected arrives, or when a step's silence has gone on past what its recorded runs make ordinary. |
| **Gate** | What admits: it reads the passes a target requires, runs nothing, and admits or refuses. |
| **Lock file** | A repository's `flake.lock`: the recorded observation of each input. A take moves it. |
| **Build lock** | For one commit, a record per deployment of the exact store paths it runs. A deploy reads it and builds nothing. |
| **Land** | Moving main to exactly one tested commit: ancestry plus an exact lease, then main read back. No rewrite, no retry after an uncertain write. An effect on the branch. |
| **Qualify** | The observation that proves a deployment: its verify. It counts only if everything that ran is the commit's. A deployment refuses a commit older than what it runs. |
| **Promotion** | A build lock moves to the next deployment only after it qualified on the one before. |
| **Authority** | A named credential a step may ask for. See Trust. |
| **Holder / custody** | Who holds a resource (a worktree, a run, a lease). The resource ends with its holder and is settled before another may take it. Connection loss is not proof of stop. |

## Crates

The crates are cut by what the model lets each kind do, so that a rule of the model is a
fact about which crate depends on which, and the compiler holds it.

Four crates are the four things provable does, one for each kind:

| Crate | Holds | May | May not |
|---|---|---|---|
| `provable-judgement` | What decides from records: keys, the store of passes, whether a pass may be reused, what is due, targets, the gate, the judgement of claims, explain, the chain behind an admission, where a change stands. | Read records. | Start a process, open a connection, hold a credential, or write anything but a record. |
| `provable-computation` | What runs a check or a build against its declared inputs: evaluation, the shell a check runs in, confinement, the run itself, its pass. | Start a confined process and write its records. | Hold a credential, or read what the step did not declare. |
| `provable-observation` | What reads a named resource: where a channel stands, what a cache holds, what a machine runs, a deployment's verify, a check on a schedule, the observer of a step's processes, a sample. | Read one resource, with a credential that only reads, and write a measurement. | Change a resource. |
| `provable-effect` | What changes a named resource: a channel's move, a branch landed, a take's commit, a deployment's change, passes and builds shared to a cache, a removal, a service restarted, a command as root. | Change the one resource it names, with the authority it names, and write an act. | Act without a judgement: each of its entry points takes the judgement that allows it. |

Under them, what they are built from:

| Crate | Holds |
|---|---|
| `provable-records` | Create-only record stores (a local directory; S3, GCS and Azure Blob through the same interface), and what every record shares: its schema, its kind, what it is about and what it rests on. It depends on nothing else of provable. |
| `provable-steps` | The step: its three kinds, its record and state, the graph steps run in, and a transaction, which composes an effect with the observation that confirms it. A sequence declared as a plain Rust function over typed steps is the replacement for shell scripts. |
| `provable-supervise` | Children as process groups (cgroup v2 on Linux, kqueue on macOS); a whole tree stopped and proven gone; every process journalled into its step. The only crate that starts a process. |
| `provable-trust` | The authority catalogue, `acquire`, routes and the audit. The only crate that holds or hands on a credential. |
| `provable-broker` | The credential broker daemon: a separate small binary, with its own system user. |
| `provable-observe` | What an observer's records mean, the same on every system: following a tree, placing a path, the lines a run reads, what a tree used, the lease, and a run's side: asking, the proof of an observer before it is believed, and each step's part of what was written. It holds no privilege and reads no kernel, and the collector is built without the run's side. |
| `provable-collector` | The collector: a separate small binary, one for each system, with its own system user and the one privilege of reading the kernel. |
| `provable-events` | What a program provable runs depends on to say what changes while it runs: a typed value sent on the channel it is given. It holds nothing else of provable, and does nothing where no channel is given. |
| `provable-event-tools` | The programs that send for what cannot send its own: `provable-nextest-events`, a test runner's results; `provable-event`, a script's words. A package of their own. |

And over them, `provable-cli`: the one `provable` binary. It reads a command and its
configuration and calls the four; it decides nothing, runs nothing and changes nothing of
its own.

**What the graph holds.**

- *Deciding runs nothing* (rule 3): `provable-judgement` depends on `provable-records` and
  on nothing that starts a process, opens a connection or holds a credential.
- *A computation has only what it declares*: `provable-computation` does not depend on
  `provable-trust`, so no credential can reach a check through it.
- *The world enters through observations and leaves through effects* (rule 5): only
  `provable-observation` and `provable-effect` depend on `provable-trust`, and only
  `provable-effect` has a function that changes a resource.
- *An act names its judgement*: that function takes the judgement, as a value only
  `provable-judgement` makes.
- *What reads the kernel does nothing else*: `provable-collector` depends on
  `provable-observe` alone, and that on nothing of provable, so the one program with that
  privilege holds no code that runs a check, holds a credential or decides. No crate
  depends on `provable-collector`: a run reaches it through its socket.

A check of provable's own reads the workspace's dependencies and refuses an edge this
section does not allow, and refuses in `provable-judgement` the standard library's own
ways to start a process or open a connection.

Later, designed for now so they need no record changes:
- `provable-custody`: holders, leases and settlement; removing a worktree settles what it
  held. Also the resource classes and budgets of Resources and cleanup. Not built
  (`provable machine gc`, the store's collection, is: Resources and cleanup).
- `provable-control`: the control plane. A durable store of requests, runs, claims and
  leases with admission, follow-ons and settlement, and a controller that runs admitted
  work as supervised steps. The store mirrors the file records; commands still run with no
  database. SQLite first, Postgres next, other stores as adapters.

## Executors

A step runs where provable was asked, unless it cannot: a check of another system, a test
on a device another machine holds, an effect on a machine that is not this one, a command
that needs root. Whatever runs a step for someone else is an **executor**, and there is one
shape for all of them.

- **A request** names the steps wanted (a commit and what a target requires of it, or one
  step), and is signed by a key the executor pins. A request for an effect carries the
  judgement that allows it.
- **Taking it** is said: the executor records that it took the request, so whoever asked
  can tell work in hand from a request nobody has seen. Taking a request is accepting it:
  the executor will run it, and says whether it has begun or what it waits for (a step, a
  resource, or capacity: the reasons any step waits, Every action a step). So whoever
  asked sees one of three things: nothing, which is a request nobody has seen; taken and
  waiting, with the reason; or taken and running. No record is changed to say so. Each
  change of state is a note of its own, signed as the answer is and written once, and the
  newest is read, so a request that begins at once leaves one note before its answer and
  one that waits leaves two. A note that says waiting also says for how long at most: an
  executor that stops cannot say so, and a waiting note older than that is an executor
  out of reach. It then runs the steps as its own, supervised and recorded as any step is.
- **The answer** is records, signed by the executor's key, put where the asker reads them.
  The asker takes only records signed by a key it pins. An executor that could not do what
  was asked says that the same way, and the asker stops waiting.

**The transport is not the executor, and carries no trust.** A request and its answer may
travel by a Git ref and a hint to look, over SSH, through a socket on the same machine, or
by a queue or a service's interface. A transport moves bytes: what makes a request
acceptable is its signature, and what makes an answer evidence is its own (rule 2). So a
new way of reaching a machine adds a transport and changes no step, and an executor that
only ever asks outward needs no way in.

**What it took runs in the machine's one schedule.** An executor has work of its own
beside what it is asked for: a machine that builds for a gate elsewhere also takes for its
repositories, deploys, and runs what is due. All of it is steps of one schedule on that
machine, each holding what it must hold alone (a repository's checkout, what a deployment
changes), and those that share nothing run at once, within a count of how much heavy work
the machine does at a time. Within that count, work someone was told is taken goes before
work nobody waits for: a gate on another machine is waiting, and a take or a check on a
schedule is not. So nothing an executor took waits behind the machine's own work for
longer than one step of it, and when it does wait, its note says for what.

**An executor says what it can run**: the systems it is, the devices attached to it by
kind (A check on a device), the resources it may change and as whom. A step goes to an
executor that can run it, and a target requires a step of a capability, not of a named
machine.

**What cannot run is known at once, not by waiting.** Before anything waits on a step,
whoever asks reads what each executor says it can run and when it last said so. A step no
executor can run (a system no machine is, a device none holds, a resource none may change)
is held then, naming what is missing. An executor that could run it and has said nothing
for longer than it promises to is out of reach: the step is held for that, naming the
executor and when it was last heard from. A wait is only ever for work an executor has
said it took.

The cases, in this shape:

| Executor | Runs | Reached by |
|---|---|---|
| A builder | The checks and builds a target requires of its system | A signed ref in the repository, and a hint |
| A machine, for its own state | The observation of what it runs and where a change stands there | Whatever reaches it; its answer is signed |
| Root on a machine | An effect that needs root there, allowed by its owner's approval, which is the judgement | A socket on that machine; from elsewhere, the same request by any transport |
| A device's holder | A check on a device it holds | As a builder is |

A command run as root is an effect like any other: what differs is the judgement it
needs, which is a person's approval given in their presence (Root on a machine, approved by
its owner's presence), and that its executor is the only thing on the machine that holds
root.

## What a machine is for

A repository's flake says what its steps are and what starts each: a target's
requirements, an input that names a channel, a branch a target judges (`on.branch`), a
check that runs of itself (`on.every`). A machine's configuration says none of that
again. It says which of three things the machine is for, and what is due on it follows
from the repositories' own declarations.

- **It gates a repository** (`provable.gate.<name>`): the repository's checkout is here,
  and so are the keys that sign its channels. Everything the repository starts of itself
  is answered here: each input whose channel moved is taken, each check whose time has
  come is run, and each target that judges a branch is admitted at what the branch names
  now. The declaration holds what the repository cannot be trusted to say of itself: where
  the checkout is, and for each input the keys its channel must be signed by. Which inputs
  there are, which checks run of themselves and which targets judge which branch are read
  from the repository.
- **It proves for a repository gated elsewhere** (`provable.prove.<name>`): an executor
  for its own system, which answers that gate's signed requests (Executors), and does
  nothing a gate did not ask of it.
- **It deploys a target** (`provable.deploy.<name>`): the change and its verify, when the
  target's channel moves. The verify says the machine is as what it deployed says, and it
  runs again on an interval, since a machine can change after it was verified: what a
  machine observes of itself (the ports it has open, say) is its deployment's verify, not a
  check. A check says whether a commit is good, and one that runs of itself (`on.every`)
  runs where its repository is gated.

**One machine gates a repository.** Its lock file and its channels are moved in one place,
so no two machines race to commit the same take, and a take or an admission that is held
is held where someone can find it. That is the rule a configuration several machines
share already follows (below); it is every repository's.

**One job for each repository gated.** What a repository starts of itself all happens in
its one checkout, so it is one job, which does in turn whatever is due there: the takes,
then the checks, then the admissions. Three takes and a run of scheduled checks in one
checkout are not four jobs that must be kept from each other. The job asks for its turn
among the machine's jobs as a build does (Executors).

**The words are the same on every surface.** A machine gates, proves for, and deploys,
and each is an option, a job and a command of that name:

| The machine | Declares | Its job | Which runs |
|---|---|---|---|
| gates a repository | `provable.gate.<name>` | `provable-gate-<name>` | `provable gate` |
| proves for a repository | `provable.prove.<name>` | `provable-prove-<name>` | `provable prove`, of the builds and checks the gate that asked requires of this system |
| deploys a target | `provable.deploy.<name>` | `provable-deploy-<name>` | `provable deploy` |

`provable gate` is one turn of a repository's gate, for a person in a checkout as much as
for a job: it takes each input whose channel moved, proves what has come due, and admits
each target whose branch moved, reading which of those there are from the repository's
flake. It is made of the stages' own verbs (`take`, `prove`, `admit`) and adds none: a
gate is what performs them for a repository, and `admit` remains the verb for the stage.
Judging alone, which this word once named as a command, is `admit --only-judge`.

**How a machine notices is mechanism.** It looks on an interval and at once when told to
(A machine looks, below). Which interval is the declaration's only word about time, and
it says nothing of what is due: a check's `every` and a branch's move do. `prove --due`
and `admit --due` are how the job asks for what has come due, and no declaration is named
for them.

**Nothing that starts of itself is left without an owner in silence.** A repository with a
target that judges a branch, or a check that runs of itself, or an input that names a
channel, has work that only its gate does. Where a machine has run a repository's checks
and no machine it knows of gates it, `provable status` says so; and the machine that
gates one says when its job last ran to its end, so one that has stopped is seen as
stopped and not as a branch with nothing new.

What a machine declares is also what it can run, as an executor says it (Executors): the
repositories it gates, the systems it proves for, the targets it deploys.

## A configuration several machines share

A repository may hold configurations that machines run: one for a single machine, or one
that many machines of a kind share. What has a target and a channel is the configuration.
A machine is what deploys a configuration's channel, and any number may deploy the same
one. Such a repository is taken for and deployed in three levels, each asking only what
whoever does it can give.

| Level | What it requires | Who can do it | What moves |
|---|---|---|---|
| The take | Every configuration evaluates with the input moved | One machine, the repository's taker: evaluation does not need a configuration's system | A commit of the lock file on the branch |
| A target for each configuration | That configuration builds | One machine of its system, once for every machine that runs it | That configuration's channel |
| The deploy | The change, then the verify | Each machine that runs the configuration | Nothing others read but its record |

- **One machine gates it**, as any repository (What a machine is for). No other machine
  moves its lock file, so no two race to commit the same move, and a take that is held is
  held in one place.
- **The take asks for evaluation and no more.** A renamed option or a value of the wrong
  type fails every configuration's evaluation at once, cheaply, before the lock file
  moves. What only a build shows is each configuration's own target's to find.
- **Each configuration has a target, admitted of itself when the branch moves.** The
  target requires the configuration's build and offers it. It says which branch it
  judges (`on`), and the machine that gates the repository admits each commit that lands there:
  no commit is made and no lock moves, so this is an admission and not a take. The build
  is made once, by a machine of the configuration's system when the gate asks, and goes
  to the binary cache; a configuration whose builder is away holds back its own channel
  and nobody else's.
- **A machine deploys its configuration's channel, and builds nothing.** Which commit a
  machine is to run is that channel, and nothing else. A hundred machines of one kind
  fetch the one build the channel names. What differs between two machines that share a
  configuration is not in the build: it is the machine's own (its name, its keys), or the
  two are two configurations.
- **A machine asks its channel, and no lock file names it.** A configuration cannot name
  the system it is built into, so no input of a configuration names its own channel. The
  machine's deployment asks the channel where it is published, each time it looks: the
  record names the admitted commit and the store path of the build, the machine fetches
  that path, and its command switches to it. The machine evaluates nothing to do so, and
  believes the channel as anything that takes one does: by the signatures pinned for it,
  and forward only.
- **Machines of one configuration need not move together.** A deployment may deploy what
  another deployment verified rather than all the gate admitted: one machine goes first,
  and the rest take only what ran there and verified.
- **A deploy is never part of a take.** A change that fails on one machine is undone on
  that machine. Were deploying part of taking, one machine's failure would undo the rest.

So machines may stand at different commits of one configuration for a while, and that is
said for each: where a change stands is told machine by machine. A machine built by hand,
or reinstalled, runs what its configuration's channel names, as one that deployed it does.

## Converging

**Converged** is a state, not an action: every repository that takes a channel has taken
its newest admitted commit, through every repository that takes from those in turn, and
every deployment runs the newest admitted commit of what it deploys. A person wants to
know that this is so, up to a commit or up to the newest, and to have someone drive
toward it when it is not.

The one who drives is a person or an agent, and the work is ordinary changes. Where a
take is held because the taking repository's checks fail with the new commit, the fix is a
commit: in the repository that published, or in the one that takes. That commit is
proved, admitted and taken as any other, and what counts as converged moves forward with
it. So converging is a loop: read where everything stands, fix what is held, read again.
provable's part is to make each turn of the loop short and its answer complete.

`provable converge [COMMIT]` is one turn of it, for a commit or, with none, the newest
admitted one of this repository:

- **It says what stands between here and converged.** For each repository that takes the
  change and each deployment that runs it, in the order they depend on one another: done,
  waiting on something it names, or held, with the cause (The model, rule 4). A later
  commit that carries the change counts as done.
- **What is held comes with what is needed to fix it**: the repository and commit where it
  is held, the check that failed and its record, what the take brought (the commits
  between and what each claims), and whose it is to act, an agent with that repository or
  a person and nobody else (an approval, a machine to turn on).
- **It asks whoever is to act to look now**: a taker to take, a builder to build, a
  deployment to deploy. It does none of their work, and what it asks is a request like
  any other. What cannot run is not waited for (Executors).
- **Its exit says which of three**: converged; held, with work for someone; or still
  moving when its time ran out.
- **It says the same as a document**, so that an agent told to bring everything up to
  date runs it, makes the commits that what is held asks for, and runs it again until it
  says converged or says what only a person can do.

Who takes and deploys what is read from what each repository and machine declares, not
written again for this command.

## Trust

### Rules

- No ambient credentials and no default environment. Nothing reads `~/.aws`, application
  default credentials or inherited cloud variables.
- No long-lived static keys except roots named in the catalogue, and no key kept in a file
  (see Chains, roots and domains).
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

### Chains, roots and domains

An authority is never had from nowhere. Each is the end of a chain: a cloud credential
acquires a network credential, which acquires what the network's policy grants.

- **Chains are explicit.** In each environment an authority has exactly one parent: another
  authority, or a root. A route says "minted from this parent by this exchange". The
  catalogue names the parent; nothing has a source credential the catalogue does not name.
- **Links only narrow.** A child is good for less than its parent, or for less time, never
  for more. What an authority may do at the end of its chain is still a grant, held where
  grants are held (the cloud, the network's policy), not a link of the chain.
- **Roots are few, and each belongs to one domain.** A domain is a set of roots and the
  authorities derived from them: one party's. A root is never shared between domains, so
  work for one party cannot act as another through a chain; cutting a party off is revoking
  its roots. An authority's name is unique across a machine and its domain is part of what
  the catalogue says of it, so two domains' credentials for one service are two authorities.
- **Records carry the chain,** root first, by name: which root a use stood on is answerable
  from the record of the step that made it.
- **No key in a file.** What a machine keeps for a route is a handle that is useless on
  any other machine, never a key or a secret. A route has one of two forms:
  - a **hardware key** (a Secure Enclave, a TPM): it signs and is never read. Every root is
    one, and so is a key that only ever signs, where the hardware has its algorithm. A Secure
    Enclave signs with NIST P-256 only, and a TPM commonly the same, not Ed25519: an SSH
    signature can be made by one, a Nix signing key cannot (found so on a Mac and on a
    NixOS machine with a TPM 2.0, where any process of the user, a background service
    included, could sign and unseal);
  - a **sealed secret**: encrypted to the machine's hardware key, unsealed at use, and handed
    to the one child that needs it by a file descriptor or a private file that exists only
    while that child runs. For what a third party issued as a static secret, and for keys a
    tool must read as bytes.
  Sealing protects what is on the disk and in its backups. Once unsealed for a tool, a
  secret can be read by anything running as that user; only separate users or a sandbox
  for each domain make a boundary on the machine, and the grant remains the boundary beyond
  it.
- **Lost hardware is re-issue.** A sealed secret that can no longer be unsealed is issued
  again by whoever issued it; a hardware key that is gone is a new public key, listed
  beside the old one where keys are pinned until what follows has moved.
- **Refresh under a running child.** A credential that expires is delivered in a form its
  tool reads again (a credentials file, a configuration folder, a helper the tool calls),
  never as a value captured when the child started, so a long-running child outlives its
  first token.

Built today is the step before this. A machine writes its routes in one file it names
(`provable.routes.v1`): each authority with its domain, its parent, its form and what the
form keeps; a chain that is broken, circular or leaves its domain is refused, and a use is
recorded as the domain and the chain by name, root first. The one form that can be used is
still a key file, or a folder, that only its owner can read; whether a machine has an
authority can be asked without using it, whatever its form; a `hardware` route can sign a
target's channel (`channelAuthority`): Git makes the commit, the machine's helper signs
it, and the signed commit is written as Git writes one, so what verifies it needs to know
nothing of hardware. A `sealed` route is unsealed by the helper for the one run that has it, into a private
file that is gone when the run ends: the cache's credentials and the key that signs a build
(`signAuthority`) can be sealed, so no third party's secret and no signing key lies
readable on the disk. `provable authority` seals a secret or makes a hardware key. It also reports
(`provable authority audit`) what the machine can act as beside what a flake asks for and
what its records say was used: each authority's form and algorithm, what names it, when a
step or a channel's commit last used it, the keys the flake pins and which of them this
machine's hardware holds, and what to act on (a key in a file, a route nothing names, a
credential in the environment that no route names). A build's record says what its key
signed with, so which records stand on which algorithm is answered from records. Not
built of that: removing what a rule says may go, a list of the algorithms a flake accepts
(so that moving to another is adding a key, signing with both, and dropping the old one
from the list), and one audit over every project of a machine. For
what is not built of this: a file descriptor in place of the private file where a tool
takes one, and a folder a tool writes back into. That program exists
for the Mac (`hardware/enclave_key.swift`, a package of provable's flake that links only
what the system provides and is offered by provable's own channel;
`hardware/key_test` checks its signatures against `ssh-keygen` and its sealing):
it makes a key the Secure Enclave holds, signs with it, and seals and opens a secret, from
a background service with no prompt. The same words for a TPM 2.0 are a script over the
TPM's tools (`hardware/tpm_key.sh`): nothing is kept in the chip, every key is made under a
primary key the chip derives again each time, and a box holds a small key the chip seals
and the secret encrypted under it, since a TPM seals only a small object. Its every step
but the chip is checked against a TPM stood in for, and the same test passes on a real
TPM 2.0. With both programs in use, a build key and a cache's credentials have been sealed
to each machine's chip and had by name, on a Mac and on a NixOS machine, and a channel
signed by a key a Secure Enclave holds; the key files they replaced are gone. A parent is named and
checked to be there, and one kind of authority is had from its parent by an exchange: a
secret a vault keeps (the `vault` form). The route keeps only where the secret is. To
have it, the parent, a key the hardware holds, signs a token that says which machine this
is and is good for five minutes; the vault's token service, which was given that key's
public half once, exchanges it for an access token; and that reads the secret, into the
same private file a sealed secret is unsealed into. So nothing lies on the machine between
uses, a machine with no secret of its own to seal (or none it may keep) has its
credentials all the same, and the vault's own log has every use. The first vault is
Google Cloud's Secret Manager, spoken to over its token and secret endpoints by `curl`,
one request each, with no cloud command or library; a test's server stands for it, and
it has run against the real service: a Mac read a secret through a token its Secure
Enclave signed, and a NixOS machine the same secret through one its TPM signed, each with
nothing of Google's installed and no credential on its disk (the provider is given each
machine's P-256 key directly, and its issuer need not be reachable). Not
built: a job's own token in place of the hardware key's (a hosted runner, which has no
hardware key), a key the vault holds and signs with, and caching a minted token for more
than the one use. The file route goes when the forms that replace it exist everywhere it
is used. `provable-trust` is a library other programs may use for the same model, and this much of
that is built: what a machine has (routes) is apart from how a tool is given it (a
delivery, one of a few kinds); each family of tools (S3-compatible stores, GitHub, Google
Cloud, Kubernetes, Git, SSH) says what is ambient for it, the variables to remove and the
ones that point a tool away from the home folder; and one entry point starts a child with
every family's ambient credentials taken away and the authorities it was given, or gives a
caller the environment to start one with. Some tools read the home folder with no variable
to move them (`ssh` not started by Git, curl's `~/.netrc`): only another home folder keeps
those from a child, and the table says so. provable's
own `nix` calls take away only the S3 family's: Nix fetches a flake's inputs with the
caller's Git and SSH credentials, which is the ambient credential that remains. To come
back to once hardware keys and sealed secrets are in use: the lock file lists every input
and how it is fetched, so the hosts that need a credential can be derived; the catalogue
would name an authority for each, provable would start Nix without the caller's Git and
SSH and with that authority alone, refuse a fetch that needs one it was not given, and
record which was used. It matters only when an input must be fetched: one already in the
store needs none. A key the hardware holds reaches SSH only through an agent serving that
one key, which is not written.

### Algorithms do not last

A pinned key is trusted for what its algorithm is worth, and that changes: the signatures
in use today (elliptic curves, RSA) are broken by a large quantum computer, and the
standards bodies have set dates after which they are deprecated and then disallowed. A
system that only asks "is this key pinned" stays on an algorithm until someone remembers
to ask. So using provable's trust is also being told, each time, where each trusted key
stands and what the next step away from a failing algorithm is.

- **One table** (`provable_trust::algorithms`) says how each algorithm stands
  (post-quantum, quantum-vulnerable, unknown) and what can replace it for each use, since a
  replacement is only one that what verifies can read: Git verifies a channel's commit, Nix
  a build. An algorithm the table does not know is not taken for a safe one. The table is
  versioned with provable, so a machine that deploys provable from its channel gets a newer table
  with a newer provable and nothing has to be remembered.
- **Steps that never break what verifies today.** A list of pinned keys is at one of three
  steps, told from the list itself: only vulnerable keys (pin a new one beside them);
  both (sign with the new one, and when every verifier pins it, drop the others); only
  new ones (done). Each step is a commit to a flake, judged by the gate as any change is.
- **No key is the first thing to clear.** A channel whose target pins no key is published
  unsigned: whoever can write its ref moves it, and whoever takes it cannot tell. It has no
  algorithm to migrate from, so a table of algorithms alone would pass over it; the gate
  and the audit say it as they say a step, and the check fails for it.
- **Said where trust is used, not only when asked.** `provable admit --only-judge` prints the next step
  for the keys its target pins at every judgement, admitted or not, until there is none;
  `provable authority audit` lists it among its findings, with each key's algorithm and
  standing.
- **What can move today.** A channel's key: OpenSSH 10.6 and later make and verify a
  hybrid of ML-DSA-44 and Ed25519 (`ssh-mldsa44-ed25519`), which Git signs a commit with,
  and a hybrid is broken only when both halves are. No hardware holds that key type, so it
  is kept sealed and unsealed for the one publication (a `sealed` route may sign a
  channel); that trades a key that cannot be read for one that a quantum computer cannot
  forge, and the trade is the flake's to make, a step at a time.
- **Both at once, where hardware allows.** A Secure Enclave holds ML-DSA-65 keys, which
  SSH has no key type for, so such a key cannot sign a commit as Git does. It co-signs
  instead (`channelCosigner`): the channel's commit keeps its SSH signature by the
  hardware's classical key, and holds a second signature, by the hardware's post-quantum
  key, over the record, the generated flake and the count of the channel's moves. A
  consumer that names both keys requires both. So a channel stands on keys that cannot be
  read and on one a quantum computer cannot forge, with no choice between them: whoever
  breaks the classical key can neither change what a channel offers nor, since the count
  only goes up, offer again an earlier record that was co-signed. A list that pins a
  co-signing key has nowhere further to migrate. The signature verifies with a general
  tool (OpenSSL's ML-DSA), which a test holds. In use: provable's own channel is signed
  so by one Mac's Secure Enclave, and a Mac and a NixOS machine that take it name both
  keys.
- **Every decision a channel bears on requires both.** A deployment that asks a channel,
  and a take of an input that publishes one, each require the SSH signature and, where a
  co-signing key is named, the co-signature: what the hardware's classical key alone
  signed moves nothing. A request to prove (`refs/provable/wanted/<target>`) is a decision
  too, of what a machine builds, and is co-signed as the channel it is for is.
- **What a path holds is had by its hash, under the channel's signatures.** A channel's
  record names each offer's store path and the hash of its contents (`nar_hash`), for a
  build entry's output as for a check's; a machine that deploys it compares what
  it fetched with that hash. The binary cache's own signature then decides only where the
  bytes came from, and whoever forges it (Ed25519, below) can make a fetch fail and no more.
- **What cannot yet.** A build's key: Nix signs and verifies a binary cache with Ed25519
  alone, so the table says to wait, and says why. A TPM 2.0 has no post-quantum
  signature either, so a machine with one co-signs with an ML-DSA-65 key that OpenSSL
  makes and the TPM seals, opened for each signature: safe on the disk and in its
  backups, and readable by what runs as that user while it signs, which a key the
  hardware holds is not. It is what such a machine can have, and the handle says which
  kind it is. Not built: the sealing itself, which is to a classical hardware key; and an
  algorithm's standing recorded on every admission.
- **Refusal comes last, and all at once.** Today the table advises. Once every use has a
  replacement that is built and in use (a channel has; a build, sealing and what a
  credential is minted from have not), refusal is turned on: a provable that refuses, at
  the gate and wherever a channel is taken, every mechanism the table says is replaceable, so that from
  that version on only the replacements are used. Before it is turned on, the same table
  is run over a system as a check that passes only when nothing replaceable is still in
  use, so the switch finds nothing to break: `provable authority audit --check`, which
  is built, and which provable's own flake passes on the machine that gates it. The
  refusal itself is not built.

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

Any project declares its own: provable's flake provides `lib`, Nix helpers for the common
shapes (`lib.cargo`, a Cargo workspace's `fmt`, `clippy`, `compile` and `tests`) and `lib.check`, which
refuses an attribute provable does not know. A project takes provable as a flake input, so
the version of the tool that judges it is pinned like everything else. provable's own flake
uses the same helpers. A template, `templates.cargo` (`nix flake init -t`), starts a Cargo
project that is checked and gated from its first commit; its checks run in a toolchain shell
without provable, so a new provable does not change their keys. Planned: more shapes, and a
published flake reference.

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

`provable prove [--flake DIR] [--state DIR] [CHECK ...]` runs the checks each after the checks
whose outputs it consumes, and of those that may run next, the one that failed in its newest
run first, then the one with the most recorded work after it, then the quickest, then by
name (see One evidence model);
as many at once as `--jobs` allows, where they need nothing of each other and hold nothing
alone in common (see Every action a step); one step each (a family: one for each item):
- The key binds the check's name, the system, every word of the command, the inputs' store
  path, the shell's, the variable naming its outputs, the outputs it consumes, a member's item, whether it declares a network or a graphics processor, and the runner contract (see Which
  provable ran a check). A pass under
  the key is `Reused` without building or running anything.
- Otherwise the step record's `output.reuse` says why it ran: no earlier pass, or which key
  fields differ from the newest pass of the same check and, for the inputs, which files and
  since which commit (see Explain from records).
- The command runs in a writable copy of the inputs, inside a fresh scratch folder under
  the system temporary directory, never in a source tree. Its environment is the shell's
  variables (none without a shell), its cache variables, `HOME` (the scratch folder) and
  `TMPDIR` (inside it), and nothing else; with no shell there is no `PATH`. Its output goes
  to `logs/<name>.log`. Exit 0 stores a pass; anything else is `Failed` with
  `check_failed`, the exit code and the end of the log.
- The step record times each part of the step in the order it ran (`output.phases`: the
  key lookup, building what it runs, the inputs' manifest, explain, reading the shell, the
  inputs, the command, measuring its slot, eviction) and names the run's evaluation, so a
  slow step says where its time went. Measured on provable with one file changed: evaluation
  0.7 s, every phase but the command 0.3 s or less.
- State lives in `<flake>/.provable` (ignored by Git): `verdicts/<key>.json` and
  `runs/<run>/steps/NN_<name>.json` and `logs/`. A failed check's scratch folder is kept
  and named in its cause; a passing one's is removed.

`provable run [--flake DIR] CHECK [-- COMMAND ...]` runs the check's command, or the given
one, in exactly the check's environment and a fresh copy of its inputs, with the terminal
attached. It records nothing, keeps the scratch folder and prints its path. This is how a
person reproduces a check that fails as a check and passes for them.

`provable shell-env [--flake DIR] [--cache DIR] [SHELL]` (its other options are below) prints a development shell's variables as
`export` lines, by the same rule, with `PATH` put before the caller's: an agent's session
loads the shell this way, without `nix develop`. `SHELL` is an attribute of the flake,
`devShells.<system>.default` by default. It also exports `PROVABLE_SHELL` (the shell's
store path, then the flake and attribute); `provable prove` and `provable run` evaluate that
attribute again and warn when the session's shell is out of date. Before printing, it holds
the shell's whole environment by a garbage-collection root (see Resources and cleanup), so
a collection cannot take the tools from a session that loaded them; a root that cannot be
made is an error, not a warning.

A session keeps the caller's `HOME`, which a person or an agent needs, so a tool that keeps
its own home under it would read whatever is there: Cargo runs a `cargo-clippy` found in
`~/.cargo/bin` before the shell's, and reads `~/.cargo/config.toml`. A flake names such
variables once, `provable.homes = [ "CARGO_HOME" ];`, and `shell-env` sets each to a folder
of its own in the shell's root, so the session's tool sees nothing of the caller's. `nix
develop` cannot do this (it is Nix's command, and a shell hook is refused), so it stays
the unprotected convenience. Not built yet: these folders count toward no budget.

The other way round, a shell may need to name a place in the caller's home: where a tool
keeps a configuration that is the person's, not the session's. Nix cannot say "the home of
whoever loads this", and a hook that works it out is refused. So a flake names such
variables with the path from the home folder (`provable.underHome = { TOOL_CONFIG =
".config/tool"; };`) and `shell-env` sets each under the caller's `HOME`: the flake says the
path, the session says the home, and a repository that several people clone writes no
one's home folder down.

`provable shell [--flake DIR] [--cache DIR] [SHELL] [-- COMMAND ...]` starts the caller's
own shell, or a command, with exactly what `shell-env` prints, over the caller's
environment: one rule builds the check's environment, an agent's session and a person's
shell, so "works in my shell, fails as a check" has fewer causes.

**A session has the shell its project has now.** A shell loaded once is right until the
flake, its lock or anything else the shell is made from changes, and then every command
runs in the wrong one without saying so. So the shell is loaded again whenever it may have
changed, which needs the answer "has it?" to cost far less than loading it:

- *One evaluation for each state of the tracked files.* Nix evaluates a flake in a Git
  repository from its tracked files as they are in the working tree. `shell-env` digests
  what Git says of them (the commit, each tracked file that differs from it, that file's
  size and time of change) into a key, and the shell's root remembers the session it
  evaluated under that key. The same key is the same files, so the same shell: the session
  is read from the root. Another key says only "evaluate again", and the answer is usually
  the same shell. On provable's own repository a remembered session takes 13 ms (one `git
  status`, one file) against 0.9 s evaluated; asking Nix its system, when no shell attribute
  is given, adds 35 ms. The key holds every tracked file because nothing says which ones a
  shell reads: an edit to a source file costs the next command one evaluation. The root
  remembers the four states used last and holds each one's shell, so a project gone back
  to a state it was in (another branch and back) is given that shell unevaluated; the
  state used longest ago is forgotten and its shell let go.
- *A person's shell* evaluates, once, what `provable shell-hook bash|fish|zsh DIR ...`
  prints. Before each prompt it then asks `provable shell-env --within DIR`, which prints
  nothing while the session has the shell of the project it is in, and otherwise the lines
  that load it, load the changed one, or put back what was there before on leaving. What
  was there before travels in `PROVABLE_SHELL_BEFORE`, so a changed shell is loaded over
  the session's own environment and not over the old shell (a `PATH` holds one shell
  however often it changed), and a shell started from the session can unload it too. Only
  projects in a folder the person named are loaded, since a shell's programs run in place
  of their own. A shell that cannot be loaded leaves the session as it is and says why once.
- *An agent's session* keeps one line where its harness keeps what runs before every
  command: what `provable shell-env --deferred` prints, which calls `shell-env` then. Each
  command gets the shell the project has at that moment, and a failure to load it is on
  that command's standard error. The line never grows, where the variables themselves,
  appended by a hook that ran again, once made a command line too long to start (case 14
  in [time_to_explain.md](time_to_explain.md)).

Not built: a shell loaded another way (`provable shell`, or inherited without
`PROVABLE_SHELL_BEFORE`) is not reloaded, only warned about by `prove` and `run`; harnesses
other than one that evaluates a file before each command; and a key narrower than every
tracked file.

[docs/reference.md](reference.md) catalogues every option, environment variable, flake
attribute and file. provable sets and reads as few variables as it can and has no
configuration file: a project declares in its flake, a run says what it does in its
flags.

### A run's subject

A run takes its source once, at its start, and nothing that happens to the checkout
afterwards reaches it: not an edit, a change to the index, a commit, or a branch that
moves. So starting a proof never holds up the next change, and the next change never
spoils a proof. Two identities do two jobs: the **subject** says what a run was of, and a
computation's **key** says what may be reused. A new subject reruns only the checks whose
keys changed.

- **The subject is a Git commit.** What is asked for is made one, once, at the run's
  start, and the run evaluates that commit (`git+file:…?rev=<commit>`, with the flake's
  folder) for everything it does: its checks, its shells' homes, its targets and builds,
  its judgement, and the recheck behind it. Nothing reads the checkout's files again.
  - `provable prove`: the tracked working tree. A copy of the index is brought up to the
    tracked files as they are (as `git add -u` would), written as a tree, and given a commit
    whose parent is `HEAD`. The checkout's own index is not touched.
  - `--staged`: exactly the index, partly staged files as staged.
  - `--rev REV`, and what `admit` judges: an existing commit, resolved once. `admit` takes
    `HEAD` at its start and judges that commit to its end, whatever the checkout does
    meanwhile.
- **A snapshot's commit is made the same way each time.** Its author, committer and dates
  are fixed, so the same tree on the same parent is the same commit. Nix then reads it as a
  locked source, and its evaluation cache applies to a working tree as to a commit. Such a
  commit is on no branch and is never pushed: it is a way of handing Nix a tree, and Git
  forgets it in time.
- **A snapshot is not a commit anyone made, and the code says so.** A subject is a commit
  of the repository's history, or a snapshot (its tree, its commit, its parent), and a
  snapshot is known as one however it is named, by its commit's id too. Writing a build
  lock, admitting and publishing take the first kind only. A snapshot makes passes, and
  builds that may go to the binary cache, as any run does, and never a lock or an admission.
- **What was asked for and what it came to are two things, and the run records both.** What
  was asked is the working tree, the index, or a commit; what it came to is a commit or a
  snapshot. An index that holds just what `HEAD` does was asked for as the index, and is
  that commit. The run's record says so (`subject`: what was asked, the kind, the commit,
  the tree, and a snapshot's parent), and a run says first what it is of: "the working
  tree, as snapshot 1a2b3c on 9f8e7d". It is the run that has a subject. A pass is a key's,
  and is reused for any tree that comes to that key, so it names the commit it was first
  made at, as evidence, and no tree: a pass's record says nothing a reader could take for
  "this tree was proven".
- **What a run reads is held while it runs.** Every step works from what the evaluation
  copied into the store: each check's `inputs`. provable's own collection waits for a run,
  and one started by anything else does not, so a run holds those paths in a root of its
  own from its evaluation to its end. The root goes with the process: one that a run left
  behind when it was killed is removed by the next run that makes one. A recheck behind a
  run takes nothing over: it evaluates the run's commit again and holds what it reads itself.
- **A snapshot's commit is held by Git's own grace, and by nothing of provable's.** Git
  prunes what no ref names once it is two weeks old, unless the repository says otherwise
  (`gc.pruneExpire`) or a person prunes at once; making the same snapshot again renews it.
  What needs the commit after its run is the recheck, which starts as the run ends. If the
  commit is gone, the recheck says which commit it was to be of and does nothing: it never
  takes `HEAD` or the checkout in its place. A ref for each run would be one more thing to
  bound and to clean up, for a wait of seconds.
- **Reuse is by key, never by intent.** A key holds no commit, revision, checkout or time
  (What reuse assumes, below), so a commit whose tree is the one a staged proof was of finds
  every pass that proof made, and one that differs reruns what its difference reaches.
- **A gate may say that a commit's tree was proven before; that decides nothing.** Among
  the newest runs of the state folder (a bounded number, one small record read of each), it
  looks for one of the same tree under another commit. Such a run is an earlier proof of the
  commit only when it saw every check the target requires on this machine's system pass
  under the very key the gate judged. Otherwise the gate says how many of them it did, and
  never that the tree was proven: a run of some checks is not a proof, a check that
  reads the revision has another key in the commit, and other systems' checks were not
  that run's to make. When no such run is found nothing is said: that every pass was reused
  from runs of other trees is not that this tree was proven. The admission is judged from
  the commit's own keys first, and its record holds nothing of this.
- **A check that reads the revision is keyed by it.** A check learns the revision only from
  evaluation (`self.rev`, `self.lastModified`), and what evaluation gives it is in its
  derivation, so in its key: it runs again for the real commit when it uses the revision, and
  is reused when it does not. Nothing forbids it. A build is still held to having no revision
  (No revision in a build).
- **Where a run works stays with the checkout.** Cache slots, kept trees, roots and run
  locks are the checkout's, as before, and not the subject's: a new snapshot of the same
  checkout keeps its warm build folders, and a kept tree rewrites only the files that
  differ, so a compiler sees unchanged files unchanged.
- **What it cost, measured on provable's own repository** (57 checks, all reused): a warm
  proof took about 3.6 seconds before and after, clean or with a document changed; the
  metadata Nix was asked of the checkout went from three or four reads a proof to none, and
  a judgement alone from six to one; the source of a snapshot of a working tree is the
  store path Nix had made of the same changed tree read as a folder, so no key moved and no
  pass made before was lost; and the snapshot of a tree is the same commit whether it is
  taken from the working tree or the index, so a staged proof and a working-tree proof of
  one tree share every pass. Landing this change was itself a working-tree proof, a commit,
  and an admission that reused all 57 passes.
- **Two runs that need one key run it once.** A step that finds no pass under its key takes
  the key's turn before anything else it waits for, and looks again: one that another run
  made meanwhile is reused. So of the runs that share a state folder one runs the command,
  and the others wait for it, saying for whom. The turn goes with the step that holds it,
  and with its process if that dies. A step that failed leaves no pass, so the next runs
  its own: a failure is evidence and is not reused. A step that would run whatever passes
  there are (a recheck, a check that runs always) takes no turn. Passes made in one
  checkout are not yet found from another of the same repository (each has its own state
  folder); a store of passes for the machine is a design of its own, not this one.

### What reuse assumes

A pass under a key is reused without running anything. Whether that is right is a claim
about every check and every later commit, so it is stated and proved, in Lean
([proofs/reuse.lean](../proofs/reuse.lean)), and provable's own `proofs` check holds the
proof to each commit. The proof is a few lines. What it is for is the list it forces: the
things reuse rests on, each of which provable enforces or does not.

The statement: a check's command asks questions of the world it runs in (what a file
holds, whether a path exists, what is on `PATH`, what time it is, what an address answers)
and ends with a result. If a run asked only questions whose answers the key fixes, then in
any world with the same key the command asks the same questions and ends the same way.
The file also shows the condition cannot be dropped: one question outside the key, and
two worlds with one key end differently.

| Assumption | For provable | Held by |
|---|---|---|
| (A) The command is a function of the answers it gets. | Its next step depends on what it read, not on how its own threads happened to interleave. | Nothing. A test that races is a test that fails sometimes, and its pass means "passed once". |
| (B) The key fixes the answers to what it covers. | A store path names one content: the inputs' tree (so every file, absence and listing in it), each word of the command, the shell's tools, the outputs it consumes; and the system. | Nix, for a path made from content (the inputs). For a built path (a tool), one machine's store holds one content under it; two machines agree only as far as the build repeats. A pass shared between machines rests on that. |
| (C) The run asked nothing the key does not cover. | The command read nothing but its inputs, its tools and what it consumes. | In part. **Enforced:** the working folder is a copy of the inputs and nothing else; the environment is the shell's variables, with `HOME` and `TMPDIR` in the scratch folder, and nothing of the caller's; the time zone is UTC, and the locale and where OpenSSL reads its settings are fixed unless the shell names its own (`TZ`, `LC_ALL`, `OPENSSL_CONF`), so a command does not take them from the machine, as an observer saw checks do. The network is cut on macOS but for loopback, unless the check declares one, which its key then says (No network unless declared). **Not enforced:** a read of an absolute path outside the store; the machine's loopback on macOS and its unix sockets on Linux (What confines a check, by system); the clock and random numbers; a kept cache folder (assumed to change how long a check takes and not how it ends); the machine beyond its system (its kernel, its hardware). A host check says in its key and record that its tools are the machine's. |

(C) is observed only for a run the machine's observer watched (see An observer of what
a step's processes do): its step record then says what its processes opened or asked about outside the
step's own folders, the store and the devices. For any other run it is what the
confinement allows, and each line under "not enforced" is a way a reused pass can be
wrong. They are the work this names: confine reads to the store and the scratch folder,
and say what a kept cache may hold.

`provable show keys` adds up what the records say of each check's key, both ways it can be
wrong: the passes run again and how many ended otherwise; the watched runs and how many
reached outside their key, by folder; and the runs predicted to end as their last pass
did (below) and how many did not. On provable's own repository, over its first 1,424
runs on one machine: 2,705 passes run again and none ended otherwise; and of 53 runs an
observer watched, 47 reached outside their key, in 20,972 opens. Most were questions
whose answer was "not there". Cargo looks for `.cargo/config` in the scratch folder and
then in each folder above it, up to the root; programs ask for a text-encoding file in
the home folder and for preference files of the system's. No such file was there, so no
pass was wrong, and every one of them is an answer the key does not fix: a file put at
one of those paths changes what the command does and leaves the key as it was. That is
(C) not holding, seen and not inferred, and the paths say where confinement has to
reach first.

The condition is more than reuse needs. A command may ask what it then ignores (the time,
to say how long it took) and its pass is still reused rightly: what reuse needs is that
how the command ends is fixed by the covered answers alone. The file proves that too, and
that it is the weaker of the two. (C) is the form that could be enforced, by refusing
every question outside the key; the weaker form is what most checks meet, and nothing
enforces it.

What the proof is not. It is of this statement, not of the Rust that computes a key: the
two agree only as far as the table's middle column is true of the code.

### Minimal and correct, in the words of build systems

The terms of *Build systems à la carte* (Mokhov, Mitchell and Peyton Jones, 2018) fit
provable, and are used here to say what a run of checks promises ([theory.md](theory.md)
says more of how they carry over, and of what the paper leaves out):

- **Tasks, store, traces.** A check is a task, a pass is its value, and the state folder
  with the passes machines share is the store. A pass is what the paper calls a
  constructive trace: it is found by the content of what the check directly needs, on any
  machine, and not by the sources behind that. A Nix build is a deep one, named by its
  whole recipe down to the sources. What an observer saw a check read decides no reuse: it
  audits what the check declared.
- **The scheduler and the rebuilder are two choices.** Which step runs next is the
  machine's schedule (Executors); whether a step runs at all is its key. The paper shows
  the two are independent, and provable keeps them so: no schedule decides that a pass is
  stale, and no key decides an order.
- **Early cutoff.** A check is keyed by the content of what it consumes, not by the run
  that made it, so a step above it that ran again and made the same outputs runs nothing
  below it.

Two claims follow, stated and proved of a model of a run in
[proofs/rebuild.lean](../proofs/rebuild.lean), beside reuse:

- **Correct.** After a run, each check's recorded result is what running it now would
  give.
- **Minimal.** A run runs each check at most once, and only a check whose key changed: one
  that depends, through what it declares, on something that changed.

Both rest on the assumptions of What reuse assumes, and the second on one more: that a
key covers what the check reads and no more. A key wider than what is read runs a check
again for a change it never reads, and is not minimal: How far a key is from the narrowest
that would do (below) measures that distance, and the observer (An observer of what a
step's processes do) is what shows a key narrow enough to be correct. A step that observes
the world (a host check that always runs, a detached check, a deployment's verify) is
outside both claims, as the paper's volatile tasks are: its result is of a moment, not of
its inputs.

### How far a key is from the narrowest that would do

The proof and the rechecks are about a reused pass being right. The other question is
whether a check that ran had to: its key holds every file of its inputs, so it runs again
when any of them changes, whether or not its command ever opens that file. A run that
could only have ended as the last one did is time spent for no answer, and nothing
counted them.

- **What a run read, without a privilege.** A file's time of last access is kept by the
  file system. Before a check's command starts, each file of its inputs in the folder it
  works in is given an access time long past; when the command has ended, a file whose
  time moved was read. The step says how many of its inputs' files there are and how many
  were read (`output.inputs_read`), and the list is kept for the check's next run, one
  file for each check.
- **Proven before it is believed**, as an observer is. A file system may be mounted not
  to keep access times. So each step first reads a file of provable's own beside the
  folder and looks for the move; where there is none, the step says its reads were not
  observed and why, and nothing is predicted from it.
- **A prediction, then an observation.** Reading a file's contents moves its time; asking
  whether it exists, or how large it is, does not. So "not read" proves nothing by
  itself. When a check's key moves by its inputs alone, by files that were there before
  and are there now, none of which the run of the pass it is compared with read, the
  step says before it runs that it is predicted to end as that pass did
  (`output.predicted`). It runs as it would have. How it ends is the observation: the
  same, and the run is one a narrower key would have saved; otherwise, and the command
  depends on that file in a way reading does not show, which is as much worth knowing.
  A file added or removed predicts nothing, since a command that lists a folder is
  changed by it and reads no file to be so.
- **The count.** A run that had such a step says how many, the seconds they took and how
  many ended otherwise, for itself and for the state folder's newest runs. That is the
  measure: seconds spent on runs predicted to say nothing new, and how often the
  prediction was wrong.
- **A copy that reads nothing is not seen.** Where a file system copies a file by
  sharing its blocks (APFS, for a program that asks for a clone, as Rust's `fs::copy`
  does), the file is used and no byte of it is read, so its time does not move. Found
  here when a test's data was cut to what its runs had read: the test that copies a
  model file for another program failed for want of it. That is the safe way round, a
  failure and not a stale pass, and it is one more reason a prediction is run and not
  acted on.
- **Not of a check that keeps a cache.** A build that finds its work done in the folder
  it keeps opens none of its sources: it compares times and stops. What such a run read
  is what was stale, not what it depends on, and the first real count here showed it,
  predicting that a compile "never read" three files it plainly compiles. So a check
  that declares a cache says its reads were not observed, and why, and nothing is
  predicted for it. Those are the long checks, so this measure covers the cheap ones;
  for the others what a command depends on has to come from the tool that knows (a
  compiler's own list of what each unit read), which is not built.
- **Nothing is skipped for it.** A prediction is not a pass. Acting on it, reusing the
  earlier pass when only unread files moved, is the step after: it wants the count to
  show the prediction holds, check by check, and a rule for what a contradiction undoes.
- **Where the time is, before whose key is too wide.** A narrower key saves a run of a
  check; which check is worth it is a sum over records that are already kept. `provable
  costs` reads the newest runs and says each check by what its command took in all and
  how often a pass stood in for it, and each test by its mean, from the ends a check's
  command sends. A check's tests run beside one another, so two numbers are said of
  them: what they take in all, and the longest, which no run of the check is shorter
  than. Here that showed at once what no reading of keys would: a suite of two hundred
  tests whose command takes little longer than its one longest test, so that only that
  test, and then the next longest, makes feedback faster.
- **Not built.** The same for what a check consumes and for a family's item, which are
  copies outside the folder watched; folders listed; the count asked for on its own, by
  a command; a machine whose scratch is mounted without access times given one that
  keeps them; and whether a test that ran could have failed at all (a test that has
  never failed, or never alone), which is the same question asked of the suite.

### Trying the claim

The proof says when a reused pass is right; nothing in it says a given check is such a
check. `provable prove --recheck` tries it: each named check that has a pass under its key
runs anyway, and whether it ended as the pass says is recorded
(`rechecks/<key>/<run>.json`). It is the one measure of the conclusion itself, so it
catches what no confinement does: a command that reads what its key does not hold by a way
still open, and a command that passes only sometimes, which is assumption (A).

- **A failure under a pass's key is a contradiction.** The step is `Failed`, and its
  summary says so before the command's own: it passed in that run and failed now under the
  same key, so what it does is not fixed by what its key holds. Only the command's own
  failure counts. A run that was interrupted, timed out or could not start observed
  nothing and records nothing.
- **The newest run under a key decides.** A pass whose newest run failed is not taken: by
  `prove`, which runs the check and says why (`its pass from run … was contradicted by
  run …`), or by the gate, which refuses the commit by that check and says what mends it.
  Once the check passes again under the key, the pass is taken again by both. The pass
  itself stays: records are not deleted.
- **Why the newest, and not any.** Refusing on the newest failure costs nothing a fresh
  run would not cost: the check fails now, for anyone. Refusing for a failure that a
  later run did not repeat would hold up whoever commits next, often for a change that
  has nothing to do with the check, and running the check every time from then on would
  slow every run for good. A check that fails sometimes is instead a debt that is said:
  the gate's evidence for it reads `of N runs under this key since, M failed and the
  newest passed`, at every admission that rests on it, until its inputs change. Such
  debts can be paid together, when someone chooses to.
- **The count.** A run with `--recheck` ends by saying how many passes it ran again and
  how many failed, for itself and for every run recorded in the state folder. That number
  is what says whether reuse can be trusted here: it is evidence, where the table above is
  argument.

**A pass made elsewhere is tried elsewhere.** A gate shares each run of its passes again,
signed, and a gate that takes a pass from another machine reads the runs shared beside
it, each signed by a pinned key, with its own: the newest of them all decides. So a pass
whose newest run failed on the machine that made it is not taken by a machine that never
ran the check, which is the only machine its failure could otherwise not reach. A shared
run that is there and cannot be read (not signed by a pinned key, or of another pass) is
not passed over, since what it says may be that the pass failed: the requirement is
unmet, saying which object and why.

Not built. A target cannot yet refuse a check that failed more often than it allows.

**Behind a run, not in it.** Trying a pass costs the time of its check, so it is kept off
what anyone waits for. `prove --then-recheck` and `admit --then-recheck` report, and only
then start `provable prove --recheck` as a process of its own, which they do not wait for: the
result, the build, the gate and the channel are no later for it.
- It is given a tenth of the time the run took, and 30 seconds at least, and spends it
  where an answer is worth most: checks whose pass failed a recheck before, so that how
  often they fail becomes known; then checks never tried again; then the least tried.
- It starts what is expected to end in the time left, by how long each check took when it
  passed, and passes over the rest. With time still left at the end it starts one of
  those, the first it reached, which may run past the time: a check longer than any
  recheck is given would otherwise never be tried, and it is never tried ahead of the
  ones that fit. (The first recheck of this repository spent its 30 seconds starting a
  61-second check, and reached none of seven that take under a second.)
- It runs nothing for the first time: a check with no pass under its key, because the
  tree moved on, is left alone. What a first run finds belongs to a run someone asked for.
- It works in the checkout's own folders, so the next run in the checkout stops it first,
  as an interrupt would, and a check it had not finished records nothing. Measured on
  this repository: stopped 0.8 s after the next `provable prove` began.
- What it finds changes nothing already said. The next run and the next gate read it,
  and the newest run under a key decides.

Not built: a flake that asks for this of every run, so that no one need pass the flag;
the same on a machine that builds and checks for another, which is idle between requests;
and what one machine observed reaching another's gate.

A check with outputs that passes again is also asked whether it made the same outputs.
When it did not, the recheck says so (`outputs_agreed: false`, and the count names how
many), and the pass's outputs stay as they were: a recheck observes and changes nothing a
commit offers. That a build does not repeat is not a contradiction of its pass; it is the
limit of assumption (B) for what is built, measured.

### What the decisions are stated to do

Three decisions, one protocol and one reading of records are stated in Lean beside reuse
and what a run promises, each as a function of what it is given,
and the `proofs` check holds every file to each commit (`proofs/prove.sh` fails on a Lean
file it does not name). Each has a function in the code that reads nothing and is tested
against the same cases; a change to one is a change to the other.

| File | The decision, and the code's | What is proved |
|---|---|---|
| [admission.lean](../proofs/admission.lean) | A commit is admitted when every requirement is met (`gate::admits`, over the requirements an admission record lists, a lock that contradicts another among them). A check is met by a pass under its key whose newest run since, if any, did not fail. | An admitted commit meets each requirement. A refusal names a requirement that is not met. Passes and builds that are only added never turn an admission into a refusal; the two records that can are a lock written against the commit and a run of a required check that failed after its pass. With reuse and honest records: each check an admitted commit requires would pass if run now. |
| [channel.lean](../proofs/channel.lean) | A good offer is taken when what is named is an ancestor of it; otherwise what is named stays. Good is "admitted" for the gate that moves a channel and "signed by a pinned key" for whoever takes the channel. | Whatever is offered, in any order, by whoever can write the ref: what is named never goes back, and was offered good. A consumer that starts with nothing takes only admitted commits, if the pinned key signs only those. |
| [hold.lean](../proofs/hold.lean) | A token releases a hold when it is live, not revoked, for this deployment, within its kind's limit, signed by a pinned key, and of this id and path (an approval) or of the scope the command judged the plan within, confirmed (a blessing) (`hold::judged`, then the signature). | A release is by a pinned key. A deployment that pins none is never released. An approval is of one id and path. A blessing needs the command's word and a confirmation. A revocation voids everything issued up to its second. Nothing releases past its kind's limit, whatever expiry was signed. |
| [service.lean](../proofs/service.lean) | Who may change a running service: one holder at a time; whoever holds it stops it through its agent, works while nothing runs, and starts it through its agent. No code follows it yet but the restart itself (`provable machine service`): it is the protocol a deployment and a check that borrows a service are to follow. | A borrowed service always comes back as it was, however the check ended. A deployment replaces the copy only while nothing runs, and wherever it stops leaves the service stopped or running one whole version, the last that qualified when it is not healthy. At most one instance, as long as only the agent starts it; and what breaks when something else does. The registration stays at the place, and a copy elsewhere that asks the system about it takes it. |
| [evidence.lean](../proofs/evidence.lean) | The records behind an admitted commit, read together afterwards: a chain is complete when the admission is of this target and commit and admitted it, every requirement is met, each pass read here is under the key the admission names, did not fail the last time it ran again and was confined as the target asks, each pass not read here was taken signed by a pinned key, and the channel's move named the commit signed by a pinned key (`evidence::complete`, over the chain `provable show evidence` gathers). | A complete chain is of one commit. Every pass it read holds under the named key and did not last fail. Where the target asks, each was made under provable's own confinement. What this machine did not read was signed. The channel names the commit the chain is of. One pass whose newest run failed breaks the chain, whatever else it holds. |

Facts the system makes reach these statements in one place so far. `provable show evidence
--lean FILE` writes the chain it gathered from a machine's records as a term of
`evidence.lean`, with what the code judged of it as a statement Lean decides: the file
checks only if the Lean definition, the one the theorems are about, says of those records
what the code said. So for a real admission the theorems apply to the records themselves,
not to a model someone wrote of them, and the code's judgement and Lean's are compared on
that chain and not only on a test's. The test of `evidence` does the same for each way a
link holds or fails. What is observed and not only recorded is in the chain too: how often
each pass ran again and how that ended, so a complete chain rests on passes that held when
tried, where that was tried. And what another machine made need not be taken on the
admission's word: the admission says where shared passes were looked for and which keys
were pinned, and `provable show evidence --shared` reads each such pass from there and checks
its signature itself, after which the pass is judged as one of this machine's own (its
key, how its run was confined). What a machine sees of its passes when it runs them again
is shared the same way, each run signed, by its next gate; and `evidence --shared` counts
every machine's runs of a pass, so that a pass which last failed anywhere does not hold
on a machine that never ran it. The gate reads the same of a pass it takes from another
machine, before it admits (Trying the claim).

What these are not. Each is a model: the proofs are of the Lean functions, and the code
agrees with them as far as its tests show and its reviewers read. They assume what they
say they assume (Git's ancestry is reflexive and transitive, a signature check is sound,
a key signs only what its holder means, a pass was recorded only after its command
passed), and none says the code finds its evidence truly: that the key computed is the
commit's, that the cache's signature was checked. Not built, but for
`evidence`: a second decision, compiled from the Lean and run on the same records as the
code's, which would turn "agrees as far as tests show" into a comparison on every
judgement. A chain says its records are all there and agree, and which were read and which
taken signed: not that a record is true of the world, and nothing of a build beyond the
admission's word that the cache held it signed. It is read on the machine that gated; the
rechecks it counts are that machine's, and with `--shared` every machine's that were shared.

### Stopping a check

`provable-supervise` runs a check's command as the leader of its own process group and
ends every run by stopping that group, and on macOS every process followed from it, and
proving them gone.

- **Timeout.** A check may declare `timeout = <seconds>;`. Past it the group is stopped and
  the step is `Failed` with `timed_out`. A timeout is not a key field.
- **Interrupt.** `SIGINT`, `SIGTERM` or `SIGHUP` to provable stops the running check's group:
  that step is `Failed` with `interrupted`, every later check gets a `NotStarted` record with
  the same cause, and `provable prove` exits 130.
- **Following (macOS).** A process can leave the group: `setsid` (a daemon's double
  fork), `setpgid`, or job control, as `cargo nextest` gives each test a group of its own.
  On macOS provable follows every process descending from the command with kqueue: when one
  forks it lists that process's children and watches each, and each newly watched process
  has its own children listed. Those still running outside the group when the run ends are
  stopped with it.
- **Stopping.** `SIGTERM` to the group and to each followed process outside it, a grace
  period (5 s), then `SIGKILL`. Gone means the system reports no process left in the group
  and every followed process has exited. Anything not proven gone makes the step
  `Uncertain` with `not_stopped`, whatever the command's exit.
- **Strays.** A command that exits and leaves processes behind (a background job, a daemon)
  has them stopped the same way. The step keeps its outcome, and `output.supervision` says
  so.
- **Journal.** `output.supervision` records the group, `containment` (`followed` on macOS,
  `group` elsewhere), why it was stopped, the processes stopped outside the group (`outside`:
  each pid and name), the signals sent and whether everything is gone.
- **What following cannot prove.** kqueue reports that a process forked, not which child it
  made (`NOTE_TRACK`, which did, is gone since macOS 10.5). A process that forks and exits
  before provable watches it leaves its child to `launchd`, unseen, and nothing can then
  tie that child to the check. In tests, a deliberate double-forking daemon was caught every
  time (90 runs under parallel load, and 150 in an earlier prototype), but `gone` means
  "everything seen is gone", not a proof that nothing escaped.
- **Linux.** Processes are not yet followed out of the group: `containment` is `group`.
  cgroup v2, which holds every descendant whatever it calls and can prove the set empty, is
  the planned way, once there is a Linux machine to test it on.
- **`nix build`.** A build runs under the Nix daemon as a build user, not under provable:
  the daemon contains it, and stops it when the `nix` client provable supervises is stopped.
- **Not in the key.** Containment is evidence in the record, not a key field. A pass on
  macOS is keyed by its system and never counts for Linux; a gate may later require a given
  containment.

### Kept trees and caches

A check may declare `cache = [ "CARGO_TARGET_DIR" ];`: environment variables that provable
sets to kept folders, so a miss builds only what changed instead of everything.

- **Slots.** Each check has a slot under the cache root (`$XDG_CACHE_HOME/provable`, else
  `~/.cache/provable`, or `--cache DIR`), split by the check's name, its shell's store
  path and the checkout it runs from (the flake's folder). A toolchain change starts an
  empty slot rather than mixing builds. Two checkouts of one project each have their own,
  so two agents in two worktrees build at the same time, neither waiting for the other's
  lock nor rebuilding what differs between their trees; and two projects that give a slot
  the same name never share a build folder. A slot holds one kept folder per declared
  variable and a kept source tree. Checks of one checkout that declare the same
  `cacheSlot` share one, so one can build what the next uses: provable's own `compile` and
  `tests` do, and so report the compile and the tests apart without compiling twice.
  What Nix provides is shared by every checkout all the same: the shell and vendored
  sources are store paths. What the build tool compiles is not, so a new checkout's first
  build compiles its dependencies once.
- **The kept tree** is the working directory in place of a fresh copy. Before each run it
  is brought to the current inputs by writing only the files whose bytes or mode differ and
  removing what the inputs no longer hold; unchanged files keep their times. Build tools
  that decide by file times (Cargo among them) then rebuild only what changed.
- **Vendored crates at a path that stays.** The store's folder of a lock's crates is a new
  path for any change of the lock, and Cargo, seeing every crate's source somewhere new,
  builds them all again: a lock changed by one blank line rebuilt 70 crates here, and a
  take that moved one git dependency rebuilt 316 in another repository, fourteen minutes
  each. `lib.cargo`'s building checks give Cargo the crates through a folder in the kept
  target folder instead (`provable-vendor`, a link to each crate in the store), replacing
  a link only where its crate changed. The same blank line then rebuilt none.
- **A lock.** A run holds its slot's lock from the sync to the end of the command; a second
  run of the same slot waits.
- **Four rules, each predictable from the record.** A slot is never one in use when
  removed, and each removal or reset is in the step record's `output.cache`:
  - *Its checkout is gone.* A slot names the checkout it belongs to. After each check, a
    slot whose checkout's folder no longer exists is removed (`evicted`, reason
    `checkout_gone`), so removing a worktree frees its build folder without a wait. A
    checkout that is moved or renamed is a new one, and starts an empty slot.
  - *Unused.* After each check, a slot unused for 7 days is removed, however small the
    folder is (`evicted`, reason `unused`). Slots a toolchain change or a renamed check left
    behind go on a known schedule.
  - *A limit per slot.* A slot holding more than its limit (`--cache-slot-limit`, 8 GiB by
    default) is emptied when next opened, and the run builds from empty (`reset`, with the
    bytes removed). Build tools such as Cargo never clean their own folders, so a slot in
    daily use would otherwise grow without end.
  - *A budget.* After each check the whole folder is held to a budget by removing slots,
    least recently used first (`evicted`, reason `budget`). `--cache-budget` sets it; by
    default it is the smaller of 20 GiB and a quarter of the free space on the cache's
    volume, so a full disk shrinks it. The budget in force is recorded (`budget`).
- **A slot says its own size.** The step that used a slot measures it once, when its command
  has ended, and writes the size in the slot; the rules read that. So what a step pays for
  the rules is a walk of the folder it has just built in, and does not grow with the other
  slots on the machine. A slot in use counts as it was before that use, and one whose last
  use was killed before measuring it is measured by the next step that asks. Walking every
  slot after every step took a median of 0.5 s and at worst 15.5 s over 218 steps of one
  repository, with the steps that follow waiting for it.
- **Never a key field.** A cache can only make a result faster, never change it: the key
  is the same with or without one, and a command that gives a different answer from a
  warm slot is a broken command, not a different check.

### What a check is

- **The check is the authority.** A pass counts only from `provable prove`; an interactive
  shell or `provable run` is a convenience for getting there.
- **The caller's configuration does not reach it.** `HOME` is the scratch folder and the
  environment is the shell's, so `~/.cargo/config.toml`, `~/.gitconfig`, `RUSTFLAGS`,
  `CARGO_HOME`, an inherited `PATH` and the rest never affect a check.
- **What only one check may use at a time is named.** A check that needs the machine to
  itself in some way (the screen, an installed application, a port) names a lock: `exclusive = [ "idle-measure" ]`. It holds the lock while its
  command runs, across checkouts and projects, and a second check naming it waits, says
  who holds it and records the wait. Waiting is not the command's time, so it uses none of
  the timeout. The name is not in the key: it says how the check is run, not what it
  checks. Why an attribute and not a lock in the check's own script: the script's wait
  was silent and used up its timeout.
- **It changes nothing outside its own folders.** A check writes only in its scratch
  folder and the kept folders of its slot, and signals only the processes it started, so
  it cannot change the checkout it runs from, the caller's home folder or another
  process. On macOS its command starts under a sandbox profile that denies every other
  write and signal (measured: 8 ms a check). Where provable itself runs in a sandbox that
  forbids applying another (an agent's session), the check runs under that one instead.
  The step records which (`output.confined`: `provable`, `inherited`, or `none`), and so
  does the pass. On Linux the command starts in namespaces of its own, made by
  bubblewrap (see What confines a check, by system). The same confinement cuts its
  network (see No network unless declared), and hides the home folder of whoever runs
  provable from its reads (see No reads of the home folder). Other reads and starting
  programs are not confined, so a check can still read the rest of the machine by absolute
  path and start a program that acts for it (open an application).
- **A host check is the declared exception.** `host = true` gives a check the caller's
  home folder, the system's `PATH`, and a program that may be outside the store (see Host
  checks and committed generated content).
  A host check is not confined: only a check that says `host` in the flake can change the
  machine, and what it changes is its own to state.
- **What stays impure in every mode.** The key covers what a check is given, not what it
  reaches for. A check still sees this machine's loopback, and on Linux the whole network (see No
  network unless declared), the filesystem by absolute path (`/usr`, `/etc`, `/bin/sh`), the Nix daemon and
  its settings, the kernel, the CPU and its count, and the clock. A check that reads
  anything else must take it as an input. An interactive shell adds the caller's own
  `HOME`, `PATH` tail and variables.

Exit status of `provable prove`: 0 when every check `Succeeded` or was `Reused`, 1
otherwise, 2 when the checks could not be evaluated. `provable run` exits with the
command's status.

### The machine to one check

A measurement is spoilt by work beside it: a check that measures what a program costs at
rest cannot run beside a build. An `exclusive` name keeps out only the checks that name it,
so every heavy check in every repository would have to name it too. A check declared
`exclusive = true` instead has the whole machine: it runs while no other step of
provable's runs its command there. (It was first declared `quiet = true`, which is still
read as the same. The name changed because what the check is given is the machine to
itself, of which a quiet machine is one use.)

- **A shared lock and an exclusive one.** Every step whose command runs holds the machine's
  lock shared, and so does a build step while Nix builds; an exclusive check waits until
  none does and holds it alone. A gate in front of it, which a waiting exclusive check
  holds, keeps steps that keep starting from holding it off for ever. In its own run an
  exclusive check runs with no other step beside it (the scheduler's `alone`).
- **One long holder does not stop the machine.** A waiting exclusive check that held the gate
  for as long as it waited made every step that started after it wait too, for whatever
  it waited for. A build that held the machine through a download of several gigabytes,
  and a scheduled measurement that then waited for it, kept every step of every repository
  on a machine waiting for the download (time to explain, case 43). The gate is not what
  gives way: an exclusive check that waits is certain of its turn, and that it holds
  everything else while it waits is what exclusive means. (For a day a waiting one stood aside
  every 30 seconds; it could then wait for ever, and a measurement that may never run is
  no measurement.) Two other things give way. A build fetches what it would download
  before it holds the machine at all: of the derivations Nix says it would build, those
  whose output is named by its content are realised first, holding nothing, since a fetch
  uses the network and none of the machine (`output.fetched_first`). And an exclusive check is
  run when someone asks for its answer (`on.named`), who then accepts that the machine
  stops for it; one on a schedule (`on.every`) stops the machine whenever the schedule
  says, beside whatever a person is doing, and is to be the exception.
- **Observed as held.** An exclusive check records that it held the machine alone, how long it
  waited and for which steps (`output.machine`), from a note each holder leaves while it
  holds the lock, so whether a measurement ran beside anything of provable's is evidence
  and not assumed.
- **What it does not hold back.** Only provable's steps take the lock: another program, the
  system's own work, a build someone starts by hand still run. That is the world's, and
  where a measurement needs to know of it, the process observer or the measurement itself
  is the evidence. Not built: an exclusive check saying the machine's load before and after.
- **Could not observe now.** A measurement may find the machine not as it needs it (a
  display asleep, a machine on battery) when no commit is at fault. Reporting that as a
  failure would be a false observation, and reporting it as a pass a false one the other
  way. A check declares the exit code that means "not now" (`notNow`); exiting with it, its
  step is `NotStarted` with the cause `not_now`: nothing observed, nothing failed, no pass
  stored, and no hold on its schedule, so `provable prove --due` runs it again at the next look.
  The commit stays unproven by it, which is what is true. The code is declared rather than
  fixed, so a check that never meant it is not read as saying it.

### A check started by the machine, not by provable

A host check, or a deployment's verify, that observes the machine (which ports listen,
what runs) must be shown what the machine shows a program it starts. On macOS it is not,
below provable: a process with a live ancestor that is not the system's own (provable, or
any program from the Nix store) is shown less. `netstat` under a host check listed none of the 32 listening sockets it listed
from a person's shell; a binary of one's own that started `/bin/sh` saw none, one that
replaced itself with it saw all, and a job launchd started saw all. So the cause is the
ancestry, not the environment or the process group, which were each tried alone.

- **Started as launchd starts a job.** A check declared `detached` (a host check) has its
  command started as a job of the user's launchd, the command itself, in the
  check's folder and environment, writing to the step's log, with its exit status left
  in launchd for provable. provable waits for it, and removes the job when its time is up or the run
  is interrupted, which ends what it runs. A deployment's verify declared detached
  (`verifyDetached`) is started the same way, with the path, as a verify always is. What
  it runs must be the system's own too: a verify that was a shell from the Nix store,
  started by launchd, still saw no sockets.
- **Nothing between launchd and the command.** The job is the command itself: launchd
  sets its folder (`WorkingDirectory`), its standard input (`/dev/null`), its log and its
  environment, and keeps its exit status, which provable reads from launchd, so no shell
  runs on provable's side of the command. The environment is exactly the step's (a check's
  variables, or a verify's own), never the caller's, so the job does not differ with who
  asked for it. Where provable must act inside the job, it is through a program of
  provable's that replaces itself with the command (`exec`), so that no program of
  provable's stays an ancestor.
- **Said as what it is.** Its record says the service manager held it
  (`output.supervision.containment`). Its processes are not provable's descendants, so the
  run's observer does not see them, and the step is not observed.
- **Not built:** the same through `systemd-run` on Linux, where nothing has been seen to
  need it.

### Host checks and committed generated content

Some builds cannot take their tools from Nix: an app built with a vendor's toolchain, signed
with credentials the user's home folder holds. Nix still gives such a project an exact
identity for its source and for what it built, but the key cannot hold the toolchain. Two
things make that honest rather than hidden.

**A host check** (`host = true`) says so in its key and its record. Its program may be an
absolute path outside the store; `HOME` is the caller's, since a machine's tools find a
user's settings and credentials through it; `PATH` is the system's. It declares no shell.
Its pass means "this source passed on a machine", and the record names the home folder
and `PATH` it was given.

**Committed generated content** turns what the key cannot see into a file it can. A check
declares `generates = "GENERATED"` and writes there what it derives: the version of the
machine's toolchain, test snapshots, generated code, a table made from other files. It
passes only when each file it wrote equals the committed file at the same place in its
inputs. So the commit itself states what it expects, the key holds it through the inputs,
and the gate stays a function of the commit: it runs nothing and observes no machine.
- When they differ the check fails with `generated_differs`, naming each file and, for a
  small text file, the lines: `pin: -xcode 15 +xcode 16; run provable update toolchain`.
- `provable update` runs the same command and writes the files into the working tree. It
  is the one command that writes into a source tree, and it records nothing.
- A generator that reads the machine declares `always = true`: its pass is never reused
  by `provable prove`, so every run observes the machine, and a machine that changed is
  noticed even when every other check is reused. A generator that reads only its inputs
  (snapshots, generated code) leaves `always` out and is reused like any check.
- A check that must not run on a machine that differs names the generator in `needs`:
  when the generator did not pass in this run, it does not start, pass or no pass. Without
  that, a build could run with another toolchain and record a pass under a key that holds
  the old pin.

Why a committed pin and not a fact in the key: a key that held an observed fact could
only be computed by observing, so the gate would have to probe the machine it runs on, or
accept whatever was recorded. A committed pin costs one command when the machine changes
and keeps "this commit was proven with this toolchain" a statement about the commit.

Not built: facts recorded as evidence without being pinned (a system build number that
changes with every update). Left out on purpose: outputs taken from a path inside a kept
folder, which is the project's own choice of what its product is, and variables in a
command's words, which would make them a small language. So a check whose command needs
one of provable's folders as an argument is a short script. A pin is true of one
machine at a time: a second machine with another toolchain fails until the pin is updated.

### A check on a device

A phone, a tablet or a board attached to a machine is a resource, and a test on it is not
a computation. Putting the build on the device is an effect on the device. Running the
tests there is an observation of it: what it says depends on the device's system, on what
else it holds and on how warm it is, none of which a key covers. So a check on a device is
a transaction (The model): the effect, then the observation, and how it ended.

- **What it leaves** is a measurement and not a pass: of which build, by its key, on which
  device, with that device's model and the version of its system, and whatever else the
  check says of the state it found. The build itself is a computation's output, keyed and
  reused as any other.
- **Whether it stands in for running again is declared**, not an accident of a key. A
  check on a device says for how long its measurement serves: never, so every change that
  reaches it runs it; or for the same build on the same device and system. Nothing is
  reused across devices unless the check says they are one kind.
- **Which machine runs it** is by what the machine holds. A machine declares the devices
  attached to it, by kind, and a target requires the check of a machine that holds one, as
  it requires another check of a system.
- **provable holds the device and records; it does not drive it.** One check at a time has
  a device. Choosing it, starting it, installing and retrying are the check's own command,
  supervised and recorded as any command is, with each test's end said as an event.

### No network unless declared

A check fetches nothing. Everything from outside (a revision of another repository, a
dataset, a crate) enters through a step made for it before the check runs: a Nix fetch
for what is pinned, a read for what is observed (see Assets outside the repository). A
check then gets store paths, and its network is cut.

- **What is cut, on macOS.** The sandbox profile that confines a check's writes denies
  its network too: every address but this machine's loopback, name resolution, and every
  unix socket outside its own folders. A connection is refused at once (measured: a fetch
  by address fails in 1 ms, where it took 19 ms to succeed). Each operation is allowed by
  name: one rule for "the network, at a local address" lets every outbound connection
  through (time-to-explain case 21).
- **What it still reaches.** Loopback, any port, because a test starts its own servers
  there; unix sockets under its scratch and kept folders; and the Nix daemon's socket, so
  a test of real Nix still builds. Loopback is a gap that stays: a service of the machine
  that listens there (a database, a proxy that forwards outward) answers a check, and
  what it answers is outside the key.
- **Nix is told to substitute.** The daemon fetches what a check asks Nix for, outside
  the confinement. But Nix's own command, finding no network of its own, tells the daemon
  not to: what the store lacks is then built from source, which needs the network the
  check does not have. On a machine whose store had just been collected, every real-Nix
  test failed that way, wanting 709 derivations built (time-to-explain case 36). So a
  check whose network provable cut is given `NIX_CONFIG` with `substitute = true` first,
  before whatever its shell gives, which still decides. A check that declares its
  network, or that provable did not confine, is given nothing.
- **A check that must reach a network declares it** (`network = true;`). That is in its
  key, and its step says so (`output.network`: `declared`; otherwise `cut`, or `open`
  where nothing of provable's cut it). It is the exception, named, never the default.
- **A failure says so.** A failed check whose network was cut, and whose log has a line a
  tool prints when a name does not resolve or an address does not answer, says in its
  summary that it reached for a network, quotes the line, and names the attribute
  (`details.network_refused`).
- **Why.** A check that fetches does so through a tool's own cache, which belongs to
  whoever runs it, with the network as its unstated fallback. It is fast where the cache
  is warm and slow, failing or different elsewhere (time-to-explain case 9).

### No reads of the home folder

A check that is not a host check reads nothing of the home folder of whoever runs provable
but its own folders there. What that folder holds is in no key: the checkout as it is
being edited (a check's inputs are a copy, and the key is of the copy), a user's settings
and credentials, the caches tools keep there. A check already has a home of its own
(`HOME` is its scratch folder) and none of the caller's variables, so it found the real
one only by a path written out; now such a path does not read.

- **What it still reads.** Its scratch folder and its kept folders, wherever they are; the
  Nix store; and everything outside the home folder: the system's files, which on macOS
  are a machine's own state and no part of any key, and temporary folders. Those are gaps
  that stay for now. Narrowing a check's reads of the store to the closure of what it
  declares is not built: a path there is named by its content, so a check can only name
  one it was given, and provable's own tests of real Nix read what they just built.
- **Where nothing is hidden.** Where hiding the home folder would hide the system: a home
  folder that is `/`, or one that holds the Nix store or the system's programs. And where
  provable's own confinement is not what confines the check (`inherited`, `none`). The
  step says which (`output.reads`: `home_hidden` or `open`).
- **A check that needs the machine as it is** is a host check (`host = true`), which is in
  its key. There is no narrower exception yet: one path of the home folder, declared and
  in the key, is what would be built when a check needs one.
- **A failure says so.** A failed check from which the home folder was hidden, and whose
  log has a line that names a path there and says it could not be read or is not there,
  says in its summary that a check reads only its own folders of the home folder, quotes
  the line, and names `host` (`details.home_refused`). The tool's own line names the path
  and never that provable hid it; on Linux it says the file does not exist.
- **It is not in the key or the pass.** A pass made before, or where nothing was hidden,
  is reused: hiding changes no check that read nothing there, and one that did is found
  the next time it runs.
- **The size of its own log is not hidden.** A step's log is in the state folder, which is
  in the home folder when the checkout is. A command that sends events asks how large the
  file its output goes to is, to say where in its output each event falls; the macOS
  sandbox counts that as reading the file's metadata, and refused it, so every event was
  placed where provable found it, later. The profile now lets the command ask that of
  that one file. Its contents stay hidden, and so does every file beside it.
- **Seeing what a check does read is not built, and tracing it is not how it would be.**
  Hiding says what a check may not read; nothing says what it did read of what is left
  (the system's files, the whole store). The ways to watch were tried or weighed. On
  macOS a profile's rule can ask that an allowed read be reported, and nothing was
  reported for it; a denied read is written to the system's log, which only an
  administrator reads, which holds one line for many reads of a file, and which showed
  entries minutes late or not at all: no record could rest on it. Tracing every file
  call needs root there. On Linux, following a command's calls needs code this
  workspace forbids or an outside tool, and the kernel's own file notices need a
  privilege a check's run has not got. What both systems can do is deny: run a check
  again with a place it does not declare made unreadable, and record whether it ends as
  its pass says. That is a recheck with less to read, said as one, and it is what would
  be built: for the store, only the closure of what the check declares; for the system's
  files, the folders a machine's own tools are installed to.

### Marked data

Hiding says what a check may not read. Of what is left, provable cannot watch what is read
(above), but it can put something there and look for where it turns up. The idea is the
honeytoken's, turned to another end: not to stop whoever reads one, but to have it said,
in the records a commit's evidence is read from, that one was read.

- **A marker** is a random string of one shape, so it is found by its shape wherever it
  is, with nothing to configure where the looking is done. It is planted where nothing a
  flake declares should consume it: a variable of the caller's shell named as a tool's
  credential is, a credentials file where a tool looks for one, the shared temporary
  folder, any place Nix does not capture. Where each was planted is written down under its
  hash (`provable mark`); the marker is kept nowhere but where it was planted.
- **Where it is looked for.** In what a step's command left: the step's log and its
  events, and every file of the outputs folder of a check that declares one, once, when
  the command ends, whatever became of it. The step's record says what was scanned, how
  much, and each marker in it by hash, file and line. A step that saw none says what was
  looked through, so that "none" is a statement about something. A marker in a check's
  outputs is in what the check made, and goes wherever that does.
- **In the chain.** The pass made from the step holds what the scan found, so it goes
  where the pass goes: a machine that takes another's pass, signed, reads what was seen
  where it was made. `provable show evidence` prints it with the pass: which marker, where it
  was in what the step left, where it was planted. A marker there is something no key
  holds having reached what the step did, which is what a key is there to rule out.
- **A finding is evidence, and policy decides what it does.** The scan records and
  refuses nothing: a step is not failed for a marker, and a chain is not incomplete for
  one. That is the rule for every detection provable makes: what was seen is always
  recorded, by the thing that saw it, and what is done about it is a separate thing a
  target asks for. Refusing an admission for a finding, and stopping whoever read one, are
  such policies. Neither is built, and neither would be the default.
- **What it does not see.** What flows, not what is read: a marker read and never printed,
  or printed in another form, is not seen. A command that knows the shape can avoid
  printing one. So it answers "did something undeclared reach what this step said", for
  tools that are not trying to hide it, and nothing about a tool that is.
- **Not built.** Scanning what a build made (a store path Nix built, where a marker would
  mean an impure input) and what a deployment's command left. A gate that judges by a
  finding, for a target that asks. A control: a check that prints a marker on purpose, so
  that each run shows the scan sees what it should. The same scan over what an agent
  reads, run by its harness on each tool result, and how a session's findings are tied to
  a commit.

### What the store gained while a step ran

A step's key is what is predicted: the same inputs give the same result. What Nix did to
get those inputs is not. A path the store kept costs nothing; one a garbage collection
removed is fetched again from a binary cache, or built, and that depends on the machine's
history, its caches and its network, not on the commit. Hidden, it shows up only as a step
that was slow, or failed where its network was cut (time-to-explain case 36). So it is
observed, and recorded beside the prediction, as evidence of what the world did:

- **Read from the store's own numbering.** Nix's database numbers what the store
  registers, in order, and says of each path whether it was built here and which keys
  signed it. A step reads the newest number before its inputs are realised and after each
  phase, and records what came between (`output.store`: `realise`, `prepare`, `command`),
  by where it came from, with the largest by name. Reading it takes a tenth of a second;
  asking Nix for the whole store took over eight.
- **Where it came from is checkable.** A fetched path carries the signature of the cache
  that served it, and that key's name is what the record says; one built here says so.
- **What it lost, too.** The same read counts what the store holds, so a phase says what
  it removed: what was held before, and gained, and is not held after, by count and bytes.
  Which paths, the database no longer says. A garbage collection run as a check (`on.every`)
  is then evidence of what it took.
- **What it does not say.** Who asked. Anything else on the machine that added to the
  store during the phase is counted too, so it is an upper bound on what the step cost,
  and exact when nothing else ran. It is read without writing, from a layout Nix does not
  promise: a store whose layout has another version number is not read, and the step
  says so rather than guess.
- **What it is for.** Knowing what garbage collection costs each check, and then
  deciding what to keep. Not built: a check that keeps fetching the same paths after each
  collection having them held by a root of its own, as its shell is, with a bound and a
  time after which it is let go; and a summary over runs of what each check fetched.

### What a step used

How long a step took says little of why, and nothing of whether another could run beside
it. So each step says what its command used of the machine: processor time, memory, what
it read from and wrote to disk, and, where the system says it, the processor's energy.
Every step is read this way, always, with no privilege and nothing to set up: a system
lets a user see what their own processes used. What takes a privilege (which files, which
addresses) is the observer's, below, and is asked for.

- **The processor time is exact.** A system adds what a process used to its parent's count
  when the parent takes its exit. So the command, read after it has ended and before its
  own exit is taken, holds the time of every process that was waited for below it, however
  short. On Linux the same is true of the disk. A process whose parent goes without
  waiting for it is in no such count, and the program that confines a step on Linux leaves
  one each time, with all of the step's work in it. So provable takes such a process as
  its own there, waits for it, and adds what it used.
- **The rest is of the processes that were read**, and the record says how much that is.
  Memory is what the processes hold at one reading, added up, and the most of those. On
  macOS the disk and the energy are counted by process, and a process that came and went
  between two readings is missed. The part of the exact time that belongs to processes
  that were read (`covered`) says how far such a count can be trusted: a build of 540
  processes was covered to 97%, and a script of nine to 99%.
- **How often follows from what a reading costs.** About a microsecond a process on macOS,
  so fifty times a second; on Linux several files each, so four times, where only a peak
  of memory between two can be missed. Read four times a second on macOS, the script of
  nine was covered to 46%.
- **Energy on Linux is reckoned, by the observer.** There the processor counts its energy
  for a core or for the whole package, never for a process, and reading the count takes a
  privilege. So a step says its energy only in a run that is observed, and says it with
  what was observed (`observed.used`), apart from what the system measured: the collector
  divides what was drawn by who ran, second by second, and the step's is its processes'
  part of the time. The step says what was divided and by which count, so the reckoning can
  be judged. The run asks for a count as each step's command ends, so a step's last part
  of a second is its own and nothing waits a second for it. Where no counter is, the time
  is said and the energy is not.
- **The network is counted by the observer, and only what leaves the machine.** No system
  tells a user how many bytes a process of theirs moved, so this too is said only in a run
  that is observed, and the collector counts it. It is exact, and each process's own: what
  its programs were sent and sent, in bytes, without what the protocols add. What goes
  over the machine's loopback is left out, since a test that talks to a server it started
  costs nobody a network. A step whose network was counted and that used none says 0; one
  whose network was not counted says nothing of it.
- **The same while it runs and after.** A command that runs for a second or more leaves a
  history as it goes: a line a second, then further apart, each a sixtieth of the run from
  the last, so an hour leaves some three hundred lines and nothing has to be cut. `provable
  sample` gives the newest while the step runs, and what is in its record once it has
  ended. It is a file of its own and no event: a line a second among the events would wake
  every wait, and make a step that says nothing look as if it spoke.
- **It decides nothing.** What was used depends on the machine and on what ran beside it,
  so it is in no key, and a pass does not hold it. `provable show costs` adds it up by
  check.
- **What it does not say.** Work done for the step by a process that is not below it: a
  build Nix makes, which its daemon starts; a service the step asks, and what that service
  has from the network for it; the graphics
  processor's time and energy, though on macOS the memory a process asked of it is in the
  memory. Memory that two processes share is counted for each, and pages of files that the
  system can drop are not counted.
- **What it is for.** Saying which check is worth making cheaper, and in what. Then two
  uses that act on it: a check declares a bound on what it may use, and passes only within
  it; and a step starts beside others when what its earlier runs held fits in what the
  machine has left, where today a check that holds much memory has to ask for a turn
  (`exclusive`).
### An observer of what a step's processes do

Markers say what flowed. What was read and never printed needs something that watches the
kernel, which takes a privilege, code for one system, and a process that outlives a step.
What a step depended on is evidence, and provable is where evidence is kept, judged and
shown, so the observer is provable's: all of it but the privilege. The part that holds
the privilege is small and reads the kernel; the rest is provable's own code; and what
shows a machine's activity to a person is a surface over what provable recorded.

- **Where its parts live.** Three parts, each kept as small as its job allows:
  - *The collector*, one per system, is the one part with a privilege (eBPF on Linux, the
    kernel's trace buffer on macOS): a program of provable's of its own, run as its own
    user, as the credential broker is, holding that privilege and no other. It reads the
    kernel, keeps one process tree's events, and writes them to these lines. It judges
    nothing and keeps nothing. It is a service of the machine (`nixosModules.collector`),
    which one run at a time asks over a socket: who may ask is the machine's to say, and
    a user may have a process of their own watched and no other's. Another run that asks
    meanwhile is told so at once, and goes on without. Nothing of it runs in the kernel
    while no run is watched.
  - *The observer's logic* is provable's, in one crate, the same on every system:
    following a tree, placing a path, the proof of an observer before it is believed, the
    lease, what a step says it read, and from that what each step depended on.
  - *A surface* (a menu bar's view of a machine, a terminal's, a page's) reads provable's
    records and what a collector is writing, and shows what runs now and what each step
    read. It holds no tracing logic of its own, so two surfaces never disagree on what
    was observed.

  A program outside provable may still answer as an observer, to the same lines: the
  lines are the contract, and provable's collectors are one way to meet it.

- **What is asked.** For the processes of one step (provable journals each with when it
  started and ended): which files they opened, to read or to write, which programs they
  started, between the step's start and its end. And of the answer itself: who observed,
  at which version, over which window, and whether anything was lost.
- **Who answers.** The machine's collector, which the run asks itself (`prove --observe`),
  or any program named to a run as its observer (`prove --observer PROGRAM`), which the run
  starts. Either is asked once before any step and told which process to follow the
  descendants of: the provable that runs the checks. It writes one event to a line as
  things happen (`fork`, `exec`, `exit`, `open` with the path and whether to read or
  write, an open that failed said as that) and says first what it is, its version and
  which kinds it covers, so that a kind it does not write is not read as a thing that did
  not happen. The reference has
  the words. That a run is watched, and by what, is said by whoever starts it, not by the
  repository.
- **How long it watches.** As long as the run holds its lease, which is a pipe: when the
  run ends, or the provable that started it dies, the pipe closes and the observer stops.
  No length is agreed beforehand, and nothing is left watching by a run that is gone. An
  observer may still stop of its own accord after a time, so that a run that is stopped
  and holding its pipe does not keep the machine's one trace for ever. A run that lives
  writes a line on the pipe each minute, which moves that time on: the run does not have
  to read a warning in time to act on it, and the time never comes under a run that is
  alive. An observer always says in its last line why it stopped, and when it stopped
  while the run held its lease, each step that ends afterwards says it was not observed
  and gives that reason: a trace that ended early is never read as a step that opened
  nothing. It
  writes as things happen, so whoever reads is woken by the next event, not by a timer:
  a step is read once the observer has written something later than the step's end, and
  is said to be `behind` when two seconds pass without that.
- **An observer is proven before it is believed.** What a kernel's trace gives of a path
  is not the same on every system, and may be cut short where the path is long, as paths
  in the Nix store are. An observer that passed a cut path on would have a step's files
  listed under names that are not theirs, and nothing in the record would say so. So the
  run does not take the observer's word that it works: once it is ready, provable itself
  opens a file whose path is longer than any a step is likely to open, and looks for that
  open with the path whole. One that reports it cut, or not at all, observes nothing for
  the run, and the reason says what was opened and what was written. The file is held
  open while provable looks, so an observer that asks the system for an open file's path
  has the time to: a step's process may close a file sooner, and an open the observer
  could not make whole it has to say as that (`unresolved`). A step says how long
  a path was proven, and how many of its opens were of a longer one. The same holds on
  any system and of any observer, since it asks nothing about how the observer reads: a
  system where paths cannot be had whole is found out by the run, and its steps say they
  were not observed.
- **What exists of one.** On macOS one exists: a monitor's root helper reads the kernel's
  trace buffer, the mechanism the system's own file-activity tools use, which works with
  system protection on and needs no entitlement, keeps the events of one process tree,
  and holds the trace for as long as its lease. provable's own checks have been run again
  under it. What that run showed that no record had: a build tool looks for its
  configuration in every folder above the one it runs in, up to the root, so a file made
  in any of them would change what the step does; a library looks for a configuration
  under `/usr/local`; tools look for files in the home folder that the confinement hides,
  and are refused; and each reads the system's locale files. None of those is in a key.
- **A process the system starts for a step.** An observer follows the processes that
  descend from the run. An application a test asks to be opened, or a service reached by
  name, is started by the system's service manager and descends from that. Nothing the
  system records ties such a process to whoever asked for it. What does identify it is
  where its program is: a step makes the program it has opened, in a folder of the run's.
  So the observer is told the run's own folders (its scratch and the cache), and one that
  can follows a program there that the system starts, and the services the system holds
  that program responsible for, and says of each why it is followed. Such a process is
  the step's whose command was running: one command runs at a time. A step says how many
  of its processes were followed that way, and the observer says which ways of following
  it has, so that a step observed by descent alone is not read as one that had no such
  process. Still missed, and no record says so: a program that ended before the observer
  read its start; a script the system starts, which is its interpreter and in no folder
  of the run's; and the services of a process that is not an application, which the
  system holds a whole terminal session responsible for.
- **What is known of an open that could not be placed is still said.** The kernel's trace
  gives one path for an open, and when the path went through a link, only what follows
  the last link: the folder the link was in is not given, and asking the system for the
  path of the open file afterwards may name another file. Such an open has no whole
  path, and it is not nothing either. The step lists them by kind: the program that made
  the open and the path as it was given, with how many and how many failed. So "most of
  what could not be placed is one tool reading a framework's own resources" or "is the
  loader trying names that are not there" is read from the record and not supposed.
  Not built: a path inferred and checked on the disk, said as inferred; a class for a
  pinned toolchain's folder beside the system's.
- **How much it could not place.** In that run about one open in five was `unresolved`:
  mostly a file opened by a name relative to a folder that was gone before the observer
  could look, and what is left of a path after a relative link. They are counted and not
  guessed. Two of the sixteen steps were read with the observer `behind`, and three had
  events `lost`, among them the one that ran eighteen thousand processes.
- **What it costs, which decides when.** The kernel has one trace buffer for the whole
  machine: one observed step at a time, taken as a machine-wide lock is, and other
  tracing tools find it busy meanwhile. Measured there with a cold build running, about
  1.2 million kernel events a second across the machine: the kernel's filter by process
  does not follow the processes a process starts, so the whole machine is read and the
  tree is picked out by the reader; its filter by kind cannot tell an open from any other
  system call, so reading opens alone saves nothing; a reader that does little else took
  about a fifth of a processor; and events were lost once in 45 seconds with a 64 MiB
  buffer, and 38 times with 16. Paths came whole, up to about 390 bytes. A path cannot be
  had afterwards from the open file: by the time an open is read the file is often
  closed and its number used again, so the answer may name another file. A path is
  therefore taken from what the kernel looked up, or said to be unresolved, which was
  about one open in forty. So it is not always on: it is for a run of a check again,
  asked for, where nothing waits on the result.
- **What a step then says.** That it was observed, by what, covering which kinds, and
  how completely (events lost, the observer behind, lines unread); how many processes
  descended from its command and how many files they opened; and of those the ones
  outside its scratch folder, the cache folder, the store and the devices, counted by
  folder and listed by path, one looked for and not there among them: make that file and
  what the step does may change, as with one it read. Those are findings, as a marker is:
  recorded with the step, deciding nothing unless a target asks. A step that was not
  observed says why, and a pass is true of its key either way.
- **What the system shipped is counted apart.** On macOS the system as it was shipped is
  on a volume of its own, signed and read-only, the same on every machine with the same
  build. A file there is not this machine's: what a step read of it is fixed by the
  build, which the record names, with how many opens by folder and no list of files. A
  system has no other files that are left out: its preferences, `/etc` and `/usr/local`
  are a machine's own and are listed. On a system built by Nix what is shipped is in the
  store, and nothing is counted this way.
- **Where the finding goes.** With the run of the pass again that was watched
  (`rechecks/`), not in the pass: a pass is made once and an observation is of one run,
  and a key may be watched many times. A run of a pass again is already shared signed
  between machines and read by `provable show evidence`, which then says for each pass what
  the newest watched run of it saw, and how many passes have none.
- **What a second system asked of the lines.** The collector for Linux differs from the
  first observer in three ways, and each became a word. It filters
  in the kernel and writes one tree's events alone, so nothing later arrives to show that
  a quiet step was written to its end: it says how far it has written (`mark`). It has a
  successful open's path whole from the kernel, and for a failed open only the name as
  the program gave it, where a link along the name may lead elsewhere: such a path says
  so (`as_asked`) and is listed apart (`?`), not passed off as the file that was meant.
  And a program there commonly asks about a file without opening it: a build that finds
  its work done compares times and opens no source, so its opens say nothing of what it
  depends on. Asking is a kind of its own (`look`), counted apart from the opens and
  listed with them.
- **What a step read of its inputs, from the observer.** The opens and looks of a step's
  processes inside the folder its command worked in are what it read of its inputs, and
  where a run had an observer that is what is kept for the check's next run to predict
  from, in place of what access times showed (How far a key is from the narrowest that
  would do). It sees what those cannot: an open that read no byte, which is all a copy
  by cloning makes, and, from an observer that covers `look`, a source asked about and
  never opened. So a check that keeps a cache, which access times say nothing true of,
  has its reads kept from such an observer and from no other. Kept only when the
  observer saw all of the step: nothing lost, late or unread, and no open or look that
  could not be placed and may have been in that folder. The collector for Linux covers
  `look`; no real cached build has been read this way yet.
- **Not built.** The store narrowed to the closure a check's key names, a
  target that asks for what was observed (nothing is refused for it), a recheck that asks
  for an observer by itself, and the machine-wide lock that one trace buffer calls for.
- **A step with no process seen was not observed.** Provable starts a step's command, so
  one process at least descends from it in the step's time. When the observer wrote
  none, the step says it was not observed, and does not say that it opened nothing. The
  first runs under a real observer had five such steps of eighteen, each after a step
  of millions of opens: provable read the observer's whole file at every step, fell
  seconds behind it, and read the next step before its events were there. Each step now
  reads only what was written since the step before, and the same run had none.

### What confines a check, by system

The two systems confine with different things, and what each holds a check to is not the
same. The table says which, so that a pass's `confined` and `network` can be read for what
they mean on the system that made it.

| | macOS: a sandbox profile | Linux: namespaces, by bubblewrap |
|---|---|---|
| **Writes** | Denied everywhere but the check's scratch and kept folders, and a few devices. | The whole filesystem is read-only but those folders; `/dev` and `/proc` are the check's own. |
| **Signals** | Denied to any process outside the sandbox. | The check is alone in a process namespace: no other process exists for it to signal. A process id it prints is its own namespace's, and means nothing outside. |
| **The network, cut** | Every address but the machine's loopback is denied, and name resolution with it. | A network namespace of its own: a loopback that is the check's alone, and nothing else. |
| **Loopback** | The machine's: a test's own servers, and any other service that listens there. A gap. | The check's own: its servers, and nothing of the machine's. No gap. |
| **Unix sockets of the machine** | Denied outside the check's folders, but for the Nix daemon's. | Reachable: a socket is a file, and files are all still there to read. A gap, where macOS has none. |
| **Reads of the home folder** | Denied, for the home folder of whoever runs provable, but for the check's scratch and kept folders inside it (and the Nix store, were it there): a file there cannot be read and the folder cannot be listed. The folders on the way to the check's own can be passed through, and the size of the step's own log can be asked. | That folder is an empty one of the check's own, with its scratch and kept folders put back inside: nothing else of it exists for the check. |
| **Other reads** | Not confined: the system's own files, other users' folders, temporary folders of the machine. | Not confined: everything else is there, read-only. |
| **When it cannot be applied** | Inside a sandbox that forbids another (an agent's session): `inherited`. | Where namespaces are refused (some containers): `inherited`. Where provable was built without bubblewrap's place: `none`. |

A check that declares `network = true` keeps the machine's network on both.

A check that declares `gpu = true` has the machine's graphics processor. On Linux the
check's `/dev` is its own and holds no render device, so a test of code that runs on one
found none, or a software one too small for the work, and skipped: the path was proved on
macOS, whose profile denies no such device, and never on Linux. Declared, the machine's
render devices are put in that `/dev`. Which processor a check found is outside its key,
as what a host check reads of its machine is: the key says only that it may use one, and
the pass says which it was made on (`output.gpu`). Not built: a target that takes a pass
only from a named processor, and a processor's identity in the key, which a gate on
another machine could not then compute.

#### A graphics processor's shader cache

A graphics driver compiles a program's shaders the first time it sees them and keeps the
result in the user's cache folder, so a person running a test twice compiles once. A
confined check may not write that folder, so it compiled every shader on every run: for
one project's GPU tests on a Mac, some 280 of each test's 290 seconds, where by hand the
test took 13. The cache is the driver's, keyed by shader, device and driver, and outside
any key as the processor itself is; but it is shared with every program the user runs,
so a check may not simply write it.

- **A check's own, beside the user's.** macOS gives a program's per-user folders a name of
  their own when its environment says so (`DIRHELPER_USER_DIR_SUFFIX`): its cache folder is
  then a folder of that name in the user's. A check that declares a graphics processor is
  given a stable one for its root folder (`provable-<digest>`), and may write Metal's two
  folders there (`com.apple.metal`, `com.apple.metalfe`) and nothing else of it. What it
  compiled is there for its next run; nothing it writes reaches the user's own programs,
  and nothing of theirs reaches it.
- **Kept and let go with the check's root.** The folder is used when the check runs, and
  goes when the check's root is unused for its time to live (Resources and cleanup).
- **What the step says.** Where its shaders were kept (`output.gpu.shader_cache`), so a
  slow run can be told from a warm one.
- **Measured** on one project's agent tests, seven that run a large model on a Mac's
  processor: 2,973 s with no cache; 240 s with an empty one, since the seven then compile
  once between them; 134 s warm. The first two are runs of whole gates, with other checks
  beside them, so the ratio is rough.
- **What it rests on.** Programs the system signed ignore the variable; a project's own
  build of its tests reads it, which was tried. A program that ignores it compiles its
  shaders again and is otherwise as before: the check still writes nothing else. On Linux
  a driver's cache is under the check's own home in its scratch folder, and goes with it.

A pass says how the run that made it was confined (`confined`: `provable`, `inherited` or
`none`; `network`: `cut`, `declared` or `open`). It is true of its key wherever it was
made, and a target that wants more says so: with `requireConfined`, the gate takes for a
check only a pass made under provable's own confinement, and says of any other where it
was made. Without it, a pass made inside an agent's sandbox is reused as any other.

That rule is about evidence already made. The other half is not making the weaker
evidence at all: a flake that says `provable.requireConfined` has its checks run only where
provable gives its own confinement. Inside a sandbox that forbids another, or with a
provable built without the means, such a check does not run, and says where to run it.
Without that, a pass made in the weaker place sat under the check's key, where a pass is
never rewritten, and a commit whose target asked for confined passes could not be admitted
until its inputs changed: the first target that asked found exactly this. A host check is
the declared exception to both.

Not built. A list of hosts a check may reach, rather than all or none: neither mechanism
can hold a command to a name. A target that refuses passes of checks that declare a
network. And reads, on either system.

### The lock file and inputs that move

A check, a build and a gate never write a project's `flake.lock`; one command does, in a
checkout of its own, to make a commit that is then gated (`provable take`, below).
provable evaluates with `--no-update-lock-file`,
so a missing lock, or one that does not lock every input, fails with a message that says
to run `nix flake lock`, rather than being locked by whoever ran the check. A check run
does not change the source it checks. Only that flag: probed with Nix 2.35, adding
`--no-write-lock-file` turns the refusal into a warning, and Nix then locks the missing
inputs in memory, fetching a branch's newest revision.

*Not built yet:* an input that follows a moving branch (an upstream's main) is read again
on purpose, in
one of two ways, both starting from a read that records "branch B was at revision R at
time T":

- *Adopted: an update that becomes a commit.* The update writes R into `flake.lock` and
  makes a commit or pull request ("nixpkgs: R1 → R2"), which is checked and gated like any
  edit. Main only ever runs a revision that was checked, and every result names its
  revision through its commit.
- *Watched: an observed input.* provable evaluates with the input overridden to exactly R
  (`--override-input`), changing nothing in the repository. The input's store path is in
  the key, so a head that did not move reuses every pass, and one that moved runs what
  depends on it, explain naming the observation that changed. These passes stand on a
  commit and an observation, so a target counts them only when it says so (a canary
  target: does main still work against upstream's main).

Reading again on a schedule is the read run periodically: an unmoved head costs one
request and reused passes.

### A repository takes what an input's gate admitted

The first of those two, for the inputs where "the newest revision worth having" has an
answer already: a repository whose own gate publishes a channel. Its channel says which
commit it admitted. A repository that uses it through a flake input was at that commit
only when someone moved the lock, and learnt that a newer one breaks it only then, days
later, from whoever happened to try.

`provable take INPUT TARGET` moves the lock as soon as the channel moves, and through the
taking repository's own gate:

1. It asks the input's source what its channel names, reads that commit into a
   repository of its own, checks its signature against the keys it was given, and reads
   the admitted commit from the channel's record.
2. When the branch's lock names something else, it checks the branch out as its remote
   has it, in a checkout of its own, moves the input there, and commits the lock file:
   one commit.
3. That commit is admitted as `provable admit` admits one: the target's checks, its
   builds, its gate, its channel.
4. Admitted, the commit is pushed to the branch, never forced. Refused, nothing is
   pushed.

- **Both outcomes are records.** `takes/<input>/` holds one for every take: the commit
  the input's gate admitted, the commit the lock named before, the branch and where it
  was, the commit that was made, how it ended, and for a refusal the run and the checks
  that did not pass. So "this commit of the input breaks that repository, at this check"
  is written down minutes after the input's gate admitted it, by the repository it
  breaks, with the run to read.
- **A refusal holds until something moves.** The same commit of the input on the same
  commit of the branch would end the same way, so it is not tried again. It is tried
  when the channel names another commit, or the branch moves: someone made it pass, or
  the input was fixed.
- **Only a finding holds, and the type says which.** A take's ending is one of a fixed
  set, each holding what there was by then and no more: no commit before one was made,
  no run before checks ran. Whether an ending holds is asked of the ending, and every
  ending answers: those that are a finding about the two commits together hold (the lock
  could not be moved, the repository's own command failed, checks or builds failed, the
  gate refused); those where the take was cut short or the trouble was in carrying it
  out do not (interrupted, an error, admitted and not published or not pushed), since
  nothing was learnt of the commit. The first records held an ending as a word, and
  compared it with "admitted" to decide: an interrupted take then held a commit nobody
  had judged, and the gate's "did not admit" and "admitted and could not publish" were
  one word. `provable admit` tells those two apart now, for whoever reads how it ended.
- **One commit takes the input whole.** A repository may name the input's commit in more
  than its `flake.lock`: one that also builds against the input's crates pins the same
  source in `Cargo.lock`, and checks that the two agree. Moving one of them makes a
  commit that its own check refuses, every time. The first repository tried showed this.
  So a repository says what else moves with an input (`provable.takes.<input>.also`, a
  command told the commit), and the take runs it in the same checkout, in the
  repository's development shell, before the commit: what it changes is in the same
  commit, and the record lists the files. The command is the repository's, as its checks
  are.
- **Only what was admitted.** The lock is moved by Nix to what the input's source names,
  and that must be the commit the channel admitted (or the channel's own commit, for an
  input locked to the channel). A source whose branch is ahead of its channel is not
  taken: the take ends there and says so.
- **Nobody's work is touched.** The checkout a person or an agent works in is asked for
  its remote and its objects, and is never written to. The branch moves on the remote,
  so a checkout with commits that are not pushed has to be brought onto it, as after
  anyone else's push; a lock move conflicts only with another change to the lock file.
- **What it costs.** Checks are keyed by what they read. A repository that keeps provable
  out of what its checks run with reuses every pass, and a take is an evaluation and a
  gate. One that builds against the input runs what depends on it.
- **Who runs it.** A machine that gates the repository, each time it looks
  (`provable.gate.<name>` in the modules):
  on the interval, and at once when a gate elsewhere tells the machine to look.
- **Where everyone is, read and not asked.** `provable show taken INPUT DIR ...` reads the
  takes of several repositories on one machine and says, for the newest commit any of
  them has a take of, which is at it, which is held and at what, which will try again,
  and which has no take of it. It asks no remote and reads no lock: it is what the
  takes found, when they found it. Before it, the answer came from asking whoever kept
  each repository, one at a time.
- **Not built.** An input that publishes no channel (an upstream's branch): the read is
  then an observation with a time, as above. The input's own gate reading what the
  repositories that use it found, before it moves its channel: that would keep a commit
  that breaks a named repository from being offered at all, and would make every one of
  those repositories' checks a condition of the input's own gate. The same view over
  repositories on other machines, which needs their records shared. The NixOS module
  has no such option yet.

### A status for whatever shows it

A person should see where their repositories stand without running anything: what fails,
what wants a look, what is running, who holds the machine. Something that shows that (a
menu bar, a dashboard) needs the meaning of provable's records, which only provable should
decide: what counts as failing, when a scheduled check is overdue, whether a take's failed
run is the branch's. So provable says it, as a judgement over records with a versioned
schema (`provable status --json`, `provable.status.v3`), and a program that shows it
renders that schema and reads none of `.provable/` itself.

- **From records alone.** It runs nothing, asks no remote and evaluates no flake, so it is
  cheap to ask often (0.4 s for five repositories here) and is the same whenever it is
  asked of the same records. What it needs to know and a flake alone said, a step now
  records (`output.on`: how often a scheduled check is due).
- **Three levels.** `failing` is a check's newest outcome failed. `attention` is a take held,
  a scheduled check not passed for more than an interval past due, a folder missing.
  Everything else is `ok`, including "not now": each such run is right, and only a run of
  them long enough to say nothing was observed wants a look.
- **A take's runs are the take's.** A run a take made is of a commit not on the branch; what
  it found shows as the take's (held, with what it brought), not as the branch failing.
- **Pushed, not asked.** A program that shows it should not run a command on a timer: it
  costs the machine whether anything changed or not. So provable writes the same document
  to one file of the machine's cache (`<cache>/status.json`) whenever something it says
  may have changed: a run of checks begins or ends, a gate decides, a take ends. A
  program watches the file. Which repositories it covers is the
  machine's own: each one a run happens in names itself, and one whose records are gone
  is dropped, so nobody keeps a list.
- **The first thing that shows it** is a menu-bar widget of the machine's own monitor. Not
  built: a step's own start and end (a run's are said; a step's phase is not), the
  machine's next look, and the same across machines.
- **Whether the machine runs what was admitted.** A target's newest admission is in the
  repository's records, and what each deployment wants and has put in place is in its own
  folder, with the admitted commit the channel named for it. The two meet through that
  commit, so no list of which deployment asks which repository is kept: a deployment is
  of the repository that admitted the commit it wants, for the target it asks. Wanting is
  not running: the deployment may wait (its command said not now) or be held. So a
  deployment says whether the machine runs a target: in place, waiting and why in its
  command's words, or still wanting an earlier commit. The reason alone is said apart
  from the output when the command reports one as such (`reason`), so a reader shows it
  without picking it out of what the command printed. Waiting because the command said
  not now is as it should be, and is said; held or failed wants a look, and so does one
  still wanting an earlier admitted commit once a machine should have asked. A deployment
  the configuration no longer declares stops being told what it wants, and is left out.
  The machine's status also lists its deployments as they are, whatever repository each
  is of, since that is what another machine asks it for (Where one change stands).
- **What a check found, in its own words.** What a measurement's numbers mean is the
  check's to say, not provable's or the monitor's. A check declares a variable
  (`summary`) naming a file it may write one line to; provable records the line whatever
  the outcome (a failure or "not now" says why in its numbers as much as a pass), cut
  short, without control characters, and never when it holds marked data, and status
  passes it on. It is not part of the check's key: it says what was seen.
- **What a pass wrote that nobody read.** The log of a step that passed is not opened, so
  what it writes to its standard error on a pass lasts: a comparison that printed fifty
  warnings at every run passed hourly, unseen. The cost is paid later, when the step does
  fail and its reason is among lines that were always there. Standard error alone is no
  signal, since a build tool writes its progress there, so it is a prediction a step
  makes: a check declares that it writes nothing there (`silent`), and a deployment's
  verify command, short and of the deployment's own, is held to it without declaring.
  provable gives such a command a pipe, copies what comes through to the log and records
  how much there was, how it began and a digest of the whole. A pass that wrote any is a
  **notice**: said by status, in no level, so a noisy step does not make a machine look
  unwell. The same words from run after run are one notice with a count, by the digest;
  a run that writes none ends it. There is nothing to acknowledge: the command is made to
  say nothing there, or the check stops declaring it. A step that fails is not noticed
  for it, since there its standard error is what it has to say. Not built: the same for a
  service's health command, whose output is kept only when it fails.

### Where one change stands, and a board of many

A change makes things due, and each due thing moves through the same stages: its checks
are proved, on each system the target asks; a gate admits the commit; the channel names
it; the repositories that take it do so through their own gates; the machines that
deploy it run it. At each stage it is done, waits on something that can be named, or is held
for a reason. Every one of those facts was recorded, and each was read by a different
command (`evidence`, `taken`, `status`, a deployment's own status), so "did my change get
there, and if not what is it waiting on" was four questions and a comparison by hand.

`provable show change` reads them together for one commit and answers in those five
stages, and `--wait` stays with a change that waits until it is done or held. It is the
view an operator follows a change to completion with. `provable show board` is the same
reading for the newest changes, written as one page: a row a change, a column a stage. It
is a file provable writes and nothing serves: no script and nothing loaded, so it is as
true as the moment it was written and says that moment. A page that stays current
(written again as records change, or served) is not built.

Two things had to be true first. The gate kept what it waited for in the admission
(`waited`): how long a commit took to be admitted, and for which machine, was printed and
kept nowhere. And what another machine deploys is in no record this machine has, so it is
asked: `--machine HOST` reads that machine's own `provable status --json` over `ssh`, the
way a root request reaches a machine's root service, and takes it as that machine's word.
That is a pull by whoever asks, with no new record and no new key. It does not serve a
machine that cannot be reached so: for that, a machine would share a signed note of where
a change stands there, beside the passes it shares, as it does when it takes a request
for a build. Not built.

A machine often runs a commit it never named. Its deployment asks a configuration
repository's channel, and that repository took the commit: what the machine wants is a
commit of the configuration, and which commit of ours that brings is in the lock file at
it. So a deployment that wants another repository's commit is read through that lock, in a
checkout of the repository on the machine that asks: the commit of ours it locks, or the
move of our channel it locks, which names one. It then stands as a deployment of ours
does, and says what it came through. Where no checkout here has the commit it wants, what
it brings is not known, and that is said.

Not seeing is two answers, and they are kept apart. *Not seen*: everything asked answered,
and none of it says anything of this commit. *Could not look*: something asked gave no
answer (a machine not reached, a repository not fetched), and why. The first is a fact
about the change; the second is one about the looking, so a change with a part that could
not be looked at is never said to stand done. `--wait` looks again at both a change that
waits and one it could not look at, and says as it goes when what it sees changes, so a
look that keeps failing is seen while it fails and not taken for a change that is late.

A take's record is in the repository that took, on the machine where the take ran, and a
held take was pushed nowhere: so what a repository made of a commit could be seen only
from that machine. A take now also says how it ended on a ref of the repository's own
(`refs/provable/taken/<input>`), where its channel is published, as the publisher says
what it admitted on its channel: the taker's word, in the taker's repository, with
the taker's visibility, and needing no access to what it takes. What is said is
small (about a kilobyte a take) and holds commits and the names of checks only. A take's
own record also holds what was said of it and what the input's commits claim; those are a
machine's words and another project's, and a public repository that takes a private one
would publish the private one's commit subjects with them. So they are not said there.
`show change --taker` reads a repository's word for a commit from that ref.

Who takes a repository is said by the machine, not by the repository taken. The
relation is declared, once, where it is true: a repository that takes names the channel
as an input in its own flake and lock. But the repository taken cannot list its
takers in its own flake without publishing them, and a public tool's takers are
often private; and a taker's own word for its key is as writable as its ref. So the
list a reader uses is the machine's: its file (`takers` of `provable/machine.json`) names
each repository that takes one, and the keys that sign its word, and `show change`
asks those with nobody naming them. Whoever asks may still name others (`--taker`). Not
built: gathering the list from the takers' locks, so that it is not written twice.

What is said on a taken ref is read only when one of the keys the
reader gives signed it (`--signed-by`): whoever can push to a repository can write the
ref, and only who holds its channel's key can sign what is on it. A key the machine's file
names for the repository is asked for the same way, and stands over what is remembered.
With no key given by either, the key is remembered: the one that signed the repository's newest signed word the first time
it was read, kept in the reader's state folder, and from then on the only key whose word
is read. That is trust on first use, as a host's key is taken the first time one connects
to it: whoever writes the ref before the first reading is believed, and nobody after. A
repository's own declaration of its keys would be no better, being as writable as the ref;
a key given by the reader, or pinned in the reader's own configuration, is the stronger
form and stands over what is remembered.

### Explain from records

Explain works from records alone, never from the earlier pass's inputs in the Nix store:
those may be collected, or the pass may come from another machine. The first two points
are built; the rest are not.

- *A manifest per pass.* A pass names its inputs' manifest (each path, and for a file its
  SHA-256 and executable bit, for a link its target), stored once under its own hash
  (`manifests/<sha256>.json`), so passes of the same tree share it. Explain compares the
  earlier manifest with the current tree's. A pass holds no store path for explain:
  nothing has to outlive it for explain to work. A pass that names a manifest that is not stored is an
  error (`verdicts_unreadable`), not a quieter explanation.
- *The revision.* A pass records the source's commit and whether the tree differed from
  it; the step record names the commit it ran from (`output.source`), and a miss names the
  earlier pass's. Explain then gives both revisions and the changed files, so a person or
  an agent goes straight to `git diff <earlier> -- <files>`. When the earlier tree had
  uncommitted changes, its contents are in no commit, and explain says so: the files are
  named, their earlier contents are not available. The commit is evidence, never part of a
  key.
- *Units, not only files.* (Not built yet.) Where the producer's outputs say which package
  holds which files (Cargo's metadata, from the archive), explain maps changed files to
  packages, and a family member to the reason it ran: "`provable-cli` ran again: its binary changed,
  because `crates/provable_records/src/lib.rs` changed in package `provable-records`, on
  which it depends."
- *The shell.* (Not built yet.) A pass records its shell's packages, so "shell changed"
  names what changed ("rustc 1.90 → 1.91").
- (Not built yet.) The same manifest is the record of every other kind of content: a
  fetched source, a dataset pinned into the store, a dataset by reference (at the evidence level of its
  listing), a read's observation. Explain compares manifests whatever their origin. A
  check's outputs already have one, named in the pass: it is compared when outputs made
  again differ from the pass's.

A family member's item in the key is the newest schema version (`provable.key.v9`,
`provable.pass.v11`); a pass of an earlier schema is neither reused nor compared with, but
for the one before (`provable.pass.v10`), which differs only by what a pass may lack and is
read as a pass that lacks it. A record type says which earlier versions it still reads
(`Schema::BEFORE`): only ones that differ by fields that may be absent, so that a change
of that kind does not make every machine run every check again, and does not need every
machine to change at once.

### Checks keyed by what they consume

One rule decides when any check runs again: **a check's key is the content of what it
consumes, and what it consumes is either source or another check's outputs.** Nothing else
selects work: no list of files per check written by hand, no tests chosen from a diff, no
matching by name. Each of those is either unsound (it reuses a pass whose inputs changed)
or shaped differently in every project.

Before this was built the rule held, but its unit was too coarse: `lib.cargo` gave
`compile` and `tests` the whole workspace as inputs, so any file reran every test.

**The design.**
- *Outputs.* (Built.) A check may declare `outputs`: a folder its command fills. After a
  pass, provable adds the folder to the Nix store; the store path is content-addressed, so
  the same bytes give the same path. The pass records it.
- *Consuming.* (Built.) A check may name another check's outputs. The consumer runs after
  the producer, and the producer's output store path is part of its key, so the key rule
  is unchanged: store paths holding everything the check reads. Identical outputs from a
  changed source reuse the consumer's pass (an early cutoff).
- *Families.* (Built.) A producer's outputs hold items; a consuming check
  then stands for one step per item, named `<check>.<item>`, each keyed by its own item
  and data. A target that requires the check requires every member at that commit.
- *Data.* (Built, by variable.) What an item reads at run time beyond its own bytes is
  declared once and becomes part of that item's key. A name left out is absent when the
  item runs, so what needs it fails.
- *Explain* follows the chain: a member ran again because its item changed, because the
  producer's inputs changed, in these files.
- *The gate* still runs nothing: the producer's pass at the commit lists its outputs, from
  which the members' keys follow, and their passes are read like any other.

**Outputs, as built.** The first slice:
- A check declares `outputs = "OUT";`, an upper-case variable. provable sets it to a new,
  empty folder in the scratch folder, outside the working directory, so nothing of the
  inputs or of an earlier run is in it. The variable is a key field: the command can see
  it, and a pass under the key has outputs.
- When the command passes, the folder is added to the store as `<check>-outputs` (`nix
  store add`), held by a root of its own, and its manifest stored; then the pass is
  written, naming the store path and the manifest. Each of those that fails is the
  step's cause (`outputs_missing`, `outputs_not_stored`, `outputs_unrooted`,
  `outputs_unreadable`) and there is no pass: a pass never names outputs nothing holds.
- A hit holds the pass's outputs again and names them in its step record, so every step
  of a check with outputs says which outputs stand, made or reused.
- A check holds its latest outputs only, in one root per check and flake. When it makes
  or reuses other outputs, the ones it held are let go and deleted from the store at
  once, and the step names them (`output.outputs.released`). So a check that builds
  keeps one set of outputs, not one for every edit. Outputs unused for 7 days are let go
  and deleted the same way (see Resources and cleanup). Outputs another flake's root
  still holds are kept by Nix, and the step says they were not deleted.
- A pass whose outputs the store no longer has still stands, for `provable prove` as for
  the gate: its step is `Reused` and names the outputs without holding them
  (`"held": false`). A check that consumes them is keyed by what the pass names, so its
  own pass is found without the bytes. The producer runs to make them again only when
  they are needed: a check that consumes them may run (it has no pass, or a check it
  consumes from may run, or it is itself to make outputs again), or the producer is named
  on the command line, or the run is of a target whose channel offers them on this system.
  A target requires that its checks passed and not that what they made is here, so to be
  required is not to be needed. The producer then says so (`ran: the outputs of its pass
  are needed and are no longer in the store`). This is decided from records before any
  step runs. A consumer that runs and finds outputs missing all the same fails
  (`consumed_gone`).
- The pass under a key is created once. When outputs made again have another store path
  (a build that does not repeat byte for byte), the step holds what it made and records
  how they differ from the pass's, file by file from the two manifests
  (`output.outputs.differs_from_pass`). The pass is kept, and what its outputs are from
  that run on is recorded beside it (`remade/<key>/<run>.json`; the newest counts): every
  reader of the pass, the gate among them, then finds outputs the store has. Without that
  record such a pass named a path that was gone for good, and no run could mend it
  (time-to-explain case 23). A check that consumes the outputs is keyed by their path, so
  it runs again: it had consumed other bytes.
- A run that only tries a pass again (`--recheck`, or a contradicted pass) does not
  replace the pass's outputs while the store has them: what it made instead is named in
  the step (`output.outputs.made_again`) and left for the store to collect.
- `provable run` gives the command the same empty folder and adds nothing to the store.

Measured on Nix 2.35: `nix store delete` refused a path a root held, naming the root;
deleted it 0.27 s after the root was removed (20 MiB); and succeeded on a path already
gone. `nix store add` gave one path for the same folder added twice with
different file times; a link made by `nix build --out-link` on that path is reported by
`nix-store --query --roots`; and once the path is deleted, rooting it fails ("there is no
substituter that can build it"), which is how a hit learns the outputs are gone.

**Consuming, as built.** The second slice:
- A check declares `consumes = { OBJECTS = "compile"; };`: each upper-case variable is set
  to the store path of the named check's outputs. They stay in the store, read-only, beside
  the check's own `inputs`; nothing is copied or joined. So the key binds two kinds of
  store path, the inputs and each consumed outputs, where the design above said one.
- Checks run each after the checks it consumes from, and otherwise what observes the
  commit's claims first (A change says what it is), then what failed last,
  then the one with the most work after it, then the quickest, then by name. Naming a check on the
  command line brings those checks with it. A check that consumes from an undeclared
  check, from one without `outputs`, or from itself through others is refused before
  anything runs.
- The consumer takes the outputs its producer's step holds in the same run, made or
  reused, and its record names that step (`output.consumes`). When the producer did not
  pass, the consumer does not start (`producer_not_passed`).
- The key holds, for each variable, the producer's name and its outputs' store path and
  manifest. A miss on them names the variable, the producer and the files that differ
  between the two outputs, from the manifests (`output.reuse.consumed`); why the
  producer made other outputs is in the producer's own step.
- A consumer that writes beside what it reads lists the variable in `copies`, and is given
  a writable copy in its scratch folder; whether it takes one is a key field.
- The gate and `provable run` run nothing: they compute the producer's key at the commit,
  read its pass, and take the outputs the pass names. A producer with no pass leaves the
  consumer's key unknown, and the gate says so.

Measured on Nix 2.35: a consumer cannot write to the outputs it is given (`touch` fails),
and a file changed in the producer's source that its outputs do not carry gave the same
outputs store path, so the consumer's pass was reused.

**Families, as built.** The third slice:
- A check declares `each = { BINARY = "compile"; };`, one variable and one producer. The
  items are the entries at the top of the producer's outputs, read from the outputs'
  manifest: nobody lists them, and there is no manifest file of items for a producer to
  write, where the design above said there might be.
- Each item is one step, `<check>.<item>`, with a record, a log and a pass of its own, in
  name order after the producer. A member's key binds the item's own manifest (the hash of
  its files, relative to the item) and never the store path of the outputs that hold it,
  so a member whose item is the same keeps its pass when another item changed. This is
  the one key field that is content by hash and not a store path.
- The variable is set to a writable copy of the item, alone in a folder of the scratch
  folder, so a member cannot read another member's item beside its own.
- A miss on the item names it and the files in it that differ (`output.reuse.item`). An
  item that is one file is listed as `.`.
- A family never passes with no member: outputs that hold nothing, an item whose name
  cannot name a step, or a member named as a declared check is, leave one failed step
  under the family's own name. When the producer did not pass, the family is one step
  that did not start.
- `provable prove <check>.<item>` runs one member and the producer; `provable run` takes
  one member by that name.
- The gate reads the producer's pass at the commit, lists the items from its outputs'
  manifest, and requires each member's pass; the admission names each member.
- Nothing may consume a family's outputs yet: each member would have its own.
- What one member reads is declared by the item's name: `members.<item>.env`, variables
  that member is given beside the family's own (`env`, which any check may declare). They
  are key fields, and a value names what is read by its store path: a member runs again
  when its own dataset is another, and no other member does. A miss names the variable and
  both values (`output.reuse.env`).
  - *Resolved in one place*, where a member is made from its family, so a run, the gate and
    `provable run` cannot disagree.
  - *Fetched when that member runs*, and not to know its key: a member reused, and the gate,
    fetch nothing, and running one member does not fetch what another reads.
  - *Held* by a root folder of the member's own, as a shell holds what it names: a dataset
    moved from a shell to a member is otherwise the next collection's, and tens of
    gigabytes to fetch again.
  - *One value each.* A variable that provable, the shell, the family and the member would
    set twice is refused, and so is a declaration for an item the outputs do not hold: a
    test renamed cannot lose what it reads without a word.
  - *What provable cannot see:* a test that finds its variable unset and returns has passed,
    having tested nothing. A project's tests must fail instead, and a variable for the
    whole family (`env`) is where it tells them that they run as a check.
  - `inputs` and `shell` stay the family's: a file a member alone reads is given by a
    variable, as a dataset is.

**For Cargo** (built), `lib.cargo` makes `compile` the producer and `tests` the family:
- `compile` builds the test binaries and outputs one folder for each: the binary and what
  its package built beside it (its other binaries, its build script's output) at their
  places in the target folder, nextest's list cut down to that binary, and Cargo's
  description of the workspace. The folders are the family's members; nobody declares
  them. A folder's name is nextest's id for the binary with `::` written `.` and `/`
  written `-`, since an item's name is a step's name.
- `tests.<binary>` runs that binary alone with nextest (`--binaries-metadata`,
  `--target-dir-remap` to its folder, `--workspace-remap` to its working directory), keyed
  by the folder's content and the family's `data`.
- `data` is what the tests read when they run, laid out as the workspace is, one set for
  the whole family: a change to it runs every binary again. `env` and `members` are the
  tests' variables, all binaries' and one binary's, in `tests` and in each family set
  apart (one declaration for both: a binary's tests on the processor run again for data
  only its graphics tests read, which is more than is needed and never less).
- Not used: nextest's archive. Its file is not stable (see Probed), and the binaries are
  taken from the target folder directly, which needs no unpacking. Not tried: a package
  whose tests need a binary of another package, or a shared library the build links.

**Measured on provable** (six test binaries): a first run of every member takes 23 s, of
which `tests.provable-cli` is 20 s. After an edit to one crate's tests only that crate's
member ran (1.2 s) and the other five were reused. A run that reuses everything takes
1.4 s for the nine steps.

**Measured.** Rust test binaries are not stable under edits that change no behaviour: a
comment added to `provable_records`, at its top or at its end, changed every test binary
that depends on it, and left `provable_supervise`'s, which does not, byte for byte the
same. So the cutoff falls along the crate graph, derived from the build rather than
declared: an edit reruns the binaries whose crates depend on what changed, and an edit to
data reruns only the binaries that declare it.

**A binary is of its source alone** (built). Two things beside the source changed a test
binary, and every test in it ran again for nothing:
- *What the slot built before.* Built incrementally, the same source gave other bytes
  after a different history: on `provable-cli`'s test binary a doc comment reworded, the
  edit undone, and a function added then removed each gave a new binary, the last two of
  the very source committed. Built whole, all four gave one. So `lib.cargo`'s building
  checks build with `CARGO_INCREMENTAL=0` unless a flake says `incremental = true`. The
  cost is the edited crate's whole compile: a one-line edit to `provable-cli` rebuilt its
  tests in 9.5 s in place of 1.9 s. A person's own builds in the shell stay incremental.
- *Where the slot is.* A slot is a folder of its own for each checkout and shell, and its
  path was in the binary (133 strings naming the target folder in `provable-cli`'s) and in
  what `compile` says of it (`binaries.json`, `cargo.json`), all of which key a test. The
  checks give rustc `--remap-path-prefix` for the working tree and the target folder, to
  `/provable/source` and `/provable/target`, through a rustc wrapper of theirs
  (`RUSTC_WRAPPER`) that adds them after whatever flags Cargo gives, from `RUSTFLAGS` or
  any configuration (a flag added to `build.rustflags` instead was lost where a
  configuration set `target.<triple>.rustflags`, which Cargo takes in its place), and runs
  a wrapper the shell names in turn; build without debug information, which on macOS names
  each object file in the slot; and `compile` writes the two descriptions at the same
  fixed paths, nextest being told where each really is when it runs. Two slots of one
  source then make the same binary, byte for byte, and its tests have the same keys: what
  a store of passes shared by checkouts needs.
- *A path taken in as text.* A crate may take a folder of the slot in as text when it
  compiles (`env!("CARGO_MANIFEST_DIR")`), which no remap reaches, and changing it would
  make such a test read from a folder that is not there. On Linux, the checks build where
  bubblewrap shows the slot's folders at the fixed paths themselves, so no path of a slot
  is in anything they build. On macOS, which cannot show a folder at another path,
  `compile` looks for the slot's folders in each binary it lays out, and says of one that
  names them, in its log and as an event (`names_slot`, with the binary and the path),
  that its tests are of this checkout: another checkout's build of the same source gives
  them other keys. Reading the folder at run time (`std::env::var`) takes the binary out.

What still changes a binary changes it as it should, at a cost said here:
- An edit that moves lines of compiled code changes the binary, since a panic says its
  line: the binary does change, and the cutoff is the crate graph as above.
- A check's binary has no debug information, so a backtrace names functions but not lines;
  a panic's message still names its file and line.

**Probed** (nextest on macOS, a two-crate workspace and provable itself):
- The archive file is not stable: the same binaries archived two seconds apart gave
  different bytes (the archive holds times). So the key is each binary's bytes, never the
  archive's, and the producer's outputs are the unpacked files.
- One binary runs alone from the archive, with neither the workspace nor the target
  folder present: provable's `provable-records` binary extracted and ran its 5 tests in
  0.17 s. Archiving provable's six binaries from a built target took 1.75 s (5 MiB).
- `--workspace-remap` sets `CARGO_MANIFEST_DIR` at run time, and the working directory,
  to the package's folder in the copy, so a test that reads the variable at run time
  reads the copy's data.
- `env!("CARGO_MANIFEST_DIR")` keeps the compile's path: with the compile's tree present a
  test read the original file through it, and with it gone it read nothing.

**What it does not do.** When the crate under test changes, its tests run again, and that
is correct. In provable, `provable_cli` depends on every other crate and holds the
real-Nix tests that take 11 to 14 s, so for most code edits the loop is bounded by how fast
those tests are, not by reuse. Making them faster is separate work. Measured: their checks
take under a second; each evaluation of a fixture flake that locks nixpkgs as a store
path (`path:/nix/store/…`) takes about 2.3 s against 0.33 s unlocked, because Nix hashes
all of nixpkgs to check the lock. A locked GitHub revision is as fast, but only from the
caller's fetcher cache, which a check's own `HOME` does not have, so it is not a fix.

**Open questions.**
- *A path compiled in.* A test that reads through `env!("CARGO_MANIFEST_DIR")` reaches the
  kept tree, which holds the whole workspace, and so escapes its declared data (probed
  above, and seen: provable's own tests found the Nix helpers that way until they were
  changed). Tests read the variable at run time instead, as provable's now do.
  Whether provable can also deny reads of the kept tree (Landlock on Linux, a sandbox
  profile on macOS), so that an escape fails rather than passes, is not settled.
- *The record.* Consumed outputs are named in the key, so explain says which. Whether the
  same field should let a check name a derivation input such as crane's `cargoArtifacts`
  (see Per-crate builds) is not settled.
- *Granularity.* A binary per family member is the unit Cargo gives without declaration;
  a test inside a binary is finer, but its inputs are no different from its binary's, so
  it would add steps without adding reuse.
- *Outputs that are not reproducible.* A pass names the outputs of its first run. After
  they are deleted, a producer that does not make the same bytes again never has the
  pass's outputs in the store. While its consumers have passes nothing runs. A consumer
  that then changes is keyed by the outputs made now, so it passes under a key the gate,
  which derives the pass's outputs, does not find; and the next `provable prove` makes
  the outputs and runs that consumer again. Whether to refuse such a producer, or to
  record the remade outputs so the gate can follow them, is not settled.
- *Size.* A check holds one set of outputs, and a family member one each, counted toward
  the cache budget with the slots (see Resources and cleanup). Switching between two
  branches makes the outputs again whenever a consumer has to run, which a warm build
  folder makes quick; keeping more than the latest set was left out for that reason.
- *Two runs at once.* A run that makes new outputs deletes the earlier ones, which another
  run in the same checkout may be reading. So a run whose checks make or read outputs
  holds the checkout's lock (`<cache>/locks/run-<flake hash>`) to its end; a second such
  run waits, says which run it waits for, and records how long
  (`output.waited_for_run_seconds`). It then finds the first run's passes and reuses
  them. Runs in other checkouts, and runs without outputs, do not wait. `provable run`
  takes no lock, so a check that lets go of outputs can still take them from under a
  command started with it.
- *Item names.* An item's name is a step's name, so `b::data`, a binary id nextest gives,
  cannot be one as it is; `lib.cargo` would have to rename such binaries.
- *A member that is gone.* When an item leaves the outputs, its member has no step and
  the gate no longer requires it. Its earlier passes stay as records.

### Assets outside the repository

A check may verify something the repository does not hold: a model, a dataset, a schema in
a registry, what a deployment serves. The key rule covers it without a special case, in one
of three shapes. The first question is whether the commit fixes the asset's content
(pinned) or not (observed); a pinned asset is then either copied into the store or left
where it is. Nix evaluation is pure, so the flake can always declare how an asset is
reached, but it can hold the asset's value only when the value is pinned.

| Shape | Content fixed by the commit | In the key as | Reused while |
|---|---|---|---|
| Pinned into the store | Yes | Its store path | The pin and its recipe are unchanged |
| Pinned by reference | Yes | The declared hash | The hash is unchanged |
| Observed | No | What a read saw | What is seen is unchanged |

**Pinned into the store: the default.** The flake holds the asset's hash and Nix fetches it
like any source; the fetched path is part of the check's inputs, so it is part of the key.

```nix
provable.checks.${system}.model = {
  shell = self.devShells.${system}.default;
  inputs = pkgs.fetchurl { url = "https://assets.example/model-v3.bin"; hash = "sha256-…"; };
  command = [ "validate-model" ];
};
```

- An asset that changes at its source fails the fetch on its hash; it never passes against
  content the commit did not name.
- A new version is a commit that changes the hash, so the gate's judgement of a commit covers
  its assets. A command could refresh the pins as `nix flake update` refreshes
  `flake.lock`: read the asset, write its hash, leave the commit to the person.
- An asset declared as a package (`packages.<system>.dataset`, or a derivation that cleans
  or converts a pinned download) is the same shape: whether it reaches a check through its
  inputs, its shell or its command, the check gets a store path. Declare it inline when
  only one check uses it, and as a package when others do: it is then built once, shared
  through the binary cache, and may be listed in `provable.builds` to be locked and held.
- This needs no new mechanism (a check's inputs may be any derivation), but no test covers
  a fetched asset yet.

**Pinned by reference: the store cannot hold it** (not built yet). An asset too large for
the store (a 200 GB dataset) or not allowed into a binary cache stays where it is. The
flake names it and its hash; the content never passes through Nix:

```nix
provable.checks.${system}.train = {
  shell = self.devShells.${system}.default;
  inputs = source;
  references.corpus = {
    url = "https://data.example/corpus-2026-10.tar";
    hash = "sha256-…";
    authority = "data-reader";   # a named credential, if it needs one (see Trust)
  };
  command = [ "train" "--smoke" ];
};
```

- Each reference's name, location and hash are key fields, so a new version is a commit
  that changes the hash, and the gate treats the asset as pinned.
- The check reads the asset in place and must read exactly the named content. provable
  cannot see what a command read, so it offers the means and records whether they were
  used: it gives the command each reference (location, hash) and a reader that streams
  the content and fails the check when the bytes do not match the hash. A check that
  reads by its own route says so, and its record says the hash was not verified by
  provable.
- Nothing holds it: provable cannot root it or copy it to a cache. Whether that version
  stays available rests on the storage (an immutable or versioned object), and the
  record names the location so a missing asset is explained as missing, not as a
  failed check.
- *Open:* verifying means reading every byte. A digest the storage itself keeps (an
  object's checksum or version id) would be cheaper but makes the storage the witness; if
  allowed, the record says which kind of evidence stood behind the read.

**Observed: the asset is live state** (not built yet). The flake declares how to look, not
what will be found:

```nix
provable.reads.${system}.served = {
  command = [ "fetch-manifest" "https://app.example/manifest.json" ];
  authority = "app-reader";   # a named credential, if it needs one (see Trust)
  outputs = "out";
};
provable.checks.${system}.manifest = {
  inputs = { read = "served"; };   # the read's outputs
  command = [ "check-manifest" ];
};
```

- A read is a step of kind `read`. It runs every time, since its work is to look now, and
  is never `Reused`. Its outputs are added to the store and its record says what was seen
  and when.
- A check consuming a read is keyed by what was seen, as in Checks keyed by what they
  consume: an unchanged resource reuses the check's pass, a changed one runs it again and
  explain names the read.
- A resource that cannot be observed as content (no digest, too large to fetch) leaves
  its checks unkeyable: each runs fresh, and the record says why.
- A pass now stands on an observation, not only on a commit. The gate names the
  observation and its time, and a target may require one no older than a stated age. This
  is what qualify needs: proving a deployment means looking at it.

Pin what should change with the code (fixtures, models, datasets, schemas), into the store
by default and by reference when the store cannot hold it; observe only what is live
(deployments, services the project does not control).

### Which provable ran a check

A project pins provable as a flake input and runs that pinned, prebuilt command; its own
code never rebuilds provable. After `nix flake update provable`, the new one may run
checks differently (a changed environment rule, for example), so a pass says which
provable made it and the key says under which rules.

- Every pass records the path of the provable executable that ran it (its store path,
  when installed from one), as evidence.
- The key holds a runner contract version: a number provable raises only when something a
  check can observe changes (its environment, its working directory, how its command is
  found, where it may write). Keying on the binary itself would void every pass on every rebuild of provable;
  keying on the contract follows the rule that a key holds what can change the result.
  Explain names `runner` when it differs.

### Sampling a run, and when to look

Explain answers "why did it end this way", after the end. An agent waiting on a step needs
the same evidence before the end: what has happened so far, whether that is what it was
waiting for, and whether waiting longer is likely to tell it anything. Ad hoc shell loops
answer this badly, in two ways that are each a loss of information. A loop that pipes its
output through `tail` shows nothing until the process exits, so a change of state that
happened early is seen late (time to explain, case 26). A loop that matches text reads
what was never meant as a signal, a key in a JSON document for a state, and stops early or
never (case 27). And a step that is slow looks like one that is stuck until its timeout
(case 24). The answer is the same as for everything else here: the evidence is recorded,
and reading it is a recorded operation of its own.

The rules a change here is held to, each argued below:

- **A command's output means nothing to provable.** The log is what the command printed,
  and no line of it is an event, a state or a signal. What changed is said on a channel
  made for saying it.
- **One writer, one order.** Only provable writes a step's events. Each says when it
  happened and how much of the log there was then, so the events and the output are one
  account in one order, kept as two files.
- **An event is typed where it is made.** A program sends a value of a type of its own;
  nobody builds one out of text.
- **Silence is never the signal.** A step in which nothing happened says so: one that was
  reused, one that waits for a lock, a run whose process died. A reader is not left to
  read an absence.
- **A reader is told first what it is reading.** The run chosen for it and the step's state
  there come before anything it asked for.
- **Looking is recorded and changes nothing.** Every sample says what it read, so how well
  a step was watched is judged from records alone; and nothing is scored where there was
  nothing to watch.
- **What happened, what was looked at, and when to look stay apart.** The command writes
  the first, a sample the second, the history of earlier runs the third. Sampling never
  steers the command.

**Events: a record of their own, that only provable writes.** A step's events are in
`runs/<run>/events/<check>.jsonl`, one to a line: an object with a `kind` that names what
changed (`{"kind": "progress", "done": 3, "of": 10}`), when it happened, how many bytes
the step's log held then, and who said it (`provable`, or the step's `command`). The log
beside it is the command's output and nothing else.

The first version marked events as lines of the command's own output, so that one file
held everything in one order. That made every line a command printed a possible signal,
and it failed in the ways such channels do: a program's output to a file is buffered, so
an event sat unwritten until the buffer filled, which is the lateness sampling is there to
remove; a wrapper that captures its children's output (a test runner) never passed the
line on; nothing gave an event a time; and whatever could print could say an event. Other
systems that put commands in a child's output have moved them out of it for the last
reason. An event now has its place in the output by a number, the log's size when it
happened, and the output carries no mark.

**The channel a command sends on.** A check's command is given one variable,
`PROVABLE_EVENTS`: a file in its scratch folder that it adds a line to for each event, and
that provable follows while the command runs, recording what arrives. A file, and not a
socket or a pipe, because nothing has to be listening: a send never waits and never hangs,
a program that outlives what started it keeps its channel, and a reader that starts late
reads from where it left off. That is what a task outside a check needs too (a
deployment's command, a service), and the sender is the same there: it knows a channel in
a variable, and nothing of what follows it.

The sender says when the event happened, by its own clock, and how much it had printed by
then. provable tells it which file the step's log is (beside the channel, by device and
file number); a sender whose standard output is that file flushes what it has buffered and
reads the file's size, which places the event exactly, with no acknowledgement and no
reader in step with it. A sender whose output is something else (a program a wrapper
captures) says no place, and provable puts the event where it finds it. provable takes the
sender's word only where it can be so: a time not after now, a place not past the log's
end.

**An event is a typed value.** A Rust program sends a value of a type of its own that
serializes to an object with a `kind` (`provable_events::emit`): an enum whose variants are
the kinds, with real types in them, says a task's events in one place, and nothing else
can be sent. The crate has no part of provable in it and does nothing where no channel is
given, so a program behaves the same run by hand.

An event is typed at both ends by sharing the type, and there is no schema beside it.
What a Rust sender makes from its enum has the right shape by construction, and what acts
on an event reads it back into the same type, which refuses what does not fit: the type
is the check, and a second account of it in a schema file would only have to be kept equal
to it. provable itself reads a command's events as they are and acts on none of their
fields, but for one kind it knows: a test's result (`provable_events::testing`), which the
test relay sends and the gate's answer reads into the same type, counting any that says it
is one and does not read as one.

A script's words are read into the same types. A command line is another way of writing a
value, and reading it into the type is what checks it: `provable_events::sender::<E>()` is
the whole of a program that takes a kind and its fields as arguments, reads them into a
project's own enum `E`, and sends the value, so a project's scripts have a typed sender in
one line of Rust and are refused, where they call it, a kind the type does not have, a
field it lacks, a value of the wrong type. Since the type says what each field is,
`done=3` is a number where the type wants one. `provable-event` does this for the kinds it
knows the type of (a test's result) and sends any other kind as the words say, with no
type to hold it to: that, and a reader in another language, are what a schema beside the
type would serve, and none is built.

**What cannot send its own.** Two things have no type of theirs to send, and each has a
small program that sends for it, in a package of their own that is no part of the
`provable` command (`provable.lib.eventTools`). A script has words: `provable-event KIND
NAME=TEXT NAME:=JSON …` builds the object from them and sends it, so nobody writes JSON to
a file by hand. A test runner reports each test's result in a format of its own:
`provable-nextest-events` runs the test command, reads what it reports, and sends each result
as a typed event; `provable.lib.cargo` runs every test binary under it. A reader is then
woken by a test that failed while the others still run, and the machine that answers a
gate elsewhere names the tests that failed from what the step said of each, where it used
to look for lines of a log that began with `FAIL`.

A check's command reaches these programs as it reaches any tool: from the shell the check
uses, or by its place in the store. provable puts nothing on a command's `PATH` and copies
nothing into its folders, and a check cannot run the `provable` it was started by: that
one may be a build in a checkout under the home folder, which a check does not read. The
package is built from the two event crates alone, in a workspace of their own, so
changing provable does not build it again.

provable says the step's own changes on the same record, so every check can be sampled
whether or not its command sends anything: `{"kind": "step", "check": …, "phase":
"started"}` as its command starts, and `{"kind": "step", "check": …, "phase": "ended",
"state": …, "seconds": …}` after everything the command sent, before the step's record. A
reader that sees the record has seen the end. Every step says its end, whether or not
anything ran.

A reused step says so. Reuse is the commonest end of a step, and before it said anything a
reused step left nothing to read: sampling one looked the same as watching a run in which
nothing happened, and a report of it gave zeros, which read as a step watched poorly (a
trial "measured" a reused check and was understood only afterwards). So a step that is
reused says `{"kind": "reused", "check": …, "pass": …, "run": …}`, naming the run whose
pass stands in for it, and then its end; it has events and no log, since no command ran.
A sample of it wakes on that word whatever it asked for, says first that nothing ran in
this run and where the evidence is, and offers that run's events as that run's and not this
one's. A report of it scores nothing and says why.

A wait says what it waits for. A wait for a lock is the silence that looks most like slow
work: a deployment held a service's turn and called a service command that asked for the
same turn, each waited for the other, and for ten minutes it looked like a slow deployment,
with nothing in its log, until someone sampled the processes (time to explain, case 29). So whoever takes a service's turn writes who it is in the lock's file, and one that
has to wait says, before it waits, whom it waits for: a check as a `wait` event among its
step's events, a service command on standard error, and `provable deploy status` as `turn` for a
deployment whose service another holds. A wait whose holder is itself, or one waiting on
it, is a deadlock that the records then say, rather than a process listing.

**A sample: a read aimed at what the reader wants to know.** `provable sample CHECK` reads
the newest run of a check, or `--run RUN`, while it runs or after it ends, and returns:

- whether the step is still running, or the state its record ended in;
- the events so far, each with its time and its place in the log, filtered by `--kind KIND` and
  `--after N` (events after the N-th, so a reader asks only for what is new to it);
- the log's last lines, `--lines N`, for what no event names.

A deployment's attempt is read the same way (`provable sample --deployment NAME deploy`,
or `verify`). An attempt is a run of one step in the deployment's own folder, laid out as
a check's run is, so nothing of the reader is the deployment's own: provable says what it
did around the command (the path fetched, the wait for the service's turn, whether it may
stop, stopped, started, healthy, gone back), the command is given the same channel for
its events, its output is the log, and a wait compares its silence with the attempts that
succeeded before. It is the first step that is not a check's to be read so: what the
reader needs of a step is a run that says what it is, a log, events and a record of its
end, and none of that is a check's alone. What stays a check's is when an earlier result
still stands (a pass, for the same inputs, always); a deployment's stands while the path
is the one wanted and nothing is pending, and a verify command's never does, since a
place can change. A build entry's step is read so too (`provable sample ENTRY`): Nix's
output is read as it is said, what the builders print is the log, and which derivation is
built where, what is fetched instead, and the push are events; an entry's result stands
while the binary cache holds its outputs, signed. So every command of provable's that
runs something runs steps of one shape, with one reader: a check, a build entry, a
deployment's attempt and its verify command differ in what they do and in when an earlier
result still stands, and in nothing a reader has to know.

A run on another machine is read there, by that machine's own `provable sample`
(`--machine HOST`, over `ssh`), and its answer is given back as it was made: the folders
named are that machine's, the sample is recorded beside the run it read, and a wait is
compared with that machine's own history. So there is one reader wherever a run is, and
nobody writes a remote loop. A machine that could not be asked is said to be that, with an
exit status of its own: it says nothing of the run.

Which run a reader means: each run says what it is before any step, in
`runs/<run>/run.json` (its process, the provable command that made it, the checks it means
to run). Without `--run`, a sample reads the newest run that is still running, means to run
the check, and is not a recheck started behind another run; that run may not have reached
the check yet, and then the sample reads no events and, with `--wait`, waits for them. Only
when no such run is running does it read the newest run that recorded anything of the check. Before
this, a reader that started `provable admit` and sampled the newest run read a recheck's
tests, which the admit had just stopped, and was told of a failure that was not its run's
(time to explain, case 30). It reads files and changes none. With `--wait SECONDS`, it returns as soon as an event it
selected is written, the step ends, or the run's process is gone with the step unfinished
(`gone`: a dead run is told from a slow one at once, not at the timeout), and otherwise when
the time is up: the reader is woken
by the information it asked for, at the rate it arrives, instead of by a timer.

A wait may begin before any run has the step: a reader started beside the run it means to
read. It then waits for a run to begin, and that part of the wait has no bound but the
reader's own time, because nothing recorded says how long a run takes to begin (a run says
what it is only once the flake is evaluated). What it has instead is what it can say: how
much of the wait went before a run (`run_awaited_ms`), and, when the time is up with none,
what was in the folder (nothing, no runs, or the newest run with its command and whether its
process lives, and the steps the newest runs mean to run), so that a wrong folder, a wrong
name and a run that never began are told apart from the message. A named run that is over
and never meant the step ends the wait at once. And because a reader that looks before its
run has said what it is reads an earlier run that has the step, a step that ended a minute
or more before the read says how long before, first.

A run says that it is beginning the moment its process starts on it
(`runs/<run>/beginning.json`), before it evaluates the flake, and says why it ended when it
ends with no report (`stopped.json`). So the wait before a run is short and mostly the
other kind: a run that is beginning is the run read, its step `not started`; a run that
ends while beginning ends the wait with its own error, which before only whoever started
it read; and one that has been beginning for more than twice the longest of the recorded
beginnings wakes the wait as any silence does. How long a beginning took is the time from
the one record to the other, kept for every run: the same measure a step's command has,
for the part of a run that had none. What stays unbounded is only a reader that starts
before the process it waits for does.

**Each part of a run has a measured length, and a wait is bounded by it.** That is the
rule the above follows, stated once: for every part a reader can wait on (a run beginning,
a step's command, a test, the silence between two lines or two events, a deployment's
attempt), a record says when it started and when it ended, the newest records of the same
part say what is normal, and a wait past that is woken with the comparison in words. A
part with no such records is a part whose delay can be neither explained when it is long
nor driven down when it is not. Parts that have none yet: a gate's wait for another
machine (it has a length and no history read back), the interval a machine looks at, and what a
shell hook takes.

Every sample is recorded create-only under `<state>/samples/<run>/<check>/`: when it was
taken, by which selector, how far into the log it read (bytes and events), and what it
returned. A sample record is what makes the quality of looking measurable, below. It holds
positions and counts, not a copy of what was returned: the events and the log are the
source, and a later reader replays a sample from them.

**What a reader can be held to** (`provable sample --report`). Because every event and
every sample says when, three measures come from records alone, after the fact:

- *Recall:* of the events a reader asked for, how many did its samples return? An event
  with no sample after it, before the step ended, was never seen.
- *Precision:* of the samples a reader took, how many returned something new? A run of
  empty samples is a reader asking more often than the work changes.
- *Staleness:* for each event seen, how long it waited to be: the time of the read that
  first returned it, less the event's own. While events had no times this could only be
  bounded, between the last read without the event and the first with it; an event that
  says when makes it a subtraction.

The output's lines still carry no times of their own; giving them times would mean
provable reads the command's output through a pipe instead of handing it the file, which
puts provable in the way of every byte a command prints and is not wanted for this. These
are measures of an agent's attention, as time to explain is a measure of the tool,
and they belong in the same place: a case in docs/time_to_explain.md is a staleness or a
recall that someone noticed by hand.

**When to look: the wake policy.** `--wait` wakes a reader when what it asked for arrives.
The other half is waking it when silence becomes informative. For a check provable has run
before, its recorded runs say what is ordinary: a quota request decided in about thirty
seconds, a first plan that registers resource providers in two or three minutes with no
output. While a step is inside its ordinary range, waking the reader costs its attention
and teaches it nothing. Past that range, the chance that the step is stuck rather than slow
rises, and a look (the log's tail, a probe of the far side) is likely to find out why
sooner than the timeout would. The reader is woken at the rate the information becomes
observable, and does not sit blocked when waiting less would have shown the problem.

What is ordinary is measured, per check, in the state folder a wait reads:

- *How long its command takes.* From the step records of its runs that ran the command and
  passed, the newest twenty. A reused step ran nothing and a failed one may be the hang a
  wait is there to notice, so neither counts.
- *How long its command goes without output.* The log's lines carry no times, and the
  command is handed the file, so provable times the silences itself while the command runs:
  it looks at the log's size a few times a second, by its metadata, and records the longest
  stretch without growth in the step (`output.quiet_seconds`).
- *How long its command goes between its events.* Events say when, so the longest stretch
  from one to the next (or from the command's start to the first, or the last to its end)
  is read from each run's events, where its command sent any. A command can print all the
  while and say that nothing has changed: a loop that asks a far side every second and
  prints what it was told is never quiet, and its last event was minutes ago.

A wait on a running step then ends on silence (`woke`: `silence`) when the command has run
longer than half again its longest recorded run and five seconds (`overdue`), has added
nothing to its log for twice its longest recorded silence (`quiet`), or has sent no event
for twice its longest recorded stretch between events (`eventless`), the last two no less
than ten seconds. How long it has run is from the step's own `started` event; how long it
has printed nothing is from the log file's time; how long since an event is from the last
one's own.

Where a step's command says when each of its tests starts and ends, a wait looks first at
the tests: one that started and has not ended is running, and one that has run past twice
the longest it took in the check's recorded runs (and no less than ten seconds) ends the
wait by name (`test_overdue`). A step's other tests go on while one hangs, so its log
grows and its events keep coming, and by the step's own measures it is not silent until
everything else has finished: a hung test in a step of seventy seconds was seen when the
step was overdue, past a hundred, and nothing said which test. Now it is seen about half a
minute after that test hangs, and named. A step that is stopped with tests still running
says which never finished, in its cause and in its answer to a gate elsewhere, beside the
ones that failed. A test seen for the first time has no run to be compared with, and is
left to the step's measures. These are fixed rules a reader can
check by hand, in place of the expected-cost comparison a longer history would allow
(the time lost if the step is stuck, times how likely that is now, against the cost of one
look); that is not built.

- **A reader woken once is not woken again at once.** Each earlier wake of the step, read
  from its sample records, doubles both thresholds.
- **With nothing to compare with, the wait is as it was**, and says so (`policy`: `none: no
  recorded run …`): it ends on what was asked for, the step's end, or its time. A check may
  later declare where to start (`expect.within = "10m"`, not an attribute yet); its recorded
  runs take over as they accumulate.
- **A reused step has no silence to judge**: it has said that nothing runs, and a wait ends
  on that.
- **Every wake is recorded with its reason**, what was observed, the threshold, and where
  the threshold came from in words (`wake`), and every wait records what it compared with
  (`policy`). The report judges each wake by what became of the step: one whose step then
  passed woke its reader for a step that was only slow, and its threshold was early; one
  whose step ended any other way, or has not ended, found what it was there to find.
- **History is per check and per state folder.** A check that has only ever passed
  elsewhere has none here, and the slow run that woke a reader early is part of what is
  normal for the next.

This keeps three things apart that ad hoc loops mix: what happened (the command's output,
and the events it sent and provable recorded), what was looked at (samples, written by provable for the reader),
and when to look (the wake policy, from the records of earlier runs). Sampling never steers
the command: a command that should poll faster near a transition does so from its own
events. The record of what happened is not changed by the act of looking at it.

## Builds

How a build is made, kept and judged. Built (see [docs/reference.md](reference.md)): `provable
build` (declared entries, the revision check, a local binary cache with read-back, the lock
per commit and system) and `provable admit --only-judge` (targets, judged at a commit from passes and the
cache, with an admission record and the lock). A build records which machine built each
derivation, from Nix's machine-readable log, and holds the newest lock's outputs from
garbage collection. Not yet built: the per-deployment stamp, caches that need credentials,
and reading passes made on other machines (the gate reads this machine's state folder).

`provable prove --builds` takes its snapshot by copying the source to the store once (`nix flake
prefetch` of the reference Nix resolves the directory to, so only tracked files), and both
evaluations read that copy. Nix may read a Git source in place without copying it, and the
second evaluation needs a real store path.

### One model: a snapshot, keyed by content

Every run, check or build, is of one subject, a commit or a snapshot of what is not yet
committed, taken once at its start (A run's subject). Evaluating it copies the source it
reads into the store, and everything after works from that copy, so editing the working
tree never disturbs a running check or build. Which of the two it is makes no second way of
building: a derivation depends on content, so a build made of a snapshot is the same build
once exactly that content is committed, found in the cache and not rebuilt.

The commit matters only at a gate. To admit commit C, the gate evaluates the flake at C
(`git+file:…?rev=C`) and looks up what that evaluation names: passes by their keys,
builds by their output paths. Whatever was made earlier from identical content counts,
from an uncommitted tree or not. Anything missing refuses, named; the gate builds and runs
nothing. The lock comes from that same evaluation.

### Entries

A flake declares what may be built and pushed, as it declares checks:
`provable.builds.<system>.<name> = <derivation>;`. Nothing else is built or pushed.

### No revision in a build

An entry is built from content alone, so a commit that changes nothing rebuilds nothing.
provable holds entries to this. A build evaluates the declared entries twice, at the commit
(`git+file:…?rev=C`, where `self.rev` is set) and as a plain path (`path:…`, with no
revision at all); an entry whose derivation differs between the two reads the revision,
and provable refuses it, naming it. That costs one extra evaluation.

What needs the commit reads it from a stamp. At lock time provable adds, per deployment, a
small store path holding the commit, the deployment's name and the lock, linking to that
deployment's revision-free closure. It is made in no time, and a deployment so describes
itself, as qualify ("everything that ran is the commit's") and the deploy rule ("a target
older than what the deployment runs is refused") need. Service definitions do not refer to
the stamp, so a commit that changes nothing restarts nothing.

```
flake (content only)  ──►  entries: revision-free closures   rebuilt only when content changes
                                │
provable at lock time ──►  a stamp per deployment: commit, lock, link to its closure
                                │
                           lock record: commit → stamps → store paths
```

### The cache holds a build's evidence

A build needs no pass of provable's own: an output path is its key, and the binary cache
is where its evidence lives. When the cache holds every output path an evaluation names,
the build is done in one evaluation and one batched query, with nothing built.

The cache itself answers, each time. Nix keeps a memory on each machine of which paths a
remote cache holds, by the cache's name; provable asks with that memory turned off, so a
cache that lost a path, or was emptied and made again under the same name, is not
believed to hold it, and a push to it is not skipped.

Where builds are fetched from is said by whoever fetches. A channel's record names what it
offers by store path, and once named, for each build, the cache its gate had read it at.
That address is one machine's own word for the cache: the spelling its credentials need,
a host only its network reaches. Published, it put one setup's address in a public
repository's refs, pointed a stranger who took the channel at a place they could not reach, and
meant a cache could not move without every record already published naming a dead one. So
the record names no cache, and a machine that deploys says where it fetches from
(`provable.deploy.<name>.binaryCache`); a path is the same path whichever cache holds it,
and its signature is what is trusted, not where it came from. A publisher that has an
address meant for those who take the channel, a public one say, declares it
(`provable.binaryCache.substituter`) and the record names that.

What does not compress is not compressed. Nix compresses what it pushes, on one
processor, and a build entry of a model's weights (ten gigabytes that shrink by almost
nothing) spent most of an hour there, to be undone again at every fetch. A flake names
such entries (`provable.binaryCache.uncompressed`) and they are pushed as they are. It is
said by the flake and not found out: whether something compresses is known to whoever
declares it, and trying is the cost. How everything else is compressed is the cache's
address to say, which is a machine's; that never compresses what the flake said does not.

A large file goes to an object store in parts. Such a store refuses a file over 5 GiB sent
as one request, and Nix sends each file as one unless told otherwise, so a model's weights
could never be pushed. `build` pushes to an `s3://` address with Nix's setting for it
(`multipart-upload`, in parts of 64 MiB), which Nix applies to files over 100 MiB. And what
Nix says of a push that failed is written to the step's log, not only to its record.

Otherwise provable builds what is missing, pushes it with `nix copy`, which skips what the
cache holds, and reads it back once: one batched query that every path of the closure is
there with a signature that verifies against the cache's public key, named in the
catalogue. That read-back is the evidence a push landed. A cache
several machines write to may already hold a path of the closure with another writer's
signatures only, which a push skips; a read-back that fails is therefore followed by the
key signing the closure where it lies and one more read-back, and the record says that
happened. Nothing repeats it: a later run
that finds the paths present has that as its evidence, and a deploy, which builds nothing,
finds a missing path as a failed fetch.

What provable writes is a record of the run (the entries, their output paths, the cache,
the read-back) and, at a commit, the lock: `provable.lock.v1`, one per commit, listing each
declared entry's store paths and the stamps. Locks are held from garbage collection (see
Resources and cleanup) and become per deployment when deployments are declared.

### Caches and keys

The first cache needs no credentials: a local folder (`file://`), which is also what the
tests use, signed with a key the tests make. A cache's folder and keys belong to a machine,
not to the project, so `build` and `gate` take where the cache is and the keys to read it
back with as flags (`--binary-cache`, `--public-key`) over what the flake declares, and a
machine names its default in one variable, `PROVABLE_BINARY_CACHE`: a Nix store URL. The
key that signs is never given so: the flake names who signs (`signAuthority`) and a
machine says how it has that authority, sealed, kept by a vault, or, with no hardware to
seal to, in a file it names as a route. A key in a URL or a flag had no name, left no
line on a record and could not be audited; one had by name has all three. The same holds
for a channel's key (`channelAuthority`).
provable keeps no configuration file, and changes nothing in Nix's own settings. Each
machine signs what it built with its own key; the flake lists the builders' public keys.

### Who is trusted with what, across machines

Several credentials stand between a commit and a machine that runs it. Each says one
thing, is held where that thing is done, and is useless for the others; none of them is a
general "may deploy".

| Credential | Held by | What it says or allows | With it alone, an attacker can |
|---|---|---|---|
| Cache read access | each machine that deploys, takes or gates | fetch what the cache holds | read the builds; change nothing |
| Cache write access | each machine that builds | add paths to the cache | add paths; none is used, since no build key signed them and no channel names them |
| Build key (a Nix signing key) | each machine that builds | "this machine built this path from this derivation" | sign a path of its choosing; it is installed only where a gate then admits it or a machine substitutes outside provable |
| Pass key (an ML-DSA-65 key the hardware holds) | each machine whose checks a gate elsewhere relies on | "this machine saw this check pass under this key" | have a gate that pins it admit a commit whose checks did not pass; the builds it offers are still only ones a build key signed |
| Approval key (an ML-DSA-65 key the hardware holds) | each person who may approve what a deployment holds | "act on exactly this", or "act on what is within these bounds, once confirmed", for a day or a week at most | have a deployment that pins it act on anything its command would do; nothing the command would not do, and nothing on a deployment that does not pin it. Made to ask for its holder's presence (`--presence`), it signs nothing without them: a process in their account cannot approve alone |
| Root approval key (the same kind, made to ask for presence) | each person who may act as root on a machine | "run exactly this command as root on this machine, once, before then", or "let this asker run what this declared scope names, until then" | nothing without its holder's touch; with it, that one command, or that scope for at most the machine's limit, on a machine that pins it |
| Channel key (an SSH key) | the machine that gates a target | "this target's gate admitted this commit, offering these paths" | move the channel to a record of its choosing, naming only paths a trusted build key signed; where consumers take the commit's own outputs from the channel (`channelSource`), also any source for them, whose modules they then evaluate and whose packages they build |
| Qualified key (an SSH key) | a deployment | "this deployment proved this path of that admitted commit" | declare an admitted commit proven for those who ask that deployment |
| Write access to the channel's Git remote | whoever may push there | carry the channel's commits and the source a record names | withhold a move or a source (a source is pinned by a hash in the signed record, so another cannot be put in its place), or offer an older signed commit to a machine that has not taken the channel before; a consumer goes only forward from what it last took, and takes nothing unsigned where `signedBy` is set |

So a consumer's two pins are the keys, not the places: the build keys its machine's Nix
trusts, and the channel or qualified keys its takes and deployments require. Cache and remote access
decide who may read and carry, never what is installed.

Access to a cache that asks for credentials is part of this model, not ambient: it is an
authority (see Trust), named, one for each machine, with reading apart from writing, so a
machine that only deploys cannot add to the cache and a machine that leaves is removed
alone. The flake names the authorities its cache needs (`readAuthority`, `writeAuthority`)
and a machine says how it has each (`--authority NAME=FILE`): a key file only its owner can
read, which is the one long-lived key the rules allow, a bootstrap key named in the
catalogue. `provable-trust` hands that file to the one `nix` call that reads the cache or
pushes to it, as its only credentials file, and starts every `nix` without what the
caller's environment or home folder holds for an object store; a build's record names the
authorities it used. A deployment has the cache's read key the same way, by name (`cacheAuthority`). So
nothing reaches a cache as whoever happens to run provable. Not built: an authority that
is minted for a short time rather than kept in a file, the broker, and the audit's events;
a use is a line on the step's record, not yet an event of its own.

### Declared authorities: the trust model follows from the code

Who may sign what is declared already: the routes, the pins (`signedBy`, `approvedBy`) and
what each key may do. What was left by hand was making each key and copying its public key
into every pin, which is where a pin goes stale or a key is trusted that nobody meant to.

- **One declaration per key.** The flake declares each authority
  (`provable.authorities.<name>`: the machine that holds it, its algorithm, whether it asks
  for its holder). Pins are read from the lock (`lib.pin`), never copied.
- **Made where it is held, locked beside the flake.** `provable authority sync` on the
  holder makes each missing key where the machine's routes keep it and writes its public
  key into `authorities.lock`, which is committed like `flake.lock`. A key already there is
  adopted, not remade. A key here that is not the lock's is drift: said by `status`, never
  re-pinned by itself, since putting another key in the lock is a trust decision.
- **A new key is trusted only when a trusted key says so.** A key new in the lock, or
  replaced, carries an endorsement: a signature by a key the lock already trusts to endorse
  (one that asks for its holder, so the endorsement is a person's touch, the prompt naming
  what is trusted). A target that requires its authorities has the gate check each against
  the parent's lock: an unendorsed key, or one endorsed by a key the parent did not trust,
  is refused. The first lock stands as committed: the one step a person takes by hand.
  Removing a key needs nothing; it only takes trust away.

A machine's routes are generated from the declarations (`lib.routes`): a hardware route
for each key it holds, where `sync` makes it. An activation may make the machine's missing
keys unattended (`sync --keys-only`), and no more: a machine that committed its own new key
would be deciding its own trust, so putting a key in the lock stays a commit that someone
endorses. Not built: carrying a key made on one machine to where its endorser is (today the
lock is written in a checkout on the holder, committed and pushed, and endorsed from the
endorser's checkout).

### Root on a machine, approved by its owner's presence

A machine that lets its owner's account act as root without asking (`NOPASSWD: ALL`)
gives root to every process that account runs, an agent's among them. The aim: nothing
becomes root on a machine but a command its owner approved, in person, by name, and the
one narrow rule provable's own switch needs (`provable-switch`), which switches only to what a
channel names.

- **The key.** An ML-DSA-65 key the owner's hardware holds that asks for its holder at each
  signature (built: `provable authority make-key --algorithm mldsa65 --presence`; on the
  Mac, the Secure Enclave asks for Touch ID, and the prompt is provable's, saying what is
  approved). The machine pins its public key in its own declaration
  (`provable.root.approvedBy`, a NixOS option), so the key file is the system's, not the
  account's.
- **The request names the act.** A request is the command's words, the machine, who asks
  (a person, or an agent's session), a nonce and an end, at most minutes after it is made.
  The owner's prompt shows the command; a signature over the request approves exactly
  that, once, there, until then. A signature over a random challenge (what sudo's PAM
  modules ask an SSH agent for) could not say what it approves, which is why sudo is not
  the way in.
- **The root service.** A small service of the system's (systemd on NixOS, launchd on a
  Mac) holds root and runs one approved request: it checks the signature against the
  pinned keys, that the request is for this machine, unexpired and its nonce unused, and
  runs the command, as systemd's `run0` runs one, not as a shell. It records the request,
  the approval and how the command ended, create-only, in its own records, which a person
  or `provable show evidence` reads.
- **Who asks.** The owner, from their machine (`provable root HOST -- COMMAND`), and an
  agent on the machine, whose request waits: it is put where the owner's machine sees it
  (the status a menu bar shows), and the owner approves it there or it lapses. Nothing
  waits in a process.
- **A grant for a while.** One touch may cover many requests: a grant of a scope the
  machine declares (its command patterns, reviewed where the machine's configuration is),
  to one asker or any, for no longer than the machine allows (a day at most). Each request
  it covers runs without a prompt and is recorded with the grant that authorized it. A
  scope is named, never "any command", since some commands are root by another name (a
  shell, `nix`, anything that runs what it is given); a machine that wants that declares it
  as a scope of its own, with a short limit.
- **Order.** The key that asks (built); the request, its signature and the service with
  its records, approvals, grants and revocations (built: `provable root`); the NixOS option
  (built: `nixosModules.root`); requests that wait, listed from the owner's machine (built:
  `provable root pending HOST`), and said where the owner looks: what that command found is
  left for the owner's machine's status, which asks no machine itself, so run at an
  interval it puts an agent's ask in the menu bar with the command that approves it
  (built). Not built: the machine telling the owner's at once (a hint), so a request need
  not wait for the next look. A machine then drops `NOPASSWD: ALL`, keeping
  `provable-switch`. Until then a
  machine's own configuration may take approval through sudo's PAM stack (a forwarded
  agent whose key asks for Touch ID), which asks for presence but cannot say for what.

### Passes shared between machines

A pass is made where its check ran, and a gate reads the passes in its own state folder.
That is enough while one machine runs every check a target requires. It stops being enough
when a target requires checks of two systems, each run on a machine of its own system, or
when more than one machine may gate: the machine that gates has to read a pass it did not
make.

So a target may pin the keys of the machines that may say a check passed (`passKeys`) and
name the authority a machine signs with (`passAuthority`). A gate then does two things
beyond judging. What it read from its own folder it shares: each pass, as a record
(`provable.shared_pass.v1`) that holds the pass byte for byte and the machine's signature
over its key and the hash of those bytes, written beside the builds, in the binary cache's
folder or object store, under `provable/passes/<key>.json`. And what it does not find in
its own folder it takes from there, when a pinned key signed it. Sharing happens at the
gate and not at the check: a check runs anywhere, offline and in a sandbox that hides the
hardware, and most passes are of trees no commit holds; the gate is where a pass starts to
matter to another machine, and it already reaches the cache and the hardware.

- **One store, read through.** The gate's records are its folder first and what is shared
  second, behind one interface, so everything it learns from a pass (a check's key, the
  outputs a check consumes, the members of a family, which the manifest of a producer's
  outputs names) it learns the same way from another machine's. A manifest is shared
  unsigned, since its name is the hash of its bytes. Nothing taken is written to the
  gate's own folder: each judgement says again which passes were another machine's, where
  they are shared and which key signed them.
- **Post-quantum from the start.** The signature is ML-DSA-65 by a key the hardware holds,
  the kind that co-signs a channel: a new signature has no reason to begin on an algorithm
  that is on its way out, so the list of pass keys has no migration to make, and the audit
  reports a key of another algorithm there as one that signs nothing.
- **A refusal, never a silent miss.** A shared pass that does not verify, that another key
  signed, or that is kept under another key than its own is said, as the reason the check
  is not met. Only an object that is not there reads as no pass.
- **What it costs to be wrong.** A pass key says a check passed; it moves no channel and
  signs no build. Whoever holds one can have a gate admit a commit whose checks did not
  pass, on the gate's own machine, whose channel key then signs the move. It is a smaller
  thing than a channel key and is listed beside it (Who is trusted with what).
- **No cloud library.** An object store is asked with a GET and a PUT that `curl` signs
  with the credentials of the authority the cache is read or written as, given on its
  standard input. A signature is checked by provable itself, in code that is part of it
  (ML-DSA-65, FIPS 204): which program a session has on its `PATH` decides nothing.

Shared passes are small records, one for each key a gate judged and one manifest for each
set of outputs; nothing removes them, as nothing removes a pass from a state folder.

It has run between two machines: a Mac gated provable and shared its eleven passes in an
object store, each signed by its Secure Enclave, and a NixOS machine, which cannot run a
check of the Mac's, gated the same commit on them from a fresh clone, building and running
nothing. That first run also moved the channel a second time for the one commit: the second
machine spelled the source's URL its own way and signed with its own key, and a channel
counted as naming a commit only when this machine's key had signed that exact record. A
channel now names a commit when keys the target pins signed the same admission, whoever
wrote it.

A machine is asked to run another system's checks as it is asked for a build. A target
may require a check of a system the gating machine is not; a gate told to wait
(`--wait`) that finds no pass for one, its own or shared, makes the same signed request
as for a build and looks again every few seconds for a pass under the key its own
evaluation names. The machine that answers (`provable.prove`) builds, runs the checks
the target requires of its system (`provable prove --target`), and judges the commit
without moving any channel (`provable admit --only-judge --no-channel`), which shares the passes it
read, signed as that machine. So a change is run on each kind of machine before any
machine deploys it, where before it was run on one kind and found wrong on the other
(time-to-explain cases 20 and 23). One wait's length covers passes and builds together.

The machine that was asked also answers. Its judging step says, signed and beside its
passes, what the commit does not meet on its system, or that nothing is unmet. The gate
that waits reads the answer each time it looks: one that names a check ends the wait for
that system at once, and the requirement repeats what that machine said. Before this, a
gate knew only that no pass had come, waited out its whole time, and someone had to read
the other machine's files to learn why (time-to-explain case 24). The judging step never
waits itself: the gate that publishes is the one that waits.

And it says when it starts. An answer comes at the end, so until then a machine at work,
a machine that stopped, and no machine at all said the same nothing. The machine asked now
says, signed and in the same place, that it has taken the request, before it builds
anything; the gate that waits says so when it sees it, and a wait that ends with no answer
says which silence it met: no machine took the request (none builds for the repository,
or none was reached), or one took it at a time it names and had not answered.

A check's key is computed by the provable that runs it, so the two machines must run the
same one. For most repositories they do, each having the provable it follows. provable's
own repository is gated with the commit's own command, and the machine asked had checked
it with the provable it had installed, the one before: a commit that changed how a key is
computed could then never be admitted, each machine keeping passes the other could not
find. A repository that builds provable says so (`provable.checkedBy`), and the machine
asked checks and judges the commit with the provable that commit builds.

Not built: a shared pass's outputs fetched to a machine that offers them on a channel;
and passes shared by anything but a gate.

### One command to land a commit

Taking a commit to its target was `provable admit` with things around it that only the
person or agent typing knew: fetch the channel's ref first, set three variables, pass the
wait, push the branch after, and cut the output down with another program. Each was a
place to get it wrong, and one was got wrong: output piped through a filter gave the
filter's exit status to what came next, and a failed check was walked past. What was
around the command is now in it or declared:

- **The channel is caught up by the gate.** Before it publishes, the gate takes what the
  channel's remote names when that is ahead of this checkout's ref.
- **The wait and the recheck are the target's** (`wait`, `recheckAfter`). A flake can
  ask for the recheck behind every run of its checks too (`provable.recheckAfter`), so
  that passes are tried again as a matter of course and not when someone remembers the
  flag; provable's own flake does.
- **Where the commit lands is the target's** (`land`): once the channel names the commit,
  the gate pushes it to the branch, so the branch follows the channel and never leads it.
- **What the machine knows of itself is in one file** (`provable/machine.json`), for every
  shell, service and agent on it, where it was three variables each had to set.
- **`--brief`** says only what needs attention, so nothing is piped.
- **A commit's checks are evaluated once.** The checks, each gate and red all ask what
  the commit's flake declares, and an evaluation costs seconds: `provable show costs` showed a
  test that admits four commits spending 37 of its 46 seconds in fifteen of them. A tree
  with nothing changed is evaluated as its commit, and what a commit's flake declares for
  a system is kept for the life of the process, so one `admit` evaluates a commit once
  (twice with red, which runs another tree). Not kept longer: an evaluation also puts
  the flake's sources and derivations in the store, which a later process cannot assume
  are still there.

So landing a commit is `provable admit TARGET`, and its exit status is the whole answer.
Not built: chains a project declares for itself beyond check, build, gate and land.

### Restarting a service

Putting a new build or a new configuration of a long-lived program in place is stop, swap,
start, and know that it runs. Each place that did it wrote the steps in shell and got one
wrong in its own way. Two did the same thing wrong: `launchctl bootout` returns while the
job is still ending, a `bootstrap` straight after fails with an input/output error, and
the agent is left unloaded with nothing to say so. One of the two was provable's own
module, which loads the agent that looks.

`provable machine service` is those steps written once (see the reference). Each stage waits for
what it did to be true, and one that does not get there in its time is a failure that
names the stage. A project that deploys a service calls it and writes no ordering of its
own; provable's module for its own agents does.

- **Only what changed is done.** A changed property list is unload, wait, swap, load. The
  same list is a restart in place, and an agent found unloaded is loaded: the state a
  restart that was walked away from leaves is mended by the next one.
- **Confirmed means running, where it should run, and still running.** With `--running`
  the agent must run as a process that is not the one from before and still be that
  process a couple of seconds later. The first use on a real service showed why: the
  program was already running outside its agent, the agent's new copy saw it and exited
  at once by design, and the restart said "now runs as process 19725" of a process that
  was gone, having restarted nothing. An agent started only when something asks is
  confirmed by being loaded.
- **What replaces the program runs while it is stopped.** A command given after `--` runs
  between the confirmed stop and the start: an application whose bundle is swapped under
  it may load the rest of itself from the new one.
- **A copy opened outside its agent is ended too** (`--program`): the agent's stop does not
  reach a copy a person opened, and the swap would happen under it. Told the program's
  place, the stop ends such a copy and waits for it, and the confirm fails when one runs
  beside the agent's. It is the half of "only the agent starts it" that can be acted on.
  A copy is a process of that program started with no arguments, as opening an
  application starts it. A program that is also its own command-line tool (the same file,
  run with a subcommand from a terminal) is then not ended as a copy: that process is
  someone's command, and no instance of the service.
- **A label handed to a deployment is taken from whatever declared it before, in the
  same change, and that module must not clean it up.** A module that removes the agents
  its last generation declared and this one does not runs after the deployment's service
  was declared, and would unload the agent and delete its property list. It leaves alone
  any label a deployment's `service` declares. provable's own named agents are only its
  own (`provable.<name>`), which no deployment's service is.
- **A command that already holds the turn does not ask for it** (`--holding`). The
  deployment or check that took a service's turn stops and starts it through `provable
  service`, which would otherwise wait for the turn its caller holds while the caller
  waits for it.
- **A service may say it cannot be stopped now** (`mayStop`, `may_stop` in what the
  machine declares). What a stop would cut short (a run the service is keeping the
  machine awake for, a recording) can only be seen while it runs, and stopping it is what
  ends it: a deploy command that looked for it after the stop would always find nothing.
  So provable asks before every stop it makes for a deployment or a check, holding the
  service's turn. Not now is the deployment's own "not yet" (status 75), with nothing
  touched, tried again as that is; a check that would borrow it stopped does not start.
- **An idle agent may be left idle** (`--if-running`): one that an interval starts is not
  started for having a new program to start.
- **One restart of a label at a time.** A deployment and a configuration's activation may
  both restart one service in one switch; the second waits for the first.
- **Tested against a launchd that is slow to let go**, which stands in for the real one in
  the tests, and used on real services by another repository, whose report is what the
  four points above came from.

**A check borrows a service; it does not touch it.** A check that needs an installed
service out of its way, or needs it to stay as it is, used to quit it and open it again by
hand, and left it running outside its agent, where nothing restarted it. A check now
declares what it needs (`borrows.<name> = "stopped"` or `"running"`), and provable does
the rest outside the check's confinement, which the check could not leave to do it
anyway:
- It takes the service's turn, the same one a restart and a deployment take, so none of
  them happens under another.
- It asks the service's health first. A service that is not healthy is the machine's
  fault, not the commit's: the check does not start, and says that.
- It gives the service back whatever became of the check, started again when it was
  stopped, and asks its health again. A service that is not as it was fails the step,
  though the command passed; the pass stands, since it is true of the commit.
- What a service is belongs to the machine, and a check to a repository: the machine
  declares each service by name, with how it is stopped, started and asked its health, and
  a machine that declares none runs the check as it is.

This is the protocol `proofs/service.lean` states (a borrow always returns; one holder at
a time), now followed by code for checks.

**A deployment that replaces a service says so, and provable does the replacing.** A
deployment's `service` names the launch agent, the program's place and how its health is
asked. The module declares that to the machine (what a check borrows by the deployment's
name), and `provable deploy run` then does the transition itself, as the model states it:
- It holds the service's turn and stops it. A service that will not stop is not replaced:
  the command is not called.
- It calls the deployment's command while nothing runs the program. The command only
  replaces the copy; it stops and starts nothing.
- It starts the service through its agent and asks its health. A service that does not
  come back healthy is a failed deployment, and the path that was deployed before is put
  back the same way, so that what runs is the version that last did.
- A command that does not succeed (it failed, is not ready, or holds for approval) leaves
  the service started again as it was. That costs a stop and a start for a command that
  only wanted to say "not yet": a deployment whose command often holds should not declare
  a service until its command can say so before anything is stopped.

Not built: "running the expected build" counted in what a deployment qualifies, beyond
the health asked at the transition; a service on a system that has systemd; the same
contract held to a test on a real launchd and a real systemd, which the checks' confinement
and the machines they run on do not offer yet; and reconciling what is declared with what
is running, which this is the first half of.

### Nix builders and runners

Two different things run work elsewhere, and provable keeps them apart.

- **Nix builders** execute derivations: builds for another system, or extra load. They are
  Nix's own (`builders` in the Nix daemon's configuration, usually a machines file of
  `ssh-ng://` lines), and provable adds no code for them. It records which machine built a
  path from Nix's machine-readable log (`--log-format internal-json`).
- **Runners** are machines that run provable itself, for steps that are not derivations: a
  check for another system, a check that needs a device, later a deploy or a qualify from a
  machine that holds the authority it needs. Nix cannot send these anywhere. For now a
  runner is `provable prove` run on that machine; bringing its records into a shared record
  store comes with `provable-records`' remote stores, and handing out work unattended
  (claims, leases, a pool) with `provable-control`.
- **A build another system must make** is the first work a runner takes unattended. A
  target may require a build for a system the gating machine is not, and the gate builds
  nothing: before, someone ran `provable prove --builds` on the other machine by hand, and a gate
  run too soon refused. Now the gate, told how long it may wait (`--wait`), asks and
  waits. It asks where the target's channel is published: a ref of its own,
  `refs/provable/wanted/<target>`, holding a commit signed as the channel's are, whose
  parent is the commit to build, so the request carries its source and says who made it.
  A machine that proves for it (`provable.prove.<name>` in the modules) asks that
  ref what it names, as a deployment asks a channel, and builds the commit in a checkout of
  its own, as itself, with its own routes. Nothing reaches into the building machine and
  it holds no credential of the asking one; it builds only what a key it names asked
  for, so whoever can write the ref cannot make it build. The request is one commit, the
  newest: three commits asked for while a build runs are one more build, of the last,
  and what the abandoned ones finished is in the store for it. The gate waits for the
  output paths its own evaluation names, so no build of another commit ends its wait,
  and its record says it waited, how long, and for what. It has run between two machines: a
  Mac's `admit --wait` asked, a NixOS machine built in 50 seconds from a checkout it made
  itself, with its own sealed key and credential and nothing of the project's shell, and
  the Mac's gate admitted after waiting 83 seconds, with no step by hand and no login to
  the other machine. provable gates itself so: its target requires the command for both
  kinds of machine, the Mac builds the Mac's, a NixOS machine builds its own in eight
  seconds when asked, each signs with its own key into one cache, and the machine that
  deploys compiles nothing. A gate on the second machine finds every build and offer met;
  the checks are the first system's to pass, and it takes their passes from those the
  first machine shared (Passes shared between machines, below). A builder that is told to look
  (below, A machine looks) starts within a second of the request, where its interval
  alone is 30 seconds by default. Not built: stopping a build under way when a newer
  request arrives; and a build's records brought back to the asking machine.

### A target's channel

A target may offer what its checks or its builds made, for others to take or deploy: an
application to install, a tool a session uses. The model is a channel of a package set
that advances only when its tests pass: `provable prove` is the tests, the gate's admission
is the advance, and the Nix store holds what is offered.

- **Declared.** `provable.targets.<name>.channel.<system> = { app = "release"; }` offers
  the outputs of the check `release` under the name `app`. The offer is then a requirement
  of the target: the check is required, has a pass with outputs at the commit, and the
  outputs are in the store. `{ tool = { build = "tool"; }; }` offers the output of the
  build entry `tool` instead: the entry is required, the binary cache holds it, and its
  output is in this machine's store. For a system the gating machine is not, the cache's
  word is enough: a machine of that system ran `provable prove --builds` and pushed, and the gate
  reads what the cache holds, signed, for the paths its own evaluation names.
- **Published on admission.** The gate writes the admitted commit and each offer's exact
  store path to a Git ref of the repository, `refs/provable/channel/<name>`, one commit for
  each move. It is no branch, so no push of branches carries it, and worktrees share it.
  A target may name a remote for it (`channelRemote`): the gate then pushes that one ref
  there before moving it here, and a consumer's input may fetch the channel from the
  remote, so the consumer's configuration names no path of one machine. The remote
  carries the record, not the offers: what it names installs only where the store paths
  are.
- **Signed.** Write access to a ref is not authority to move a channel. A target may list
  the SSH public keys its channel is signed by (`channelKeys`); the gate then signs each
  channel commit with one of them, as Git signs a commit, or publishes nothing. A
  consumer pins the keys it accepts (`signedBy`), and takes or deploys only a commit
  with such a signature, wherever it read the ref. The key is a machine's: it is given to
  the gate, never named in the flake. This says "this target's gate admitted this
  commit"; that a machine built a path is the binary cache's own signature.
- **Forward only.** The channel moves to a commit only when the commit it names is an
  ancestor of it. Gating an older commit, or one on another branch, admits it and leaves
  the channel where it is. Going back is the consumer's act: it pins an earlier commit of
  the channel.
- **Exact bytes.** An offer is a store path addressed by content, with its hash. The
  channel's generated flake derives each offer from that hash, which gives the same store
  path, so Nix finds it in the store and builds nothing. Outputs that are not
  reproducible (a signature that holds its time) are therefore never made again for a
  consumer: if the path is gone, the offer fails, naming the commit, rather than giving
  bytes no check saw. A build entry's output is addressed by its derivation, and Nix would
  make the same path again from the source; the channel still only names the path, so
  that taking it never evaluates or builds the source, and a path that is gone fails
  with Nix naming it.
- **Consumed declaratively.** A repository that builds on the project names the ref as a
  flake input and uses `packages.<system>.<offer>`; a take moves the input to the newest
  admitted commit, and its lock file is the record of what it was built from when. A
  machine that only installs an offer asks the ref itself and names no input.
- **Held.** The channel holds what it names now and what it named before its last move
  (see Resources and cleanup), so a check's rule of keeping only its latest outputs does
  not delete what the channel points at.
- **The commit's own outputs.** Offers are finished store paths, and a consumer usually
  needs more of a project than those: its modules, its library, a package for a system the
  channel has no build for. Taking the project's branch as a second input gives them, but
  nothing then ties what the consumer evaluates to a commit the gate admitted. A target may
  say its channel gives them too (`channelSource`). The record then names the admitted
  commit's source: where it is fetched from, and the hash of its archive, which is what
  pins it. The channel's flake reads each output of the commit's own flake from that
  source, with the offers laid over its packages, so one input is the whole project at an
  admitted commit, under the channel's signature: prebuilt where the channel offers a
  build, built from the admitted source where it does not. The commit's inputs are the
  ones its own lock file names, so a package is the derivation the gate saw. The gate
  carries the commit to a ref of its own beside the channel's
  (`refs/provable/source/<target>`) before the channel names it: the source is where the
  channel is, whether or not its branch was pushed. Nothing is fetched for an offer; the
  source is fetched when another output is used. A target may give its source and offer
  nothing: the channel is then the admitted commit under the channel's signature, every
  package built by whoever takes it, which needs no binary cache and suits a project
  whose one machine both gates and installs. A target that names a channel's keys or
  remote and has neither an offer nor a source publishes nothing, and its gate says so:
  the first project to declare a channel that way got "admitted" and no channel, and
  found why only in the gate's source.
- **What a move changes.** A channel moves once for each admitted commit, and most commits
  change little of what a given consumer uses: a commit to a document moves the channel
  and changes nothing. A consumer that took every move would commit a lock, switch, and
  run again every check of its own that reads its lock file, each time, for nothing. So a
  record with a source carries fingerprints, made by the gate from the evaluation it does
  anyway, of what the commit gives: for each package of each system its derivation, which
  is exact (the same derivation is the same build); and for every other output one value,
  `code`. Modules and functions are code, not derivations, and Nix does not say which
  files evaluating one reads, so the flake says what they are made of
  (`channelSource.code`, a store path as a check's `inputs` is one); without that, `code`
  is the source's own hash, which differs at every commit, so every move is taken. A
  take compares what the commit its lock names gives with what the new one
  does, and when the offers, the packages and `code` are the same it leaves the lock where
  it is: nothing is fetched or committed. The declaration is not checked, and cannot be: a
  file the outputs read that `code` leaves out is a change takers do not see until
  something else moves. A narrower comparison (only the outputs a consumer names) would
  skip a move that changes a package the consumer does not use.
  In use: one configuration of a Mac and a NixOS machine takes provable itself this way,
  from provable's own channel. The Mac's command is the offered path, with nothing built;
  the NixOS machine, which the channel has no build for, builds it from the admitted
  source; and both take the modules from that source. Such a consumer reaches the
  repository another way than the gate pushes to it, so it names the address once more
  (`sourceFrom`), beside its input. A configuration that builds an offered path into
  itself (a helper a file names) and must evaluate on machines of other systems names the
  offer's `fromSource`: the same output by the admitted source's derivation, which a
  machine evaluates without having the path.
- **A machine looks.** provable's flake gives a home-manager module
  (`homeManagerModules.machine`) and a NixOS module for a machine's side. A machine keeps
  a few jobs, each started by its service manager on an interval of its own. Its **look**
  asks the channel of each deployment and proves what a gate elsewhere asked it for. Each
  repository it gates is a job, whose turn does whatever that repository has due (What a
  machine is for). They are separate so that none waits for another to end: a take runs
  a repository's checks, which may be many minutes, and a gate on another machine that
  asked this one for a build should not wait for that, nor should a deployment whose
  channel moved (measured when one program did all of it in turn: a target that waited
  for a build asked of a machine during its takes was admitted 17 minutes after it was
  asked). And they are one schedule (Executors): proving for a gate elsewhere and a turn
  of a gate here each ask for a turn before their work, the machine runs so many at a
  time, and what a gate elsewhere waits for goes first. A job whose turn it is not says why and asks again
  at its next interval, so nothing waits in a process. One run of each at a time, so a
  channel that moves several times while a job works is asked once, at what it names at
  the next run. And they work behind
  whoever is at the machine: one move of a channel many repositories take sets all of
  them taking it and running their checks, on the machine where a person is working, so
  each is declared to yield the processor and the disk (a background agent at low
  priority on macOS; `Nice` and idle input and output under systemd). Each runs on a short
  interval, since asking a remote what a ref names costs a fraction of a second and
  asking a channel does not fetch the publisher's source: a channel's commits hold two
  small files and descend only from each other, and the source a record may name is
  fetched only by a consumer that uses more than the offers. It may also be told to look:
  a machine that listens for it (`provable.hint.listen`) looks at once when a gate
  elsewhere that moved a channel, or asked for a build, says so (`--hint`): its look
  starts, and a take finds the move at its own next run. A hint is a
  connection and nothing else: it carries nothing and decides nothing, so it needs no
  credential, one that is lost costs an interval, and the interval remains what
  correctness stands on. Nothing of provable's waits for one. The socket belongs to the
  machine's service manager (launchd, or the user's systemd), which listens while the look
  does not run and starts it on a connection, as it starts it on its interval: one
  background item with two reasons to start, and no process that only waits. The program
  is handed the listening socket and takes whatever
  hints wait on it before it looks, so a burst is one run, and one that comes while it
  runs starts it once more when it ends (measured on a Mac: three hints during a run were
  one more run, begun as the first ended). Under systemd a socket cannot be started while
  the unit it starts is running, and a switch made under that unit is where a new socket
  would be started: the first such switch left a machine with no socket and nothing to
  retry it, so each run of the unit ends by starting its socket. An address the machine
  does not have when the socket is made (a private network still coming up at login)
  costs the hints and not the looks, whose interval runs all the same; which address is
  reachable by whom is the machine's to say, and provable binds what it is given.
- **Deployed.** A deployment converges the places it runs (an application folder, a set of
  phones, a machine's own system) to the store path it wants. This is the first,
  machine-local slice of a deploy: one machine, and the consumer's command as the switch.
  A deployment names the channel it asks, the keys it believes it by, and the deploy
  command; what a place is stays the consumer's. Each look asks the channel and records
  what it names as wanted (`provable deploy want`), and an agent
  runs the command until it answers deployed (0), retrying while it answers not yet (75)
  or failed (anything else). The command runs as a check's does, in its own process group
  with a time limit, so a hung install is stopped, recorded and tried again rather than
  holding the deployment. Each change of outcome for the wanted path is a create-only
  record (`provable.deploy.v2`), with the attempts so far and what the command reported
  about each place, so a run of retries is one record, not one each. `provable deploy wait
  --commit C` returns once what is wanted comes from C or a later commit and is deployed,
  so `admit` followed by `wait` confirms the whole chain (the channel's move, the look,
  the deployment) before whatever depends on it, and ends early with the reason when the
  command failed or what the channel names is not accepted. A deployment may also be of
  the configuration's own content (`provable.deployments`): a folder of its flake or
  something it builds, wanted by the configuration's own commit and told by each switch.
  No gate has judged that, so it suits what is decided when it is about to act and not
  before: a command that holds (Held, below).
- **Qualified.** A deployment's record says what the command reported when it ran; it does
  not look again. A deployment may declare a second command that does (`deploy.verify`),
  the first, machine-local slice of Qualify: called with the deployed path, it looks at
  each place and answers that all run it, that it cannot tell now, or that one does not,
  and may report what each place runs. It runs after each deployment, on an interval
  after that, since a place can change once proven, and when asked (`provable deploy
  qualify`). A record (`provable.qualify.v1`) is written each time its answer for the path
  changes, naming the commit, the path and the deploy record that put it into place, and
  `wait --qualified` waits for it. What "everything that ran is the commit's" means for a
  place (a build number on a phone, a version an application reports) only the consumer's
  command can tell, so its answer is taken and what it reported is kept. A deployment
  given a key publishes each proof: a signed commit on a ref of its own
  (`refs/provable/qualified/<target>/<deployment>`) that holds the channel's record for the
  proven commit, so it is believed exactly as a channel is. A deployment that asks that
  ref, pinning that deployment's key, receives only what was proven there: rings of
  machines are deployments that ask one another, each admitting to the next what it
  proved. A failure is recorded and reported, and nothing is undone by itself: the build
  that failed stays where it can be looked at, and what was not proven is not published,
  so nothing that asks the deployment receives it. Going back is one deliberate act
  (`provable deploy undo`): the deployment wants again the last path it verified, and holds
  there until the channel names another commit, so fixing forward needs nothing but the
  fix.
- **Held.** Some deployments should not act on their own: one whose command changes
  infrastructure, where what it would do is worth a person's look each time. Such a
  command says so. Instead of acting it answers held (77) and names, in its report,
  exactly what it would do (an id only it can read, which should cover everything the
  act depends on), a line for a person, and optionally the bounds it judged that against
  and whether it is within them. The deployment is then held: recorded, not pending, not
  done, and its agent does not call the command again, so nothing is worked out afresh
  every interval and nothing waits in a process. Two things authorize a held id. An
  **approval** is of that one id for the wanted path, and lasts at most a day. A
  **blessing** is of a scope, lasts at most a week, and covers an id only when the command
  said it is within that scope and someone **confirmed** the id, which is not signed and
  records who looked: a person signs once for a period, and whoever does the work in it
  looks at each act. Both are signed by a key the deployment pins (`approvedBy`), an
  ML-DSA-65 key the hardware holds, like a channel's co-signer; both are judged when the
  command is started; and a revocation voids all that were signed before it. The command
  is then given the id and must work out again what it would do: it acts only if that
  still has the id, and otherwise holds for the new one, so what is approved is what is
  done or nothing is. The record of the run names what authorized it. provable reads
  neither the id nor the scope. What they mean is the command's, which is why the command
  must come from somewhere trusted (a channel's offer, or the configuration
  itself). A hold is of what the command would do as the world was when it was asked: when
  only the world changes, the approved run answers held again with a new id, and a run by
  hand is how a stale hold is refreshed.

  What this does not yet do. A key the hardware holds signs without asking, so a process
  in the approver's account can approve: the hold records who authorized what and stops
  an act nobody signed for, and it is a boundary against such a process only once the
  approving key asks for its holder's presence at each signature. Built: a key made with
  `--presence` asks for it (Touch ID, on the Mac), and the prompt says what is approved; a
  deployment that pins only such keys has approvals no process signed alone. An approval
  is a file in the deployment's folder, so it is made on the machine that deploys; carrying
  one from another machine is not built. And the command reaches its credentials as it
  did before: giving the authority that acts only to an approved run is direction, and
  worth little until nothing else in the account can reach that credential.

An offer is found through the channel's record, never by looking in the store: every
store path has the same modification time, so "the newest outputs" cannot be told there.

**Saying what is wanted does not need the thing.** A deployment that asks a channel is told
a store path as text, by the channel's record, with the binary cache that holds it: no
configuration names the path, so no machine has to have it to evaluate one (a path written
into a configuration with what Nix knows of it must be in the evaluating machine's store,
or in a store that machine fetches from; time to explain, case 32). `provable deploy run`
brings the path into the machine's store where it is deployed, checked against the keys the
machine trusts, and holds it by a root of its own, before the command is called; when the
store does not answer, the deployment is not yet. The bytes are fetched once, by the machine
that uses them, and evaluating a configuration needs no other system's binaries. A
configuration that does name an offer (a take's input, built into the configuration) names
it as text too (`offered`), or by the admitted source's derivation (`fromSource`).

Measured on one machine with an application whose check signs it: the gate published, the
deployment asked the channel within its interval, and what it deployed was the admitted
store path, with nothing built.

Other machines, so far: a channel can be seen from one (its ref pushed to a remote),
required to be signed, and can offer a build entry for another system; a deployment fetches
an offered build entry from the binary cache when its path is not in the store. Nix accepts
a built path only when it is signed by a key the machine's own configuration trusts, so the
machine's administrator names the builders' keys once; provable cannot, and says so when
the copy is refused. Not built: a check's outputs are not pushed to a binary cache, so an
offer of them installs only where the check ran. A NixOS machine has the same module
(`nixosModules.machine`): its look, its other jobs and its deployments run as one user in that user's systemd
units, and that user may run one command as root, which switches to a system Nix already
built. Also not built: deployments across machines.

## Per-crate builds (crane): how provable leaves room

Crane builds a Rust workspace as Nix derivations. Studied on provable itself (macOS, Apple
SDK from nixpkgs, which crane needs no setup for), not adopted.

**How it splits a build.**
- *Vendoring*: one fixed-output path per crate, from `Cargo.lock`'s checksums.
- *Dependencies only* (`buildDepsOnly`, the `cargoArtifacts`): the workspace with every
  member's source replaced by a stub, built and stored as one `target.tar.zst`. It changes
  with `Cargo.lock`, the dependency fields of the manifests (a comment in `Cargo.toml`
  rebuilt nothing), the toolchain and the profile and flags; never with workspace source.
- *Workspace* (`cargoBuild`, `cargoNextest`): unpacks that archive and builds every
  workspace member, in one derivation that changes with any file of the cleaned source.
  The split is dependencies against workspace; the workspace's own crates are not split, so
  any change rebuilds all of them.

**Measured** (load average 25 to 55, so a second or two either way; crane builds the
release profile, the plain check the debug one):

| | Build | Tests | Wall |
|---|---|---|---|
| Plain check, fresh copy (before kept trees) | 4.0 to 5.0 s, 32 crates | 8 to 11 s | 15 to 23 s |
| Plain check, kept tree and target, one crate changed | 0.4 to 0.8 s, 1 to 4 crates | 9 to 16 s | 16 to 22 s |
| Crane, cold: dependencies, then nextest | 44 s (with fetching), then 6.3 s | 0.7 s | 58 s |
| Crane, one crate changed (dependencies reused) | 12.2 s, all 4 workspace crates | 2.8 s | 21 s |

Crane's tests leave out the real-Nix tests: a build has no Nix daemon.

**Two ways a check could use it.**
- *(a) `cargoArtifacts` as an input.* It is a derivation like any other in a check's
  command or inputs: it is built before the check, and its store path joins the key, so a
  dependency change runs the check again and a binary cache can share prebuilt
  dependencies across machines. Explain today would only say `command` or `inputs`
  changed; a check should be able to name its derivation inputs so explain can say which.
  A kept target folder could start from the archive when its slot is empty, but only if
  the check uses crane's vendored sources, profile and flags; otherwise Cargo's
  fingerprints differ and it rebuilds anyway.
- *(b) The whole check as a derivation* (`cargoNextest`): pure where Nix's sandbox is
  strict (Linux; this macOS machine runs `sandbox = relaxed`), with no network. The pass is
  then the output path, so Nix's store and binary cache hold its evidence, and the key
  is in effect the derivation. Explain would compare derivations, not input trees. There
  is no kept target folder, so every change rebuilds all workspace crates (12.2 s here
  against under 1 s), and tests that need the Nix daemon, the network or a writable home
  cannot run.

**What it costs.** An input (`crane`, following nixpkgs) and about 30 lines of flake. Eval
time is the same within noise (about 1 s). The first build fetched 47 paths (56 MiB). The
store grows by about 22 MiB per dependency change and 25 MiB per tested commit (each
workspace derivation stores its `target` archive, which can be turned off), all
collectable.

**Recommendation.** Keep plain Cargo with a kept tree and target folder as the check: it is
the fastest loop here, and it runs every test. Leave room for crane without building
anything for it now:
- A check's derivation inputs already join the key, so (a) needs no record change. When
  explain names derivations, it names `cargoArtifacts` too.
- Keep the key provable's own, so that (b) can arrive as a check whose runner is
  `nix build` of a derivation, with the derivation path as a key field and the output
  path as evidence, rather than as a second kind of pass.
- Revisit when building dependencies dominates a cold check. For provable it is a few
  seconds, while for a larger workspace shared prebuilt dependencies could be worth crane's
  cost.

## Resources and cleanup

An agent can be started, work for a long time, and have what it left behind reclaimed
without anyone tending it, so a machine neither wastes nor runs out of disk. Everything
provable creates has a holder (see `provable-custody`), a class and a limit, and removing
it is itself recorded.

| Class | Examples | Rule |
|---|---|---|
| Evidence | step records, passes | Kept. A pass that a lock or a pin depends on is never removed. Optional pruning by age. |
| Logs | `logs/*.log` | Kept for N days or within a size budget. |
| A take's checkout and the channel it read | `<state>/take/<input>.checkout`, `<state>/take/<input>.git` | `provable take`'s: one checkout for each input, made for a take and removed when it ends, however it ends; the next take removes one that a killed take left. The repository holds the input's channel commits only, which are small. The checkout's checks use build folders of their own in the cache, which the cache's budget bounds as it does any checkout's. |
| The checkout a branch's targets are admitted in | `<state>/landed/checkout` | `provable admit --due`'s: one, made for a look that has something to admit and removed when it ends, however it ends; the next look removes one that a killed look left. Its checks use build folders of their own in the cache, which the cache's budget bounds. |
| An observer's events | `runs/<run>/observed.jsonl` | The run's, for the run: each step records its part, and the file is removed when the run ends if it is over 1 MiB. |
| A builder's checkout | `~/.local/state/provable-prove/<name>.checkout` | One for each repository a machine builds for, made for a build and removed when it ends; the build's records beside it are evidence, and what it built is the binary cache's and Nix's to keep. |
| Scratch | a check's scratch folder | Removed on a pass, with its run's folder. On a failure, kept until that check's next step, or 7 days when it never runs again: one per check. `provable run` keeps one per check the same way. |
| Caches | a check's kept target folder and source tree (see Kept trees and caches), a Cargo registry | An explicit cache: slots unused for 7 days removed, a slot over its limit emptied, and the whole held to a budget relative to free space. Never part of a key, so it cannot change a result. |
| Nix store | shells, inputs, runners, locks | provable holds GC roots, with an expiry, only for what it needs (each loaded development shell, each check's shell, current locks), and collects the store itself: a collection is a step of provable's, due once a root was let go since the last one, and run when no run of provable's holds the store (`provable machine gc`, below). The store is one for the machine and its lock a cache folder's, so it is collected only with the machine's cache folder, and never from inside a step, whose cache folder is its own (time_to_explain.md, case 47). |
| A check's shader cache | `<the user's cache folder>/provable-<digest>/com.apple.metal` and `com.apple.metalfe`, for a check that declares `gpu` on macOS | One for each check's root folder, written by the driver as it compiles; used when the check runs, and removed with the check's root when that is unused for its time to live (30 days). Its size is the driver's: what one check's shaders compile to. |
| Collections | `<cache>/collections/`: one record per collection, and `collected.jsonl` | One small record for each collection; the log of the paths they deleted has its older half cut past 32 MiB, since one collection can write some 900 KiB of it and the log is what says what took a path that vanished. |
| Outputs | what a check's command left in its outputs folder | One set per check: the latest. The ones before are deleted from the store at once, and the latest after 7 days unused. They are the one kind of store path provable deletes, since only provable added them. They count toward the cache budget with the slots, and go before a slot does; but never those of another checkout while a run is going on in it, which holds them to read them (time_to_explain.md, case 39). |
| Deployments | `~/.local/state/provable-deploy/<name>/`: state files, `records/`, `qualifications/`, `runs/` and `samples/`, and the agent's log | An attempt's run (its log, events and step record) is kept for the newest 20 attempts of each step that succeeded and the newest 10 that did not, each log cut to its newest half past 1 MiB; an older run is removed, with its samples, when an attempt ends. State files are replaced in place, one each. A record is written only when a deployment's outcome changes (and for `--force`), or when its verify command's answer changes, never per retry or per interval, so they stay small and few; kept. The agent's log is cut to its newest half when it passes 1 MiB. A deployment that fetches its path holds it by one root (`fetched`), which moves to each path it fetches: the one before is the garbage collector's to take. Removing the deployment from the configuration leaves its folder; deleting it loses only history, and lets go what it held. |
| What roots let go | `<cache>/roots/released.jsonl` | One line for each store path a root of provable's released, added under the file's lock; its older half is cut when it passes 1 MiB. |
| What a check read | `<state>/reads/<check>.json` | One file for each check: the paths of its inputs its newest observed run read, replaced by the next. Bounded by the check's inputs. |
| The machine's status | `<cache>/status.json`, `<cache>/status/repositories/` | One document, replaced whole at each publish; one small file for each repository a run happened in, removed at the next publish once that repository's `.provable` is gone. |
| A deployment's channel | `~/.local/state/provable-deploy/<name>/channel.git` | Only the channel's own commits (two small files each), fetched to check their signatures and that a move comes after the last one accepted. |
| Channel offers | the store paths a target's channel names: checks' outputs and build entries' outputs | Two sets per offer: what the channel names now and what it named before its last move. What it lets go is deleted from the store unless another root holds it (a consumer's own generation does, and the newest lock its build entries); in the binary cache a build entry's output is kept as long as a channel holds it there (What the binary cache keeps, below). All of it goes when no gate has published to the channel for 30 days. |

- **Budgets.** Enforced at the end of every run. Each removal is a step
  record naming what was removed and which rule removed it, so a missing directory can be
  explained.
- **Free-space floor.** Below it a check does not start: it is `Blocked` with cause
  `disk_low`, rather than failing halfway.
- **Worktrees as holders.** An agent's worktree can hold its scratch and caches; removing
  the worktree releases them. Lifetimes then follow something that ends, rather than a
  timer someone has to tune.

The rule behind the table: keep what is expensive to make again, and drop what is cheap.
A kept build folder is expensive, so several may stay, the least recently used going
first when the budget is passed. A check's outputs are made again quickly from a warm
build folder, so one set is kept and they go before any slot. A scratch folder is worth
nothing once its check is looked at again.

Today four classes are built: caches, Nix store roots, outputs and scratch; and the
deployments' rule, which is theirs alone. Check caches
have their three rules (see Kept trees and caches). A failed check's scratch folder is
named in `<cache>/scratch/`, removed by that check's next step whatever it comes to, and
by any check's step once 7 days old; the step records what it removed and what it kept
(`output.scratch`).
Nix store roots are folders under `<cache>/roots/`, each with a `used` time:
- `provable shell-env` holds the shell it prints as a Nix profile, one per flake and shell
  attribute, with a generation for each of the four states of the project's files it
  remembers a session for; a fifth state's shell replaces that of the state used longest
  ago. The same root folder holds the sessions it remembers (one file of at most four,
  written whole) and the key of a failed load; all go with the folder.
- The `provable` that a session's lines name (a person's hook, an agent's deferred line) is
  held by a root folder of its own, one for each such `provable`, and each call from a
  session marks it used. A newer session, which may name a newer `provable`, takes nothing
  from an older one that is still running. It is let go once no session has called it for
  7 days.
- A check holds its shell the same way. A pass holds none of its inputs: explain reads
  its manifest. A reused check marks its root used.
- A check that declares outputs holds the latest ones in a root folder of its own, named
  by the check and the flake. Outputs that root lets go, for newer ones or unused, are
  deleted from the store by provable: they are the one kind of store path only provable
  added, and a build can leave a large set with every edit. Each release is recorded
  (`<cache>/roots/released.jsonl`: when, which process, why, whether the store deleted
  it), so outputs a step finds gone are said to have been released by provable, and by
  which process, or by nothing of provable's on the machine.
- Each check removes root folders unused for their time to live, 7 days for a check's
  outputs and for a `provable` that sessions name, and 30 days for the rest, and names them
  in its step record (`output.roots.expired`, each with the days it outlasted). Outputs get
  the shorter time because they can be large and the check that made them can make them
  again; a session's `provable`, because each version a session started with is another.
- A run holds what its checks read (their `inputs`, as the evaluation copied them into the
  store) in a root folder of its own, `run-<run>`, from its evaluation to its end. It is
  held by the process, through a lock, and not by a `used` time: one whose lock is free was
  left by a run that was killed, and the next run removes it.
- A shell is never used without its root: when the root cannot be made, the check fails
  with `shell_unrooted`, naming the root folder, and `shell-env` prints nothing and exits
  2. A shell read unrooted would work until a collection took its tools, which is a
  failure that shows up later and somewhere else. An expiry that fails is recorded
  (`output.roots.expire_error`) and does not change the result.

- `provable prove --builds` holds the newest lock's outputs, one root folder per flake and system;
  a later commit's lock replaces the earlier one's links.

**Collection is provable's, and part of its pipeline.** What a collection deletes is
what no root holds, and provable lets go of its roots by the rules above, each recorded
in the release log (a root folder that expires included). So whether a collection is due
is a judgement over records: due when none has run with this cache folder, or when the
log has a release newer than the newest collection covered. Not a timer of its own: each
`provable prove --due` look (a turn of the gate, `provable.gate`) collects after its checks
when one is due, and `provable machine gc` collects when asked. Not a free-space trigger either: a
collection at a moment nobody chose is one nobody can explain, and a store that fills
between collections wants a tighter rule for what is kept, in the flake.

A collection never runs during a run of provable's. Between a path Nix makes (the
derivations an evaluation writes, the outputs a check's realise builds, a path a deployment
fetches) and the root provable gives it, nothing holds it but the store's lock
(`<cache>/machine/store/`), which every run holds shared from before it evaluates until
its run ends, and a collection holds alone. A collection waits for no run: one going on
makes it not now, naming the runs, and the next look collects; so no run waits behind a
collection that waits. A run that begins during a collection waits for it to end. Each
collection is recorded (`<cache>/collections/`: why, what it covered, how many paths it
deleted, the free space before and after) and the paths it deleted are logged, so a step
that finds its outputs gone says whether a collection of provable's deleted them.

Something else that collects the store deletes what no record of provable's says was let
go, which is how outputs vanished with nothing to say why (time_to_explain.md, case 38).
Such collectors are configured outside provable (Determinate's daemon collects of itself;
NixOS's `nix.gc.automatic`; Nix's `min-free`), so they are observed: `provable status`
reads the machine's files that say so and makes the machine `attention` until each is off.

The rest is not built: `.provable/` grows without bound (records and logs, which are
small), a scratch folder counts toward no size budget, and there is no free-space floor
(the space free is recorded at each collection). What provable does not own it does not
remove; what nothing roots, a collection of provable's deletes with the rest.

### What the binary cache keeps

A binary cache is written by every machine that builds and read by every machine that
deploys, so no one machine's store says what in it is still wanted, and Nix keeps
whatever was pushed. Left so, it holds every build of every commit: on one tailnet's
cache, 58 GB in three weeks, four fifths of it pushed in the last two days. Its rule is
the store's, at the cache's scale: what something holds is kept, and the rest is
collected.

- **What holds a path there.** A gate that publishes a channel says, in the cache, what it
  needs kept (`provable/holds/<repository>/<target>.json`, where `<repository>` is a
  digest of where the channel is published, written each time it publishes): what the
  channel names now and what it named before its last move, on every system, as the
  channel's own offers are held on its machine, and for each deployment of it that
  publishes what it qualified, the newest path that qualified, which is what `deploy
  undo` goes back to. Each holds what it names and the closure of that, read from the
  cache's own records of each path's references, with no store. (A shared pass names its
  outputs by a manifest, and pushes nothing that needs holding.) That it was said, or why
  it could not be, is recorded beside the admission, and `show change` says it where the
  commit is published: what was held is read from a record, not from a gate having
  complained of nothing.
- **What lets it go.** A gate's next move replaces what it holds. A holds file not
  replaced for 30 days lapses, as a channel no gate has published to for 30 days does.
- **Nothing is deleted until holds have been said for as long.** A gate says what it holds
  when it publishes, so a channel that has not moved since holds began to be said holds
  nothing yet, and would lose what it offers. A collection therefore deletes nothing until
  it has seen holds files in the cache for 30 days, and says meanwhile what it would
  delete and how much; with no holds file at all, or one it cannot read, it deletes
  nothing.
- **The rest is collected, after a grace.** A path nothing holds is deleted once it has
  been in the cache for 7 days: a build pushed for an admission still waiting on another
  system, or a request not yet answered, is not yet named by any channel, and the grace
  is for it. Its record (`.narinfo`) goes before its contents, so a path is never listed
  that cannot be fetched.
- **Who collects.** A collection of the cache is part of the machine's one collection
  (`provable machine gc`), which collects whatever the machine has the right to: its own
  store always, and a binary cache it is declared to collect (`provable.gc`), as an
  authority the cache lets delete. One machine collects a cache. The cache's part is due
  once a day, since a path becomes collectable by its age alone and what a moved channel
  let go waits out the grace in any case, and it is recorded, each path deleted a line, so
  that a path a deployment failed to fetch can be said to have been collected, when and
  why. What it learned of each path's record is kept beside its records, since a record
  never changes once written. It holds nothing alone: a push during a collection is
  protected by the grace, not by a lock.
- **Records are not collected.** What provable keeps beside the builds (passes, rechecks,
  manifests, answers) is evidence, small, and kept, as on a machine.
- **Keeping more is another hold.** A hold is a named set of paths with its own rule for
  when it lapses, so keeping more is declaring another, not changing the collection: a
  release tagged to be kept is a holds file of its own (`provable/holds/<repository>/
  releases/<name>.json`) naming the paths of that commit's offers, which lapses when the
  tag is removed rather than after 30 days; a deployment that wants more to go back to
  holds its last few qualified paths rather than one. Not designed further until wanted.

## One evidence model, for faster feedback

What the pieces above add up to: provable keeps a theory of a repository and the evidence
for and against it. The theory says what a change can affect. Measurements of what
actually happened test it. Judgements decide from both, and effects change the world on a
judgement's word, each leaving an act. Every record is one of these four kinds (The model). They all serve one end: knowing
sooner, and rightly, what a change did.

**The four kinds.**

| Kind | What it is | Records today | How repeatable |
|---|---|---|---|
| Prediction | What the theory says a change can affect, stated before anything runs | a check's key and its fields; what a check declares of its confinement (`network`, `host`); a lock's store paths | A function of the change, the system, and the outputs it consumes. A consumed output was made by running its producer, so a consumer's key repeats only as far as its producer's build does (`outputs_agreed`), and a host check's key stands for tools the machine holds. |
| Measurement | What was seen when something ran: by whom, over what span, and what it cannot tell apart | a step record, its `started`, `ended` and phases; a pass (it passed, once, under its key); rechecks; events and samples; what confined the step (`output.confined`, `output.network`, `output.reads`); `output.observed`, `output.marks`, `output.store`; a pass or recheck another machine shared, as far as a gate reads it | From repeatable (a step whose key covers everything it asked) to the world's (networks, clocks, what else ran on the machine). Each says which, or its limits do. |
| Judgement | A decision read from other records, running nothing | admissions; explain; `evidence`; `taken`; whether a pass is still taken after its rechecks | Fully, over the records it reads. It can be made again from them, and `evidence --lean` states one as a term Lean checks. |
| Act | What an effect did to a resource in the world, recorded with the judgement that allowed it | a channel's move; a take (its lock change and push); a deployment; a removal by a budget. `deploy verify` is the measurement that confirms one. | Not repeatable: it happened once. What makes it evidence is the judgement it names and the measurement that it took hold. |

The evidence levels of the task model (Verified, Vouched, Declared, below) are a second
axis: how far a prediction's inputs are vouched for. `check(sample(step(task)))` under
observable tasks is the same kinds in motion: a step acts, a sample observes it, a check
judges.

Reuse is where they meet. The key predicts that its fields decide the outcome. A pass is
one measurement of that outcome. Reusing the pass is a judgement that rests on the
prediction (What reuse assumes). A recheck observes again and tests the prediction, and
the newest run under a key decides. The process observer, marked data and store gains
test the same claim from the side: whether a step reached past what its key covers.

**Rules the kinds impose**, so that the classification constrains and is not a relabelling
(not built as tests):
- A judgement reads records only. It runs nothing and asks the world nothing.
- A key holds no measurement but the outputs it consumes, each named, and the system.
- A measurement states its span and its limits, and of a resource, which one.
- An act names the judgement that allowed it and the one resource it changed.
- An act on a resource ends what every earlier measurement of that resource says of it.
- A transaction's record names its act, the measurement that confirmed it, and how it
  ended: kept, undone, or uncertain.
- Each record schema says which kind it is.

**What every record should share** (not built; each record now says these in its own
way): its schema and kind; what it is about (a key, a commit, a step); which provable made
it, on which machine and system; when (an instant, or a span for a measurement); what it
rests on, as the records it read by path or digest, so a chain can be walked without
knowing each kind; and a measurement's limits. The kinds stay many. What is shared is
how a record is written, found and cited. Records are written create-only; the few state
files replaced in place (Resources and cleanup) are not records.

**Faster feedback is the point, and the model has to keep it.** Evidence is what lets work
be skipped safely: a pass is reused because its key is trusted. Four places could make the
model slower. Each has a rule.

- **The theory's precision is the speed.** A check reruns when anything its key covers
  changes, so a key wider than what the check reads reruns more than the change could
  affect. Narrower inputs, or a family whose members each read less, rerun less. A
  narrower key is a stronger prediction, and observation holds it to account: a recheck or
  a store gain that contradicts it is recorded, not assumed away.
- **Determinism comes from content, not from running cold.** A step repeats because its
  inputs are named by content and found again. Running from an empty store proves nothing
  more about a key's inputs. It does test whether a build repeats (assumption (B)), which
  a recheck of outputs measures more cheaply. What the world costs is recorded instead,
  then avoided: `output.store` shows what a step fetched or copied each time. Not built:
  the paths a check fetches again after every garbage collection, held by a root the check
  owns, with a bound and a row under Resources and cleanup.
- **A judgement waits only for what its gate needs.**
  - *The fast path* gives the judgement: predicted reuse plus the checks the change
    affects. Each result is said as it ends (built: events, `sample`). Of the checks that
    may run next, the one that failed in its newest run goes first, then the one with the
    longest chain of recorded work after it (what waits on it starts sooner), then the
    quickest, by whole seconds and the runs recorded here (built). Steps that need nothing of each
    other run at once (built: `--jobs`, Every action a step).
  - *The assurance path* runs behind it and is never waited for: rechecks (built:
    `--then-recheck`), and an observed recheck (not built). The process observer is not
    on it: it watches the step's own command and costs the fast path its share, which is
    recorded.
  - Evidence keeps arriving after a judgement. A contradiction is taken by the next run and
    the next gate (built, for rechecks). A gate already admits on passes alone, so this
    weakens nothing that is guaranteed today. What it does not do yet is reach back: a
    commit already admitted, and possibly taken and deployed, is not marked when a pass it
    rests on is contradicted later. Not built: the contradiction recorded against each
    admitted commit whose chain holds that pass, and said by `evidence` and `taken`. A
    channel never moves back, so this informs and does not roll back. A target that
    must not be taken on such a pass can require its observations before it admits; until
    targets can name them, none does.
- **Reading stays fast as records accumulate.** Records are small and create-only, so
  they only grow. Not built: indexes over them for `taken`, `evidence` and a front end.
  Each would be derived from records alone, deletable and made again, with one owner and
  a bound.

**Time to signal (reported, built: `provable show signal`).** Beside time to explain (Practice),
this measures the tool: how long a run takes to say something of a change. It is measured
from a run's `beginning.json` (`started`) to the `ended` of its first step that failed, or,
when none did, of its last step. It is split into:
- evaluation (`output.evaluation_seconds`);
- waiting: for another run (`output.waited_for_run_seconds`) and for a machine-wide lock
  (the `exclusive` phase);
- the checks' commands (the `command` phase);
- provable's part: every other phase of `output.phases`;
- what no record accounts for: between and around steps, where nothing is timed.

Runs are reported by class: runs that ran something; runs where every step was reused,
which would pull a median down; runs cut short by the next run, whose unfinished steps
record nothing and would hide the slowest signals; and rechecks, behind and waited for by
no one. And by the provable command that made them: a build's run times no phases, so
counted with a check's it read as time no one accounted for. A gate's own time is not in
it. Nor is the time from an edit to the run that read it: nothing records an edit.

Measured on this repository on 2026-12-08, over its newest 300 runs. A `prove` that ran
(70) said something in 115 s at the median, 137 s at the 90th percentile; one where every
step was reused, in 1 s. Of the time to signal of the checks that ran, commands were 85%:
one family member (`tests.provable-cli`) 60%, and the member split from it for the shell
hook's tests 16%. provable's own phases were 10%, most of it adding outputs to the store
(5%). Evaluation was 1%, no run waited, and 5% is between and around steps, where no
phase times it. A `build` that ran (34) took 18 s at the median, none of it timed by
phase. Not built: phases for a build's step; and a budget for provable's part, a share of
each step's time apart from `command`, held by a check so that an observation that slows
every step fails in its first run.

**Order**, each useful alone:
1. Time to signal, reported from what runs record (built).
2. Narrower keys where it says the time goes: today one test family member, 60% of it.
3. Checks ordered by recorded time and past failures (built).
4. Roots for what a check fetches again and again, from `output.store`.
5. A later contradiction recorded against the commits it reaches.
6. The shared fields and the rules above, added to each record type as its schema next
   changes.
7. Indexes over records, once a reader is slow without one.
8. Targets that name the observations they require.

## Every action a step, a pipeline declared, run on change

What provable does is still several programs with loops of their own: `prove` runs checks
one after another, `build` its entries, `gate` judges, `admit` calls the three in turn, `take`
calls `admit`, a machine's look asks each channel, `deploy run` converges, `recheck` spends
a budget. Each decides on its own what comes next. The direction is one mechanism under all of
them.

**The step is the smallest unit that is scheduled.** Every action is a step: it has a name,
the steps it follows, the resources it holds alone, and a key where its result can be
reused, and it leaves one step record (`provable.step.v1`, already written by `prove` and
`build`). Each is one of the three kinds (The model): a check or a build computes; a
verify, a read of a channel and a check on a schedule observe; a channel's move, a take's
commit, a switch of a machine and a removal are effects. A gate is a computation whose
inputs are records, and what it leaves is a judgement. A command is then a request for
some steps, not a loop of its own.

**The pipeline is declared in Nix, and its edges are inferred where they can be.** The
flake already says most of it: `provable.checks` and `provable.builds` are steps; a check's
`consumes`, `each` and `needs` are edges; a target's requirements make its gate follow the
checks and builds it names, and its channel's move follow the gate; a machine's `take` and
`deploy` follow an input's channel. What a flake states is checked as a check's attributes
are; what can be inferred (that a gate follows what it requires) is not written twice.

**A change triggers what it can affect, and nothing else.** A change is a commit, a channel
that moved, an input that moved, or a time that passed. The keys say which steps it can
affect: a step whose key is the same is reused, which is the theory of software applied to
the whole pipeline and not to checks alone. What runs is the steps whose keys moved and the
steps that follow them. The triggers that exist (`provable machine hint`, a machine's interval,
`--then-recheck`) become one: a change arrives, the steps it reaches are scheduled.

**One scheduler decides what starts.** It is a function from the declared steps, what has
ended and what is running to what may start now, and, for each step that may not, why:
waiting for a step, for a resource (an `exclusive` name, a borrowed service, a cache slot),
or for capacity. Executors run what it says; each step's record says what it waited for and
how long, so time lost to waiting is evidence too (`provable show signal`). Steps that need
nothing of each other run at once. A run that must not overlap (one observed by time,
a recheck spending a fixed budget) asks for one at a time, and its records say so.

**Order**, each useful alone:
1. The scheduler, with `prove` as its first executor: checks and family members that need
   nothing of each other run at once (measured here: the two largest test members took
   71 s one after the other, 46 s at once). Built: `crate::schedule` decides, from the
   steps known, those ended and those running, what starts and why each other waits; `prove`
   runs each step on a thread of its own and keeps every record, event and pass as before,
   in the order steps end. A check's steps are known once every check it follows has ended,
   since a family's members are what its producer made. What a step holds alone is its
   `exclusive` names, the services it borrows and its cache slot. A run given an observer,
   and a recheck, run one step at a time. Each step says how it came to start
   (`output.scheduled`). What the store gained while a step ran (`output.store`) then
   includes what steps beside it gained, as it already included anything else on the
   machine.
2. Builds as steps in the same schedule, so that `admit` builds while it checks. Built in
   part: `admit`'s checks, builds and gate are three tasks of `crate::schedule::run`, the
   gate following the other two, which run at once with more than one job. A build's own
   entries are not yet steps of the check run's schedule, and one begun beside checks that
   fail runs to its end (it cannot be stopped part-way yet).
3. The gate and the channel's move as steps that follow what the target requires:
   `admit` becomes "run the target's steps".
4. `take`, `deploy` and verify as steps of a machine's pipeline, started by a channel's
   move.
5. One trigger: a change, the steps it reaches by their keys, and the schedule. Built, for
   time: a check declares when it runs of itself (`on.every`, seconds), and `provable prove --due`
   runs the checks whose newest recorded run is older than that. Whether one is due is a
   judgement over the step records, made again the same from them; what runs leaves the
   records any check does, so a periodic job whose effect is worth knowing (a garbage
   collection, with what `output.store` saw it do) is evidence like any other. The machine
   says only where the checkout is and how often to look (`provable.gate`); its timer, a
   systemd timer or a launchd interval, stays the clock. A check may also say it runs
   only when named (`on.named`): a measurement that costs too much to run but when someone
   asks for its answer is left out of a run of every check, is never due, and is reused as
   any check is when named again. Built, for a release: the store's
   garbage collection is a step of provable's own that each look takes after the checks,
   due when a root was let go since the last one (Resources and cleanup), and recorded as
   any step's result is: a look's checks, the readings a claim lacks on a parent's code
   and the collection are three tasks of `crate::schedule`, the collection last and
   holding the store, and a collection that does something is a step record (`gc`) of a
   run in the state folder, with what the store registered and removed while it ran.
   Not built: `on` for a commit, a channel's move or an input's, which the
   trigger above would take.

**What is declared and what is observed.** Work whose result should be evidence is declared
in the flake, as a check or a step with its trigger, and so is scheduled, keyed and recorded.
What a machine does that provable does not own (a timer configured elsewhere, the system
updating itself, another program filling the store) is not declared to provable and cannot
be: it is observed, as it shows in a step's span (`output.store`, the observer), and said
as the world's. Moving a job from the second to the first is a choice that buys evidence
of what it did.

The task model below is where the same steps are bound to production's inputs.

## A change says what it is, and points in history gather it

A commit says what changed in its tree and, in its message, why, in prose no program can
hold to account. The step records say what was observed of the commit, but not what the
change set out to do, so nothing compares the two. The direction is for a change to carry
a short claim of its own: what kind of change it is, and what should be observed because
of it. A claim is a prediction (One evidence model), written by whoever made the change and
tested by the steps that already run. Points in history (a release, a deployment, a
milestone) then gather claims and their verdicts, so a span of history can be read as what
it was meant to do and what was seen.

**A claim is a prediction about observations.** Each kind of change predicts something
provable can check, and a kind that predicts nothing checkable is only a message and is not
worth a kind:

| Kind | What it predicts | What tests it |
|---|---|---|
| `fix` | A named rule was broken and now holds; a named test states it | The test passes on the commit and fails on its parent: run on the parent, under the parent's key, as a recheck is run (red, then green) |
| `feature` | New behaviour, stated by named tests | The tests exist on the commit and pass; they are new or newly passing since the parent |
| `refactor` | Nothing observable changes | Every check that ran on both the parent and the commit ended the same, and no test was removed |
| `performance` | A named measure moves, by about how much | A measuring check (usually `exclusive = true`) on the parent and the commit, its value moved as said, beyond its own spread over earlier runs |
| `dependency` | An input moved; nothing else in the tree did | The lock changed and no other file did; the checks it reaches are the ones the keys say |
| `declaration` | What is declared to provable changed (a check, an attribute, a target) | The evaluation's steps differ from the parent's as said |

A change may make several claims; a commit with none is judged as today. The repository's
own rules become claims too: "a fix says which rule was broken, and the rule decides the
test" (AGENTS.md) is exactly a `fix` claim that provable can hold.

**Where a claim lives.** In the commit, as trailers (`Change: fix`, `Rule: …`, `Test: …`), so
it is written with the change, reviewed with it, signed with it, and carried by Git to every
machine without a store of provable's. The observations stay where they are, as step
records. The verdict on a claim is a judgement: a record (create-only, keyed by the commit
and claim) that names the claim, the records that test it, and whether they bore it out.
That makes it a judgement like the gate's, made again the same from the records, and one a
gate may require: a target can ask that every `fix` it admits was seen red, then green.

**A point gathers a span.** A point is a record naming a commit and the point before it.
What lies between them is a set of commits, and so a set of claims and verdicts: what the
span set out to do and what was seen of it. Read in order, points are a time axis made of
meaning rather than of commits: "when did this behaviour appear", "which points did this
measure move between", "what was claimed and never observed" are judgements over records.

**The point that matters most is a take.** A take already is one: a commit of the consumer
that moves its lock from one admitted commit of an input to a later one (A repository takes
what an input's gate admitted). The span it brings is the input's commits between the two,
with their claims and the verdicts the input's own gate recorded. So a take's own claim
need not be written by anyone: it is `dependency`, and it inherits what the span claimed.
What the consumer then observes tests those claims where they land:
- a `feature` of the input that the consumer uses shows in the consumer's checks;
- a `fix` the consumer was waiting on can be named by the consumer's own test, which then
  passes after the take and failed before it;
- a `refactor` of the input predicts that none of the consumer's checks end differently,
  which the take's run tests directly;
- a check of the consumer that fails after a take is said with the span's claims beside it
  ("took 5fcaa33..13f1b7a: notNow (feature), detached host checks (feature)"), which is most
  of explaining it.

A take that the consumer's gate refuses is then a contradiction of a claim of the input's,
recorded on the input's side as well: the input learns that a change it admitted broke a
consumer, which is the faster feedback a channel exists for. A release is the same point
made by hand, with notes generated from its claims; a deployment's convergence is a point
of a target's history. Neither needs more than the take does.

**For faster feedback.** A claim tells the scheduler what the author expects to change, so
the predicted observations run first: the named test of a `fix`, the measure of a
`performance` change. A claim that misses is said as soon as its test ends, before the rest
of the run, and it is a sharper signal than a failure ("this was meant to fix R, and R's
test still fails" against "a test failed"). A `refactor` claim can let a gate stop at the
first check that ended differently.

**What could make it worse, and the rule for each.**
- *Ceremony.* Claims are optional, and each kind exists only because provable checks it.
  A claim provable cannot test is not written as one.
- *Running the parent costs.* The red half of red-then-green runs only the named tests, and
  only under the parent's key; most parents have passes already, and a named test's run on
  the parent is reused like any other.
- *A claim the author got wrong.* A verdict that does not bear a claim out is recorded and
  shown, not failed by default; a target that relies on claims says so by requiring them.

**Order**, each useful alone:
1. Read the trailers into a claim and record the verdict of `fix` (red, then green) and
   `refactor` (nothing changed) for a commit `prove` ran, with the parent's passes. Built:
   reading them (`crate::claims`), and the gate's verdict on an admitted commit's `fix`,
   `feature`, `refactor` and `dependency` claims, from the passes its admission and its
   parent's stand on (each pass names its run, whose events say each test's end),
   recorded beside the admission and said. It is made at the gate, not at `prove`: a check
   runs before its commit exists, and only the admission ties passes to a commit. A fix's
   test is usually new with it, or changed by it, so the parent's passes never ran it:
   measured on this repository's history, of 8 recent commits, features with new tests
   were borne out and every fix was green with red unobserved. So red is run (built, for
   checks that declare their shape): after the gate admits a fix, `admit` makes a commit
   of the parent's tree with the fix's changes to the check's declared test files
   (`testFiles`), runs that one check there with only the named tests (`selectTests`), in
   a state folder of its own, and judges the claim again. A take's `dependency` claim had
   to allow a manifest's pinned commit moving with the lock, which the first rule (locks
   only) called a change of the tree's own.

   **The repository's shape is a gradient, not a gate.** Red needs to tell a test from
   the code it tests, and to run one test alone. provable cannot know either for every
   runner, so the check declares them, and a repository that does not is not refused:
   its fixes are judged green with red unobserved, and the record says exactly what about
   its shape keeps red from being seen (no `testFiles`; the test in a file declared as
   code; a test that needs what the fix added, which a test stating the rule through the
   interface the parent had would not; no `selectTests`, so every test ran). Each is a
   change to the repository that makes the feedback faster and sharper, so whoever
   searches the codebase for what to change (a person, or an agent reading the records)
   is pushed, one verdict at a time, toward a test suite whose fixes show red then green.
   Shapes differ by runner, and red is written against the event channel and two
   attributes rather than any runner: built and tested with pytest
   (`provable.lib.pytest`, whose plugin sends each test's end and keeps only the selected
   node ids, so a project writes nothing for provable in its suite) and with nextest
   (`provable.lib.cargo`). The helpers are the easy end of the gradient: a project that
   declares its suite with one has the shape red needs but for `testFiles`. Built too, for
   a fix whose test is in the same file as its code (Rust's inline `#[cfg(test)] mod
   tests`): the test's own lines are taken rather than its file, the parent's version of
   the file with the commit's test modules in it (`crate::inline_tests`), so a Rust project
   needs no `testFiles` for these. Not built: a test module inside another module, and the
   same for other languages' inline tests.
2. Takes as points: a take's record names the span it brings and the claims in it, and a
   consumer's run after a take says them beside any check that ended differently. Built:
   the take's record holds the span (`span`, the newest 100 commits and a count of the
   rest), its outcome says the span's kinds beside how it ended, and the commit that moves
   the lock lists each claiming commit and claims `Change: dependency` itself, so the
   consumer's own history carries what each take brought. Built too: the consumer's checks
   that ended otherwise than at the commit the branch was at are recorded (`differed`)
   and named beside the claims that might explain them, a `refactor`'s as contradicted.
3. A refused take recorded on the input's side, as a contradiction of what it admitted.
   Built, where the input's repository is on the consumer's machine: a take that says
   something of the commit (admitted, or refused by the consumer's checks, builds or
   gate) is told to each repository here whose gate admitted it (`taken_by/`), and the
   input's status says a refusal until the consumer's newer take of the commit is
   admitted. Not built: telling an input on another machine, which would go through its
   channel's remote.
4. A target may require claims' verdicts, as it requires checks. Built: `claims =
   "uncontradicted"` (no claim's verdict is `not_borne_out`) or `"borne_out"` (each is).
   The gate that publishes judges the claims before it decides, from the admission as it
   would be written, and they are one of its requirements; red, when a fix names its
   test, runs before that gate, which `admit` gates for twice (once without publishing,
   which red reads, then with red's finding). The first of the two does not wait for
   another system's part, so it often does not admit; red needs only this system's part,
   which says which check ran the test here, and runs when that is met. A target chooses how much of the gradient
   it holds a commit to: `uncontradicted` refuses only what an observation contradicts,
   so an unobserved claim (a test seen on another machine, a measure not yet read) does
   not hold a commit back.
5. `performance` claims, read from exclusive measuring checks over their spread; releases as
   points made by hand, with notes generated from claims. Built: a check sends each number
   it reads as a `measure` event, and a `performance` claim, or a `fix` proven by a measure
   rather than a test, is judged by the readings on the parent's inputs against those on
   the commit's (a step's key says which inputs it read, so a run at any commit with the
   same key counts): moved when there are three at least on each side and none overlap.
   The first real case was a fix that named a measure and no test, which the test rules
   could only call unobserved. A measuring check runs of itself after the gate, so a run
   of `prove` at the commit judges the claim again until it is no longer unobserved. Each
   such verdict says what it lacks (a check that sends no reading, too few readings), the
   same gradient as red's. Built too: when the parent has too few readings, each
   `provable prove --due` look runs the measuring check once on the parent's code, checked out
   apart and recorded apart from the branch's runs, as red runs a fix's test there, and
   judges the claim again; bounded, so a check that cannot read on the parent's code is
   not run there for ever. And by about how much it moved: median to median, with the
   nearest and farthest any reading at the commit is from any at the parent ("down by
   about 46% (36–58%)").
6. The scheduler runs a claim's predicted observations first. Built: of the checks that
   may run next, one whose recent runs observed a test the commit's `Test:` names or a
   measure its `Measure:` names (and what it follows) goes before the rest, before what
   failed last, so a claim that misses is said as soon as its check ends. Not built: a
   test new with the commit, which no run has observed yet, found by its files.

## One task model for CI and production

Where the pieces above are meant to lead: CI assembled from Nix-defined tasks with
structured concurrency, and a production task system built from the same tasks, so that
test and production differ only in what can be listed and recorded.

**Evidence levels.** Every input of a step is recorded with what vouches for its content,
and a target may require a minimum per input:

| Level | Who vouches | Cost |
|---|---|---|
| Verified | provable read every byte and the hash matched (a store path is always this) | a full read |
| Vouched | the storage's own checksum or version id | one metadata request |
| Declared | nobody: the flake says what it should be | none |

An input that cannot be verified, or takes too long to, is then a recorded choice rather
than a gap: main may accept a vouched corpus where a release requires a verified one.

**A task and its bindings.** A task is what a check is today, generalized: a command, an
environment (a Nix closure), named input slots, outputs, an authority, and supervision
(timeout, stop, strays). It leaves a record. A binding fills the slots: CI binds fixtures
(pinned into the store); production binds the real data (pinned by reference, or
observed). A lock already fixes the store paths a deployment runs, so production runs the
closure the checks passed against, not a rebuild of it.

**Every difference between test and production is a field.** They may differ only in:
the inputs bound (with content ids and evidence levels), the machine, the authority, and
where effects go (a writable scratch place in CI, the real system in production; writes
are declared outputs, never side channels). A production run's record has the same
schema as a check's, so explain compares a failed production run with the nearest passing
run of the same task: the same closure (the lock says so), which binding differs, which
machine, which authority. Time to explain then covers production, not only CI.

**Shape.** A slot may declare the shape it expects (a schema). A check holds the fixtures to
it and a read holds production data to it, so test data drifting from production data is
a recorded failure rather than a surprise.

**Structured concurrency.** Tasks form a tree under custody: a parent ends only when its
children are settled, stopping goes down the tree (provable-supervise's process groups,
grace and kill), and an outcome that cannot be known is `Uncertain`, never retried
blindly. Content-addressed outputs make running a finished task again safe, since its
result is found again; effects on outside systems are where it is not, which is why they
are declared and stepped.

**Order**, each step useful alone:
1. Checks that consume other checks' outputs (Checks keyed by what they consume).
2. Evidence levels on inputs, with pinned by reference.
3. Tasks with named slots and bindings; `provable run` with a production binding on one
   real dataset is the first production use.
4. Effects as declared outputs.
5. A scheduler, last, once one real workload has run on the steps before it.

**Prior art to learn from.** Dagster's software-defined assets with swappable IO managers
(the same asset bound to test or production storage) and Temporal's durable execution.
provable's own part is Nix closures as the identity of what ran and evidence on every
result; it does not remove production's hard problems (durable scheduling across
restarts, backpressure, partial failure of effects), which step 5 has to meet.

## Observable tasks

Sampling a run (above) reads what a step chose to say. This is where it leads: a task
declares how it can be observed, at what rate its observations may change, and what must
hold of them; observing it is a step of its own; and advancing a pipeline is a check over
what was observed. It refines step 4 of the task model above, effects as declared outputs,
by saying what an effect is.

**Two ways to sample a process.** *Passive*: the process says what changed, as events in
its log (built). It costs nearly nothing and sees only what the program chose to report.
*Active* (`sampler = active`): provable runs a sampler against the running process and reads
state it did not choose to report. A sampling profiler is the extreme, reading stacks and
memory without the program's help; it needs a debugger's rights (which macOS restricts) and
breaks whenever the program's insides change. Between the two is the form to build first: a
**declared read-only index**. The task declares the shape of its observable state (progress,
queue depths, the item in hand, a view of its own data structures) and a sampler program
that reads that shape from the running process: a snapshot file the task keeps, a read-only
socket, a mapped region. The index is a contract the task owns and changes with its code.

**A sampler is a step.** It is declared with the task (`samplers.progress = { command = …;
every = "2s"; }`, not an attribute yet), pinned and keyed like a check, and run by provable
during the task's step, confined to reading what the index names (given at a path), never
writing it. What it prints are events in the task's record, and what it cost (time, reads)
is recorded beside them, so a sampler that slows its task is seen in the records, not
guessed at. A sampler judges other code, so it is held to what a check is held to.

**Rates, declared like a sensor's bandwidth.** Each observable quantity declares how fast it
may change: a temperature a tenth of a hertz, a queue depth once a second, a phase a few
times a run. The declared rate does three things:

- *It schedules looking.* Each quantity is sampled at its own rate rather than all at the
  fastest one's, and a reader is woken when what it depends on is due to have changed.
  Aligning nearby wakeups to one, so many readers cost one look, is what operating systems
  call timer coalescing; propagating each stream's rate through what is computed from it is
  what synchronous languages call a clock calculus (Lustre's clocks, Esterel), and what
  multi-rate dataflow does between stages.
- *It bounds staleness.* A value read at `t` from a quantity declared to move at most `r` is
  off by at most `r × (now − t)`, so a consumer says how stale it may act on, and is told
  when that bound is about to pass.
- *It is checked.* A quantity that moved faster than declared is either a new fact about
  the world or a wrong declaration (aliasing, or a fault), and either is recorded, as a
  silence past its ordinary range is in the wake policy.

**`check(sample(step(task)))`.** The three compose:

- `step(task)`: the task runs: its shape (inputs, outputs, index) and the program that does it.
- `sample(...)`: the running step as a stream of observations: its events, and its
  samplers' at their declared rates. Recorded, so the stream can be read again.
- `check(...)`: a judgement over the stream, not only over the final outputs: progress never
  goes back; an event at least every 30 s; a service's turn never held more than five
  minutes; the declared rates kept. These are temporal properties checked against a recorded
  trace (runtime verification), declared with the task (`holds = [ … ]`, not an attribute
  yet), and part of its pass, so a pass says how the task behaved while it ran, not only
  what it left.

**Effects are sensors; advancing a step is a check of them.** An effect on the world (a
deployment switched, a record written, a service restarted) is declared as what it will be
seen to do: observations published into typed indexes. A deployment's effect is "the
service at this label runs this path and answers healthy"; a write's is "this key reads
back these bytes". A step advances a pipeline when the evidence collected while and after
it ran shows its declared effects observed: qualify, generalized. A step is then a check
that gathers evidence that the process computed what it was to compute *and* that its
effects happened, and a consumer downstream depends on those observations, at their
rates, rather than on a promise or a timer. A consumer may even start on a running
task's observations, "once the build has its first artifact", rather than on its end:
dataflow over partial results, with the same records behind it.

**Channels: a kind of event, declared.** An event's `kind` is a channel in all but
declaration, and its type is the Rust type it is sent as and read back into (Sampling a
run). Declaring a kind with the task (`events.progress = { … }`, not an attribute yet)
would add what the type does not say: a rate, and a name that stays the same across runs
so their histories compare. A channel is a step's events of one kind in order, and `--kind`
with `--after` is already a cursor on one. A schema beside the type is not planned: it
would be a second account of the type, worth having only for senders and readers that
cannot share it.

**Draining what tools already say.** Much of what a step could report is already encoded
by its tools for other readers: a compiler's diagnostics and artifacts as JSON, a test
runner's result for each test, a program's own tracing spans with their fields, probes a
profiler reads. Each is turned into events by an adapter beside the tool (a wrapper that
reads its structured output and sends events, a tracing subscriber that does), not by
provable learning each format. The first is built: a test's result as an event
(`provable-nextest-events`, under Sampling a run).

**What it would take, in order**, each useful alone: declared samplers on a check, run during
its step; declared rates, used by the wake policy and checked against the events; `holds`,
judged as part of a pass; effects declared as indexes, and qualify as their check; and,
last, consumers that depend on a running task's observations.

**Cautions.** Observing must not change what is observed: samplers are read-only and
confined, and their cost is in the record. An index is a contract, not a window into
memory: reading what a program did not promise to show is a profiler's tool, worth having
for a diagnosis and not for a claim. And a stream of observations is only as good as its
recall: the measures under Sampling a run (recall, precision, staleness) hold samplers to
account as they hold readers.

## Practice

- Time to explain, from what provable recorded alone, is a measure of the tool: the cases
  and strategies are in [docs/time_to_explain.md](time_to_explain.md).
- Tests check behaviour against real code in one process, with scripted fakes for remote
  services. No skip flags or fallbacks.
- Rust, built with plain Cargo in the Nix development shell; `cargo nextest run`. The
  toolchain is Rust's own release binaries at one exact version, named in the flake
  (through `rust-overlay`), for the shell and the `provable` package alike.
- Repository-owned file names use snake_case.
