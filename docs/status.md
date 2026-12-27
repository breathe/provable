# Status: what is left to build

[design.md](design.md) is the target. This page says what we intend to build to reach it, in
order, then what waits for a need, then where the code falls short of the design with no
work planned. An entry is removed once it is built.

## Next, in order

1. **Every check of a target's systems is required unless left out by name.** A target may
   still list its checks by name (`checks`), and one that was forgotten is not reported.
   Remove that form **after** every project names its `systems`.
2. **Any run can be observed.** Only `prove` can ask for it. The checks an admission or a
   take runs, a deployment's command and verify, and what a machine starts on its own
   cannot be watched. An observed run also does one step at a time, because a process is
   given to the step that was running when it started and not to the one it descends from.
3. **Projects share what they have in common.** Each sets up its Rust toolchain, its pinned
   Xcode and its lints in its own way.
4. **A take runs only when it can bring something.** One that gives the repository nothing
   new still runs all of it. One refused because a newer provable wrote a pass is held even
   if this machine will soon run that provable. A take refused on another machine is not
   reported back to the input.
5. **A gate overtaken by a later commit says so and stops.** It keeps waiting for its own
   commit and is not told what to merge. A machine busy with another commit of the
   repository acknowledges a request only once it is done with that one, and reports a wait
   without saying for how long.
6. **Everything a machine does is a step of one schedule.** Build entries, takes and
   deployments are not, and publishing leaves no step record. A run does not record the
   steps its checks resolved to. `provable show due` leaves out a target's builds, and
   `provable deploy NAME` is still two commands (`deploy want`, `deploy run`).
7. **A check that became slower is reported, with the commit it began at.** A change in a
   metric is reported only for a commit that claims it. A measurement names its check but
   not the build or deployment it measured. A contradiction found after a commit was
   admitted is not recorded against it.
8. **On Linux a control group holds what a command starts.** A process that leaves its
   process group is not followed, and can go on after provable is killed and its locks are
   free.
9. **A failure is explained by what changed.** It is not compared with the last success, and
   a changed shell is reported without what changed in it. A deployment that is in place but
   not verified is not reported as such.
10. **An update of provable reruns only what it changed.** Every test of a Rust project
    that uses one of provable's crates by commit runs again at each update, because its
    binaries hold that commit's name. On Linux, binaries of `lib.cargo` that embed a path at
    compile time are specific to their checkout.
11. **Restarting a service** works on macOS only, and its verify does not check that the
    build that is running is the one expected.
12. **Secrets stay out of files.** A secret reaches a tool in a private file and not through
    a file descriptor, and a minted token is not ended with its run.

`provable-cli` still holds code that belongs in the four core crates, where one function may
judge, observe and change state; `provable-judgement` is the furthest along. Code moves when
it is being changed for one of the reasons above, not for its own sake.

## When it is needed

| What | When |
|---|---|
| Preparing and giving back a simulator (a check that needs one does it in its own script) | A second check needs one |
| Checks on a device that name the device in their pass | A device check exists that is not tied to one phone |
| Keeping compiled shaders between checks on Linux. On 2026-12-26 compiling them cost one test 1 second of 31, and another nothing | A check spends a noticeable share of its time on it |
| Stopping a borrowed service once for a whole family of checks | Doing it for each member costs a noticeable share of its time |
| Steps that declare how much memory or processor they need, scheduled from what earlier runs used | Steps that run together slow or break one another |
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
- **What an observer sees.** On macOS the observer is an external program, and network use is
  not counted. On Linux a file opened only to be named (`O_PATH`) is not reported. What
  Nix's daemon builds is outside a run's process tree, so it is not in what a step used.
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
- **Approvals and keys** are made on one machine and carried by a person, by commit. `nix` is
  started with the caller's own Git and SSH credentials.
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
| Can provable report automatically that a check now costs more, and since which commit? Across many metrics, three runs vs. three differ by chance one time in ten. | Re-run a suspected shift interleaved on both commits' inputs, and measure how many of the shifts the records suggest turn out to be real. |
| Should a step keep what a program reports of its own work (what each stretch of time was for, what it waited on inside itself, its counters), and via which interface: the event channel, a standard protocol on a local socket, or collector probes? | Have one slow check whose program already emits spans send them through the event channel: check whether they show where the time went when its CPU time and files do not, what each costs, and how many are lost. |
| Is a single line pointing to the documentation rules enough for agents to follow them, or is a check worthwhile (broken links, a gap naming no section of the design)? | Track several weeks of doc changes across repositories that carry only that line, noting how often rules break and which ones. |
| Can a build report what it used even though Nix's daemon starts it outside the run's process tree? On Linux, Nix can give each build its own control group (`use-cgroups`) that the collector could follow, though it is not yet known how to map a group to a specific build. | Run one build on a machine with `use-cgroups` enabled: test whether its group can be identified from its derivation, and whether kernel totals match the collector's. |
| Should builds be cut finer than per crate, either by provable or by another tool? | Measure from records what share of build time goes to code no edit touched. |
| Should a run also keep a full list of the programs that ran beside it, for an audit? A list made at two moments misses what started and ended between them, and one that misses nothing needs the collector. | Name one question an audit would ask that the busiest programs do not answer, and see which of the two lists answers it. |
