# Status: where the code falls short of the design

[design.md](design.md) is the target. This page lists only the gaps between it and the
code, each by the section of the design it belongs to. An entry is removed when the code
catches up, and the page is meant to shrink to nothing. What is not listed here is built
as the design says.

## The documents themselves

- design.md still says what is and is not built in the body of many sections (about
  seventy remarks), and its Crates table has a status column. Each is moved here, or
  dropped, as its section is reworked.
- The model's words are not yet the words everywhere. *Verdict* remains where it is a name
  that is read back: the folder passes are kept in (`verdicts/<key>.json`, in a state
  folder and beside the builds a machine shares), the cause `verdicts_unreadable`, and the
  `verdicts` of a judgement of claims, with the text that describes them. The text and the
  code still say *observation* for a measurement in places,
  and *measure* for a metric (the `measure` event and the `Measure:` line of a commit among
  them).
- The commands do not yet follow the stages as how_it_works.md says. Nothing shows what
  is due (`show due`). `provable deploy NAME` is `deploy want` then `deploy run`.
- The names a person types and declares are not yet the model's either: what a
  deployment's verify proved
  is recorded and waited for as *qualified* (`refs/provable/qualified/`, `--qualified`),
  and a step's record says `change` and `read`.
  The goal is the model's names and no others: each is renamed, every repository that uses
  it is moved to the new name, and the old name is then removed, not kept beside it.

## Gaps, by section of the design

| Section | What is not built |
|---|---|
| The model | A step's record says its kind as `build`, `test`, `change` or `read`, not as computation, observation or effect, and names no resource. An observation leaves no measurement record of its own kind, and nothing ends a measurement when an effect touches its resource. Rule 5 is held by nothing, and a check's kind is not worked out from what it declares: one that declares a network, or runs on a schedule, leaves a pass as a computation does. No record is a transaction's: a take records how it ended and a deployment what it qualified, each in its own form. A deploy whose verify fails is not undone by itself: `provable deploy undo` goes back to the last commit that qualified when someone asks, and the design does not yet say when a deploy should do so unasked. |
| Crates | `provable-computation`, `provable-observation`, `provable-effect`, `provable-broker`, `provable-custody` and `provable-control` do not exist. `provable-judgement` holds keys, passes, reuse, explain, the admission record with its decision, and what each of a target's requirements comes to from the facts found (a pass given the runs since, a build held, a channel's offer, a lock, authorities, claims); everything else the four are to hold is in `provable-cli`, where one function may judge, observe and change: the gate there evaluates, waits, reads the cache, finds the facts, publishes and shares in one function. How each claim of a commit bears out is still judged there (`claims`), from Git and the state folder as it reads them. An effect takes no judgement as a value, `provable-records` knows no kinds, and `provable-steps` knows no transaction and no graph. |
| What a machine is for | Built: a machine gates a repository with one declaration and one job (`provable.gate.<name>`, `provable gate`), and proves for one gated elsewhere (`provable.prove.<name>`). Not built: which inputs a gate takes is declared to the machine with their keys, and not read from the repository's flake, so an input the flake gains is not taken until the machine's configuration names it. Nothing says that a repository has work that starts of itself and no machine gating it, nor when a gate's job last ran to its end, so a gate that has stopped looks like a branch with nothing new. A machine that proves for a gate elsewhere runs `prove --builds`, `prove --target` and `admit --only-judge` from its program's own text, where a gate's turn is one command. |
| A configuration several machines share | Built: a machine's deployment asks a channel what it wants and deploys that, with no lock file moved (`provable.deploy.<name>`), and a target that judges a branch is admitted at each commit that lands there (`on.branch`, `provable admit --due`). Not built: going back to the last path a deployment verified (`deploy undo`); a `deploy wait --commit` that is met by a later commit than the one named, for a deployment that asks a channel; a deployment declared in the modules that publishes what it verified, or asks what another deployment verified. What the binary cache keeps is built, and a cache collected deletes nothing for its first 30 days: holds files for tagged releases, and more than one path to go back to for a deployment, are not. |
| Converging | None of it. What exists: `provable show change --machine … --taker … --wait` reads where a change stands and waits, `provable deploy wait` waits for one deployment, and a hint tells a machine to look. Nothing reads every consumer in the order they depend on one another, says for what is held what is needed to fix it, or asks every consumer at once to look. |
| Executors | Built: a machine's jobs take turns in one schedule, where what another machine waits for goes first (`provable machine turn`). Only a machine that proves for a gate elsewhere has the shape of a request, a taking and an answer, and only for what a target requires of a system: a request cannot name one step. It says that it took a request only once it has its turn, and never that it waits or for what or for how long, so a gate elsewhere still cannot tell a machine that is busy from one that is away. A hint starts a machine's look and not its gates, which find a channel's move at their own interval. Asking a deployment's channel waits for a proving the look has begun, and one proving for another. Root has a protocol of its own (`provable root ask`, `approve`, a socket, and SSH to reach it from elsewhere), and a machine's status is asked over SSH and its answer is not signed. No executor says what it can run or when it was last heard from: a step goes to a machine by its system and nothing else, and one that is away is found by a wait running out. |
| Trust: Chains, roots and domains | All of it. |
| Trust (`provable-trust`) | Minted credentials, the broker and the audit's events. Built: an authority had by name through a machine's route, delivered to one child. |
| Trust: Algorithms do not last | A sealed box is sealed to a classical hardware key (an agreement over P-256 on a Mac), so a copy of one, in a backup say, is open to a quantum computer. The keys co-sign with ML-DSA-65, where CNSA 2.0 names ML-DSA-87. Refusal is not built, nor an algorithm's standing recorded on each admission. |
| A check started by the machine, not by provable | Built on macOS only. |
| A graphics processor's shader cache | Built on macOS only. On Linux a driver's shader cache is under the check's home in its scratch folder, so a check compiles its shaders on every run. Not yet measured on a real GPU test: that its warm runs find what its first compiled. |
| A check on a device | None of it. A test on a device today is a host check that holds a named lock (`exclusive`): it leaves a pass, reused by its key like any other, that names no device; a machine declares no devices and a target requires a check of a system only. |
| Marked data | Built: markers, the scan of a step, and the evidence line. The rest is not. |
| An observer of what a step's processes do | The observers that exist are programs outside provable, one for each system, and none of the observer's logic is in a crate of provable's, nor is there a collector of provable's. Reads outside a check's key are seen and not refused. |
| A repository takes what an input's gate admitted | Built for an input that publishes a channel, and for no other. A take is made for every move of the channel: one that gives the repository nothing new (A target's channel, What a move changes) is not left out. |
| Minimal and correct, in the words of build systems | Neither claim is stated or proved in `proofs/`. (How far a run is from minimal is already measured: `provable show keys` counts the checks that ran for files their last pass never read.) |
| A run's subject | Built: one subject per run, taken at its start (the working tree, `--staged` or `--rev`), and every evaluation of the run of it, `admit` and builds included; a snapshot writes no lock. Not built: a record says a snapshot's parent and that it is changed (`source`), not its kind and tree; the source is not rooted for the run, and a snapshot's commit is held by nothing, so a recheck long after its run could find it gone; `admit` does not say that a commit's tree is one an earlier proof was of; and a run looks for a pass under a key once, before waiting for a slot or a lock. |
| Checks keyed by what they consume | Built: outputs, consuming and families. The rest is not. A Cargo test binary is not yet of its source alone where a crate takes a path in as text at compile time (`env!("CARGO_MANIFEST_DIR")`), which is not remapped, or where a flake's configuration sets `target.<triple>.rustflags`, which Cargo takes in place of the `build.rustflags` the remap is added to. |
| Root on a machine, approved by its owner's presence | Built in part; the section says which. |
| Resources and cleanup | `.provable/` grows without bound, a scratch folder counts toward no budget, and there is no free-space floor. |
| One evidence model, for faster feedback | Not built except where the section says. Its rules are not held by tests. |
| Every action a step, a pipeline declared, run on change | Not built except where the section says. |
| A change says what it is, and points in history gather it | Not built except where the section says. |
| One task model for CI and production | Not built. |
| Observable tasks | Not built. |

## Gaps in how repositories and machines chain

What [how_it_works.md](how_it_works.md) describes and the code does not do:

- A board that stays current as records change, or covers several repositories.
- Who takes what is written twice: in each taking repository's lock file, and in the
  machine's file that lists who takes what and the key each signs by. Gathering it from the
  lock files is not built.
- What a machine has taken and deployed is read by asking it over SSH. A signed note of
  where a change stands there, shared beside its passes, for a machine that cannot be
  asked, is not built.
- A channel is started again by removing the state of whoever took it. A recorded, signed
  step that restarts one is not built.
