# How provable works

A short map: what a change goes through, what a person types, how machines exchange
information, and where things are kept. [design.md](design.md) opens with the model this
page stands on and says why each part is as it is; [reference.md](reference.md) lists every
command and file; [status.md](status.md) says where the code falls short of what
is described here.

provable is one command-line program. It has no server and no database: what it knows is
in files and Git refs, and nothing is trusted for where it came from, only for the
signature it carries.

## The model, in five lines

- A **step** is a *computation* (a check, a build: it reads only what it declares), an
  *observation* (it reads something in the world and changes nothing), or an *effect* (it
  changes one thing in the world).
- A computation leaves a **pass** under its **key**, the digest of everything it could
  read. An observation leaves a **measurement**. An effect leaves an **act**.
- A step is **due** when no recorded evidence covers the present. Nothing else runs.
- **Admitting** a commit is a **judgement**: it reads records and runs nothing.
- A **take** and a **deploy** are **transactions**: an effect, the observation that
  confirms it, and how it ended.

## What a change goes through

A change is either a new commit in a repository or a new admitted commit on a channel the
repository takes. provable compares each change against the evidence it has recorded.
Anything whose recorded evidence no longer covers its current inputs is due: a check whose
key changed, a build the binary cache does not hold, a dependency that has moved ahead of
the lock file, a check that runs on a schedule and whose time has come.

Every change then passes through the same five stages. At each stage it is in one of three
states: *done*; *waiting* on something provable can name; or *held*, with the reason
recorded. When a repository takes a change, that produces a new commit there, which passes
through the same stages in turn.

| Stage | The question | What happens | Kind | What it leaves | Where it is declared |
|---|---|---|---|---|---|
| Proved | Do the checks pass with this change? | Each check whose key moved runs, confined, on a machine of each system the target asks. A check whose key did not move keeps its pass. | Computations | A pass for each check, under the key of everything the check could read, in the state folder of the machine that ran it. | The repository's `flake.nix`: each check, with its command, inputs and shell (`provable.checks.<system>.<name>`). |
| Admitted | May this commit go in? | The gate reads the passes, the builds in the binary cache and the commit's claims, and decides. It runs nothing. | A judgement | An admission: every requirement, met or why not, and what the gate waited for. | The repository's `flake.nix`: a target, with the checks and builds it requires of each system, what it asks of claims, and whose passes it takes (`provable.targets.<name>`). |
| Published | Where do others find what was admitted? | The target's channel moves forward to the commit, signed. | An effect, on the channel | A commit on `refs/provable/channel/<target>`. | The same target: what the channel offers and which authority signs it (`provable.targets.<name>.channel`, `channelAuthority`); the builds and the cache they go to (`provable.builds`, `provable.binaryCache`). |
| Taken | Does it work for what depends on it? | Whatever takes the channel moves its lock file to the commit and puts that through its own checks and its own gate. It keeps the move, or stays where it was and says why. | A transaction: an observation of the channel, an effect on the taking repository, its gate's judgement | A commit in the taking repository, and how the take ended on its `refs/provable/taken/<input>`. | The taking repository's `flake.nix`: an input that names the channel. And the configuration of the machine that gates the taking repository: whose signature it requires on that channel. |
| Deployed | Is it running, and well? | A deployment brings what it looks after to the admitted commit, and its verify proves it there. | A transaction: an effect on the resource, then an observation of it | What the deployment did, and what its verify found. | The machine's configuration: what it deploys, whose signature it requires, the command that makes the change and the one that verifies it. |

`provable show change` reads all five for one commit and says where it stands.

So what is particular to a repository is in two places, both Nix. Its own `flake.nix` says
what its steps are and what starts each. The configuration of each machine says what that
machine is for. provable itself holds none of it.

### What starts a step, and which machine answers

Nothing runs because a clock ticked or a loop came round. A step runs because something
changed that its evidence does not cover, and each kind of change is declared once, in the
repository it belongs to:

| What changed | What becomes due | Declared in the repository as |
|---|---|---|
| Someone asks for a commit to be admitted | Its checks and builds, then its gate | A target's requirements |
| A channel the repository takes moved | A take of that input | An input that names the channel |
| A branch a target judges moved | That target's gate, at the new commit | The target's `on.branch` |
| Time passed | A check that runs of itself | The check's `on.every` |
| A gate elsewhere cannot prove a system | That system's checks and builds | A target's requirement of that system |
| A target's channel moved | A deploy | Nothing: who deploys is not the repository's to say |

A machine's configuration does not repeat any of that. It says which of three things the
machine is for, and what is due there follows:

| The machine | So it answers | It needs |
|---|---|---|
| **Gates** a repository | Everything that repository starts of itself: taking each of its inputs, its checks that run on a schedule, admitting what lands on a branch a target judges | The repository's checkout, the keys that sign its channel, and the keys it requires each input's channel to carry |
| **Proves for** a repository gated elsewhere | That repository's checks and builds for this machine's system, when its gate asks; and its checks that run on a schedule for this machine's system, which only this machine can observe | The key the request must carry, and a checkout for the checks that run on a schedule |
| **Deploys** a target | The change and its verify, when the target's channel moves | The keys the channel must carry, and the two commands |

One machine gates a repository, so nothing races to move its lock file or its channel. A
repository that no machine gates has nothing that starts of itself, and `provable status`
says so rather than leaving its branch unjudged in silence. How a machine notices a change
(it looks on an interval, and at once when told to) is mechanism, and is the same for all
three.

### How repositories chain

The stages do not end at one repository. What one publishes, another takes, and a
machine's configuration is a repository like any other.

```mermaid
flowchart LR
  X["Repository X<br/>its flake: checks, a target, a channel key"]
  CX(("X's channel"))
  Y["Repository Y<br/>an input names X's channel"]
  CY(("Y's channel"))
  C["A machine's configuration<br/>inputs name the channels it takes,<br/>and it pins their keys"]
  CC(("its channel"))
  M["The machine"]
  X -- "admitted: the channel moves, signed" --> CX
  CX -- "take: Y's lock file moves,<br/>through Y's own checks and gate" --> Y
  Y -- "admitted: Y's channel moves,<br/>and Y says how the take ended" --> CY
  CX -- "take" --> C
  CY -- "take" --> C
  C -- "admitted" --> CC
  CC -- "deploy: the change, then the verify" --> M
```

- **A publisher never names who takes from it.** X declares what it proves and publishes.
  Who takes X, and which keys they require X's channel to be signed by, is declared by
  whoever does it. So a publisher cannot widen whom it is trusted by, and need not know who
  depends on it.
- **There is one way a lock file moves.** A take moves it to a channel's new commit and
  puts that through the taking repository's own checks and gate: it ends in a commit there,
  or in a refusal that names the checks that failed. A machine's configuration is taken for
  in the same way.
- **A deploy is what a machine does with an admitted commit.** Switching to its own
  configuration is one deployment, of that configuration's channel; an application it
  installs is another. Each has the command that makes the change and the one that
  verifies it.
- **They chain.** X is admitted; Y takes X through Y's gate; Y's channel moves; a machine's
  configuration takes Y through its gate; the machine deploys. Each arrow is the five
  stages again, for the repository it arrives in, and each is held where it fails without
  disturbing what came before it.

A configuration several machines share is gated by one machine, like any repository. Its
takes ask only that every machine's configuration evaluates. Each machine then has its own
target, which judges the branch and requires that machine's build, made by a machine that
proves for the repository; and each machine deploys its own target's channel. A machine
that is away holds back only itself. So a machine picks up a new commit after its configuration
builds, not seconds after the channel moved, and machines may stand at different commits
for a while.

Converged is the state where every repository has taken the newest admitted commit of what
it takes and every deployment runs it. `provable converge` is one turn of the loop that
gets there: it says what stands between here and converged, gives for each thing held
what is needed to fix it (where, which check, what the take brought, whose it is to act),
and asks whoever is to act to look. An agent told to bring everything up to date runs it,
commits the fixes, and runs it again.

A pass is not signed where it is made: it is a file in the state folder of the machine
that ran the check, and that machine's gate reads it as its own. It is signed when it
leaves the machine: a gate whose target names a key for passes (`passAuthority`) copies
each pass it read beside the builds in the binary cache, signed by a key that machine's
hardware holds, and a gate elsewhere takes only a pass signed by a key its target pins
(`passKeys`).

```mermaid
sequenceDiagram
  participant D as A machine that gates
  participant G as Git remote
  participant B as Binary cache
  participant O as Another machine
  Note over D: check runs each check confined and records a pass under its key
  Note over D: git commit
  D->>B: build puts built outputs there, signed
  D->>G: gate says what it still needs (refs/provable/requests)
  D-->>O: hint, look now
  O->>G: fetches the commit that is wanted, and checks who asked
  O->>B: a signed note that it took the request: running, or waiting and for what
  Note over O: check and build, for its own system
  O->>B: its passes and builds, signed by its key
  B->>D: gate reads the shared passes and checks each signature
  Note over D: gate judges from records alone and writes the admission
  D->>G: the channel moves (refs/provable/channel), signed, and the branch lands
  D-->>O: hint, look now
  O->>G: fetches the channel and checks the signatures
  Note over O: take moves its lock file through its own gate, then deploy changes the machine and verifies
```

With one system and nothing taking from it, the right-hand column is empty and the gate
decides from its own records.

## What a person types

| Command | For |
|---|---|
| `provable prove` | Prove here what a change made due: its checks and its builds. |
| `provable admit TARGET` | Judge a commit and publish it, proving first what is due; or say what it waits on. |
| `provable ask TARGET [CHECK ...]` | Ask other machines for evidence of a commit, and go on. |
| `provable take INPUT` | Move this repository's lock file to what an input's channel admitted, through its own gate. |
| `provable deploy NAME` | Bring what a deployment looks after to the admitted commit and verify it; `verify` and `undo` are its two halves by name. |
| `provable gate` | One turn of this repository's gate: take each input whose channel moved, prove what has come due, admit each target whose branch moved. What a machine that gates the repository runs. |
| `provable status` | Where each repository and this machine stand. |
| `provable show change [COMMIT]` | Where one change stands, stage by stage, and what holds it. |
| `provable show board > board.html` | The same for the newest changes, as one page: a row a change, a column a stage. |
| `provable show due`, `taken`, `costs`, `keys`, `signal`, `evidence` | What the records say: what a commit still lacks and what of it is asked for, how each take ended, where time goes, how right the keys are, how long runs take to answer, the chain behind an admission. |
| `provable shell` | The project's own environment. |
| `provable guide docs` | How a repository's documents are kept. |

Setting a machine or a project up uses `provable authority` (keys the hardware holds) and
`provable root` (a command run as root on a machine, approved in person).

The commands follow the stages: one verb for each, and `show` for reading. The jobs a
machine keeps follow what it is for (one for each repository it gates, one for each it
proves for, one for each deployment, which provable's Nix modules generate), and each runs
the command of its name: `provable gate`, `provable prove`, `provable deploy`. A machine runs its
jobs in one schedule: each holds what it must hold alone, those that share nothing run at
once within a count of how much heavy work the machine does at a time, and what another
machine was told is taken goes before what nobody waits for. What is left is a
machine's upkeep, which is no stage: collecting the store, telling another machine to
look, restarting a service safely. `provable --help` says the commands in the table, and
`provable --help all` every command.

## How machines exchange information

There is no protocol of provable's own. Machines share two stores and send two kinds of
small message.

| Path | Carries | How |
|---|---|---|
| A Git remote | Commits, and the refs under `refs/provable/` (below). | `git push`, `git fetch` |
| A binary cache | Built outputs, and beside them the passes, the runs of them again, and the answers a machine shares. All signed. | A folder or an object store |
| A hint | "Look now." No content and no authority: the machine that gets it looks early. | One connection to a host and port |

A machine that does work for another says three things, each a signed record written once:
that it took the request, whether it is running it or what it waits for, and the answer.
So whoever asked can tell a request nobody has seen from one that is queued, and never
waits on a machine that has said nothing.

| SSH | A request to run a command as root on another machine and its signed approval; and that machine's own status, when someone asks where a change stands there. | `ssh HOST provable …` |

Which machine, which cache and which keys are never in the program: each is an argument,
an environment variable, or a declaration in a project's `flake.nix` or a machine's
configuration.

### What lives under `refs/provable/`

Every repository that uses provable uses the same names, in its own repository. They are
not branches: a plain clone does not bring them and a Git host's pages do not list them.

| Ref | Who writes it | Says |
|---|---|---|
| `refs/provable/channel/<target>` | The repository's gate | The newest admitted commit and what is offered, one commit for each move, forward only. Signed, and co-signed with a count of its moves. What a taker names as its input. |
| `refs/provable/source/<target>` | The repository's gate | The admitted source itself, so it can be fetched whether or not its branch was pushed. Pinned by its hash in the channel's signed record. |
| `refs/provable/requests/<target>/<commit>` | The repository's gate | "Prove this commit for the systems I cannot." One ref for each request, removed once it or a later commit is admitted. Signed as the channel is; a machine that builds checks the signature before it acts. |
| `refs/provable/taken/<input>` | A repository that takes `<input>` | How each of its takes ended: commits and the names of its checks, nothing else. Signed as its channel is when it has a key. |
| `refs/provable/verified/<target>/<deployment>` | A deployment | What it proved in place. Signed. |

What is acted on is checked first: a channel's move is taken, and a builder takes a
request, only when it is signed by a key the one acting pins. `taken` is read to say where
a change stands and nothing acts on it; a reader given the repository's key reads only what
that key signed, and one given none says what it read is unchecked.

## Where things are kept

| Place | Scope | Holds |
|---|---|---|
| The Git repository | Shared through its remote | Source, `authorities.lock`, and the refs above. |
| `.provable/` | One repository on one machine | Every run with its logs and events, the passes, what running a pass again found, what a run read, admissions, claims, takes. |
| The cache folder | One machine | Kept build folders, the roots that hold things from garbage collection, the machine's status, what waits for root elsewhere. |
| The binary cache | Shared between machines | Built outputs, and under `provable/` what machines share about them, signed. |
| Key hardware | One machine | Private keys that do not leave it, used by name. |

The rule for what goes where: a judgement about a commit is small and goes in Git, where
whoever can read the repository can read it. The measurements behind a judgement (passes,
runs, logs) are large or many, and stay beside the builds and on the machine that made
them. Records are JSON, written once and never edited.

## What a pass rests on

A pass is reused without running anything, so everything rests on its key. The key is a
prediction, that its fields decide the outcome, and it can be wrong two ways. Both are
metrics provable reports (`provable show keys`):

- **Too narrow**: the command read something the key does not hold, and a reused pass
  could be wrong. Confinement refuses that; passes are run again in the background and
  compared; and a run a machine's observer watched says what it opened outside its key.
- **Too wide**: the key holds a file the command never reads, and the check runs again
  for nothing. Each run records what it read, and a run whose key moved only by files its
  last pass never read is predicted to end the same, and then seen.

The statement of when reuse is sound, and what it assumes, is in Lean
([proofs/reuse.lean](../proofs/reuse.lean)) and in design.md, What reuse assumes.
