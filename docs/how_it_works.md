# How provable works

A short map: what a change goes through, what a person types, how machines exchange
information, and where things are kept. [design.md](design.md) says why each part is as it
is, and [reference.md](reference.md) lists every command, option and file. This page says
what is built unless it says otherwise; its last section is the shape the tool is moving
toward.

provable is one command-line program. It has no server and no database: what it knows is
in files and Git refs, and nothing is trusted for where it came from, only for the
signature it carries.

## What a change goes through

A change is either a new commit in a repository or a new admitted commit on a channel the
repository follows. provable compares each change against the evidence it has recorded.
Anything whose recorded evidence no longer covers its current inputs is *due*: a check
whose key changed, a build the binary cache does not hold, a dependency that has moved
ahead of the lock, a check that runs on a schedule and whose time has come.

Every change then passes through the same five stages. At each stage it is in one of three
states: *done*; *waiting* on something provable can name; or *held*, with the reason
recorded. When a repository takes a change, that produces a new commit there, which passes
through the same stages in turn.

| Stage | The question | What happens | What it leaves | Where it is declared |
|---|---|---|---|---|
| Proved | Do the checks pass with this change? | Each check whose key moved runs, confined, on a machine of each system the target asks. A check whose key did not move keeps its pass. | A pass for each check, under the key of everything the check could read, in the state folder of the machine that ran it. | The repository's `flake.nix`: each check, with its command, inputs and shell (`provable.checks.<system>.<name>`). |
| Admitted | May this commit go in? | The gate reads the passes, the builds in the binary cache and the commit's claims, and decides. It runs nothing. | An admission: every requirement, met or why not, and what the gate waited for. | The repository's `flake.nix`: a target, with the checks and builds it requires of each system, what it asks of claims, and whose passes it takes (`provable.targets.<name>`). |
| Published | Where do others find what was admitted? | The target's channel moves forward to the commit, signed. | A commit on `refs/provable/channel/<target>`. | The same target: what the channel offers and which authority signs it (`provable.targets.<name>.channel`, `channelAuthority`); the builds and the cache they go to (`provable.builds`, `provable.binaryCache`). |
| Taken | Does it work for what depends on it? | A repository that follows moves its lock to the commit and puts that through its own checks and its own gate. It keeps the move, or stays where it was and says why. | A commit in the following repository, and how the take ended on its `refs/provable/taken/<input>`. | The following repository's `flake.nix`: an input that names the channel. And the configuration of the machine that takes: which input, and whose signature it requires (`provable.take.<name>`). |
| Deployed | Is it running, and well? | A machine that follows switches to it, and a deployment's verify command proves it. | The follower's state on the machine, and what a deployment qualified. | The machine's configuration: what it follows, whose signature it requires, the command that switches and the one that verifies (`provable.follow.<name>`). |

`provable show change` reads all five for one commit and says where it stands.

So what is particular to a repository is in two places, both Nix: its own `flake.nix` says
what proves a change and what admits and publishes it, and the configuration of each
machine that follows says what that machine takes and deploys. provable itself holds none
of it.

### How repositories chain

The stages do not end at one repository. What one publishes, another takes, and what that
one publishes, a machine follows.

```mermaid
flowchart LR
  X["Repository X<br/>its flake: checks, a target, a channel key"]
  CX(("X's channel"))
  Y["Repository Y<br/>an input names X's channel"]
  CY(("Y's channel"))
  C["A machine's configuration<br/>declares what it takes and follows,<br/>and pins the keys"]
  M["The machine"]
  X -- "admitted: the channel moves, signed" --> CX
  CX -- "take: Y's lock moves,<br/>through Y's own checks and gate" --> Y
  Y -- "admitted: Y's channel moves,<br/>and Y says how the take ended" --> CY
  CX -- "follow" --> C
  CY -- "follow" --> C
  C -- "switch, then verify" --> M
```

- **A publisher never names who follows it.** X declares what it proves and publishes. Who
  takes or follows X, and which keys they require X's channel to be signed by, is declared
  by the machine that does it. So a publisher cannot widen whom it is trusted by, and need
  not know its followers.
- **There are two ways to consume a channel.** A *take* moves another repository's lock to
  the new commit and puts that through that repository's own gate: it ends in a commit
  there, or in a refusal that names the checks that failed. A *follow* moves a machine
  configuration's lock and switches the machine. One follower on each machine makes every
  such move.
- **They chain.** X is admitted; Y takes X through Y's gate; Y's channel moves; a machine
  follows Y and switches. Each arrow is the five stages again, for the repository it
  arrives in, and each is held where it fails without disturbing what came before it.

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
  D->>G: gate says what it still needs (refs/provable/wanted)
  D-->>O: hint, look now
  O->>G: fetches the commit that is wanted, and checks who asked
  Note over O: check and build, for its own system
  O->>B: its passes and builds, signed by its key
  B->>D: gate reads the shared passes and checks each signature
  Note over D: gate judges from records alone and writes the admission
  D->>G: the channel moves (refs/provable/channel), signed, and the branch lands
  D-->>O: hint, look now
  O->>G: its follower fetches the channel and checks the signatures
  Note over O: take moves its lock through its own gate, then deploy switches and verifies
```

With one system and nothing following, the right-hand column is empty and the gate decides
from its own records.

## What a person types

| Command | For |
|---|---|
| `provable check` | Prove here what a change made due. |
| `provable admit TARGET` | Take a commit through every stage, or say what it waits on. |
| `provable status` | Where each repository and this machine stand. |
| `provable show change [COMMIT]` | Where one change stands, stage by stage, and what holds it. |
| `provable show board > board.html` | The same for the newest changes, as one page: a row a change, a column a stage. |
| `provable show costs`, `keys`, `signal`, `evidence` | What the records say: where time goes, how right the keys are, how long runs take to answer, the chain behind an admission. |
| `provable shell` | The project's own environment. |

Setting a machine or a project up uses `provable authority` (keys the hardware holds) and
`provable root` (a command run as root on a machine, approved in person).

What the jobs a machine keeps run (a follower, a deployment, a builder, which provable's
Nix modules generate), and what provable runs itself, is under one word: `provable job
gate`, and so `build`, `take`, `taken`, `due`, `recheck`, `hint`, `service` and `gc`. They
are documented in the reference and seldom typed. `provable --help` says the commands in
the table; `provable job --help` these; `provable --help all` every command.

## How machines exchange information

There is no protocol of provable's own. Machines share two stores and send two kinds of
small message.

| Path | Carries | How |
|---|---|---|
| A Git remote | Commits, and the refs under `refs/provable/` (below). | `git push`, `git fetch` |
| A binary cache | Built outputs, and beside them the passes, the runs of them again, and the answers a machine shares. All signed. | A folder or an object store |
| A hint | "Look now." No content and no authority: the machine that gets it runs its follower early. | One connection to a host and port |
| SSH | A request to run a command as root on another machine and its signed approval; and that machine's own status, when someone asks where a change stands there. | `ssh HOST provable …` |

Which machine, which cache and which keys are never in the program: each is an argument,
an environment variable, or a declaration in a project's `flake.nix` or a machine's
configuration.

### What lives under `refs/provable/`

Every repository that uses provable uses the same names, in its own repository. They are
not branches: a plain clone does not bring them and a Git host's pages do not list them.

| Ref | Who writes it | Says |
|---|---|---|
| `refs/provable/channel/<target>` | The repository's gate | The newest admitted commit and what is offered, one commit for each move, forward only. Signed, and co-signed with a count of its moves. What a follower names as its input. |
| `refs/provable/source/<target>` | The repository's gate | The admitted source itself, so it can be fetched whether or not its branch was pushed. Pinned by its hash in the channel's signed record. |
| `refs/provable/wanted/<target>` | The repository's gate | "Prove this commit for the systems I cannot." Signed as the channel is; a machine that builds checks the signature before it acts. |
| `refs/provable/taken/<input>` | A repository that follows `<input>` | How each of its takes ended: commits and the names of its checks, nothing else. Signed as its channel is when it has a key. |
| `refs/provable/qualified/<target>/<deployment>` | A deployment | What it proved in place. Signed. |

What is acted on is checked first: a follower takes a channel's move, and a builder takes a
request, only when it is signed by a key that follower or builder pins. `taken` is read to
say where a change stands and nothing acts on it; a reader given the repository's key
reads only what that key signed, and one given none says what it read is unchecked.

## Where things are kept

| Place | Scope | Holds |
|---|---|---|
| The Git repository | Shared through its remote | Source, `authorities.lock`, and the refs above. |
| `.provable/` | One repository on one machine | Every run with its logs and events, the passes, what running a pass again found, what a run read, admissions, claims, takes. |
| The cache folder | One machine | Kept build folders, the roots that hold things from garbage collection, the machine's status, what waits for root elsewhere. |
| The binary cache | Shared between machines | Built outputs, and under `provable/` what machines share about them, signed. |
| Key hardware | One machine | Private keys that do not leave it, used by name. |

The rule for what goes where: a verdict about a commit is small and goes in Git, where
whoever can read the repository can read it. The evidence behind a verdict (passes, runs,
logs) is large or many, and stays beside the builds and on the machine that made it.
Records are JSON, written once and never edited.

## What a pass rests on

A pass is reused without running anything, so everything rests on its key. A key can be
wrong two ways, and both are measured (`provable show keys`):

- **Too narrow**: the command read something the key does not hold, and a reused pass
  could be wrong. Confinement refuses part of that; passes are run again in the background
  and compared; and a run a machine's observer watched says what it opened outside its
  key.
- **Too wide**: the key holds a file the command never reads, and the check runs again
  for nothing. Each run records what it read, and a run whose key moved only by files its
  last pass never read is predicted to end the same, and then seen.

The statement of when reuse is sound, and what it assumes, is in Lean
([proofs/reuse.lean](../proofs/reuse.lean)) and in design.md, What reuse assumes.

## The shape it is moving toward

Not built, or built in part. Each is a direction, not a promise of a date.

- **One word for moving a lock.** Today there are two, for one act. A *take* moves a
  repository's lock to a channel's new commit through that repository's checks and gate. A
  *follow* moves a machine configuration's lock to it through no gate, and then builds the
  configuration and switches the machine. The first step is the same, and a machine's
  configuration is a repository like any other. The shape intended:
  - *Take* is the only way a lock moves, a machine configuration's included: the move is a
    commit that passes the configuration's own checks and gate, or is held and says why.
  - *Deploy* is what a machine does with an admitted commit: switching to its own
    configuration is one deployment, of that configuration's channel, and an application it
    installs is another. Each has the command that switches and the one that verifies.
  - So every consumer is taken, and some are then deployed, as the stages already say; and
    what a machine declares is which repositories it takes for, and what it deploys.

  What it costs: a machine picks up a new commit after its configuration's checks have
  passed, not seconds after the channel moved; and a configuration whose own checks are
  broken stops moving until someone mends it or deploys by hand. Not built, and not
  decided in its details: which machine takes for a configuration several machines share,
  and what its target requires of each.
- **A board that stays current.** `show board` writes a page of the newest changes at the
  moment it is asked. One that is written again as records change, or that covers several
  repositories at once, is not built.
- **Who follows what, written once.** A repository that follows says so in its own lock,
  and the machine's file lists who follows what with the key each signs by, which is what
  `show change` reads. The two are written separately; gathering the list from the locks
  is not built.
- **A machine's word, without asking it.** What a machine follows is read by asking that
  machine over SSH. A machine that cannot be reached so would share a signed note of where
  a change stands there, beside the passes it shares.
- **Reads confined to the key.** A check's home folder is hidden from it, and its time
  zone, locale and OpenSSL settings are not the machine's. Other reads outside the store
  and its own folders are seen by an observer and not yet refused.
- **A channel that restarts.** A follower refuses a channel that does not come after the
  one it followed. Starting a channel again is done by removing the follower's state; a
  recorded, signed step is not built.
