# Status: where the code falls short of the design

[design.md](design.md) is the target. This page lists only the gaps between it and the
code, each by the section of the design it belongs to. An entry is removed when the code
catches up, and the page is meant to shrink to nothing. What is not listed here is built
as the design says.

A gap is open to whoever takes it, unless it says what it waits for:

- **After** something: it cannot be closed before that.
- **When** something: it is put off on purpose, until that shows it is worth closing.

What the design does not settle yet is under Questions, at the end, each with what would
answer it.

## Names

- Old names are kept. A machine that proves reads `refs/provable/wanted/<target>` and a
  `wanted.json` there, beside `refs/provable/requests/<target>/` and `request.json`: removed
  **after** no gate asks so. A request is co-signed in `wanted.sig`, and a machine reads
  `request.sig` too: **after** every machine that proves does. A `measure` event and a
  commit's `Measure:` line are read as `metric` and `Metric:`: **after** no project sends the
  event. A state folder's `verdicts` is a link to its `passes`: **after** no provable in use
  stores a pass there.
- The commands do not yet follow the stages as how_it_works.md says. `provable show due` does
  not look at the builds a target requires. `provable deploy NAME` is `deploy want` then
  `deploy run`.

## The model

| Section | What is not built |
|---|---|
| Steps and resources | Putting a check on an interval makes it an observation even if it reads only fixed inputs. A step's record names no resource. A check that observes the world leaves a pass like a computation and cannot say how long the reading counts. Nothing makes a service's earlier health check stale when a switch starts. |
| One task model for CI and production | An input cannot be given when a check is asked for: each is named by the commit. A trial of 2026-12-24 gave one, with nothing new declared: a check that scores a recording was given the recording as a folder, on a machine that could not have made it. Its key was that of the same bytes made by the check it consumes, its report was the same to the byte as the one made where the recording was, and the same bytes from another folder were reused. To build: the option. A run given something is no run of what the commit names, and each reader that asks how a check last ended (the status, the order of a run, what a take differed in) has to know it from one. Its record names a folder, and not who made what is in it. A check that consumes another is declared only where that one can be, though it is given what it would have made. No record joins a request to all its attempts. |
| Transactions | A configuration's restart of an agent outside the declared services leaves no transaction. If interrupted it waits until the next time the configuration is put in place. |
| Observable tasks | A task cannot declare what must hold throughout a run. There is no judgement of progress over an interval that accounts for gaps in what was seen. |
| The rules | A check that needs a run made since a given time can say only how often it runs of itself. Nothing enforces rule 5. A shared result does not say how long its evidence will remain available if its machine goes away (rule 6). |

## Checks and reuse

| Section | What is not built |
|---|---|
| A run's subject | A pass found from another checkout is still taken here after a run of it again fails there. |
| Checks keyed by what they consume | On Linux `lib.cargo`'s checks do not yet build with the slot shown at fixed paths, so on both systems a binary that takes a path in as text when it compiles (`env!("CARGO_MANIFEST_DIR")`) is of its checkout, and is said to be. A miss names files, not the package they are in, and says that the shell changed but not what in it. The event tools, which are provable's own build, are in the key of each Cargo test and of each check that names them: a change to them runs those again. A Rust project that depends on one of provable's crates by commit builds that commit's name into its programs, so each move of its provable runs the tests of all that use the crate, changed or not. |
| What reuse assumes | A recheck runs behind a run that asks for it, and not on a machine that is idle between requests. A check it had no time to try is told to those that consume it as one that did not pass. |
| How far a key is from the narrowest that would do | Reads of what a check consumes, and of a family's item, are not recorded. No real cached build has been read by an observer yet. |
| What confines a check | The system's programs and libraries are in no key, but as the version of the system (What reuse assumes). A read of a file provable gives a check on Linux is listed as one of the machine's. On macOS the names in `/` can be listed, and the system's services, which no sandbox of the check's holds, answer it. |
| A graphics processor's shader cache | Built on macOS only. On Linux a check compiles its shaders on every run. |
| Checks of the machine and of the world | A check is started by the system on macOS only. A check on a device is not built: such a test is a host check that holds a named lock, and leaves a pass that names no device. A family whose members borrow a service stops and starts it for each: **when** that costs a noticeable part of its time. |
| Assets outside the repository | Only what is pinned into the store. |
| Stopping a check | On Linux a process that leaves the group is not followed: control groups are not used. |
| A session has the shell its project has now | A shell loaded another way (`provable shell`, or inherited) is warned about and not loaded again. |

## Evidence

| Section | What is not built |
|---|---|
| One evidence model | Its rules are not held by tests, and records do not share the fields it names. A measurement does not say which build or deployment it is of, only which check. A number that moved is said of a commit that claims it moves, and of no other. A contradiction found after a commit was admitted is not recorded against that commit. A pass of a later form than this provable reads fails its check, where it is only one that cannot be reused. A brief run says nothing until it ends, and a check whose time went to fetching what it needs is shown by its total alone. |
| Explaining a result and running it again | Inputs do not say who vouches for them or what a target accepts. Comparing a failure with an earlier success and trying a substitute input both wait until **after** an input can be given when a check is asked for. |
| What a step used | A build entry's step does not say, since Nix's daemon starts what it runs. The network is not counted on macOS. A check cannot declare a bound, and no schedule reads what a step's earlier runs held. |
| An observer of what a step's processes do | On macOS there is no collector of provable's: the observer there is a program outside provable. Two runs that ask one observer do not take turns on macOS. On Linux a file opened only to be named (`O_PATH`) is not said. Where processes take processors from each other, some files are said to be asked for and not how that came out; a step's record lists those and does not count them. |
| Marked data | What a build made and what a deployment's command left are not searched. |
| Sampling a run | A gate's wait for another machine, a machine's interval and a shell's loading are not compared with earlier ones. A run does not record that it ended, so a reader works it out: one killed between two members of a family looks ended, and one whose process id another process has now looks as if it goes on. A deployment's attempt leaves a step's record of a form of its own. Of what a step's record holds under `output`, only what it used, what an observer saw, its parts and its machine have types in the library that reads it. |

## A change on its way

| Section | What is not built |
|---|---|
| A change says what it is | A `declaration` claim is read and not judged. A fix's test inside a nested test module, or beside its code in a language other than Rust, is not run on the parent alone. A fix whose test runs only on another system than the one that admits is not seen to fail first. A refused take is told to an input on the same machine only. Releases as points, with notes from claims. |
| Builds | The stamp for each deployment, and a lock for each: there is one lock for a commit and system. |
| The gate | `provable admit --only-judge` moves the channel of a commit its branch does not have yet, where the two are to move together. A commit that another overtook while it was being proved is told that the channel stays, and not what to merge. A pass key cannot be let go while a pass it signed is in use: a gate refuses the pass, and the machine that made it does not sign it again. **When** a pass key has to be withdrawn. A take, a deployment and an attempt each record a beginning and an end in a way of their own, and the record of a take does not name its attempt. An attempt is kept in the state folder of the checkout it was made in, and goes with it. An admission says why a requirement is not met in words, so a reader cannot tell what failed from what nobody has made yet. |
| A target's channel | A gate whose channel offers only what is on its own machine is told to declare a key for the binary cache, which would hold nothing of it. A check's outputs are not pushed to a binary cache, so an offer of them installs only where the check ran. |
| A repository takes what an input's gate admitted | An input that publishes no channel. A take is made for every move of the channel: one that gives the repository nothing new is not left out. A take refused because a later provable wrote a pass this one cannot read holds its commit as any other refusal does, though this machine may run that provable by the next look. |
| Deployments | `provable deploy undo`. A deploy command whose provable was killed may still run while the next one starts: its turn ends with provable and not with it. A command cannot say that it is not to be called again or that what it did can be undone: every one that was cut short is called again. An approval is made on the machine that deploys, and cannot be carried from another. A deployment declared in the modules neither publishes what it verified nor follows what another did. |
| Where one change stands | A board that stays current as records change, or covers several repositories. Who takes what is written twice, in each lock file and in the machine's own file. A machine is asked over SSH, and one that cannot be reached so shares no signed note of where a change stands there. A deployment is not said by place and since when, nor one that is in place and not verified as such. "Not seen" is said alike of a repository nothing takes and of one whose takers were not found, and a machine that was not asked is not named. |
| Converging | A held take is given with what its record says in words: what it brought is left to `provable show taken`. Only the repositories that have run on this machine have their channels looked at, and one whose takes are made elsewhere and said nowhere is seen by its deployments alone. A repository that takes a channel and was not heard of is not named. |

## Machines

| Section | What is not built |
|---|---|
| Every action a step | One schedule holds a run's checks, and one the tasks of `admit` (checks, builds, the gate, what it publishes) or of a look. A build's entries, a take and a deployment are not steps of it, and what is published has no step's record. A check runs on a schedule or when named, and not on a commit or a channel's move. The machine's schedule does not count what a running service holds for its requests. |
| Executors | Only a machine that proves for a gate elsewhere has the shape of a request, a taking and an answer, and a request can name checks and not builds. A gate that is told a later commit was admitted meanwhile still waits for its own. It says once that a request waits, and not for how long; one that comes while it is at another commit of the same repository is told so only when it is done with that. A machine of a target that pins no `passKeys` gives no answer, so a build that failed there is not asked for again. A machine that answered that nothing is unmet is not asked again for that commit either, so one that has since taken another release of provable does not prove it anew; and which release it proves with is not on its answer. A hint starts a machine's look and not its gates. Root has a protocol of its own, and a machine's status is asked over SSH and not signed. No executor says what it can run or when it was last heard from. |
| Evidence gathered later | A check of this machine's own system cannot be asked for: it is run here or not at all. A request does not say which systems it asks, so a machine that was asked shows its check as due, and not as asked for, until it says it has the request. What it then says is of its system and not of itself, is of the whole request and not of one check, and says what it waits for in words, once: **when** two machines of one system prove for a gate, or someone is misled by it. A check waiting or running in this checkout is shown as due. No machine can be reserved: **when** a lock for each command is seen to fall short. One trial on a graphics processor found it enough. |
| What a machine is for | Which inputs a gate takes is declared to the machine with their keys, and not read from the flake, so an input the flake gains is not taken until the machine's configuration names it. Nothing says that a repository has work that starts of itself and no machine gating it, nor when a gate's job last ran to its end. A machine that proves for a gate elsewhere runs three commands from its program's own text, where a gate's turn is one. |
| Restarting a service | On macOS only. A verify does not count that the service runs the expected build. |
| Root on a machine | An owner's machine finds a waiting request at its next look and is not told at once. |

## Trust, resources, crates

| Section | What is not built |
|---|---|
| Trust | `nix` is started with the caller's own Git and SSH credentials, which fetching a flake's inputs uses. Removing what a rule says may go, and one audit over every project of a machine. |
| A machine signs as itself | A project may declare no name: then nothing can follow it. Who reads another repository's takes does not say whose they must be. |
| Chains, roots and domains | Of the credentials to be minted, only a vault's secret is: not a cloud role, nor a hosted runner's from its job's token. A route may still be a key file. A secret reaches a tool by a private file, never by a descriptor. A key a vault holds and signs with. |
| Declared authorities | A new key's lock entry is committed on the machine that holds it, then endorsed from the endorser's checkout: nothing carries it between them. `provable authority sync` cannot say what it would do without doing it. The audit of a machine that gates nothing for a target says that its key is missing from those that may sign its channel. |
| Algorithms do not last | A sealed box is sealed to a classical hardware key (an agreement over P-256 on a Mac), so a copy of one, in a backup say, is open to a quantum computer. The keys co-sign with ML-DSA-65, where CNSA 2.0 names ML-DSA-87. Refusal is not built, nor an algorithm's standing recorded on each admission. |
| Resources and cleanup | A scratch folder counts toward no budget; and there is no free-space floor. |
| What the binary cache keeps | Holds for tagged releases, and more than one path to go back to for a deployment. |
| Crates | `provable-broker`, `provable-custody` and `provable-control` do not exist. `provable-computation` holds the confinement, the folders a step works in and what is kept of what it says and uses, and not the running of a check or a build itself. `provable-observation` holds what an observer saw and no other reading, and `provable-effect` what is done to a service and no other effect; each starts its processes itself. `provable-judgement` holds keys, passes and the runs of them again, reuse, explain, the admission record with its decision, what each of a target's requirements comes to from the facts found, how each claim bears out, and whether a deployment, a take, a channel's move and a push to a branch go ahead; everything else the four are to hold is in `provable-cli`, where one function may judge, observe and change. Of the effects, a service's stop, the call of a deployment's command, a channel's move and the push of an admitted commit to its branch take their judgement as a value; an undo, and the moves of the refs that say what was verified and taken, do not. `provable-records` knows no kinds, and `provable-steps` knows no graph. |

## Questions

What the design does not say yet. An experiment starts here, with what it is to find out. A
row goes when it is answered: into the design, or, where the answer is no, with the commit
that removes it saying why.

| Question | What would answer it |
|---|---|
| When does a service need its own rule for choosing what runs next? | Run short requests beside a long check on one graphics processor. Compare the waits with and without grouping requests, under the same limit. |
| How much evidence can a busy service keep for each request? | Measure the bytes kept per request and the time spent recording them. After the inputs have gone, try to explain one failed request from the records alone. |
| How is a channel started again, by a recorded, signed step? Now it is by removing the state of whoever took it. | The next channel that has to be, done by hand and written down |
| When does a deployment whose verify fails go back unasked? | A failure where going back was right and somebody had to say so, and one where it was not |
| Does a step claim a kind of thing (a graphics processor, so much memory) and not a named lock? | Steps that name different locks and are seen to slow or fail each other |
| Where is a check recorded that can only pass once its commit is deployed? | Writing the one known case as a deployment's verify, and seeing what that does not cover |
| Is what a killed effect left in a service outside provable (a held lock, an orphan) settled as a transaction is? | Killing an apply half way, and seeing what the next one can find out by itself |
| Can provable say unasked that a check came to cost more, and at which commit? Among many numbers, three runs against three part by chance one time in ten. | One suspected move, run again in turns on the two commits' inputs, and how many of those the records suggest turn out real |
| Does a step keep what a program says of its own work: what a stretch of time was for, what it waited on inside itself, its counts? And by which way in: the channel of events, a standard protocol on a local socket, or probes the collector reads? | One slow check whose program already emits spans, sent through the channel of events: whether they say where the time went when its CPU time and files do not, what each costs, and how many are lost |
| Is one line that names the rules for documents enough for agents to follow them? Is any of it worth a check (links, a gap that names no section of the design)? | Some weeks of changes to documents in a few repositories that have only the line: how often a rule was broken, and which |
| Can a build say what it used, though Nix's daemon starts it and it is no process of the run's? On Linux Nix can give each build a control group of its own (`use-cgroups`), which the collector could follow; what is not known is how a group is told to be of one build. | One build on a machine with that setting: whether its group can be found from its derivation, and whether what the kernel counts for it is near what the collector does |
| Are builds to be cut finer than a crate, by provable or by another tool? | The share of build time that goes to what no edit touched, from the records |
