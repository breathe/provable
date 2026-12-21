/-
What a run of checks promises: it is correct, and it is minimal.

The two words are those of *Build systems à la carte* (Mokhov, Mitchell and Peyton Jones,
2018). A run is correct when every result it leaves is what running that task now would
give. It is minimal when it runs each task at most once, and only one that depends, however
far back, on something that changed. docs/theory.md says what else the paper's terms mean
for provable.

The model. A name is a source or a task. A rule says what a task needs and what it makes
from the values of those needs and from nothing else: that is what reuse.lean proves of a
command that asks only what its key covers, taken here as given. The words of a command
are one of its needs, a source like any other, so a changed command is a changed need. A
store holds a value for each name. A pass is what a task made, found again by the task's
name and the values its needs had: the paper's constructive trace, which is keyed by what
a task directly consumes and not by the sources behind that.

A run goes through the tasks in an order. It takes a pass where there is one under the
values the needs have now, and otherwise runs the task and records a pass.

What is not here: that the code computes the key of what a check needs, that a pass
found is true of the world (`Holds`, below, is assumed of the passes a run starts from),
steps that run at once, a task that fails, and one that is run whatever passes there are.
-/

namespace Provable

/-- What a task needs, by name, and what it makes from their values. -/
structure Rule (Name Value : Type) where
  needs : List Name
  makes : List Value → Value

abbrev Rules (Name Value : Type) := Name → Rule Name Value

/-- The value each name has. -/
abbrev Store (Name Value : Type) := Name → Value

/-- What a task made, by its name and the values its needs had. -/
abbrev Passes (Name Value : Type) := Name → List Value → Option Value

variable {Name Value : Type} [DecidableEq Name] [DecidableEq Value]

def Store.set (store : Store Name Value) (name : Name) (value : Value) : Store Name Value :=
  fun other => if other = name then value else store other

def Passes.record (passes : Passes Name Value) (name : Name) (key : List Value) (made : Value) :
    Passes Name Value :=
  fun other values => if other = name ∧ values = key then some made else passes other values

/-- What a task's pass is found by: the values its needs have. -/
def Rules.key (rules : Rules Name Value) (store : Store Name Value) (name : Name) : List Value :=
  (rules name).needs.map store

/-- Where a run is: what each name's value is, the passes there are, and what has run. -/
structure Run (Name Value : Type) where
  store : Store Name Value
  passes : Passes Name Value
  ran : List Name

/-- One task: a pass under its key is taken, and otherwise it runs and leaves one. -/
def Run.step (rules : Rules Name Value) (run : Run Name Value) (name : Name) : Run Name Value :=
  let key := rules.key run.store name
  match run.passes name key with
  | some made => { run with store := run.store.set name made }
  | none =>
    let made := (rules name).makes key
    { store := run.store.set name made
      passes := run.passes.record name key made
      ran := run.ran ++ [name] }

/-- The tasks of `order`, one after another. -/
def Run.through (rules : Rules Name Value) (run : Run Name Value) (order : List Name) :
    Run Name Value :=
  order.foldl (Run.step rules) run

/-- A run from the sources `world` with the passes there are. -/
def run (rules : Rules Name Value) (order : List Name) (passes : Passes Name Value)
    (world : Store Name Value) : Run Name Value :=
  Run.through rules { store := world, passes := passes, ran := [] } order

/-- The same with no pass taken: every task runs. -/
def anew (rules : Rules Name Value) (order : List Name) (world : Store Name Value) :
    Store Name Value :=
  order.foldl (fun store name => store.set name ((rules name).makes (rules.key store name))) world

/-- Every pass is of what its task makes: what reuse.lean gives, under its assumptions. -/
def Passes.Holds (rules : Rules Name Value) (passes : Passes Name Value) : Prop :=
  ∀ name key made, passes name key = some made → made = (rules name).makes key

/-- An order in which a run may go: a task comes once, and after every task it needs. -/
def Ordered (rules : Rules Name Value) : List Name → Prop
  | [] => True
  | name :: rest =>
    name ∉ (rules name).needs ∧ name ∉ rest ∧ (∀ later ∈ rest, later ∉ (rules name).needs)
      ∧ Ordered rules rest

/-! What one step does. -/

omit [DecidableEq Value] in
theorem set_other (store : Store Name Value) (name other : Name) (value : Value)
    (different : other ≠ name) : store.set name value other = store other := by
  simp [Store.set, different]

theorem step_leaves_others (rules : Rules Name Value) (start : Run Name Value) (name other : Name)
    (different : other ≠ name) : (start.step rules name).store other = start.store other := by
  unfold Run.step
  dsimp only
  split <;> exact set_other _ _ _ _ different

theorem step_keeps_passes (rules : Rules Name Value) (start : Run Name Value) (name other : Name)
    (key : List Value) (made : Value) (had : start.passes other key = some made) :
    (start.step rules name).passes other key = some made := by
  unfold Run.step
  dsimp only
  split
  · exact had
  · rename_i none_here
    simp only [Passes.record]
    split
    · rename_i same
      rw [same.1, same.2, none_here] at had
      exact absurd had (by simp)
    · exact had

theorem step_is_anew (rules : Rules Name Value) (start : Run Name Value) (name : Name)
    (holds : start.passes.Holds rules) :
    (start.step rules name).store
        = start.store.set name ((rules name).makes (rules.key start.store name))
      ∧ (start.step rules name).passes.Holds rules := by
  unfold Run.step
  dsimp only
  split
  · rename_i made found
    exact ⟨by rw [holds _ _ _ found], holds⟩
  · refine ⟨rfl, ?_⟩
    intro other key made
    simp only [Passes.record]
    split
    · rename_i same
      intro is
      rw [same.1, same.2]
      exact (Option.some.inj is).symm
    · exact holds other key made

theorem through_is_anew (rules : Rules Name Value) (order : List Name) :
    ∀ start : Run Name Value, start.passes.Holds rules →
      (start.through rules order).store = anew rules order start.store
        ∧ (start.through rules order).passes.Holds rules := by
  induction order with
  | nil => exact fun start holds => ⟨rfl, holds⟩
  | cons name rest onward =>
    intro start holds
    have here := step_is_anew rules start name holds
    have after := onward (start.step rules name) here.2
    refine ⟨?_, after.2⟩
    have := after.1
    rw [here.1] at this
    exact this

theorem through_leaves_others (rules : Rules Name Value) (order : List Name) (other : Name) :
    ∀ start : Run Name Value, other ∉ order →
      (start.through rules order).store other = start.store other := by
  induction order with
  | nil => exact fun _ _ => rfl
  | cons name rest onward =>
    intro start outside
    have parts := List.ne_and_not_mem_of_not_mem_cons outside
    exact (onward (start.step rules name) parts.2).trans
      (step_leaves_others rules start name other parts.1)

theorem through_keeps_passes (rules : Rules Name Value) (order : List Name) (other : Name)
    (key : List Value) (made : Value) :
    ∀ start : Run Name Value, start.passes other key = some made →
      (start.through rules order).passes other key = some made := by
  induction order with
  | nil => exact fun _ had => had
  | cons name rest onward =>
    exact fun start had => onward _ (step_keeps_passes rules start name other key made had)

/-- When a task's turn comes its needs have the values they end with. -/
theorem key_is_settled (rules : Rules Name Value) (start : Run Name Value) (name : Name)
    (rest : List Name) (ordered : Ordered rules (name :: rest)) :
    rules.key (start.through rules (name :: rest)).store name = rules.key start.store name := by
  unfold Rules.key
  refine List.map_congr_left fun need needed => ?_
  refine through_leaves_others rules (name :: rest) need start ?_
  intro among
  rcases List.mem_cons.mp among with same | later
  · exact ordered.1 (same ▸ needed)
  · exact ordered.2.2.1 need later needed

/-! Correct. -/

/-- Taking passes gives what running everything gives. -/
theorem a_run_ends_as_if_all_had_run (rules : Rules Name Value) (order : List Name)
    (passes : Passes Name Value) (world : Store Name Value) (holds : passes.Holds rules) :
    (run rules order passes world).store = anew rules order world :=
  (through_is_anew rules order _ holds).1

theorem through_is_correct (rules : Rules Name Value) (order : List Name) :
    ∀ start : Run Name Value, start.passes.Holds rules → Ordered rules order →
      ∀ name ∈ order, (start.through rules order).store name
        = (rules name).makes (rules.key (start.through rules order).store name) := by
  induction order with
  | nil => intro _ _ _ name among; cases among
  | cons first rest onward =>
    intro start holds ordered name among
    have here := step_is_anew rules start first holds
    rcases List.mem_cons.mp among with same | later
    · subst same
      rw [key_is_settled rules start name rest ordered]
      have kept := through_leaves_others rules rest name (start.step rules name) ordered.2.1
      refine Eq.trans kept ?_
      rw [here.1]
      simp [Store.set]
    · exact onward (start.step rules first) here.2 ordered.2.2.2 name later

/-- A run is correct: each task's result is what running it now, on what its needs now are,
would give. -/
theorem a_run_is_correct (rules : Rules Name Value) (order : List Name)
    (passes : Passes Name Value) (world : Store Name Value) (holds : passes.Holds rules)
    (ordered : Ordered rules order) :
    ∀ name ∈ order, (run rules order passes world).store name
      = (rules name).makes (rules.key (run rules order passes world).store name) :=
  through_is_correct rules order _ holds ordered

/-! Minimal. -/

theorem step_ran (rules : Rules Name Value) (start : Run Name Value) (name : Name) :
    (start.step rules name).ran = start.ran
      ∨ ((start.step rules name).ran = start.ran ++ [name]
          ∧ start.passes name (rules.key start.store name) = none) := by
  unfold Run.step
  dsimp only
  split
  · exact .inl rfl
  · rename_i none_here
    exact .inr ⟨rfl, none_here⟩

theorem through_ran (rules : Rules Name Value) (order : List Name) :
    ∀ start : Run Name Value, ∃ some_of : List Name,
      (start.through rules order).ran = start.ran ++ some_of ∧ some_of.Sublist order := by
  induction order with
  | nil => exact fun start => ⟨[], by simp [Run.through], List.Sublist.refl _⟩
  | cons name rest onward =>
    intro start
    obtain ⟨some_of, is, part⟩ := onward (start.step rules name)
    rcases step_ran rules start name with same | ⟨more, _⟩
    · exact ⟨some_of, by rw [← same]; exact is, part.cons _⟩
    · refine ⟨name :: some_of, ?_, part.cons_cons _⟩
      have : (start.through rules (name :: rest)).ran = (start.step rules name).ran ++ some_of := is
      rw [this, more]
      simp

/-- Nothing runs twice, in an order that names each task once. -/
theorem nothing_runs_twice (rules : Rules Name Value) (order : List Name)
    (passes : Passes Name Value) (world : Store Name Value) (once : order.Nodup) :
    (run rules order passes world).ran.Nodup := by
  obtain ⟨some_of, is, part⟩ :=
    through_ran rules order { store := world, passes := passes, ran := [] }
  unfold run
  rw [is]
  simpa using part.nodup once

theorem what_ran_had_no_pass (rules : Rules Name Value) (order : List Name) (name : Name) :
    ∀ start : Run Name Value, Ordered rules order →
      name ∈ (start.through rules order).ran →
      name ∈ start.ran
        ∨ start.passes name (rules.key (start.through rules order).store name) = none := by
  induction order with
  | nil => exact fun _ _ among => .inl among
  | cons first rest onward =>
    intro start ordered among
    rcases onward (start.step rules first) ordered.2.2.2 among with before | without
    · rcases step_ran rules start first with same | ⟨more, none_here⟩
      · exact .inl (same ▸ before)
      · rw [more] at before
        rcases List.mem_append.mp before with earlier | just
        · exact .inl earlier
        · have is : name = first := by simpa using just
          subst is
          rw [key_is_settled rules start name rest ordered]
          exact .inr none_here
    · refine .inr ?_
      cases had : start.passes name (rules.key (start.through rules (first :: rest)).store name) with
      | none => rfl
      | some made =>
        have kept := step_keeps_passes rules start first name _ made had
        exact absurd (kept.symm.trans without) (by simp)

theorem every_task_has_a_pass_after (rules : Rules Name Value) (order : List Name) (name : Name) :
    ∀ start : Run Name Value, Ordered rules order → name ∈ order →
      ∃ made, (start.through rules order).passes name
        (rules.key (start.through rules order).store name) = some made := by
  induction order with
  | nil => intro _ _ among; cases among
  | cons first rest onward =>
    intro start ordered among
    rcases List.mem_cons.mp among with same | later
    · subst same
      rw [key_is_settled rules start name rest ordered]
      have here : ∃ made, (start.step rules name).passes name (rules.key start.store name)
          = some made := by
        unfold Run.step
        dsimp only
        split
        · rename_i made found
          exact ⟨made, found⟩
        · exact ⟨_, by simp [Passes.record]; rfl⟩
      obtain ⟨made, had⟩ := here
      exact ⟨made, through_keeps_passes rules rest name _ made (start.step rules name) had⟩
    · exact onward (start.step rules first) ordered.2.2.2 later

/-- A task all of whose needs end as they did in the last run does not run, whatever ran
above it. This is early cutoff: a producer that ran again and made the same stops there. -/
theorem same_needs_do_not_run (rules : Rules Name Value) (order : List Name)
    (passes : Passes Name Value) (before now : Store Name Value) (ordered : Ordered rules order)
    (name : Name) (among : name ∈ order) :
    let last := run rules order passes before
    let next := run rules order last.passes now
    rules.key last.store name = rules.key next.store name → name ∉ next.ran := by
  intro last next same ran
  obtain ⟨made, had⟩ := every_task_has_a_pass_after rules order name
    { store := before, passes := passes, ran := [] } ordered among
  rcases what_ran_had_no_pass rules order name
    { store := now, passes := last.passes, ran := [] } ordered ran with earlier | without
  · cases earlier
  · have there : last.passes name (rules.key next.store name) = some made := same ▸ had
    exact absurd (there.symm.trans without) (by simp)

/-- A name depends on a change: it is a source that differs, or needs such a name. -/
inductive Changed (rules : Rules Name Value) (before now : Store Name Value) : Name → Prop where
  | source {name} : before name ≠ now name → Changed rules before now name
  | through {name need} : need ∈ (rules name).needs → Changed rules before now need →
      Changed rules before now name

omit [DecidableEq Name] [DecidableEq Value] in
theorem different_keys_have_a_different_need (rules : Rules Name Value)
    (first second : Store Name Value) (name : Name)
    (different : rules.key first name ≠ rules.key second name) :
    ∃ need ∈ (rules name).needs, first need ≠ second need := by
  apply Classical.byContradiction
  intro none_differs
  refine different (List.map_congr_left fun need needed => ?_)
  exact Classical.byContradiction fun differs => none_differs ⟨need, needed, differs⟩

omit [DecidableEq Value] in
theorem a_different_value_depends_on_a_change (rules : Rules Name Value)
    (before now : Store Name Value) (order : List Name) :
    ∀ first second : Store Name Value,
      (∀ name, first name ≠ second name → Changed rules before now name) →
      ∀ name, anew rules order first name ≠ anew rules order second name →
        Changed rules before now name := by
  induction order with
  | nil => exact fun _ _ known => known
  | cons task rest onward =>
    intro first second known
    refine onward _ _ ?_
    intro name differs
    by_cases is : name = task
    · subst is
      have keys : rules.key first name ≠ rules.key second name := by
        intro same
        exact differs (by simp [Store.set, same])
      obtain ⟨need, needed, apart⟩ :=
        different_keys_have_a_different_need rules first second name keys
      exact .through needed (known need apart)
    · exact known name (by simpa [Store.set, is] using differs)

/-- A run is minimal: what runs after a change depends on something that changed. -/
theorem only_what_depends_on_a_change_runs (rules : Rules Name Value) (order : List Name)
    (passes : Passes Name Value) (before now : Store Name Value) (holds : passes.Holds rules)
    (ordered : Ordered rules order) (name : Name) (among : name ∈ order) :
    let last := run rules order passes before
    let next := run rules order last.passes now
    name ∈ next.ran → Changed rules before now name := by
  intro last next ran
  have keys : rules.key last.store name ≠ rules.key next.store name :=
    fun same => same_needs_do_not_run rules order passes before now ordered name among same ran
  obtain ⟨need, needed, apart⟩ := different_keys_have_a_different_need rules _ _ name keys
  have kept : last.passes.Holds rules :=
    (through_is_anew rules order { store := before, passes := passes, ran := [] } holds).2
  rw [show last.store = anew rules order before from
        a_run_ends_as_if_all_had_run rules order passes before holds,
      show next.store = anew rules order now from
        a_run_ends_as_if_all_had_run rules order last.passes now kept] at apart
  exact .through needed
    (a_different_value_depends_on_a_change rules before now order before now
      (fun _ differs => .source differs) need apart)

/-! Trust. Whose passes a run takes is a choice of whoever asks, beside the two above. A run
that takes fewer runs more and ends the same. So minimal is always minimal for a policy:
work another machine did is done again when its word is not taken, and no key says so. -/

theorem who_takes_fewer_passes_runs_more (rules : Rules Name Value) (order : List Name) :
    ∀ strict trusting : Run Name Value,
      strict.passes.Holds rules → trusting.passes.Holds rules →
      strict.store = trusting.store →
      (∀ name key made, strict.passes name key = some made →
        trusting.passes name key = some made) →
      trusting.ran.Sublist strict.ran →
      (trusting.through rules order).ran.Sublist (strict.through rules order).ran := by
  induction order with
  | nil => exact fun _ _ _ _ _ _ part => part
  | cons name rest onward =>
    intro strict trusting strict_holds trusting_holds same more part
    have left := step_is_anew rules strict name strict_holds
    have right := step_is_anew rules trusting name trusting_holds
    refine onward _ _ left.2 right.2 (by rw [left.1, right.1, same]) ?_ ?_
    · intro other key made
      cases found : strict.passes name (rules.key strict.store name) with
      | some _ =>
        intro had
        refine step_keeps_passes rules trusting name other key made (more _ _ _ ?_)
        simpa [Run.step, found] using had
      | none =>
        intro had
        by_cases is : other = name ∧ key = rules.key strict.store name
        · have made_is : made = (rules other).makes key := left.2 _ _ _ had
          obtain ⟨value, there⟩ : ∃ value,
              (trusting.step rules name).passes other key = some value := by
            rw [is.1, is.2, same]
            unfold Run.step
            dsimp only
            split
            · rename_i value here
              exact ⟨value, here⟩
            · exact ⟨_, by simp [Passes.record]; rfl⟩
          rw [there, right.2 _ _ _ there, made_is]
        · refine step_keeps_passes rules trusting name other key made (more _ _ _ ?_)
          simpa [Run.step, found, Passes.record, is] using had
    · rcases step_ran rules trusting name with kept | ⟨longer, without⟩
      · rw [kept]
        rcases step_ran rules strict name with other | ⟨other, _⟩
        · rw [other]; exact part
        · rw [other]; exact part.trans (List.sublist_append_left _ _)
      · rw [longer]
        have none_here : strict.passes name (rules.key strict.store name) = none := by
          cases had : strict.passes name (rules.key strict.store name) with
          | none => rfl
          | some made =>
            have there := more _ _ _ had
            rw [same] at there
            exact absurd (there.symm.trans without) (by simp)
        have ran : (strict.step rules name).ran = strict.ran ++ [name] := by
          simp [Run.step, none_here]
        rw [ran]
        exact part.append (List.Sublist.refl _)

/-! One example, computed by Lean. A source is compiled, and the compiled program tested
beside a fixture. The source is a number whose last digit is a comment, which the compiler
drops. -/

namespace Example

inductive Of where
  | source
  | fixture
  | compile
  | test
  deriving DecidableEq

def compiled (values : List Nat) : Nat := values.headD 0 / 10

/-- The test needs what the compiler made. -/
def rules : Rules Of Nat
  | .compile => { needs := [.source], makes := compiled }
  | .test => { needs := [.compile, .fixture], makes := List.sum }
  | _ => { needs := [], makes := fun _ => 0 }

/-- The same test keyed by the sources behind what it needs: the paper's deep constructive
trace. It finds its pass before anything is compiled, and has no early cutoff. -/
def deep : Rules Of Nat
  | .test => { needs := [.source, .fixture],
               makes := fun values => compiled values + values.getLastD 0 }
  | other => rules other

def order : List Of := [.compile, .test]

def world (source fixture : Nat) : Store Of Nat
  | .source => source
  | .fixture => fixture
  | _ => 0

/-- What runs at the second pair of sources, after a run at the first. -/
def then_ran (rules : Rules Of Nat) (before now : Store Of Nat) : List Of :=
  (run rules order (run rules order (fun _ _ => none) before).passes now).ran

/-- Nothing changed: nothing runs. -/
example : then_ran rules (world 120 7) (world 120 7) = [] := by decide

/-- The comment changed: the compiler runs, makes the same, and the test does not run. -/
example : then_ran rules (world 120 7) (world 121 7) = [.compile] := by decide

/-- The program changed: both run. -/
example : then_ran rules (world 120 7) (world 130 7) = [.compile, .test] := by decide

/-- The fixture changed: only the test runs. -/
example : then_ran rules (world 120 7) (world 120 8) = [.test] := by decide

/-- Keyed by its sources, the test runs for a comment. -/
example : then_ran deep (world 120 7) (world 121 7) = [.compile, .test] := by decide

end Example

end Provable
