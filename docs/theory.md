# The theory behind provable

A build system asks: *what work is needed to make this result?* provable asks: *what work
is needed to show that this is so, to whoever must be convinced?* A program built is one
case. A test that passed, a commit fit to land and a machine that runs what was landed are
others.

This page says how that question sits beside the published account of build systems,
*Build systems à la carte* (Mokhov, Mitchell and Peyton Jones, 2018), which terms carry
over, where provable adds something, and what is proved. What changes the world is no
computation, and [rests on other papers](#changing-the-world). [design.md](design.md) says what
provable does and why; where this page needs a rule of the design it names the section
and does not repeat it.

## The paper's choices, and provable's

The paper takes a build system apart into choices that do not depend on one another.

| The paper's term | What it is | In provable |
|---|---|---|
| Task | A computation, with what it needs | A check or a build |
| Store | What is known now: a value for each name | The state folder, the Nix store and the binary cache |
| Trace | What was recorded of a task that ran: its needs and its result | A pass, under its key |
| Rebuilder | Whether a task has to run | The key: it runs when no pass is under it |
| Scheduler | What runs next | The machine's schedule (design.md, Executors) |

The last two being independent is a rule here: no schedule decides that a pass is stale,
and no key decides an order. Speed may be had from either without a question about the
other's correctness.

### Which kind of trace

The paper names four ways to decide whether a task must run. provable uses the last two,
and which one is used where decides what a change reruns.

| Rebuilder | It asks | Can it stop early? | Can another machine's result be used? |
|---|---|---|---|
| Dirty bit | Was a need marked as changed? | Not by itself | No |
| Verifying trace | Do the needs still have the values seen last time? | Yes | No: only that it is unchanged is known |
| Constructive trace | What was made from these values of what it *directly* needs? | Yes | Yes |
| Deep constructive trace | What was made from these *sources*, however far back? | No | Yes, before anything between is made |

- **A pass is a constructive trace.** A check's key holds the content of its inputs and of
  the outputs it consumes, and not the sources those outputs were made from. So a
  producer that runs again and makes the same bytes stops there: nothing below it runs.
  This is *early cutoff*. A family takes it further, since each member is keyed by its own
  item of the outputs: when one test program of many changed, that one runs.
- **A Nix build is a deep constructive trace.** Its output path is worked out from its
  whole recipe, down to the sources, before anything is built. So a result can be fetched
  without making what lies between, and there is no early cutoff: a comment in a library
  gives every build above it a new path.
- **A key holds both kinds, and the seam costs something.** The tools in a check's shell
  are named by their Nix paths. A compiler built again to the same bytes from a changed
  recipe has another path, and every check that uses it runs again. That is always right
  and sometimes needless. It is the price of naming tools the way Nix does.

Neither kind is better. The deep one answers sooner when a result exists elsewhere. The
other runs less when much of what changed makes no difference. provable's split follows
from that: what changes with each edit is checks over consumed outputs, and what changes
seldom, tools and packages, is builds.

### Needs found by running

The paper's dynamic dependencies are needs a task finds only as it runs. provable has two
things near this and neither is the same.

- A family's members are known only once its producer has made its outputs. What each
  member needs is still settled before it starts.
- What a check read is observed as it runs (design.md, How far a key is from the narrowest
  that would do; An observer of what a step's processes do). This does not decide reuse. It
  audits what was declared, in both directions:

| What was declared | The harm | What shows it |
|---|---|---|
| Too little: the check read something its key does not hold | A pass may be reused wrongly | A read outside the key |
| Too much: the key holds something the check never read | A check runs with no need | An input that was not read |

What was observed shows a need. What was not observed shows nothing unless the observer
could have seen it, so an observation carries what it could not see, and an absence is
evidence only as far as that reaches. A narrower key is a new prediction, to be tried
against runs, and is never put in place by the observer.

## Three properties, not one

These are often run together. Each can hold where the others do not.

- **Correct.** Each result left is what running that task now would give. A wrong key
  breaks it.
- **Minimal.** A task runs at most once, and only if it depends on something that changed.
  Taken of what is declared, as the paper takes it, a key wider than need be still meets
  this. Taken of what the task reads, it does not, and the work is wasted.
- **Trusted.** Whoever acts on a result has evidence they accept. A key says nothing of it:
  a pass can be correct and made by a machine whose word is not taken.

The third is what the paper leaves out, having no reader who doubts the store. It changes
what minimal means. A gate that takes no other machine's passes has to see a check run
that another machine ran already, and that run is needed. So for provable:

> A run is minimal for a policy: it does only the work without which the evidence that
> policy accepts would be missing.

The missing work may be a compilation, a test, a second machine's run, a signature, or
nothing.

What it is to accept evidence is the subject of another paper, Lampson, Abadi, Burrows and
Wobber, *Authentication in distributed systems*, 1992. A key *says* a statement, wherever
the statement was fetched from, and that counts only if the key *speaks for* someone the
reader already believes. A pin is that relation in its narrow form, for one kind of
statement about one project. A new key is let in by a key that is believed saying so, never
by its own word, and two keys that must both sign are one principal made of two. The paper
limits a grant by its lifetime. provable's pins do not run out: one ends when it is taken
off the list, and a reader that has not seen the list since still believes it.

### What is proved

[proofs/rebuild.lean](../proofs/rebuild.lean) states these of a small model of a run, in
Lean, and the `proofs` check holds it to each commit.

| Statement | In words |
|---|---|
| `a_run_ends_as_if_all_had_run`, `a_run_is_correct` | Taking passes ends where running everything would, and each result is what its task would make now |
| `nothing_runs_twice` | At most once |
| `only_what_depends_on_a_change_runs` | What runs after a change needs, however far back, a source that differs |
| `same_needs_do_not_run` | Early cutoff: whatever ran above a task, it does not run if its needs came out the same |
| `who_takes_fewer_passes_runs_more` | A stricter policy runs at least what a laxer one does |

The first rests on every pass being true of what its task makes, which is what
[proofs/reuse.lean](../proofs/reuse.lean) shows of a check that asks only what its key
covers. Whether a real check does so is not proved, and cannot be from here: design.md,
What reuse assumes, lists what is enforced and what is not.

The model is of tasks run one after another, none of which fails. Two runs at once, a
failure, and a check run again whatever passes there are, are outside it.

### An example that runs

The same file ends with an example Lean computes. A source is compiled, and the program
tested beside a fixture. The compiler drops comments.

| What changed since the last run | Test keyed by the program | Test keyed by the source |
|---|---|---|
| Nothing | nothing runs | nothing runs |
| A comment | compile | compile, test |
| The program | compile, test | compile, test |
| The fixture | test | test |

The second row is the whole difference between the two kinds of constructive trace.

## Beyond a build

The paper ends when the store is right. provable goes on to who may act on it, and each
question after that takes other things into account:

```
compute(inputs)                                   → result
verify(result, who is believed)                   → evidence
judge(commit, target, evidence)                   → admission
publish(admission, where the channel is, policy)  → a channel's move
deploy(admission, the state of a machine)         → what the machine runs
```

Each line takes only what is written in it, and what is left out is the point.

- **A computation does not know where its source came from.** A working tree, an index, a
  commit on no branch and an admitted commit with the same files come to the same keys. So
  commits may be reworded, reordered or squashed, and wherever a tree comes out as one
  already proven nothing runs again (design.md, A run's subject).
- **Evidence is of a computation, and admission of a commit.** A pass names no tree.
  Admission is what ties passes to a commit, for one target.
- **Admission does not ask whether a branch holds the commit.** That can change with
  nothing about the commit changing, so it cannot be part of what is judged of it. A
  repository that wants only commits of a branch on its channel is asking something of
  the move.
- **Being a snapshot is no guard.** That a commit is one provable made of a working tree is
  read from the commit, which anyone could write. It keeps honest use from going wrong.
  What guards a channel is the key that signs its moves.
- **Publication and deployment change the world**, so they are not computations: they have
  no key, are never reused, and are confirmed by looking (design.md, The model).

A policy can then change without work being done again. A target that asks for one thing
more is judged from the passes there are, and only what it newly lacks is run.

**Evidence outlives what it is about.** A pass stands after the outputs it names were
deleted: that they were made, and passed, is still so. A judgement can therefore succeed
where a fresh run would have to make the outputs again. Two questions are kept apart
throughout, *is it known?* and *is it here?*, and only a step that will read the bytes asks
the second.

## Changing the world

In a build system what is stored can always be made again, so doing something twice costs
time and nothing else. An effect may not be repeatable or undoable, and can end half done.
What provable says of transactions (design.md, The model) rests on other papers, each for
one question. `nix build .#papers` gives all of them, with their words as text.

| Question | Source | What it says | In provable |
|---|---|---|---|
| When may something that cannot be undone be done? | Gray, *The transaction concept*, 1981 | Only once the transaction is committed, and under a name, so that a second try of it is known and dropped | A commit is admitted before it is deployed; an approval is of one id |
| What if whoever did it is gone? | Lampson and Sturgis, *Crash recovery*, 1979 | It usually cannot be found out whether an action completed, so it must be one that can be done again | The beginning is recorded first; settling twice does no more than settling once |
| Who recovers? | Candea and Fox, *Crash-only software*, 2003 | Starting is recovering, so the code that recovers is not kept for rare days | A run that comes anyway settles; one that waits beside the effect only makes it sooner |
| What if the one who is gone is still at it? | Burrows, *The Chubby lock service*, 2006 | Holding a lock does not stop what its last holder sent; what is changed has to be told whose turn it is, or time left for it to arrive | A turn is held for as long as what was started runs |
| How is it known to have worked? | Saltzer, Reed and Clark, *End-to-end arguments*, 1984 | Only the ends can tell; what lies between can make it likelier | A deployment is confirmed by its verify, never by its command's exit |
| What of a change in several steps? | Garcia-Molina and Salem, *Sagas*, 1987 | Each step stands when it is done. Then either the rest are done too, or each that was is made up for by another, which does not bring back what was before | A change taken by several repositories goes forward: a channel does not move back, and what was wrong is mended by the next commit |
| What may be said without hearing from everyone? | Hellerstein and Alvaro, *Keeping CALM*, 2019 | What more facts cannot make untrue | Records are only added, and may be read in any order; a judgement of what is so now says when it was made and what could not be seen |

**Where provable departs from them.** A database can undo what it did and knows each thing it
changed. A command that changes a machine promises neither, so there is a third end,
*uncertain*. Against that, provable can often look where Lampson and Sturgis could not: an
effect that leaves its own name behind, as a push leaves its commit on the branch, says for
itself whether it was done. Looking says only what is so by then, though. While something
that was started may still act, it is not an end.

**A thing done, a thing so and a thing known are three.** A deployment was kept; the machine
has drifted since; nobody can reach it to see. All three may hold at once, so no one word
says how a deployment stands.

None of this is proved here beyond who may change a running service
([proofs/service.lean](../proofs/service.lean)).

## What another build system does well

Buck2 is the nearest system built around the same theory at a large scale. It is a
reference for provable and not a part of it.

| Its idea | What it would be here | Standing |
|---|---|---|
| Two requests for one action share it | Two runs that need one key run it once | Design, A run's subject |
| An action cache apart from the content it names | A store of passes for a machine, and passes shared between machines | Between machines, yes; between a machine's checkouts, not yet |
| Outputs fetched only when something reads them | The gate judges a large build without fetching it | The gate does; a run fetches what it consumes whole |
| The graph kept and updated as files change | Less time evaluating the flake | Evaluation is a small share of a run where it was measured |
| Many small actions, run on many machines | Checks finer than a crate | Only if a crate's compile is where the time goes |

A repository could use such a system inside a check, as one uses Cargo. Taking it as the
base would leave admission, trust, channels and deployment still to be built above it,
and bring a second set of rules for what a key holds. The order of worth is: passes that
can be trusted and shared; seeing where work and time go; auditing what is declared; and
only then a finer graph or work sent to other machines, if what was seen asks for it.

## Questions left open

- **How should tools be named?** By content they would allow early cutoff through a
  rebuilt compiler. That needs either a store that names builds by content or a digest
  provable keeps beside each path.
- **Can the proof reach steps that run at once?** The key's turn (design.md, A run's
  subject) is what holds *at most once* between two runs, and is tested and not proved.
- **What does a contradiction undo?** A pass tried again that then fails is no longer
  taken. What was admitted on it stands. The theory has no word for a store found wrong
  afterwards, and the design has only the start of one (One evidence model).
- **When is an observer complete enough to refuse a read, and not only to report it?**
