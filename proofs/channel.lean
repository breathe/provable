/-
A channel only moves forward.

A channel names one commit at a time. The gate moves it to a commit it admitted, and only
to one the commit it names is an ancestor of. A consumer (a take, or a deployment) takes
what the channel names only when a pinned key signed it and, again, only when what it has
now is an ancestor of it. This file states one rule for both and proves what it gives: whatever is offered,
in whatever order, by whoever can write the ref, what is taken never goes back and was
always good.

The model. `reaches a b` says a is b or an ancestor of b; it is assumed to be what Git's
ancestry is, reflexive and transitive. An offer is a commit and whether it is good: for
the gate, that the commit is admitted; for a consumer, that a pinned key signed it. The
offers are any list at all: the proof assumes nothing about who made them.

What is not here: that the code asks Git the right question, that a signature check is
sound, and that a key signs only what its holder means it to (the last theorem takes
that as an assumption).
-/

namespace Provable

/-- Commits and their ancestry. -/
structure Ancestry (Commit : Type) where
  /-- `reaches a b`: a is b, or an ancestor of b. -/
  reaches : Commit → Commit → Bool
  itself : ∀ a, reaches a a = true
  onward : ∀ a b c, reaches a b = true → reaches b c = true → reaches a c = true

/-- What is offered: a commit, and whether it is good (admitted, for the gate that moves
the channel; signed by a pinned key, for a consumer). -/
structure Offer (Commit : Type) where
  commit : Commit
  good : Bool

variable {Commit : Type}

/-- The rule: take a good offer when nothing is named yet or what is named reaches it;
otherwise stay. -/
def Ancestry.take (ancestry : Ancestry Commit) (named : Option Commit) (offer : Offer Commit) :
    Option Commit :=
  if offer.good then
    match named with
    | none => some offer.commit
    | some at_ => if ancestry.reaches at_ offer.commit then some offer.commit else some at_
  else named

/-- What is named after a list of offers. -/
def Ancestry.after (ancestry : Ancestry Commit) (named : Option Commit) (offers : List (Offer Commit)) :
    Option Commit :=
  offers.foldl ancestry.take named

/-- It never goes back: once a commit is named, whatever is named after any offers is that
commit or a descendant of it. -/
theorem a_channel_never_goes_back (ancestry : Ancestry Commit) (offers : List (Offer Commit))
    (named : Commit) :
    ∃ later, ancestry.after (some named) offers = some later ∧ ancestry.reaches named later = true := by
  induction offers generalizing named with
  | nil => exact ⟨named, rfl, ancestry.itself named⟩
  | cons offer rest step =>
    simp only [Ancestry.after, List.foldl_cons, Ancestry.take]
    cases good : offer.good with
    | false => simpa [Ancestry.after] using step named
    | true =>
      cases forward : ancestry.reaches named offer.commit with
      | false => simpa [Ancestry.after] using step named
      | true =>
        obtain ⟨later, ends, reached⟩ := step offer.commit
        exact ⟨later, by simpa [Ancestry.after] using ends,
          ancestry.onward named offer.commit later forward reached⟩

/-- What is named was offered good: after any offers, the commit named is the one named
before or the commit of a good offer among them. -/
theorem what_is_named_was_good (ancestry : Ancestry Commit) (offers : List (Offer Commit))
    (named : Option Commit) :
    ancestry.after named offers = named
      ∨ ∃ offer, offer ∈ offers ∧ offer.good = true ∧ ancestry.after named offers = some offer.commit := by
  induction offers generalizing named with
  | nil => exact .inl rfl
  | cons offer rest step =>
    have taken : ancestry.take named offer = named
        ∨ (offer.good = true ∧ ancestry.take named offer = some offer.commit) := by
      simp only [Ancestry.take]
      cases good : offer.good with
      | false => exact .inl rfl
      | true =>
        cases named with
        | none => exact .inr ⟨rfl, rfl⟩
        | some at_ =>
          cases forward : ancestry.reaches at_ offer.commit with
          | false => exact .inl (by simp [forward])
          | true => exact .inr ⟨rfl, by simp [forward]⟩
    simp only [Ancestry.after, List.foldl_cons]
    rcases step (ancestry.take named offer) with stays | ⟨other, among, good, ends⟩
    · rcases taken with same | ⟨good, took⟩
      · exact .inl (by simpa [Ancestry.after, same] using stays)
      · exact .inr ⟨offer, by simp, good, by simpa [Ancestry.after, took] using stays⟩
    · exact .inr ⟨other, by simp [among], good, by simpa [Ancestry.after] using ends⟩

/-- A consumer that starts with nothing takes only what a pinned key signed. When that
key signs only admitted commits, which is what the gate does with it and what keeping the
key is for, a consumer takes only admitted commits, whoever writes the ref it reads. -/
theorem a_consumer_takes_only_what_was_admitted (ancestry : Ancestry Commit)
    (admitted : Commit → Prop) (offers : List (Offer Commit))
    (signs_only_admitted : ∀ offer, offer ∈ offers → offer.good = true → admitted offer.commit)
    (taken : Commit) (ends : ancestry.after none offers = some taken) :
    admitted taken := by
  rcases what_is_named_was_good ancestry offers none with stays | ⟨offer, among, good, named⟩
  · rw [stays] at ends; cases ends
  · rw [named] at ends
    cases ends
    exact signs_only_admitted offer among good

/-- What one machine signs for its projects: whose it is, and the commit. -/
structure Said (Project Commit : Type) where
  project : Project
  commit : Commit

/-- What a consumer that follows `followed` makes of what is signed: an offer that is good
when the record names that project. The signature is good in every case, since one key signs
them all. -/
def Said.offer {Project : Type} [DecidableEq Project] (followed : Project)
    (said : Said Project Commit) : Offer Commit :=
  { commit := said.commit, good := decide (said.project = followed) }

/-- One key for every project moves no consumer to another project's commit. A machine signs
what its gates admitted, each for its own project; whatever of it is offered, in whatever
order, and to a consumer that has taken nothing yet, what is taken was admitted for the
project followed. -/
theorem one_key_leads_no_consumer_to_another_project {Project : Type} [DecidableEq Project]
    (ancestry : Ancestry Commit) (admitted : Project → Commit → Prop) (followed : Project)
    (signed : List (Said Project Commit))
    (signs_what_was_admitted : ∀ said, said ∈ signed → admitted said.project said.commit)
    (taken : Commit)
    (ends : ancestry.after none (signed.map (Said.offer followed)) = some taken) :
    admitted followed taken := by
  refine a_consumer_takes_only_what_was_admitted ancestry (admitted followed) _ ?_ taken ends
  intro offer among good
  obtain ⟨said, was_signed, rfl⟩ := List.mem_map.mp among
  have same : said.project = followed := of_decide_eq_true good
  exact same ▸ signs_what_was_admitted said was_signed

end Provable
