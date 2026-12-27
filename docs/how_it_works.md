# How provable works

A short map of what a change goes through, what commands a person types, how machines
exchange information, and where things are stored. [design.md](design.md) opens with the
model this page rests on and explains why each part works the way it does;
[reference.md](reference.md) lists every command and file; [status.md](status.md) notes
where the code still falls short of what is described here.

provable is a single command-line program with no central server and no database:
everything it knows lives in files and Git refs, and nothing is trusted because of where it
came from—only because of the signature it carries.

## The model, in five lines

- A **step** is a *computation* (a check or a build: it reads only what it declares), an
  *observation* (it reads something in the world and changes nothing), or an *effect* (it
  changes one thing in the world).
- A computation leaves a **pass** under its **key**, the digest of everything it could
  read. An observation leaves a **measurement**. An effect leaves an **act**.
- A step is **due** when no recorded evidence covers the present state. Nothing else runs.
- **Admitting** a commit is a **judgement**: it reads records and runs nothing.
- A **take** and a **deploy** are **transactions**: an effect, the observation that
  confirms it, and how it ended.

Use `provable show run RUN` to see the steps of one run. To follow one step as it
runs, use `provable sample --run RUN STEP`.

## What a change goes through

A change is either a new commit in a repository or a new admitted commit on a channel that
the repository takes. provable compares each change against its recorded evidence. Anything
whose recorded evidence no longer covers its current state is due: a check whose key
changed, a build the binary cache does not hold, a dependency that has moved ahead of the
lock file, or a scheduled check whose time has come.

Every change then moves through the same five stages. At each stage it is in one of three
states: *done*; *waiting* on something provable can name; or *held*, with the reason
recorded. When a repository takes a change, that produces a new commit there, which goes
through the same five stages in turn.

| Stage | The question | What happens | Kind | What it leaves | Where it is declared |
|---|---|---|---|---|---|
| Proved | Do the checks pass with this change? | Each check whose key changed runs, confined, on a machine of each system the target asks for. Any check whose key did not change keeps its pass. | Computations | A pass for each check, under the key of everything the check could read, in the state folder of the machine that ran it. | The repository's `flake.nix`: each check, with its command, inputs, and shell (`provable.checks.<system>.<name>`). |
| Admitted | May this commit land? | The gate reads the passes, the builds in the binary cache, and the commit's claims, and decides. It runs nothing. | A judgement | An admission: every requirement, either met or with the reason it is not, and what the gate waited for. | The repository's `flake.nix`: a target, with the checks and builds it requires of each system, what it asks of claims, and whose passes it accepts (`provable.targets.<name>`). |
| Published | Where do others find what was admitted? | The target's channel moves forward to the commit, signed. | An effect, on the channel | A commit on `refs/provable/channel/<target>`. | The same target: what the channel offers and which authority signs it (`provable.targets.<name>.channel`, `channelAuthority`); plus the builds and the cache they go to (`provable.builds`, `provable.binaryCache`). |
| Taken | Does it work for what depends on it? | Whatever takes the channel updates its lock file to the commit and puts that commit through its own checks and its own gate. It keeps the move, or stays where it was and records why. | A transaction: an observation of the channel, an effect on the taking repository, and its gate's judgement | A commit in the taking repository, and how the take ended on its `refs/provable/taken/<input>`. | The taking repository's `flake.nix` (an input naming the channel) and the configuration of the machine that gates the taking repository (whose signature it requires on that channel). |
| Deployed | Is it running, and healthy? | A deployment brings what it manages to the admitted commit, and its verify confirms it there. | A transaction: an effect on the resource, then an observation of it | What the deployment did, and what its verify found. | The machine's configuration: what it deploys, whose signature it requires, the command that makes the change, and the command that verifies it. |

`provable show change` reads all five stages for one commit and shows where it stands.

Everything specific to a repository lives in two places, both Nix: its own `flake.nix` declares
its steps and what starts each, and each machine's configuration declares what that machine
is for. provable itself stores none of it.

### What starts a step, and which machine answers

Nothing runs just because a clock ticked or a loop came around. A step runs because
something changed that existing evidence does not cover, and each kind of change is
declared once in the repository it belongs to:

| What changed | What becomes due | Declared in the repository as |
|---|---|---|
| Someone asks for a commit to be admitted | Its checks and builds, then its gate | A target's requirements |
| A channel the repository takes moved | A take of that input | An input that names the channel |
| A branch a target judges moved | That target's gate, at the new commit | The target's `on.branch` |
| Time passed | A check that runs on a schedule | The check's `on.every` |
| A remote gate cannot prove a system | That system's checks and builds | A target's requirement for that system |
| A target's channel moved | A deploy | Nothing: who deploys is not for the repository to say |

A machine's configuration repeats none of that. It states which of three roles the machine
has, and what becomes due there follows automatically:

| The machine | What it handles | What it needs |
|---|---|---|
| **Gates** a repository | Everything that repository starts on its own: taking each of its inputs, running its scheduled checks, and admitting what lands on a branch a target judges | The repository's checkout, the keys that sign its channel, and the keys it requires each input's channel to carry |
| **Proves for** a repository gated elsewhere | That repository's checks and builds for this machine's system when its gate asks, plus its scheduled checks for this system, which only this machine can observe | The key the request must carry, and a checkout for the scheduled checks |
| **Deploys** a target | The change and its verify whenever the target's channel moves | The keys the channel must carry, and the two commands |

One machine gates a repository, so nothing races to move its lock file or its channel. If no
machine gates a repository, nothing in it starts on its own, and `provable status` says so
rather than leaving its branch unjudged in silence. How a machine notices a change
(looking on an interval, and immediately when hinted) is shared mechanism, the same for
all three roles.

### How repositories chain

The five stages do not stop at one repository. What one publishes, another takes, and a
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
  whoever takes it. A publisher therefore cannot make anyone else trust it, and does not
  need to know who depends on it.
- **There is one way a lock file moves.** A take updates it to a channel's new commit and
  runs that commit through the taking repository's own checks and gate: it ends either in a
  commit there or in a refusal naming the checks that failed. A machine's configuration
  takes its inputs the same way.
- **A deploy is what a machine does with an admitted commit.** Switching to its own
  configuration is one deployment, following that configuration's channel; installing an
  application is another. Each has a command that makes the change and a command that
  verifies it.
- **They chain together.** X is admitted; Y takes X through Y's gate; Y's channel moves; a
  machine's configuration takes Y through its gate; the machine deploys. Each arrow runs
  the five stages again in the repository it arrives in, and each stops where it fails
  without disturbing what came before it.

A configuration shared by several machines is gated by one machine, like any repository.
Its takes require only that every machine's configuration evaluates. Each machine then has
its own target that judges the branch and requires that machine's build, made by a machine
that proves for the repository, and each machine deploys its own target's channel. A
machine that is away holds back only itself. So a machine picks up a new commit after its
configuration builds, not seconds after the channel moved, and machines may be at different
commits for a while.

Converged is the state where every repository has taken the newest admitted commit of each
input it takes, and every deployment runs it. `provable converge` is one turn of the loop
that gets there: it reports what stands between here and converged, gives what is needed to
fix each held item (where it is, which check, what the take brought in, and who needs to
act), and asks whoever is to act to look now. An agent told to bring everything up to date
runs it, commits the fixes, and runs it again.

A pass is not signed where it is made: it is a file in the state folder of the machine that
ran the check, and that machine's gate reads it directly. Signing happens when a pass
leaves the machine: a gate whose target names a key for passes (`passAuthority`) copies
each pass it read beside the builds in the binary cache, signed by a key held by that
machine's hardware, and a remote gate accepts only a pass signed by a key its target pins
(`passKeys`).

```mermaid
sequenceDiagram
  participant D as A machine that gates
  participant G as Git remote
  participant B as Binary cache
  participant O as Another machine
  Note over D: prove runs each check confined and records a pass under its key
  Note over D: git commit
  D->>G: admit asks at its start for what it still needs (refs/provable/requests)
  D->>B: build puts built outputs there, signed
  D-->>O: hint, look now
  O->>G: fetches the wanted commit and checks who asked
  O->>B: signed note that it took the request: running, or waiting and why
  Note over O: prove and build, for its own system
  O->>B: its passes and builds, signed by its key
  B->>D: gate reads the shared passes and checks each signature
  Note over D: gate judges from records alone and writes the admission
  D->>G: the channel moves (refs/provable/channel), signed, and the branch lands
  D-->>O: hint, look now
  O->>G: fetches the channel and checks the signatures
  Note over O: take moves its lock file through its own gate, then deploy changes the machine and verifies
```

With a single system and nothing taking from it, the right-hand column is empty and the
gate decides from its own records alone.

## What a person types

| Command | Purpose |
|---|---|
| `provable prove` | Prove locally what a change made due: its checks and builds. |
| `provable admit TARGET` | Judge a commit and publish it, proving what is due first, or report what it is waiting on. |
| `provable ask TARGET [CHECK ...]` | Ask other machines for evidence of a commit, without waiting for it. |
| `provable take INPUT` | Update this repository's lock file to what an input's channel admitted, through this repository's gate. |
| `provable deploy NAME` | Bring what a deployment manages to the admitted commit and verify it (`verify` and `undo` are its two halves). |
| `provable gate` | Run one turn of this repository's gate: take each input whose channel moved, prove what is due, and admit each target whose branch moved. What a machine that gates the repository runs. |
| `provable status` | Show where each repository and this machine stand. |
| `provable show change [COMMIT]` | Show where one change stands, stage by stage, and what holds it. |
| `provable show board > board.html` | Render the same overview for the newest changes as one page: one row per change, one column per stage. |
| `provable show due`, `taken`, `costs`, `keys`, `signal`, `evidence` | Read what the records say: what a commit still lacks and which of that has been requested, how each take ended, where time goes, how right the keys are, how long runs take to answer, and the chain behind an admission. |
| `provable shell` | Start a shell or command in the project's environment. |
| `provable guide docs` | Print the rules for keeping a repository's documents. |

Setting up a machine or project uses `provable authority` (keys held by hardware) and
`provable root` (a command run as root on a machine, approved in person).

The commands mirror the stages: one verb per stage, plus `show` for reading records. The
jobs a machine keeps follow its roles—one for each repository it gates, one for each it
proves for, and one for each deployment, generated by provable's Nix modules—and each job
runs the command of its name (`provable gate`, `provable prove`, `provable deploy`). A
machine runs its jobs under one schedule: each holds what it must hold alone, jobs that
share nothing run in parallel within a limit on concurrent heavy work, and requests another
machine is waiting on go ahead of work nobody waits for. Everything else is machine upkeep
that belongs to no stage: collecting the store, hinting another machine to look, and
restarting a service safely. `provable --help` lists the commands in the table, and
`provable --help all` lists every command.

## How machines exchange information

provable has no custom network protocol. Machines share two stores and send two kinds of
small message.

| Path | Carries | How |
|---|---|---|
| A Git remote | Commits, and the refs under `refs/provable/` (below). | `git push`, `git fetch` |
| A binary cache | Built outputs, plus the passes, rechecks, and answers a machine shares beside them—all signed. | A folder or an object store |
| A hint | "Look now." Carries no content and no authority; the receiving machine looks early. | One connection to a host and port |

A machine doing work for another writes three signed, write-once records: that it took the
request, whether it is running it or what it is waiting for, and the answer. Whoever asked
can tell a request nobody has seen from one that is queued, and never waits on a machine
that has said nothing.

| Path | Carries | How |
|---|---|---|
| SSH | A request to run a command as root on another machine along with its signed approval, and that machine's own status when someone asks where a change stands there. | `ssh HOST provable …` |

Which machine, which cache, and which keys are never hardcoded in the program: each comes
from an argument, an environment variable, a project's `flake.nix`, or a machine's
configuration.

### What lives under `refs/provable/`

Every repository using provable uses the same ref names inside its own repository. Because
they are not branches, a plain clone does not fetch them and Git hosting pages do not list
them.

| Ref | Who writes it | Contents |
|---|---|---|
| `refs/provable/channel/<target>` | The repository's gate | The newest admitted commit and what is offered, one commit for each move, forward only. Signed, and co-signed with a count of its moves. What a taker names as its input. |
| `refs/provable/source/<target>` | The repository's gate | The admitted source commit itself, so it can be fetched whether or not its branch was pushed. Pinned by its hash in the channel's signed record. |
| `refs/provable/requests/<target>/<commit>` | The repository's gate | "Prove this commit for the systems I cannot." One ref per request, removed once that commit or a descendant is admitted. Signed like the channel; a builder checks the signature before acting. |
| `refs/provable/taken/<input>` | A repository that takes `<input>` | How each take ended: commits and check names, nothing else. Signed like its channel when it has a key. |
| `refs/provable/verified/<target>/<deployment>` | A deployment | What it proved in place. Signed. |

Everything acted on is checked first: a repository or machine takes a channel's move, and a
builder takes a request, only when it is signed by a key that the one acting has pinned.
`taken` is read only to report where a change stands and nothing acts on it; a reader given
the repository's key reads only what that key signed, and one given no key notes that what
it read is unchecked.

## Where things are kept

| Place | Scope | Holds |
|---|---|---|
| The Git repository | Shared through its remote | Source, `authorities.lock`, and the refs above. |
| `.provable/` | One repository on one machine | Every run with its logs and events, the passes, recheck results, what runs read, admissions, claims, and takes. |
| The cache folder | One machine | Kept build folders, GC roots holding store paths, the machine's status, and remote root requests waiting for approval. |
| The binary cache | Shared between machines | Built outputs, and under `provable/` what machines share about them, signed. |
| Key hardware | One machine | Private keys that never leave the machine, used by name. |

The rule for what goes where: a judgement about a commit is small and goes in Git, where
anyone who can read the repository can read it. The measurements behind a judgement
(passes, runs, logs) are large or numerous, and stay beside the builds and on the machine
that made them. Records are JSON files, written once and never edited.

## What a pass rests on

Because a pass is reused without running anything, everything depends on its key. The key
is a prediction that its fields determine the outcome, and it can be wrong in two ways.
Both are tracked by `provable show keys`:

- **Too narrow:** the command read something its key does not hold, so a reused pass could
  be wrong. Confinement refuses such reads; passes are run again in the background and
  compared; and a run watched by an observer reports what it opened outside its key.
- **Too wide:** the key includes a file the command never reads, so the check runs again
  unnecessarily. Each run records what it read, and a run whose key changed only in files
  its last pass never read is predicted to end the same way, and then observed.

The formal statement of when reuse is sound, along with what it assumes, lives in Lean
([proofs/reuse.lean](../proofs/reuse.lean)) and in [design.md](design.md), *What reuse
assumes*.
