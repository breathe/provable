/-
What an admission says.

The gate admits a commit for a target when everything the target requires of it is met,
and it runs and builds nothing to decide: it looks up evidence. This file states that
decision as a function of the evidence, and what follows from its being one.

The model. A target requires things of a commit: a check, named here by its key at that
commit; a build, named by the path the commit evaluates to; and that the commit's lock
does not contradict one already written. The evidence answers each: whether a pass is
recorded under the key, whether the binary cache holds the path signed by a pinned key,
whether another lock is there for the same commit. The gate's code finds the evidence
(it evaluates the flake and reads records and the cache) and then judges; this file is
about the judging, which in the code is `provable_judgement::admits` over the requirements an
admission record lists.

What is not here: that the code finds the evidence truly (that the key it computes is the
key of the commit, that the cache's signature was checked), and a channel's offers, each
of which is met when the check or build it offers is required and met.
-/

import reuse

namespace Provable

/-- One thing a target requires of a commit. -/
inductive Required (Key Path Lock : Type) where
  /-- A check, by its key at the commit. -/
  | check : Key → Required Key Path Lock
  /-- A build, by the output path the commit evaluates to. -/
  | build : Path → Required Key Path Lock
  /-- That the commit's lock for a system contradicts none already written. -/
  | lock : Lock → Required Key Path Lock

/-- What the gate looks up. -/
structure Evidence (Key Path Lock : Type) where
  /-- A pass is recorded under the key, and the newest run under the key since, if the
  check was run again, did not fail. -/
  passes : Key → Bool
  /-- The binary cache holds the path, signed by a key the flake pins. -/
  holds : Path → Bool
  /-- Another lock is already written for the same commit and system. -/
  conflicts : Lock → Bool

variable {Key Path Lock : Type}

/-- Whether the evidence meets one requirement. -/
def Evidence.meets (evidence : Evidence Key Path Lock) : Required Key Path Lock → Bool
  | .check key => evidence.passes key
  | .build path => evidence.holds path
  | .lock lock => !evidence.conflicts lock

/-- The gate's decision: every requirement is met. -/
def Evidence.admits (evidence : Evidence Key Path Lock) (required : List (Required Key Path Lock)) : Bool :=
  required.all evidence.meets

/-- An admitted commit meets each thing its target requires. -/
theorem an_admitted_commit_meets_every_requirement (evidence : Evidence Key Path Lock)
    (required : List (Required Key Path Lock)) (admitted : evidence.admits required = true) :
    ∀ requirement, requirement ∈ required → evidence.meets requirement = true := by
  simpa [Evidence.admits] using admitted

/-- A refusal names something: a commit that is not admitted has a requirement that is
not met. So "refused" always has a "because". -/
theorem a_refusal_names_what_is_unmet (evidence : Evidence Key Path Lock)
    (required : List (Required Key Path Lock)) (refused : evidence.admits required = false) :
    ∃ requirement, requirement ∈ required ∧ evidence.meets requirement = false := by
  simpa [Evidence.admits] using refused

/-- Records are written create-only, so passes and held builds are added and none is taken
away. A commit that was admitted is then admitted by every later judgement, as long as no
lock was written against it and no check it requires was run again and failed: those are
the two things a later record can take from an admission, and the hypotheses say so. -/
theorem more_evidence_never_refuses (earlier later : Evidence Key Path Lock)
    (passes : ∀ key, earlier.passes key = true → later.passes key = true)
    (holds : ∀ path, earlier.holds path = true → later.holds path = true)
    (conflicts : ∀ lock, later.conflicts lock = true → earlier.conflicts lock = true)
    (required : List (Required Key Path Lock)) (admitted : earlier.admits required = true) :
    later.admits required = true := by
  simp only [Evidence.admits, List.all_eq_true] at *
  intro requirement among
  have met := admitted requirement among
  cases requirement with
  | check key => exact passes key met
  | build path => exact holds path met
  | lock lock =>
    simp only [Evidence.meets, Bool.not_eq_true'] at *
    cases conflict : later.conflicts lock with
    | false => rfl
    | true => rw [conflicts lock conflict] at met; cases met

/-- What an admission is worth, with reuse. Suppose the records are honest (D): a pass is
under a key only because the check's command ended with `passed` in a world with that
key, having asked only what the key covers. Then for an admitted commit, each check its
target requires would end with `passed` if it were run now, in any world with the key
the gate looked up. The gate ran nothing, and the claim is about running. -/
theorem an_admitted_check_would_pass_now {Question Answer Result : Type}
    (keyed : Keyed Question Answer Key) (command : Key → Command Question Answer Result)
    (passed : Result) (evidence : Evidence Key Path Lock)
    (honest : ∀ key, evidence.passes key = true →
      ∃ ran : World Question Answer, keyed.key ran = key
        ∧ (command key).result ran = passed
        ∧ ∀ question, question ∈ (command key).asked ran → keyed.covered question)
    (required : List (Required Key Path Lock)) (admitted : evidence.admits required = true)
    (now : World Question Answer) (asked : Required.check (keyed.key now) ∈ required) :
    (command (keyed.key now)).result now = passed := by
  have met := an_admitted_commit_meets_every_requirement evidence required admitted _ asked
  obtain ⟨ran, same_key, pass, only_covered⟩ := honest (keyed.key now) met
  exact a_pass_holds_under_its_key keyed (command (keyed.key now)) ran now passed pass same_key only_covered

end Provable
