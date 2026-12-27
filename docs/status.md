# Status: where the code falls short of the design

[design.md](design.md) is the target. This page lists only the gaps between the code and
the design, organized under the section of the design each gap belongs to. An entry is
removed once the code catches up, and this page is meant to shrink to nothing. Anything not
listed here is built as the design says.

A gap is open for anyone to take unless it states what it waits for:

- **After** something: it cannot be closed before that prerequisite is done.
- **When** something: it is deferred on purpose until that shows it is worth closing.

What the design has not settled yet is under Questions at the end, each paired with what
would answer it.

## Names

- A deployment's run with no `began.json` is still read, to find one that was cut short:
  remove **after** every deployment has been run by a provable that writes it.
- The commands do not yet fully match the stages in [how_it_works.md](how_it_works.md).
  `provable show due` does not look at the builds a target requires. `provable deploy NAME`
  is still `deploy want` followed by `deploy run`.

## The model

| Section | What is not built |
|---|---|
| Steps and resources | Putting a check on an interval makes it an observation even if it reads only fixed inputs. A step's record names no resource. A check that observes the world leaves a pass like a computation and cannot say how long the reading counts. Nothing makes a service's earlier health check stale when a switch starts. |
| One task model for CI and production | An input can be given only in place of what another check makes: a check cannot declare an input that no check makes. The record of a run that was given an input names a folder, not who made what is in it. A check that consumes another can be declared only where that producer can be declared, even when it is given what the producer would have made. What is given is copied to the Nix store, which every user on the machine can read, and what is made from it is kept only until the check's next run that is given an input. No record joins a request to all its attempts, and a `prove` is not an attempt. |
| Transactions | When a configuration restarts an agent outside the declared services, it leaves no transaction. An interrupted restart waits until the next time the configuration is put in place. An admission or a take that an earlier provable left open, in the form it had before every attempt shared one, is not reported: the next one asks the channel and the branch again. The record of a stopped service names the check and run it was stopped for in words, which a reader has to take apart: make them two fields, in the same change as the reasons an admission is refused (The gate), so projects move once. |
| Observable tasks | A task cannot declare what must hold while it runs. Progress over an interval is not judged in a way that accounts for gaps in what was seen. |
| The rules | A check that needs a run made since a given time can declare only how often it runs on its own. Nothing enforces rule 5. A shared result does not say how long its evidence will remain available if its machine goes away (rule 6). |

## Checks and reuse

| Section | What is not built |
|---|---|
| Checks keyed by what they consume | On Linux, `lib.cargo`'s checks do not yet build with the cache slot mounted at fixed paths, so on both systems a binary that embeds a path at compile time (`env!("CARGO_MANIFEST_DIR")`) is specific to its checkout, and is reported as such. A miss names files rather than the package they belong to, and reports that the shell changed without saying what changed inside it. The event tools, which are provable's own build, are in the key of each Cargo test and each check that names them, so changing them runs those checks again. A Rust project that depends on one of provable's crates by commit embeds that commit's name in its binaries, so whenever the project updates its provable, the tests of every crate using it run again whether or not that crate changed. |
| What reuse assumes | Rechecks run behind a run that asks for them, not on a machine that is idle between requests. A check that a recheck had no time to try is reported to the checks that consume it as one that did not pass. |
| How far a key is from the narrowest that would do | Reads of what a check consumes, and of a family's item, are not recorded. No real cached build has been watched by an observer yet. |
| What confines a check | The system's programs and libraries are in no key, except through the OS version (What reuse assumes). A read of a file provable gives a check on Linux is listed as a read of the machine's file. On macOS, entries in `/` can still be listed, and the system's services—which sit outside the check's sandbox—still answer it. |
| A graphics processor's shader cache | Built on macOS only. On Linux a check compiles its shaders on every run, which was measured on 2026-12-26 to cost one test that loads a large model about 1 second of 31, and another nothing: build it **when** a check there is seen to spend a noticeable share of its time compiling them. |
| Checks of the machine and of the world | Starting a check through the service manager works on macOS only. A check on a device is not built: such a test is currently a host check that holds a named lock and leaves a pass naming no device. A family whose members borrow a service stops and starts that service for each member: address **when** that costs a noticeable share of its time. |
| What a check uses and gives back | Only borrowing a service is built. A check that needs a simulator or a phone prepares and releases it in its own script, holding a named lock: build the simulator **when** a second check needs one. Named locks coordinate only the checks that share a cache folder. |
| Assets outside the repository | Only assets pinned into the store are supported. |
| Stopping a check | On Linux, a process that leaves its process group is not followed because control groups are not used yet. When provable is killed, two things can still act after their locks are free: a process that closed the files it inherited and left the command, and a command that macOS's service manager started, if the process left behind to stop it was killed too. |
| A session has the shell its project has now | A shell loaded another way (`provable shell`, or inherited) prints a warning and is not reloaded automatically. |

## Evidence

| Section | What is not built |
|---|---|
| One evidence model | Tests do not enforce its rules, and records do not share the fields it names. A measurement does not say which build or deployment it is of, only which check. A change in a metric is reported only for a commit that claims it. A contradiction found after a commit was admitted is not recorded against that commit. A brief run reports nothing until it ends, and a check whose time went to fetching what it needs shows only its total time. |
| Explaining a result and running it again | Inputs do not say who vouches for them or what minimum a target accepts. A failure is not compared with an earlier success. A substitute can be given only for what another check makes, not for any other input. |
| What a step used | A build entry's step does not report usage because Nix's daemon starts what it runs. Network usage is not counted on macOS. A check cannot declare a bound, and no schedule reads what a step's earlier runs used. |
| An observer of what a step's processes do | On macOS, provable has no collector of its own: the observer there is an external program. Two runs asking one observer do not take turns on macOS. On Linux, a file opened only to be named (`O_PATH`) is not reported. When processes compete for processors, some files are reported as asked for without saying how the lookup turned out; a step's record lists those separately and does not count them. |
| Marked data | What a build made and what a deployment's command left behind are not searched for markers. |
| Sampling a run | A gate's wait for another machine, a machine's poll interval, and shell loading are not compared against earlier runs. Among fields under `output` in a step's record, only what it used, what an observer saw, its parts, and its machine have typed definitions in the library that reads records. |

## A change on its way

| Section | What is not built |
|---|---|
| A change says what it is | A `declaration` claim is read but not judged. A fix's test inside a nested test module, or beside its code in a language other than Rust, is not run against the parent alone. A fix whose test runs only on another system than the admitting one is not verified to fail first. A refused take is reported back to an input on the same machine only. Releases as named points with notes generated from claims are not built. |
| Builds | Per-deployment stamps and per-deployment locks are not built: there is currently one lock per commit and system. |
| The gate | A target lists each check it requires by name: one that was left out is not reported, and neither is one a commit stops requiring. Change this **after** `provable-cli` is divided (Crates), and move every project to it. A commit overtaken by another while being proved is told only that the channel stays, not what to merge. A pass key cannot be withdrawn while a pass it signed is in use, because a gate would refuse the pass and the machine that made it does not sign it again. Address this **when** a pass key actually has to be withdrawn. An attempt lives in the state folder of the checkout it was made in, and disappears with it. An admission explains unmet requirements in free text, so a reader cannot tell what failed, what nobody has run yet, what was asked of another machine without an answer, what passed there and is not shared, and what cannot be read. Give each its own word beside the text, and show it in `show attempt`. |
| A target's channel | A gate whose channel offers only paths on its own machine is still told to declare a key for the binary cache, even though nothing goes to the cache. A check's outputs are not pushed to a binary cache, so an offer of check outputs installs only where the check ran. |
| A repository takes what an input's gate admitted | Taking an input that publishes no channel is not implemented. A take runs for every move of a channel: one that gives the repository nothing new is not skipped. A take refused because a newer provable wrote a pass this one cannot read holds its commit like any other refusal, even if this machine will run that newer provable by the next look. |
| Deployments | A command cannot declare that it must not be called again or that what it did can be undone: every interrupted command is called again. An approval must be made on the machine that deploys and cannot be carried from another machine. A deployment declared in the modules neither publishes what it verified nor follows what another deployment verified. |
| Where one change stands | A board that stays current as records change, or covers several repositories, is not built. Who takes what is written twice: in each lock file and in the machine's own file. A machine is asked for its status over SSH, so one that cannot be reached that way shares no signed record of where a change stands there. A deployment is reported without its place or how long it has been there, and one that is in place but not verified is not reported as such. "Not seen" does not distinguish a repository nothing takes from one whose takers were not found, and a machine that was not asked is not named. |
| Converging | Only repositories that have run on this machine have their channels checked. A repository whose takes are made elsewhere and published nowhere is seen only through its deployments; without any, it is not named. |

## Machines

| Section | What is not built |
|---|---|
| Every action a step | One schedule holds a run's checks, and a separate one holds the tasks of `admit` (asking other machines, checks, builds, the gate, publication) or of a look. Individual build entries, takes, and deployments are not steps of that schedule, and publication leaves no step record. A run records the names of the checks it means to run, not the steps they resolve to with the system, member and dependencies of each, so an old run's graph has to be guessed from its step names: record it **when** a reader of that graph is past its trial. A check runs on a schedule or when named, not on a commit or a channel move. The machine's schedule does not account for what a running service holds for its requests. |
| Executors | Only a machine proving for a remote gate uses the request, taking, and answer shape, and a request can name checks but not builds. A gate told that a later commit was admitted meanwhile still waits for its own commit. The machine that was asked reports once that a request is waiting, without saying for how long. A request that arrives while it is working on another commit of the same repository is acknowledged only once that commit is finished. A machine gives no answer for a target that pins no `passKeys`, so a build that failed there is not asked for again. A machine that answered that nothing is unmet is not asked again for that commit either, so one that has since updated to another release of provable does not prove it anew; its answer also omits which release of provable it proved with. A hint starts a machine's look rather than its gates. Root uses a protocol of its own, and a machine's status is requested over SSH and not signed. No executor reports what it can run or when it was last heard from. |
| Evidence gathered later | A check for this machine's own system cannot be requested from another machine: it runs here or not at all. A request does not list which systems it asks for, so a requested check shows as due rather than asked for until the machine says it has taken the request. What it then reports is per system rather than per machine, covers the whole request rather than individual checks, and gives wait reasons in words once: refine **when** two machines of one system prove for the same gate, or someone is misled by it. A check waiting or running in this checkout still shows as due. Machine reservations are not built: add **when** a lock per command proves insufficient (one trial on a graphics processor found per-command locks enough). |
| What a machine is for | Which inputs a gate takes is declared on the machine alongside their keys rather than read from the flake, so a new input added to the flake is not taken until the machine's configuration names it. Nothing reports that a repository has work that starts on its own with no machine gating it, nor when a gate's job last ran to its end. A machine proving for a remote gate runs three commands from a script, whereas a gate's turn is one command. |
| Restarting a service | Built on macOS only. Verify does not check that the service is running the expected build. |
| Root on a machine | An owner's machine discovers a waiting request at its next look rather than being notified immediately. |

## Trust, resources, crates

| Section | What is not built |
|---|---|
| Trust | `nix` is started with the caller's own Git and SSH credentials, which fetching a flake's inputs uses. Automated cleanup by retention rule and a single machine-wide audit across every project are not built. |
| A machine signs as itself | A project may still omit its name, in which case nothing can follow it. Whoever reads another repository's takes does not say which project they must belong to. |
| Chains, roots and domains | Of the credentials that should be minted, only two are built: a vault's secret, and a token for an app whose key the vault holds. Cloud roles, and a hosted runner's credential obtained from its job's token, are not. A minted token is neither renewed for a run that outlives it nor ended when the run finishes. A route may still be a key file. A secret reaches a tool via a private file rather than a file descriptor. |
| Declared authorities | A new key's lock entry must be committed on the machine holding it and then endorsed from the endorser's checkout; nothing carries it between them. `provable authority sync` cannot preview what it would do without doing it. Auditing a machine that does not gate a target still warns that its key is missing from the keys allowed to sign that channel. |
| Algorithms do not last | A sealed box is sealed to a classical hardware key (P-256 key agreement on a Mac), so a quantum computer could open a copy of one, for example from a backup. Co-signing uses ML-DSA-65, whereas CNSA 2.0 specifies ML-DSA-87. Refusing an outdated algorithm is not built, nor is each algorithm's standing recorded on admissions. |
| Resources and cleanup | A scratch folder does not count toward any budget, and there is no free-space floor. |
| What the binary cache keeps | Holds for tagged releases, and keeping more than one rollback path for a deployment, are not built. |
| Crates | `provable-broker`, `provable-custody`, and `provable-control` do not exist yet. `provable-computation` holds confinement, the folders a step works in, running a check's or deployment's command, and what is kept of what it says and uses—not running builds. `provable-observation` reads recorded runs (what an observer saw, what checks cost, how one last failed, which ended otherwise than before) what the Nix store holds and Nix says of a build, and the records kept on Git refs (channels, requests, takes, verifications), and not yet the binary cache or a flake. `provable-effect` changes a service and those refs, and not yet the store's roots, the binary cache or a lock file. Each still starts some of its own processes. `provable-judgement` holds what a flake declares, what a key binds, which checks a run looks at, the order they run in, what may start next, passes and their rechecks, reuse, explanations, what a step's command came to, whether what it generated is what is committed, the admission record with its decision, how each target requirement evaluates from found facts, how each claim bears out, and whether a deployment, take, channel move, or branch push proceeds; everything else those four should hold still lives in `provable-cli`, where a single function may judge, observe, and change state. Among effects, stopping a service, calling a deployment's command, moving a channel, and pushing an admitted commit to its branch take their judgement as a value; moving the `verified` and `taken` refs, and asking other machines, does not yet. `provable-records` knows no record kinds, and `provable-steps` knows no dependency graph. |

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
