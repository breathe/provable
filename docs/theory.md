# The theory behind provable

A build system asks: *what work is needed to make this result?* provable asks: *what work
is needed to show that this is so, to whoever must be convinced?* A compiled program is one
case. A test that passed, a commit fit to land, and a machine running what was landed are
others.

This page explains how that question relates to the published account of build systems,
*Build Systems à la Carte* (Mokhov, Mitchell, and Peyton Jones, 2018)—which terms carry
over, where provable adds something, and what is formally proved. Changing the world is not
a computation, and [rests on other papers](#changing-the-world).
[design.md](design.md) explains what provable does and why; where this page refers to a
design rule, it names the section rather than repeating it.

## The paper's choices, and provable's

The paper decomposes a build system into independent design choices:

| The paper's term | What it is | In provable |
|---|---|---|
| Task | A computation, along with what it needs | A check or a build |
| Store | What is known now: a value for each name | The state folder, the Nix store, and the binary cache |
| Trace | What was recorded of a task that ran: its dependencies and its result | A pass, stored under its key |
| Rebuilder | Decides whether a task must run | The key: a task runs when no pass exists under it |
| Scheduler | Decides what runs next | The machine's schedule (design.md, Executors) |

Keeping the last two independent is a rule here: no schedule decides that a pass is stale,
and no key decides execution order. Either one can be sped up without raising doubts about
the other's correctness.

### Which kind of trace

The paper identifies four ways to decide whether a task must run. provable uses the last
two, and which one applies where determines what a change reruns.

| Rebuilder | Question asked | Can it stop early? | Can another machine's result be used? |
|---|---|---|---|
| Dirty bit | Was a dependency marked changed? | Not by itself | No |
| Verifying trace | Do the dependencies still have the values seen last time? | Yes | No: only that it is unchanged is known |
| Constructive trace | What was made from these values of what it *directly* needs? | Yes | Yes |
| Deep constructive trace | What was made from these *sources*, however far back? | No | Yes, before anything in between is made |

- **A pass is a constructive trace.** A check's key holds the content of its inputs and of
  the outputs it consumes, not the sources those outputs were made from. When a producer
  runs again and produces the exact same bytes, execution stops there and nothing
  downstream runs. This is *early cutoff*. A family takes it further because each member is
  keyed by its own output item: when one test program of many changes, only that one runs.
- **A Nix build is a deep constructive trace.** Its output path is computed from its entire
  recipe, all the way down to the sources, before anything is built. A result can therefore
  be fetched without building anything in between, though there is no early cutoff: a
  comment in a library gives every build above it a new path.
- **A key holds both kinds, and the seam has a cost.** Tools in a check's shell are named
  by their Nix paths. A compiler rebuilt to the exact same bytes from a modified recipe
  gets a different path, so every check using it runs again. That is always sound and
  sometimes needless—the price of naming tools the way Nix does.

Neither kind is strictly better. Deep constructive traces answer faster when a result
already exists elsewhere; shallow constructive traces run less when upstream edits make no
difference to outputs. provable splits along that line: checks over consumed outputs handle
what changes with every edit, while Nix builds handle tools and packages that change less
often.

### Needs found by running

The paper's dynamic dependencies are needs a task finds only as it runs. provable has two
things near this, and neither is the same:

- A family's members are known only once its producer has made its outputs, yet what each
  member needs is still fixed before it starts.
- What a check read is observed as it runs (design.md, How far a key is from the narrowest
  that would do; An observer of what a step's processes do). This never decides reuse; it
  audits what was declared, in both directions:

| What was declared | The harm | What shows it |
|---|---|---|
| Too little: the check read something its key does not hold | A pass may be reused wrongly | A read outside the key |
| Too much: the key holds something the check never read | A check runs unnecessarily | An input that was not read |

What was observed shows a dependency. What was not observed shows nothing unless the
observer could have seen it, so every observation records what it could not see, and an
absence is evidence only as far as that reaches. A narrower key is a new prediction, to be
tried against runs, and is never put in place by the observer.

## Three properties, not one

These three properties are often lumped together, even though each can hold without the
others:

- **Correct.** Each result matches what running that task now would give. A wrong key
  breaks this.
- **Minimal.** A task runs at most once, and only if it depends on something that changed.
  Measured against what is declared (as the paper defines it), a key wider than necessary
  still counts as minimal; measured against what the task actually reads, it does not, and the
  extra work is wasted.
- **Trusted.** Whoever acts on a result has evidence they accept. A key says nothing about
  trust: a pass can be correct yet produced by a machine whose word is not accepted.

The third property is what the paper leaves out, because it has no reader who doubts the
store. Adding trust changes what minimal means: a gate that accepts no other machine's
passes must run a check that another machine already ran, and that run is necessary. So for
provable:

> A run is minimal for a policy: it does only the work without which the evidence that
> policy accepts would be missing.

Depending on the policy, the missing work may be a compilation, a test, a second machine's
run, a signature, or nothing.

What it means to accept evidence is the subject of another paper: Lampson, Abadi, Burrows,
and Wobber, *Authentication in Distributed Systems*, 1992. A key *says* a statement,
wherever that statement was fetched from, and it counts only if the key *speaks for*
someone the reader already trusts. A pin is that relation in narrow form, for one kind of
statement about one project. A new key is admitted only when an already trusted key says
so—never by its own word—and two keys that must both sign form a single principal made of
two. The paper bounds a grant by its lifetime; provable's pins do not expire on a timer,
instead ending when removed from the pin list (and a reader that has not seen the updated
list still trusts the old pin).

### What is proved

[proofs/rebuild.lean](../proofs/rebuild.lean) states these properties on a small model of a
run in Lean, and the `proofs` check holds it to every commit:

| Statement | In words |
|---|---|
| `a_run_ends_as_if_all_had_run`, `a_run_is_correct` | Reusing passes ends where running everything would, and each result matches what its task would make now |
| `nothing_runs_twice` | At most once |
| `only_what_depends_on_a_change_runs` | Everything that runs after a change depends, however far back, on a source that differs |
| `same_needs_do_not_run` | Early cutoff: no matter what ran above a task, it does not run if its direct dependencies came out the same |
| `who_takes_fewer_passes_runs_more` | A stricter policy runs at least everything a laxer one does |

The first theorem rests on every pass being true of what its task makes, which
[proofs/reuse.lean](../proofs/reuse.lean) proves for any check that reads only what its key
covers. Whether a real check actually does so is not proved, and cannot be proved from
here: *What reuse assumes* in [design.md](design.md) lists what is enforced and what is
not.

The model covers tasks run sequentially, none of which fail. Concurrent runs, failures, and
checks run again even though they have a pass lie outside it.

### An example that runs

The same file ends with an example Lean evaluates directly: a source file is compiled (the
compiler strips comments), and the compiled program is tested beside a fixture.

| What changed since the last run | Test keyed by the program | Test keyed by the source |
|---|---|---|
| Nothing | nothing runs | nothing runs |
| A comment | compile | compile, test |
| The program | compile, test | compile, test |
| The fixture | test | test |

The second row is the whole difference between the two kinds of constructive trace.

## Beyond a build

The paper stops once the store is right. provable continues on to who may act on it, and
each stage after that takes different inputs into account:

```
compute(inputs)                                   → result
verify(result, who is believed)                   → evidence
judge(commit, target, evidence)                   → admission
publish(admission, where the channel is, policy)  → a channel's move
deploy(admission, the state of a machine)         → what the machine runs
```

Each line takes only what is written in it, and what is left out is the point:

- **A computation does not know where its source came from.** A working tree, a staged
  index, a commit on no branch, and an admitted commit with the same files produce the same
  keys. Commits may be reworded, reordered, or squashed, and wherever the resulting tree is
  one already proven, nothing runs again (design.md, A run's subject).
- **Evidence belongs to a computation, and admission belongs to a commit.** A pass names no
  tree. Admission is what ties passes to a commit for a given target.
- **Admission does not ask whether a branch holds the commit.** Branch membership can
  change without anything in the commit changing, so it cannot be part of judging the
  commit. A repository that wants only commits on a branch in its channel is putting a rule
  on the channel move.
- **Being a snapshot is not a security boundary.** Whether a commit was made by provable
  from a working tree is read from the commit itself, which anyone could forge. It keeps
  honest use from going wrong; what actually guards a channel is the key signing its moves.
- **Publication and deployment change the world**, so they are not computations: they have
  no key, are never reused, and are confirmed by observation (design.md, The model).

A policy can therefore change without redoing prior work. A target that adds a new
requirement is judged from existing passes, and runs only what has no evidence yet.

**Evidence outlives what it is about.** A pass remains valid even after the outputs it
names are deleted: that they were made and passed is still true. A judgement can therefore
succeed where a fresh run would have to recreate the outputs. Two questions are kept apart
throughout—*is it known?* and *is it here?*—and only a step that will actually read the
bytes asks the second.

## Changing the world

In a build system, anything stored can always be made again, so doing work twice costs time
and nothing else. An effect may be neither repeatable nor undoable, and can end half done.
What provable specifies for transactions (design.md, The model) rests on seven papers, each
addressing one question (`nix build .#papers` provides all of them as text):

| Question | Source | What it says | In provable |
|---|---|---|---|
| When may something that cannot be undone be done? | Gray, *The Transaction Concept*, 1981 | Only once the transaction is committed, and under a name so that a second try is recognized and dropped | A commit is admitted before it is deployed; an approval is for one id |
| What if whoever did it is gone? | Lampson and Sturgis, *Crash Recovery*, 1979 | It usually cannot be determined whether an action completed, so it must be safe to do again | The beginning is recorded first; settling twice does no more than settling once |
| Who recovers? | Candea and Fox, *Crash-Only Software*, 2003 | Starting is recovering, so recovery code is not reserved for rare failures | A run that happens anyway settles; a process waiting beside the effect only makes it happen sooner |
| What if the one who is gone is still acting? | Burrows, *The Chubby Lock Service*, 2006 | Holding a lock does not stop work its previous holder already sent; what is changed must be told whose turn it is, or enough time must be left for that work to arrive | A turn is held for as long as what was started continues running |
| How is it known to have worked? | Saltzer, Reed, and Clark, *End-to-End Arguments*, 1984 | Only the ends can tell; intermediate checks can only improve the odds | A deployment is confirmed by its verify, never by its command's exit status |
| What about a change in several steps? | Garcia-Molina and Salem, *Sagas*, 1987 | Each step stands once done. Then either the rest are completed, or each completed step is compensated by another, which does not restore the earlier state | A change taken by several repositories moves forward: a channel does not move backward, and a bad change is fixed by the next commit |
| What may be said without hearing from everyone? | Hellerstein and Alvaro, *Keeping CALM*, 2019 | Facts that additional information cannot make untrue | Records are append-only and can be read in any order; a judgement of current state records when it was made and what it could not see |

**Where provable departs from these papers.** A database can undo what it did and knows
every row it changed. A command that changes a machine promises neither, so there is a
third outcome, *uncertain*. On the other hand, provable can often look where Lampson and
Sturgis could not: an effect that leaves its own name behind, such as a push leaving its
commit on a branch, shows for itself whether it completed. Looking tells only what is true
by then, however—while something already started may still act, it is not final.

**A thing done, a thing true now, and a thing known are three separate states.** A
deployment was kept; the machine has drifted since; nobody can reach it to look. All three
can hold at once, so no single word describes how a deployment stands.

Only three of the rules this section describes are proved: who may change a running service
([proofs/service.lean](../proofs/service.lean)), that a channel never goes back
([proofs/channel.lean](../proofs/channel.lean)), and that a held act is released only for
exactly what was approved ([proofs/hold.lean](../proofs/hold.lean)).

## What another build system does well

Buck2 is the closest large-scale system built around the same theory. It serves as a
reference for provable, not a component of it:

| Its idea | What it would be here | Standing |
|---|---|---|
| Two requests for one action share it | Two runs needing the same key run it once | Design, A run's subject |
| An action cache separate from the content store | A per-machine store of passes, plus passes shared between machines | Between machines, yes; between a machine's checkouts, not yet |
| Outputs fetched only when something reads them | The gate judges a large build without fetching it | The gate does; a run fetches what it consumes whole |
| The dependency graph kept and updated as files change | Less time spent evaluating the flake | Evaluation is a small share of a run where it was measured |
| Many small actions run across many machines | Checks finer than a crate | Only if compiling a crate is where the time goes |

A repository can use a system like Buck2 inside a check, just as one uses Cargo. Building
provable on top of it would still leave admission, trust, channels, and deployment to be
built above it, while adding a second set of rules for what a key holds. The order of
priority is: passes that can be trusted and shared; visibility into where work and time go;
auditing what is declared; and only then a finer graph or remote execution, if measurements
justify it.

## Questions left open

- **How should tools be named?** Naming them by content would allow early cutoff across a
  rebuilt compiler, requiring either a store that names builds by content or a digest
  provable keeps beside each path.
- **Can the proof cover steps that run at once?** The key's turn (design.md, A run's
  subject) ensures *at most once* between two runs. That is tested, not proved.
- **What does a contradiction undo?** A pass tried again that fails is no longer accepted,
  while what was admitted on it earlier stands. The theory has no word for a store found
  wrong afterwards, and the design has only the start of one (One evidence model).
- **When is an observer complete enough to refuse a read, rather than only reporting it?**
