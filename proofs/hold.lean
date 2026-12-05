/-
What releases a held deployment.

A deployment's command may say that what it would do must be approved first: the
deployment is then held, with an id for exactly that plan. What releases it is a signed
record: an approval of that id, or a blessing of a scope the command says the plan is
within, once someone confirmed the id. This file states the decision as a function of the
records and proves what it never does.

The model follows `hold::judged` in the code, field for field, with the signature check it leaves to its
caller. A token is what was
signed, with whether its signature verifies under the key it names. Times are seconds.
Subtraction of naturals stops at zero here as the code's does.

What is not here: that a signature check is sound, that the pinned key is held by who
should hold it, and that the command applies the plan it gave the id to (it is told the
approved id, and must refuse when its plan is now another).
-/

namespace Provable

inductive Kind where
  | approval
  | blessing
  deriving DecidableEq

/-- The longest a token of each kind may be signed for. -/
def Kind.limit : Kind → Nat
  | .approval => 86400
  | .blessing => 604800

/-- A signed record that may authorize a hold. -/
structure Token where
  kind : Kind
  deployment : String
  target : String
  /-- The wanted path an approval is for. -/
  path : Option String
  /-- An approval: the id it approves. A blessing: the scope it blesses. -/
  covers : String
  issued : Nat
  expires : Nat
  /-- The key that signed it, and whether the signature verifies under that key. -/
  key : String
  verifies : Bool

/-- What is wanted of a deployment, and who may approve. -/
structure Wanted where
  name : String
  target : String
  pinned : List String

/-- What the command said when it held. -/
structure Held where
  id : String
  /-- The wanted path it was held for. -/
  path : String
  scope : Option String
  within_scope : Bool

/-- The records beside the tokens: the newest revocation's time, and whether someone
confirmed the held id. -/
structure Standing where
  revoked : Option Nat
  confirmed : Bool

/-- Whether one token authorizes what is held, at `now`. -/
def authorizes (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat) (token : Token) : Bool :=
  now < token.expires
    && (match standing.revoked with
        | none => true
        | some revoked => revoked < token.issued)
    && token.deployment == wanted.name && token.target == wanted.target
    && token.issued ≤ now + 300 && token.expires - token.issued ≤ token.kind.limit
    && wanted.pinned.contains token.key
    && (match token.kind with
        | .approval => token.covers == held.id && token.path == some held.path
        | .blessing => held.scope == some token.covers && held.within_scope && standing.confirmed)
    && token.verifies

/-- The decision: some token authorizes it. -/
def released (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat) (tokens : List Token) : Bool :=
  tokens.any (authorizes wanted held standing now)

/-- A release is by a pinned key: some token among the records is signed by a key the
deployment pins, its signature verifies, and it has not expired. -/
theorem a_release_is_by_a_pinned_key (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat)
    (tokens : List Token) (is_released : released wanted held standing now tokens = true) :
    ∃ token, token ∈ tokens ∧ token.key ∈ wanted.pinned ∧ token.verifies = true ∧ now < token.expires := by
  simp only [released, List.any_eq_true] at is_released
  obtain ⟨token, among, authorized⟩ := is_released
  simp only [authorizes, Bool.and_eq_true, and_assoc, decide_eq_true_eq, List.contains_iff_mem] at authorized
  obtain ⟨live, unrevoked, _, _, _, within, pinned, covers, verifies⟩ := authorized
  exact ⟨token, among, pinned, verifies, live⟩

/-- A deployment that pins no key is never released: whatever is recorded, by anyone. -/
theorem no_pinned_key_no_release (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat)
    (tokens : List Token) (none_pinned : wanted.pinned = []) :
    released wanted held standing now tokens = false := by
  cases is_released : released wanted held standing now tokens with
  | false => rfl
  | true =>
    obtain ⟨token, _, pinned, _⟩ := a_release_is_by_a_pinned_key wanted held standing now tokens is_released
    rw [none_pinned] at pinned
    cases pinned

/-- An approval is of one plan: it authorizes only the id it names, for the path it was
made for. A plan that changed has another id, and the approval of the old one does not
release it. -/
theorem an_approval_is_of_one_plan (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat)
    (token : Token) (approval : token.kind = .approval)
    (authorized : authorizes wanted held standing now token = true) :
    token.covers = held.id ∧ token.path = some held.path := by
  simp only [authorizes, Bool.and_eq_true, and_assoc, decide_eq_true_eq, List.contains_iff_mem] at authorized
  obtain ⟨live, unrevoked, _, _, _, within, pinned, covers, verifies⟩ := authorized
  simpa [approval] using covers

/-- A blessing releases only what the command itself says is within the blessed scope,
and only once the id was confirmed. -/
theorem a_blessing_needs_the_commands_word_and_a_confirmation (wanted : Wanted) (held : Held)
    (standing : Standing) (now : Nat) (token : Token) (blessing : token.kind = .blessing)
    (authorized : authorizes wanted held standing now token = true) :
    held.scope = some token.covers ∧ held.within_scope = true ∧ standing.confirmed = true := by
  simp only [authorizes, Bool.and_eq_true, and_assoc, decide_eq_true_eq, List.contains_iff_mem] at authorized
  obtain ⟨live, unrevoked, _, _, _, within, pinned, covers, verifies⟩ := authorized
  simpa [blessing, and_assoc] using covers

/-- A revocation voids everything issued up to its second: after one, nothing recorded
before it releases anything. -/
theorem a_revocation_voids_what_was_issued_before (wanted : Wanted) (held : Held) (confirmed : Bool)
    (now revoked : Nat) (tokens : List Token)
    (before : ∀ token, token ∈ tokens → token.issued ≤ revoked) :
    released wanted held ⟨some revoked, confirmed⟩ now tokens = false := by
  cases is_released : released wanted held ⟨some revoked, confirmed⟩ now tokens with
  | false => rfl
  | true =>
    simp only [released, List.any_eq_true] at is_released
    obtain ⟨token, among, authorized⟩ := is_released
    simp only [authorizes, Bool.and_eq_true, and_assoc, decide_eq_true_eq, List.contains_iff_mem] at authorized
    obtain ⟨live, unrevoked, _, _, _, within, pinned, covers, verifies⟩ := authorized
    have issued := before token among
    omega

/-- Nothing outlives its limit: a token authorizes only within its kind's limit of when
it was issued, whatever expiry was signed into it. -/
theorem nothing_outlives_its_limit (wanted : Wanted) (held : Held) (standing : Standing) (now : Nat)
    (token : Token) (authorized : authorizes wanted held standing now token = true) :
    now < token.issued + token.kind.limit := by
  simp only [authorizes, Bool.and_eq_true, and_assoc, decide_eq_true_eq, List.contains_iff_mem] at authorized
  obtain ⟨live, unrevoked, _, _, _, within, pinned, covers, verifies⟩ := authorized
  omega

end Provable
