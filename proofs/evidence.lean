/-
What stands behind an admitted commit, link by link.

provable keeps a record of each thing it did: a pass under a key, each time that pass was
tried again, an admission that names the passes it rests on, a channel that names the
commit and is signed. Each record was checked when it was made. This file is about reading
them together afterwards: a chain is the records behind one commit of one target, and it is
complete when every link is there and matches the next. A command gathers a chain from a
machine's records (`provable show evidence`); the function here says whether it is complete, and
the theorems say what a complete one means.

The model follows the command's own record, field for field. A requirement is something
the target requires of the commit, with what the gate found. For a check that is a pass:
the key the admission names and the key the pass record itself holds, how the run that made
it was confined, and what has been seen of it since (how often it ran again, how often that
failed, and whether the newest of those failed). A pass another machine made is one this
machine did not read: the admission took it signed by a pinned key, and that is all a chain
gathered here can say of it.

What is not here: that a record is true of the world (that the check really passed, that
the signature check is sound, that a key is held by who should hold it). A complete chain
says the records are all there and agree, and names which of them were read here and which
were taken signed. The observations are what make it more than agreement: a pass that was
tried again and held is evidence, where a pass alone is a claim.
-/

namespace Provable

/-- How the run that made a pass was confined. -/
inductive Confined where
  | provable
  | inherited
  | nothing
  deriving DecidableEq

/-- A pass, as a chain holds it. -/
structure PassLink where
  /-- The key the admission names for the check. -/
  named : String
  /-- The key the pass record itself holds; none when this machine does not have the
  record, having taken the pass signed from another. -/
  held : Option String
  /-- How its run was confined; none for a pass not read here, or a host check's. -/
  confined : Option Confined
  /-- How often it was run again, and how often that failed. -/
  runs : Nat
  failed : Nat
  /-- Whether the newest of those runs failed. -/
  newest_failed : Bool
  /-- The pinned key that signed it, when it was taken from another machine. -/
  signed_by : Option String

/-- One thing the target requires of the commit, as the admission lists it. -/
structure RequirementLink where
  name : String
  met : Bool
  /-- The pass it rests on, when it is a check. -/
  pass : Option PassLink

/-- The records behind one commit of one target. -/
structure Chain where
  target : String
  commit : String
  /-- The admission's own answer, and the target and commit it names. -/
  admitted : Bool
  admission_target : String
  admission_commit : String
  requirements : List RequirementLink
  /-- Whether the target takes only passes made under provable's own confinement. -/
  require_confined : Bool
  /-- The commit named by the move of the target's channel that named this one, wherever
  the channel is now (and where no move did, what it names now), and whether a pinned key
  signed that; none for a target with no channel. -/
  channel : Option (String × Bool)

/-- A pass link holds: read here, it is under the key the admission names, its newest run
did not fail, and it was made as the target asks; taken from another machine, a pinned key
signed it. -/
def PassLink.holds (pass : PassLink) (require_confined : Bool) : Bool :=
  match pass.held with
  | some key =>
    key == pass.named && !pass.newest_failed
      && (!require_confined || pass.confined == some .provable || pass.confined == none)
  | none => pass.signed_by.isSome

def RequirementLink.holds (requirement : RequirementLink) (require_confined : Bool) : Bool :=
  requirement.met
    && match requirement.pass with
       | some pass => pass.holds require_confined
       | none => true

/-- The chain is complete: the admission is of this target and commit and admitted it,
every requirement is met and its pass holds, and the channel, when the target has one,
names this commit signed by a pinned key. -/
def Chain.complete (chain : Chain) : Bool :=
  chain.admitted
    && chain.admission_target == chain.target
    && chain.admission_commit == chain.commit
    && chain.requirements.all (·.holds chain.require_confined)
    && match chain.channel with
       | some (names, signed) => names == chain.commit && signed
       | none => true

/-- A complete chain's admission is of the commit the chain is of. A record of another
commit, however good, completes nothing. -/
theorem a_complete_chain_is_of_one_commit (chain : Chain) (complete : chain.complete = true) :
    chain.admitted = true ∧ chain.admission_target = chain.target ∧ chain.admission_commit = chain.commit := by
  simp only [Chain.complete, Bool.and_eq_true, beq_iff_eq] at complete
  exact ⟨complete.1.1.1.1, complete.1.1.1.2, complete.1.1.2⟩

/-- In a complete chain every requirement is met, and every pass read on this machine is
under the key the admission names and has not failed the last time it was tried. -/
theorem a_complete_chain_rests_on_passes_that_hold (chain : Chain) (complete : chain.complete = true)
    (requirement : RequirementLink) (among : requirement ∈ chain.requirements) :
    requirement.met = true
      ∧ ∀ pass key, requirement.pass = some pass → pass.held = some key →
          key = pass.named ∧ pass.newest_failed = false := by
  simp only [Chain.complete, Bool.and_eq_true, List.all_eq_true] at complete
  have holds := complete.1.2 requirement among
  simp only [RequirementLink.holds, Bool.and_eq_true] at holds
  refine ⟨holds.1, ?_⟩
  intro pass key is_pass is_held
  have link := holds.2
  simp only [is_pass, PassLink.holds, is_held, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at link
  exact ⟨link.1.1, link.1.2⟩

/-- Where the target asks for it, every pass read here was made under provable's own
confinement, a host check's aside (which says nothing of how it was confined). -/
theorem a_complete_chain_is_confined_where_asked (chain : Chain) (complete : chain.complete = true)
    (asked : chain.require_confined = true)
    (requirement : RequirementLink) (among : requirement ∈ chain.requirements)
    (pass : PassLink) (is_pass : requirement.pass = some pass)
    (key : String) (is_held : pass.held = some key) (how : Confined) (said : pass.confined = some how) :
    how = .provable := by
  simp only [Chain.complete, Bool.and_eq_true, List.all_eq_true] at complete
  have holds := complete.1.2 requirement among
  simp only [RequirementLink.holds, Bool.and_eq_true, is_pass, PassLink.holds, is_held, asked,
    Bool.not_true, Bool.false_or, Bool.or_eq_true, beq_iff_eq, said, Option.some.injEq] at holds
  rcases holds.2.2 with provable | nothing
  · exact provable
  · cases nothing

/-- A pass taken from another machine holds only when a pinned key signed it: what this
machine did not read, it does not vouch for by itself. -/
theorem a_pass_not_read_here_is_signed (chain : Chain) (complete : chain.complete = true)
    (requirement : RequirementLink) (among : requirement ∈ chain.requirements)
    (pass : PassLink) (is_pass : requirement.pass = some pass) (not_here : pass.held = none) :
    pass.signed_by.isSome = true := by
  simp only [Chain.complete, Bool.and_eq_true, List.all_eq_true] at complete
  have holds := complete.1.2 requirement among
  simp only [RequirementLink.holds, Bool.and_eq_true, is_pass, PassLink.holds, not_here] at holds
  exact holds.2

/-- And the channel of a complete chain names this commit, signed by a pinned key: what a
machine that follows the channel is given is the commit the chain is of. -/
theorem a_complete_chains_channel_names_the_commit (chain : Chain) (complete : chain.complete = true)
    (names : String) (signed : Bool) (has : chain.channel = some (names, signed)) :
    names = chain.commit ∧ signed = true := by
  simp only [Chain.complete, Bool.and_eq_true, has, beq_iff_eq] at complete
  exact complete.2

/-- One failed run breaks it: a chain with a pass whose newest run failed is not complete,
whatever else it holds. -/
theorem a_pass_that_last_failed_breaks_the_chain (chain : Chain)
    (requirement : RequirementLink) (among : requirement ∈ chain.requirements)
    (pass : PassLink) (is_pass : requirement.pass = some pass)
    (key : String) (is_held : pass.held = some key) (last_failed : pass.newest_failed = true) :
    chain.complete = false := by
  cases complete : chain.complete with
  | false => rfl
  | true =>
    have held := (a_complete_chain_rests_on_passes_that_hold chain complete requirement among).2
      pass key is_pass is_held
    rw [last_failed] at held
    cases held.2

end Provable
