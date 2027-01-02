# Status: what is left to build

[design.md](design.md) is the target. This page says what we intend to build to reach it, in
order, then what waits for a need, then where the code falls short of the design with no
work planned. An entry is removed once it is built.

## Next, in order

Nothing is waiting to be built now. What comes next is something a project that uses
provable needs, a row below whose time has come, or the answer to one of the questions.

`provable-cli` still holds code that belongs in the four core crates, where one function may
judge, observe and change state; `provable-judgement` is the furthest along. Code moves when
it is being changed for another reason, not for its own sake.

## When it is needed

| What | When |
|---|---|
| `converge` naming a project that sets up a Rust of its own and does not say why | A project does |
| Recording against an admitted commit that a later recheck of one of its passes failed. The recheck ends reuse of the pass already. By 2026-12-29, 2 of 7,665 rechecks had failed | One matters to somebody who took the commit |
| Reporting a test that became slower, beside its check | A slower check does not make plain which test it is |
| A measurement that names the build or deployment it is of, as one names its check | Somebody compares what builds or deployments cost |
| What changed inside a shell, or in a build that failed, since it last worked. A check that fails already names what changed since its last pass, and says only that the shell did | A failure takes minutes to explain for want of it |
| Restarting a service on Linux. systemd waits for each stage itself, and one project's own script does the rest | A second project needs such a script |
| Reusing on Linux the binaries of another checkout when they embed a path at compile time | Two checkouts there build the same often enough to matter |
| Ending a minted token with the run it was made for | A token lasts long enough to matter |
| Preparing and giving back a simulator (a check that needs one does it in its own script) | A second check needs one |
| A run that records the steps its checks resolved to, and what each follows and holds | A step's own account of what it waited for and ran beside does not explain a slow run |
| Build entries that are made side by side. In December 2026 that would have shortened two runs, by 5 minutes and by 2 | Runs often make several entries that each take minutes |
| Deployments that take a turn among the machine's jobs. They start at once, whatever runs | One slows or breaks a check that runs beside it |
| Verifying again as soon as a deployment's verify command changes. A configuration that changes its own is verified once by the old command, and the answer stands until the next interval | A wrong answer leads somebody to act on it |
| Trying a take again once this machine runs the newer provable that wrote a pass it could not read | One is held for that |
| Checks on a device that name the device in their pass | A device check exists that is not tied to one phone |
| Keeping compiled shaders between checks on Linux. On 2026-12-26 compiling them cost one test 1 second of 31, and another nothing | A check spends a noticeable share of its time on it |
| Stopping a borrowed service once for a whole family of checks | Doing it for each member costs a noticeable share of its time |
| Steps that declare how much memory or processor they need, scheduled from what earlier runs used | Steps that run together slow or break one another |
| A turn for a check that needs several things. Others can keep taking one of them first, for as long as they come, so its wait has no limit. Keeping a place for it bounds the wait, at the cost of leaving something idle: in a simulation of 4,096 cases, the longest wait fell from 40 seconds to 12, and a graphics processor stood idle for up to 6 | A check names more than one lock, and its record shows that it was passed over |
| Reserving a machine for a while | A lock for each command proves too little |
| Evidence and requests per machine and per check, not per system | Two machines of one system prove for the same gate |
| Withdrawing a pass key that is in use | One has to be withdrawn |
| Pushing a check's outputs to the binary cache | A channel has to offer one to another machine |
| Checking inputs whose origin a person has to vouch for, and inputs no check makes | A program admitted here runs on real data |
| A deployment's command that must not be repeated, or that can be undone | One is declared for which calling it again is wrong |
| Holding a tagged release in the binary cache, and notes made from claims | The first release is tagged |
| Cloud roles, and credentials for a hosted runner | A project deploys to a cloud from a gate |
| Vault boxes sealed with an algorithm a quantum computer cannot break (they use P-256) | Before a box leaves the machine it was made on |

## Known limits, with no work planned

The design states these more fully than the code does. Read them before relying on that part.

- **What a check reads.** Reads of what it consumes, or of a family's item, are not
  recorded. The system's programs and libraries are in its key only through the OS version.
  On macOS a check can still list the entries of `/` and be answered by system services.
- **How busy the machine was.** A step names only the busiest programs beside it. macOS says
  nothing of other users' processes, and Linux says how busy a graphics processor is only
  where its driver does (AMD).
- **What an observer sees.** On macOS the observer is an external program, and only a command
  that is given one is watched: the home-manager module has no option for a machine's own
  work. Network use is not counted there. On Linux a file opened only to be named
  (`O_PATH`) is not reported. What Nix's daemon builds is outside a run's process tree, so
  it is not in what a step used. In a virtual machine, the processor time it gives a step
  holds what the host took meanwhile.
- **Observations and measurements.** A check that reads the world leaves a pass, as a
  computation does, and cannot say how long the reading counts. A switch does not make a
  service's earlier health check stale.
- **What records join.** No record joins a request to all its attempts. An attempt lives in
  its checkout's state folder and goes with it. No result says how long its evidence will
  be kept (rule 6), and nothing enforces rule 5.
- **Given inputs** are copied to the Nix store, which every user of the machine can read.
- **Claims.** A `declaration` is not judged. A fix's test in a nested module, beside its code
  in another language than Rust, or run only on another system is not shown to fail first.
- **Where a change stands.** Only repositories that ran on this machine are followed.
  Machines are asked over SSH, so one that cannot be reached is left out.
- **Machines.** Which inputs a gate takes is declared on the machine and not read from the
  flake. Nothing reports a repository whose own work no machine starts. A request can name
  checks but not builds.
- **Projects that share a machine see each other's names.** A check that waits for a lock
  says which run, check and checkout holds it, and so do the lock's file and the record of
  the wait. Saying only what is busy, and for how long, would keep names out of the
  messages and records. Keeping one project from reading another's files needs separate
  users and file permissions.
- **Approvals and keys** are made on one machine and carried by a person, by commit. `nix` is
  started with the caller's own Git and SSH credentials.
- **An opened secret is a file while it is used**, which only its user can read: tools take
  a path. Of one whose process was killed, the file stays until the next secret is opened
  there, and the TPM program's own files until the machine restarts. On Linux these are in
  memory, which the system may move to its swap space: only encrypted swap, or none, keeps
  them off a disk. On macOS they are on the disk, which FileVault encrypts where it is on;
  provable does not check that it is. The TPM program gives OpenSSL the keys of a sealed box
  as arguments, which other users of the machine can see while it runs.
- **A restarted service** is seen to run. That it runs the wanted build is for its
  deployment's verify command to say.
- **Interrupted work.** Restarting an agent outside the declared services leaves no
  transaction. A scratch folder counts toward no budget, and no free space is kept.

## Questions

What the design does not settle yet. An experiment starts here with what it is meant to find
out. A row leaves this table once answered—moving into the design, or removed with a commit
explaining why the answer is no.

| Question | What would answer it |
|---|---|
| When does a service need its own rule for choosing what runs next? | Run short requests beside a long check on one graphics processor, and compare wait times with and without grouping requests under the same limit. |
| When can a request to make a simulator that never reported back be closed? One can still appear after its caller was killed and a look at the whole set found nothing. | Kill a request in flight, restart the machine, and see whether the simulator service ever finishes it. |
| How much evidence can a busy service afford to keep per request? | Measure bytes kept per request and the time spent recording them. After the inputs are gone, try explaining one failed request from the records alone. |
| How should a channel be reset via a recorded, signed step, instead of clearing consumer state by hand? | Perform the next real channel reset by hand and write down what it needed. |
| When should a deployment whose verify fails roll back automatically? | Compare a failure where rolling back automatically was right (and someone had to ask) against one where it would have been wrong. |
| Should a step claim a kind of resource (a graphics processor, a memory amount) instead of a named lock? | Steps that name different locks and are observed slowing or breaking one another. |
| Where should a check be recorded if it can only pass once its commit is deployed? | Write the one known case as a deployment's verify, and see what that does not cover. |
| Can external state left by a killed effect (a held lock, an orphan) be settled like a transaction? | Kill an apply halfway through, and see how much the next run can determine on its own. |
| Should a step keep what a program reports of its own work (what each stretch of time was for, what it waited on inside itself, its counters), and via which interface: the event channel, a standard protocol on a local socket, or collector probes? | Have one slow check whose program already emits spans send them through the event channel: check whether they show where the time went when its CPU time and files do not, what each costs, and how many are lost. |
| Is a single line pointing to the documentation rules enough for agents to follow them, or is a check worthwhile (broken links, a gap naming no section of the design)? | Track several weeks of doc changes across repositories that carry only that line, noting how often rules break and which ones. |
| How should a build be watched, which Nix's daemon starts outside the run's process tree? On Linux a build made in a store of its own (`nix build --store FOLDER`) descends from provable's command: tried with one build on 2026-12-26, the collector gave the files it opened and the processor time and energy it used. Such a store begins empty. Following the daemon's builds by control group (`use-cgroups`) is untried. | Build one real entry both ways: compare the output paths and how long each took, the fetching of what it needs included. |
| Should builds be cut finer than per crate, either by provable or by another tool? | Measure from records what share of build time goes to code no edit touched. |
| Should a run also keep a full list of the programs that ran beside it, for an audit? A list made at two moments misses what started and ended between them, and one that misses nothing needs the collector. | Name one question an audit would ask that the busiest programs do not answer, and see which of the two lists answers it. |
