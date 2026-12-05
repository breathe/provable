/-
When is it sound to reuse a pass?

provable does not run a check again when it holds a pass under the same key. This file
states what that rests on and proves it from the statement. The proof is short; what it
is for is the list of assumptions, each of which provable either enforces or must say it
does not (docs/design.md, What reuse assumes).

The model. A check's command is something that asks questions of the world it runs in and
ends with a result: "what does this file hold", "does this path exist", "what is on PATH",
"what time is it", "what does this address answer". Which question it asks next, and how
it ends, depend only on the answers it got so far. That is assumption (A): the command is
a function of the answers to the questions it asks. A command that is not (it races its
own threads) is outside this model.

A world answers every question. A key is taken from a world, and fixes the answers to
some questions, the covered ones: the files of the inputs' store path, the words of the
command, the tools of the shell's store path, the outputs it consumes, the system. That
is assumption (B): two worlds with the same key answer every covered question alike. For
provable it is the claim that a store path names one content.

The theorem. If a run asked only covered questions, then in any world with the same key
the command asks the same questions and ends the same way: the pass can be reused. That
is assumption (C), and it is about one run, not about the command: every question the
run asked was covered.

Nothing here says (C) holds. The last example shows it cannot be dropped: a command that
asks one question the key does not cover ends differently in two worlds with one key.
-/

namespace Provable

/-- A check's command: it ends with a result, or asks a question and goes on from the
answer. Assumption (A) is that a command can be written this way. -/
inductive Command (Question Answer Result : Type) where
  | done : Result → Command Question Answer Result
  | ask : Question → (Answer → Command Question Answer Result) → Command Question Answer Result

variable {Question Answer Result Key : Type}

/-- A world answers every question. -/
abbrev World (Question Answer : Type) := Question → Answer

/-- How the command ends in a world. -/
def Command.result : Command Question Answer Result → World Question Answer → Result
  | .done result, _ => result
  | .ask question next, world => (next (world question)).result world

/-- The questions the command asks in a world, in the order it asks them. -/
def Command.asked : Command Question Answer Result → World Question Answer → List Question
  | .done _, _ => []
  | .ask question next, world => question :: (next (world question)).asked world

/-- Two worlds that answer alike every question a run asked in the first: the run in the
second asks the same questions and ends the same way. By induction on the command. -/
theorem same_answers_same_run (command : Command Question Answer Result)
    (first second : World Question Answer)
    (alike : ∀ question, question ∈ command.asked first → first question = second question) :
    command.result second = command.result first ∧ command.asked second = command.asked first := by
  induction command with
  | done result => exact ⟨rfl, rfl⟩
  | ask question next step =>
    have here : first question = second question := alike question (by simp [Command.asked])
    have rest := step (first question) (fun other asked =>
      alike other (by simp [Command.asked, asked]))
    simp only [Command.result, Command.asked, ← here]
    exact ⟨rest.1, by rw [rest.2]⟩

/-- What a key is taken from and what it fixes. -/
structure Keyed (Question Answer Key : Type) where
  /-- The key of a world: what provable computes before it decides to run. -/
  key : World Question Answer → Key
  /-- The questions the key fixes the answers to. -/
  covered : Question → Prop
  /-- Assumption (B): worlds with the same key answer every covered question alike. -/
  fixes : ∀ first second, key first = key second →
    ∀ question, covered question → first question = second question

/-- Reuse is sound: a run that asked only covered questions (C) ends the same way in every
world with the same key (B), and asks only covered questions there too. -/
theorem reuse_is_sound (keyed : Keyed Question Answer Key)
    (command : Command Question Answer Result) (ran now : World Question Answer)
    (same_key : keyed.key ran = keyed.key now)
    (only_covered : ∀ question, question ∈ command.asked ran → keyed.covered question) :
    command.result now = command.result ran
      ∧ ∀ question, question ∈ command.asked now → keyed.covered question := by
  have same := same_answers_same_run command ran now (fun question asked =>
    keyed.fixes ran now same_key question (only_covered question asked))
  exact ⟨same.1, by rw [same.2]; exact only_covered⟩

/-- A pass, then: the command ended with `passed` in the world it ran in. Under one key it
would end with `passed` now. -/
theorem a_pass_holds_under_its_key (keyed : Keyed Question Answer Key)
    (command : Command Question Answer Result) (ran now : World Question Answer)
    (passed : Result) (pass : command.result ran = passed)
    (same_key : keyed.key ran = keyed.key now)
    (only_covered : ∀ question, question ∈ command.asked ran → keyed.covered question) :
    command.result now = passed :=
  pass ▸ (reuse_is_sound keyed command ran now same_key only_covered).1

/-- A check that consumes another's outputs: its world is the producer's result beside its
own. When the producer's pass holds under its key, and the consumer's key is taken from
that result, the consumer's pass holds too. Stated for results: a consumer keyed by what
the producer made is keyed alike whenever the producer ends alike. -/
theorem a_consumer_is_keyed_by_what_it_consumes {Made : Type}
    (keyed : Keyed Question Answer Key) (producer : Command Question Answer Made)
    (consumer_key : Made → Key) (ran now : World Question Answer)
    (same_key : keyed.key ran = keyed.key now)
    (only_covered : ∀ question, question ∈ producer.asked ran → keyed.covered question) :
    consumer_key (producer.result now) = consumer_key (producer.result ran) := by
  rw [(reuse_is_sound keyed producer ran now same_key only_covered).1]

/-! (C) cannot be dropped. Two questions: what the one input file holds, which the key
covers, and what time it is, which it does not. A command that asks the time ends
differently in two worlds with the same key. -/

inductive Asked where
  | file
  | clock
  deriving DecidableEq

/-- The key is what the file holds. -/
def by_file : Keyed Asked Nat Nat where
  key := fun world => world .file
  covered := fun question => question = .file
  fixes := by
    intro first second same question covered
    subst covered
    exact same

/-- A command whose result is the time. -/
def reads_the_clock : Command Asked Nat Nat := .ask .clock .done

theorem an_uncovered_question_breaks_reuse :
    ∃ ran now : World Asked Nat,
      by_file.key ran = by_file.key now
        ∧ reads_the_clock.result ran ≠ reads_the_clock.result now :=
  ⟨fun _ => 0, fun question => if question = .clock then 1 else 0, rfl, by decide⟩

/-! (C) is more than reuse needs. What it needs is that how the command ends does not
depend on an answer the key does not fix: a command may ask the time to say how long it
took, and end the same way whatever the time is. (C) is the form of this that could be
enforced, by refusing every uncovered question; the weaker form is what most checks
meet, and nothing enforces it. -/

/-- How the command ends is fixed by the covered answers alone. -/
def Command.ends_by (command : Command Question Answer Result) (covered : Question → Prop) : Prop :=
  ∀ first second : World Question Answer,
    (∀ question, covered question → first question = second question) →
    command.result first = command.result second

/-- Reuse is sound for a command whose end ignores what the key does not fix, whatever it
asked. -/
theorem reuse_is_sound_when_the_end_ignores_the_rest (keyed : Keyed Question Answer Key)
    (command : Command Question Answer Result) (ran now : World Question Answer)
    (same_key : keyed.key ran = keyed.key now)
    (ignores : command.ends_by keyed.covered) :
    command.result now = command.result ran :=
  ignores now ran (fun question covered => (keyed.fixes ran now same_key question covered).symm)

/-- A command that asks only covered questions, in every world, is such a command. -/
theorem asking_only_covered_ends_by_covered (command : Command Question Answer Result)
    (covered : Question → Prop)
    (only_covered : ∀ world question, question ∈ command.asked world → covered question) :
    command.ends_by covered := by
  intro first second alike
  exact (same_answers_same_run command first second (fun question asked =>
    alike question (only_covered first question asked))).1.symm

/-- And the weaker condition is weaker: a command that asks the time and ends with what
the file holds asks an uncovered question in every world, and its pass can be reused. -/
def asks_the_time_and_ignores_it : Command Asked Nat Nat := .ask .clock (fun _ => .ask .file .done)

theorem a_command_may_ask_what_it_ignores :
    asks_the_time_and_ignores_it.ends_by by_file.covered
      ∧ ∀ world : World Asked Nat, ∃ question,
          question ∈ asks_the_time_and_ignores_it.asked world ∧ ¬ by_file.covered question := by
  refine ⟨?_, ?_⟩
  · intro first second alike
    exact alike .file rfl
  · intro world
    exact ⟨.clock, by simp [asks_the_time_and_ignores_it, Command.asked], by simp [by_file]⟩

end Provable
