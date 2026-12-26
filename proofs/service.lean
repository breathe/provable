/-
Who may change a running service, and what every change leaves behind.

A service is a program that stays: one installed copy at a place, an agent that starts it
and starts it again, and what the system registers for it. Several parties want to change
that state: a deployment replaces the copy, a check needs it out of the way, a person
quits it. Each did so in its own way, and each fixed what another had left: two instances
running, an agent that restarted nothing, a registration that followed a test's copy and
broke when the copy was deleted.

This file states one protocol for all of them and proves what it leaves. One party at a
time holds the service (a lease). Whoever holds it stops the service through its agent,
does its work while nothing runs, and starts it through its agent; a check that borrows it
is given it back whatever became of the check; a deployment that does not end healthy goes
back to the version that last did.

The model. The state is the version installed at the place, the version that last
verified, each running instance by who started it, where the system's registration
points, and who holds the lease. An instance is started by the agent or by something else
(a person, a script that opens the program). The agent's stop ends the agent's instance
and no other; the agent's start starts one when none runs, and when another runs the
program it starts sees that and exits, which is what such a program does.

What is not here: what the system itself does (that a registration follows the copy last
launched is taken from what was seen, and stated as an action); that the health check
measures what it claims; and that the install command replaces the copy whole or not at
all. Health is the bridge: the invariants below, asked of the real machine after each
change.
-/

namespace Provable

-- One list of definitions is unfolded in every proof, whichever of them it needs.
set_option linter.unusedSimpArgs false

/-- Who started an instance. -/
inductive Starter where
  | agent
  | other
  deriving DecidableEq

/-- Where the system's registration for the service points. -/
inductive Registered where
  | place
  | copy
  deriving DecidableEq

/-- Who holds the service. -/
inductive Holder where
  | deployment
  | check
  deriving DecidableEq

structure Service (Version : Type) where
  /-- The version at the place. -/
  installed : Version
  /-- The version that last ended a deployment healthy. -/
  verified : Version
  /-- Each running instance, by who started it. -/
  instances : List Starter
  registration : Registered
  lease : Option Holder

variable {Version : Type}

/-- Only the agent started what runs: nothing, or the agent's one instance. -/
def Service.owned (service : Service Version) : Prop :=
  service.instances = [] ∨ service.instances = [.agent]

/-- What health asks of the machine: one instance, the agent's, and the registration at
the place. -/
def Service.healthy (service : Service Version) : Prop :=
  service.instances = [.agent] ∧ service.registration = .place

/-! The lease: one holder at a time. -/

/-- Take the service, when no one holds it. -/
def Service.taken (service : Service Version) (holder : Holder) : Option (Service Version) :=
  match service.lease with
  | none => some { service with lease := some holder }
  | some _ => none

def Service.released (service : Service Version) : Service Version :=
  { service with lease := none }

/-- While one party holds the service, no other takes it. -/
theorem one_holder_at_a_time (service : Service Version) (first second : Holder)
    (held : Service Version) (took : service.taken first = some held) :
    held.taken second = none := by
  cases lease : service.lease with
  | some holder => simp [Service.taken, lease] at took
  | none =>
    simp only [Service.taken, lease, Option.some.injEq] at took
    subst took
    rfl

/-! What the agent does. -/

/-- Stop, through the agent: the agent's instance ends. An instance something else
started is not the agent's to end. -/
def Service.stopped (service : Service Version) : Service Version :=
  { service with instances := service.instances.filter (· ≠ .agent) }

/-- Start, through the agent: one instance, when none runs. When another runs, what the
agent starts exits at once, and nothing changes. -/
def Service.started (service : Service Version) : Service Version :=
  match service.instances with
  | [] => { service with instances := [.agent] }
  | _ => service

/-- A service only the agent started is stopped by the agent's stop. -/
theorem an_owned_service_stops (service : Service Version) (owned : service.owned) :
    service.stopped.instances = [] := by
  rcases owned with none | one <;> simp [Service.stopped, *]

/-- And started again by the agent's start, as its one instance. -/
theorem a_stopped_service_starts (service : Service Version) (owned : service.owned) :
    service.stopped.started.instances = [.agent] := by
  rcases owned with none | one <;> simp [Service.started, Service.stopped, *]

/-! A check borrows the service: it is stopped for the check and given back after it,
whatever became of the check. -/

/-- How a check ended. Nothing below depends on it, which is the point. -/
inductive Ended where
  | passed
  | failed
  | timed_out
  | interrupted

/-- Borrow: take the lease and stop the service. -/
def Service.borrowed (service : Service Version) : Option (Service Version) :=
  (service.taken .check).map Service.stopped

/-- Return: start the service and let the lease go, however the check ended. That someone is
there to do it when the borrower itself was killed is `the_lease_is_free_only_when_it_runs`,
below. -/
def Service.returned (service : Service Version) (_ : Ended) : Service Version :=
  service.started.released

/-- A borrow always returns: a service only its agent started, borrowed and returned, runs
again as the agent's one instance, at the version and the registration it had, with no one
holding it, whether the check passed, failed, timed out or was interrupted. -/
theorem a_borrow_always_returns (service : Service Version) (owned : service.owned)
    (free : service.lease = none) (ended : Ended) :
    ∃ held, service.borrowed = some held
      ∧ (held.returned ended).instances = [.agent]
      ∧ (held.returned ended).installed = service.installed
      ∧ (held.returned ended).registration = service.registration
      ∧ (held.returned ended).lease = none := by
  refine ⟨{ service with lease := some .check }.stopped, by simp [Service.borrowed, Service.taken, free], ?_⟩
  rcases owned with none | one <;> simp [Service.borrowed, Service.taken, Service.returned, Service.released, Service.started, Service.stopped, *]

/-- And while it is borrowed nothing runs it, and no deployment can take it. -/
theorem a_borrowed_service_is_stopped_and_held (service : Service Version) (owned : service.owned)
    (held : Service Version) (borrowed : service.borrowed = some held) :
    held.instances = [] ∧ held.taken .deployment = none := by
  cases lease : service.lease with
  | some holder => simp [Service.borrowed, Service.taken, lease] at borrowed
  | none =>
    simp only [Service.borrowed, Service.taken, lease, Option.map_some, Option.some.injEq] at borrowed
    subst borrowed
    rcases owned with none | one <;> simp [Service.borrowed, Service.taken, Service.returned, Service.released, Service.started, Service.stopped, *]

/-! Who returns it. The borrower may be killed at any moment, so a second process, the
keeper, shares the lease and starts the service when the borrower is gone. The check's
command outlives a borrower that is killed, and shares the lease too, so the keeper waits
for both. What is taken and not proved: that the keeper itself is not killed, that it
learns when both have ended (its input ends), and that a start that is asked for happens. -/

/-- A borrow as it goes: whether the service runs, and which of the three are there. Each
that is there holds the lease. -/
structure Borrowing where
  runs : Bool
  borrower : Bool
  keeper : Bool
  command : Bool

/-- What may happen next. -/
inductive Borrowing.Next : Borrowing → Borrowing → Prop where
  /-- The borrower starts the keeper. -/
  | keep (runs keeper command : Bool) : Next ⟨runs, true, keeper, command⟩ ⟨runs, true, true, command⟩
  /-- The borrower stops the service, which it does only once there is a keeper. -/
  | stop (runs command : Bool) : Next ⟨runs, true, true, command⟩ ⟨false, true, true, command⟩
  /-- The borrower starts the check's command, with the service stopped. -/
  | launch : Next ⟨false, true, true, false⟩ ⟨false, true, true, true⟩
  /-- The command ends, by itself or stopped, at any moment whatever. -/
  | command_ends (runs borrower keeper : Bool) :
      Next ⟨runs, borrower, keeper, true⟩ ⟨runs, borrower, keeper, false⟩
  /-- The borrower starts the service again, having seen the command end. -/
  | start (runs keeper : Bool) : Next ⟨runs, true, keeper, false⟩ ⟨true, true, keeper, false⟩
  /-- The borrower, having started it, tells the keeper to go. -/
  | dismiss (keeper : Bool) : Next ⟨true, true, keeper, false⟩ ⟨true, true, false, false⟩
  /-- The borrower ends, by itself or killed, at any moment whatever. -/
  | ends (runs keeper command : Bool) : Next ⟨runs, true, keeper, command⟩ ⟨runs, false, keeper, command⟩
  /-- The keeper, left alone, starts the service and goes. -/
  | keeper_returns (runs : Bool) : Next ⟨runs, false, true, false⟩ ⟨true, false, false, false⟩

/-- What a borrow comes to from a service that runs and a borrower that has its lease. -/
inductive Borrowing.Reached : Borrowing → Prop where
  | taken : Reached ⟨true, true, false, false⟩
  | next {before after : Borrowing} : Reached before → Next before after → Reached after

/-- At every moment of a borrow the service runs or its keeper is there. -/
theorem it_runs_or_is_kept {borrowing : Borrowing} (reached : borrowing.Reached) :
    borrowing.runs = true ∨ borrowing.keeper = true := by
  induction reached with
  | taken => exact .inl rfl
  | next _ step kept => cases step <;> simp_all

/-- While the command is there the service is stopped, whoever was killed: it is not started
beside a command that needs it stopped. -/
theorem it_is_stopped_while_the_command_runs {borrowing : Borrowing} (reached : borrowing.Reached)
    (there : borrowing.command = true) : borrowing.runs = false := by
  induction reached with
  | taken => simp at there
  | next _ step stopped => cases step <;> simp_all

/-- So when neither holds the lease any more the service runs, wherever in the borrow the
borrower was killed: nobody else has the lease while it is stopped. -/
theorem the_lease_is_free_only_when_it_runs {borrowing : Borrowing} (reached : borrowing.Reached)
    (keeper_gone : borrowing.keeper = false) : borrowing.runs = true := by
  rcases it_runs_or_is_kept reached with runs | kept
  · exact runs
  · simp [keeper_gone] at kept

/-! And when the keeper is killed too, or the machine loses power, or a deployment is
killed, which has no keeper. The transaction is recorded as open before the service is
stopped, and its end only once it was started. So a service that was left stopped is always
found: whoever next has the lease settles it. What is taken and not proved: that somebody
comes, which a job at an interval does, and that a start that is asked for happens. -/

/-- Whether the service runs, whether what was begun on it is open, and whether anyone has
the lease. -/
structure Transaction where
  runs : Bool
  opened : Bool
  held : Bool

/-- What may happen next, whoever has the lease: the one who began it, or one who settles. -/
inductive Transaction.Next : Transaction → Transaction → Prop where
  | begins (runs opened : Bool) : Next ⟨runs, opened, true⟩ ⟨runs, true, true⟩
  /-- It is stopped only once that is on record. -/
  | stop (runs : Bool) : Next ⟨runs, true, true⟩ ⟨false, true, true⟩
  | start (runs opened : Bool) : Next ⟨runs, opened, true⟩ ⟨true, opened, true⟩
  /-- The end is recorded only of a service that was started. -/
  | ends (opened : Bool) : Next ⟨true, opened, true⟩ ⟨true, false, true⟩
  /-- Everyone who had the lease is gone, killed at any moment whatever. -/
  | left (runs opened : Bool) : Next ⟨runs, opened, true⟩ ⟨runs, opened, false⟩
  | taken (runs opened : Bool) : Next ⟨runs, opened, false⟩ ⟨runs, opened, true⟩

inductive Transaction.Reached : Transaction → Prop where
  | first : Reached ⟨true, false, false⟩
  | next {before after : Transaction} : Reached before → Next before after → Reached after

/-- A service that does not run is one whose transaction is open. -/
theorem it_runs_or_is_open {transaction : Transaction} (reached : transaction.Reached) :
    transaction.runs = true ∨ transaction.opened = true := by
  induction reached with
  | first => exact .inl rfl
  | next _ step known => cases step <;> simp_all

/-- Settle: an open one is started, and its end recorded; nothing is done of another. -/
def Transaction.settled (transaction : Transaction) : Transaction :=
  if transaction.opened then { transaction with runs := true, opened := false } else transaction

/-- So wherever everyone was killed, settling leaves the service running and nothing open. -/
theorem settled_it_runs {transaction : Transaction} (reached : transaction.Reached) :
    transaction.settled.runs = true ∧ transaction.settled.opened = false := by
  rcases it_runs_or_is_open reached with runs | opened
  · cases opened : transaction.opened <;> simp [Transaction.settled, opened, runs]
  · simp [Transaction.settled, opened]

/-- And settling twice does no more than settling once. -/
theorem settling_twice_is_settling_once (transaction : Transaction) :
    transaction.settled.settled = transaction.settled := by
  cases opened : transaction.opened <;> simp [Transaction.settled, opened]

/-! A deployment replaces the copy at the place while nothing runs it. It may stop at any
stage; where it stops decides what it leaves. -/

/-- The stage a deployment did not get past; `nowhere`: it got past them all. -/
inductive Fails where
  | nowhere
  | stop
  | swap
  | start
  | health
  deriving DecidableEq

/-- A deployment of `version` to a service it holds. Stop; swap the copy; start; ask
health. One that does not end healthy goes back to the version that last did. -/
def Service.deployed (service : Service Version) (version : Version) : Fails → Service Version
  -- It would not stop: nothing was changed.
  | .stop => service.released
  -- The install did not succeed: started again as it was. An install replaces the copy
  -- whole or not at all, which is taken from the install and not proved here.
  | .swap => service.stopped.started.released
  -- The new copy is there and did not start: left stopped.
  | .start => { service.stopped with installed := version }.released
  -- It started and is not healthy: back to the version that last was.
  | .health => { service.stopped with installed := service.verified }.started.released
  | .nowhere => { service.stopped with installed := version, verified := version }.started.released

/-- The copy is replaced only while nothing runs: at the swap, a service only its agent
started has no instance. -/
theorem a_deployment_replaces_only_a_stopped_service (service : Service Version) (owned : service.owned) :
    service.stopped.instances = [] :=
  an_owned_service_stops service owned

/-- A deployment that got past every stage ends healthy at the new version, which is then
the one that last verified. -/
theorem a_deployment_ends_at_the_new_version (service : Service Version) (version : Version)
    (owned : service.owned) :
    (service.deployed version .nowhere).instances = [.agent]
      ∧ (service.deployed version .nowhere).installed = version
      ∧ (service.deployed version .nowhere).verified = version := by
  rcases owned with none | one <;> simp [Service.borrowed, Service.taken, Service.returned, Service.released, Service.started, Service.stopped, Service.deployed, *]

/-- One that is not healthy ends back at the version that last verified, running. -/
theorem an_unhealthy_deployment_goes_back (service : Service Version) (version : Version)
    (owned : service.owned) :
    (service.deployed version .health).instances = [.agent]
      ∧ (service.deployed version .health).installed = service.verified := by
  rcases owned with none | one <;> simp [Service.borrowed, Service.taken, Service.returned, Service.released, Service.started, Service.stopped, Service.deployed, *]

/-- Wherever a deployment stops, it leaves the service stopped, or running one whole
version: the new one, the one it had, or the one that last verified. Never running
while the copy is being replaced, and never held. -/
theorem a_deployment_leaves_it_stopped_or_whole (service : Service Version) (version : Version)
    (owned : service.owned) (fails : Fails) :
    ((service.deployed version fails).instances = []
        ∨ ((service.deployed version fails).instances = [.agent]
            ∧ ((service.deployed version fails).installed = version
                ∨ (service.deployed version fails).installed = service.installed
                ∨ (service.deployed version fails).installed = service.verified)))
      ∧ (service.deployed version fails).lease = none := by
  cases fails <;> rcases owned with none | one <;> simp [Service.borrowed, Service.taken, Service.returned, Service.released, Service.started, Service.stopped, Service.deployed, *]

/-! At most one instance, as long as only the agent starts the service. -/

/-- What may happen to a service under the protocol: the agent stops it or starts it, it
crashes or a person quits it, a deployment runs, a check borrows it and it is returned. -/
inductive Change (Version : Type) where
  | stop
  | start
  /-- A crash, or a person quitting it: nothing runs. -/
  | ends
  | deploy (version : Version) (fails : Fails)
  | borrow_and_return (ended : Ended)

def Service.after (service : Service Version) : Change Version → Service Version
  | .stop => service.stopped
  | .start => service.started
  | .ends => { service with instances := [] }
  | .deploy version fails => service.deployed version fails
  | .borrow_and_return ended =>
    match service.borrowed with
    | some held => held.returned ended
    | none => service

/-- Every change under the protocol leaves a service that only its agent started as one:
nothing running, or the agent's one instance. So never two. -/
theorem at_most_one_instance (service : Service Version) (owned : service.owned)
    (change : Change Version) : (service.after change).owned := by
  cases change with
  | stop => exact .inl (by rcases owned with none | one <;> simp [Service.after, Service.stopped, *])
  | start =>
    rcases owned with none | one
    · exact .inr (by simp [Service.after, Service.started, none])
    · exact .inr (by simp [Service.after, Service.started, one])
  | ends => exact .inl rfl
  | deploy version fails =>
    have left := (a_deployment_leaves_it_stopped_or_whole service version owned fails).1
    rcases left with none | ⟨one, _⟩
    · exact .inl none
    · exact .inr one
  | borrow_and_return ended =>
    cases lease : service.lease with
    | some holder =>
      simp only [Service.after, Service.borrowed, Service.taken, lease, Option.map_none]
      exact owned
    | none =>
      obtain ⟨held, borrowed, runs, _⟩ := a_borrow_always_returns service owned lease ended
      simp only [Service.after, borrowed]
      exact .inr runs

/-! Why only the agent may start it. Something else that opens the program breaks both
halves: there are two instances, or there is one that the agent does not own. -/

/-- Something else starts an instance: a person, or a script that opens the program. -/
def Service.opened (service : Service Version) : Service Version :=
  { service with instances := .other :: service.instances }

/-- Opened while the agent's instance runs: two instances. -/
theorem opening_a_running_service_makes_two (service : Service Version)
    (runs : service.instances = [.agent]) : service.opened.instances.length = 2 := by
  simp [Service.opened, runs]

/-- Opened while nothing ran: the agent's stop does not end it, and the agent's start
starts nothing, so a restart restarts nothing. It is not healthy, and stays so: this is
what a restart that says it restarted, and did not, looks like. -/
theorem an_instance_the_agent_did_not_start_is_not_restarted (service : Service Version)
    (none : service.instances = []) :
    service.opened.stopped.started.instances = [.other] ∧ ¬ service.opened.stopped.started.healthy := by
  simp [Service.opened, Service.stopped, Service.started, Service.healthy, none]

/-! The registration stays at the place, as long as only the copy at the place asks the
system about it. -/

/-- A copy of the program runs somewhere else, as a test's does. What moves the system's
registration is not that it runs but that it asks the system about the registration (to
read its status is enough): the system then takes the copy that asked for the owner. -/
def Service.copy_ran (service : Service Version) (asks_about_the_registration : Bool) : Service Version :=
  if asks_about_the_registration then { service with registration := .copy } else service

/-- No change under the protocol moves the registration. -/
theorem registrations_stay_at_the_place (service : Service Version) (change : Change Version) :
    (service.after change).registration = service.registration := by
  cases change with
  | stop => rfl
  | start => simp only [Service.after, Service.started]; split <;> rfl
  | ends => rfl
  | deploy version fails =>
    cases fails <;> simp only [Service.after, Service.deployed, Service.released, Service.started] <;>
      first | rfl | (split <;> rfl)
  | borrow_and_return ended =>
    simp only [Service.after, Service.borrowed, Service.taken]
    cases service.lease with
    | some holder => rfl
    | none =>
      simp only [Option.map_some, Service.returned, Service.released, Service.started]
      split <;> rfl

/-- Nor does a copy that runs and does not ask, though it carries the same identity. -/
theorem a_copy_that_does_not_ask_moves_nothing (service : Service Version) :
    (service.copy_ran false).registration = service.registration := rfl

/-- A copy that asks takes it: the registration then names the copy, and the service is
not healthy, whatever runs. When the copy is deleted, what was registered points at
nothing. This is why only the copy at the place may ask. -/
theorem a_copy_that_asks_takes_the_registration (service : Service Version) :
    (service.copy_ran true).registration = .copy ∧ ¬ (service.copy_ran true).healthy := by
  simp [Service.copy_ran, Service.healthy]

end Provable
