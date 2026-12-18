# Status: where the code falls short of the design

[design.md](design.md) is the target. This page lists only the gaps between it and the
code, each by the section of the design it belongs to. An entry is removed when the code
catches up, and the page is meant to shrink to nothing. What is not listed here is built
as the design says.

## The documents themselves

- design.md still says what is and is not built in the body of many sections (about
  seventy remarks), and its Crates table has a status column. Each is moved here, or
  dropped, as its section is reworked.
- The model's words are not yet the words everywhere. The text below it, the reference and
  the code still say *verdict* for a pass (and a crate is named for it), *follow* for a
  machine's take, *observation* for a measurement in places, and *measure* for a metric (the `measure` event and the `Measure:` line of a commit among
  them).
- how_it_works.md describes what is built and keeps the intended shape in its last
  section. It is to describe the design, with its gaps listed here.

## Gaps, by section of the design

| Section | What is not built |
|---|---|
| The model | A step's record says its kind as `build`, `test`, `change` or `read`, not as computation, observation or effect, and names no resource. An observation leaves no measurement record of its own kind, and nothing ends a measurement when an effect touches its resource. Rule 5 is held by nothing: a check that declares a network reads the world as a computation. No record is a transaction's: a take records how it ended and a deployment what it qualified, each in its own form. A deploy whose verify fails is not undone, and the design does not yet say when one should be. |
| Crates | `provable-broker`, `provable-graph`, `provable-custody` and `provable-control` do not exist. Targets, the gate, builds and deployments are in `provable-cli`, not in `provable-verdict`, `provable-build` and `provable-promote`. |
| Trust: Chains, roots and domains | All of it. |
| Trust (`provable-trust`) | Minted credentials, the broker and the audit's events. Built: an authority had by name through a machine's route, delivered to one child. |
| A check started by the machine, not by provable | Built on macOS only. |
| Marked data | Built: markers, the scan of a step, and the evidence line. The rest is not. |
| An observer of what a step's processes do | One observer exists, on macOS. Reads outside a check's key are seen and not refused. |
| A repository takes what an input's gate admitted | Built for an input that publishes a channel, and for no other. |
| Checks keyed by what they consume | Built: outputs, consuming and families. The rest is not. |
| Root on a machine, approved by its owner's presence | Built in part; the section says which. |
| Resources and cleanup | `.provable/` grows without bound, a scratch folder counts toward no budget, and there is no free-space floor. |
| One evidence model, for faster feedback | Not built except where the section says. Its rules are not held by tests. |
| Every action a step, a pipeline declared, run on change | Not built except where the section says. |
| A change says what it is, and points in history gather it | Not built except where the section says. |
| One task model for CI and production | Not built. |
| Observable tasks | Not built. |

## Gaps in how repositories and machines chain

From how_it_works.md, The shape it is moving toward:

- A machine *follows* a channel: its lock moves through no gate. The design is that it
  takes, as a repository does, and then deploys.
- A board that stays current, or covers several repositories.
- Who follows what, gathered from the locks and not written twice.
- A machine's signed note of where a change stands, for a machine that cannot be asked.
- A recorded, signed step that restarts a channel.
