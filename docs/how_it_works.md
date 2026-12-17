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

A change arrives: a commit in a repository, or something the repository follows moving
(another repository's channel, a machine's configuration). It makes things due, and each
due thing moves through the same five stages. At each stage it is done, waits on something
that can be named, or is held for a reason.

| Stage | The question | What happens | What it leaves |
|---|---|---|---|
| Proved | Do the checks pass with this change? | Each check whose key moved runs, confined, on a machine of each system the target asks. A check whose key did not move keeps its pass. | A pass for each check, under the key of everything the check could read; signed when shared with another machine. |
| Admitted | May this commit go in? | The gate reads the passes, the builds in the binary cache and the commit's claims, and decides. It runs nothing. | An admission: every requirement, met or why not, and what the gate waited for. |
| Published | Where do others find what was admitted? | The target's channel moves forward to the commit, signed. | A commit on `refs/provable/channel/<target>`. |
| Taken | Does it work for what depends on it? | A repository that follows moves its lock to the commit and puts that through its own checks and its own gate. It keeps the move, or stays where it was and says why. | A commit in the following repository, and how the take ended on its `refs/provable/taken/<input>`. |
| Deployed | Is it running, and well? | A machine that follows switches to it, and a deployment's verify command proves it. | The follower's state on the machine, and what a deployment qualified. |

`provable show change` reads all five for one commit and says where it stands.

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

Every other command is run by the jobs a machine keeps, which provable's Nix modules
generate (a follower, a deployment, a builder), or by provable itself: `gate`, `build`,
`take`, `due`, `recheck`, `deploy`, `hint`, `service`, `gc`. They are documented in the
reference and seldom typed.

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

- **A board that stays current.** `show board` writes a page of the newest changes at the
  moment it is asked. One that is written again as records change, or that covers several
  repositories at once, is not built.
- **A smaller surface.** The usage text leads with the commands above and still lists
  every command at the top level. The commands only jobs call are to move under one
  internal name, and three that nothing calls are to go.
- **Who follows what.** A repository that follows says so in its own lock. Nothing gathers
  those into a list, so a view of what a change was taken by names the repositories to ask.
- **A machine's word, without asking it.** What a machine follows is read by asking that
  machine over SSH. A machine that cannot be reached so would share a signed note of where
  a change stands there, beside the passes it shares.
- **Reads confined to the key.** A check's home folder is hidden from it, and its time
  zone, locale and OpenSSL settings are not the machine's. Other reads outside the store
  and its own folders are seen by an observer and not yet refused.
- **A channel that restarts.** A follower refuses a channel that does not come after the
  one it followed. Starting a channel again is done by removing the follower's state; a
  recorded, signed step is not built.
- **A quiet check, by another name.** A check declared `quiet` has the machine to itself
  while it runs, and stops every step that starts while it waits. That is exclusive use of
  the machine, and the name is to say so.
