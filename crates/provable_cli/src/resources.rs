//! What a step holds of the machine it runs on, from before its command starts until it has
//! ended: the machine itself, named locks, and services it borrows and gives back
//! (docs/design.md, Resources and cleanup).

use crate::locks::{self, ExclusiveError};
use crate::phases::Phases;
use crate::prepared::Prepared;
use crate::step::{Ended, Step};
use provable_effect::service::{self, Borrowed, Holder, Turns};
use provable_steps::StepRecord;
use serde_json::{Value, json};
use std::time::Instant;

/// The services a step holds, and what its record says of each.
pub(crate) type Services = (Vec<Borrowed>, Vec<Value>);

/// Give back what a step borrowed, in the reverse of the order taken, and say in its record
/// what that was. Returned: what is wrong with each that is not as it was.
///
/// Where the step's command is not `gone`, it may still use what it was given: that is left
/// to it, and is free once it has ended.
pub(crate) fn give_back(
    (borrowed, held): Services,
    gone: bool,
    record: &mut StepRecord,
    phases: &mut Phases,
) -> Vec<String> {
    if held.is_empty() {
        return vec![];
    }
    let given_back = |service: Borrowed| match gone {
        true => service.give_back().err(),
        false => Some(service.leave()),
    };
    let not_returned: Vec<String> =
        phases.time("return", || borrowed.into_iter().rev().filter_map(given_back).collect());
    record.observe("borrows", json!({ "held": held, "not_returned": not_returned }));
    not_returned
}

impl Step<'_> {
    /// Who holds the machine or a lock while the step runs, as one that waits is told it.
    fn holder(&self) -> String {
        let (run, name) = (self.run, &self.spec.name);
        format!("run {run}, check {name}, in {}", locks::named(self.flake))
    }

    /// All that the step holds of the machine, from here to its end: the machine itself, alone
    /// for an exclusive step and shared by any other, the locks it names, and the turns of the
    /// services it borrows. A step that shares the machine takes them all at one moment, and
    /// holds none of them while it waits for one. An exclusive step takes the machine first,
    /// so that it is certain of its turn, and has then only services left to wait for. What
    /// was waited for is said, and is no part of the command's time, so none of its timeout.
    pub(crate) fn hold(
        &self,
        prepared: &mut Prepared,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Turns, Ended> {
        let (spec, root, asked) = (self.spec, &self.cache.root, Instant::now());
        let interrupted = Some(self.interrupted);
        let waits = |name: &str, holder: Option<&Holder>| self.waits("service", json!({ "service": name }), holder);
        let mut said = std::collections::BTreeSet::new();
        let mut turns = || match service::turns(spec.borrows.keys(), &self.of_check()) {
            Ok(Ok(turns)) => Some(Ok(turns)),
            Ok(Err((name, holder))) => {
                // Once for each: it looks again many times.
                if said.insert(name.clone()) {
                    waits(&name, holder.as_ref());
                    service::say_wait(&name, holder.as_ref());
                }
                None
            }
            Err(why) => Some(Err(why)),
        };
        if spec.alone {
            let machine = locks::machine(root, true, &self.holder(), interrupted).map_err(|e| self.not_held(e))?;
            phases.since("machine", asked);
            held_machine(machine, prepared, record);
            return self.only_turns(&mut turns, phases);
        }
        let taken = match locks::together(root, &spec.exclusive, &self.holder(), interrupted, &mut turns) {
            Ok(taken) => taken,
            // Where the cache folder cannot hold the machine's lock, a step that needs nothing
            // else runs as it would and says the machine was not held.
            Err(ExclusiveError::Io(what, error)) if what == "machine" && spec.exclusive.is_empty() => {
                record.observe("machine", json!({ "unheld": error.to_string() }));
                return self.only_turns(&mut turns, phases);
            }
            // No named lock was waited for, and a service was.
            Err(ExclusiveError::Interrupted(what)) if what == "machine" && !said.is_empty() => {
                return Err(self.interrupted_for_a_turn());
            }
            Err(error) => return Err(self.not_held(error)),
        };
        // It is one wait, however many things it was for, so it is one phase.
        let waited_for = match (spec.exclusive.is_empty(), said.is_empty()) {
            (false, _) => Some("exclusive"),
            (true, false) => Some("borrow"),
            (true, true) => taken.machine.waited.map(|_| "machine"),
        };
        if let Some(phase) = waited_for {
            phases.since(phase, asked);
        }
        held_machine(taken.machine, prepared, record);
        prepared.exclusive = taken.exclusive;
        if !prepared.exclusive.is_empty() {
            let each = prepared.exclusive.iter();
            let each =
                each.map(|lock| json!({ "name": lock.name, "waited_seconds": lock.waited, "holder": lock.holder }));
            record.observe("exclusive", each.collect::<Vec<_>>());
        }
        taken.others.map_err(|why| self.no_turn(&why))
    }

    /// What `turns` takes, waited for: by a step that has the machine alone, or that could
    /// not hold it, and so has nothing else left to take.
    fn only_turns(
        &self,
        turns: &mut dyn FnMut() -> Option<Result<Turns, String>>,
        phases: &mut Phases,
    ) -> Result<Turns, Ended> {
        let mut waited = None;
        loop {
            if let Some(taken) = turns() {
                if let Some(asked) = waited {
                    phases.since("borrow", asked);
                }
                return taken.map_err(|why| self.no_turn(&why));
            }
            waited.get_or_insert_with(Instant::now);
            if self.is_interrupted() {
                return Err(self.interrupted_for_a_turn());
            }
            std::thread::sleep(locks::LOOK);
        }
    }

    fn interrupted_for_a_turn(&self) -> Ended {
        let borrows = &self.spec.borrows;
        let names = borrows.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
        self.interrupted(
            &format!(" while it waited for its turn with {names}"),
            json!({ "borrows": borrows }),
        )
    }

    fn no_turn(&self, why: &str) -> Ended {
        let summary = format!("{} did not start: {why}", self.spec.name);
        Ended::not_started("service_not_ready", summary, json!({ "borrows": self.spec.borrows }))
    }

    /// Why a step that could not hold what it needs did not run.
    fn not_held(&self, error: ExclusiveError) -> Ended {
        let (spec, root) = (self.spec, self.cache.root.display());
        match error {
            ExclusiveError::Interrupted(what) if what == "machine" => {
                self.interrupted(" while it waited for the machine", json!({ "machine": spec.alone }))
            }
            ExclusiveError::Interrupted(name) => {
                let at = format!(" while it waited for the lock {name:?}");
                self.interrupted(&at, json!({ "exclusive": name }))
            }
            ExclusiveError::Name(name) => {
                let summary = format!(
                    "{}: {name:?} cannot name a lock; a name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
                    spec.name
                );
                Ended::failed("exclusive_refused", summary, json!({ "exclusive": spec.exclusive }))
            }
            ExclusiveError::Io(what, _) if what == "machine" && spec.alone => {
                let summary = format!(
                    "{}: the machine's lock under {root} could not be taken, so it cannot have the machine to itself",
                    spec.name
                );
                Ended::failed("machine_lock_failed", summary, json!({ "exclusive": spec.alone }))
            }
            ExclusiveError::Io(name, error) => {
                let summary = format!(
                    "{}: the lock {name:?} under {root} could not be taken: {error}",
                    spec.name
                );
                Ended::failed("exclusive_failed", summary, json!({ "exclusive": name }))
            }
        }
    }

    /// The services of the machine it holds while its command runs, and what is said of
    /// them: each is taken in its turn, asked its health, and stopped when the check wants
    /// it stopped. What is wrong with one before the command is the machine's, not the
    /// commit's: the check does not start, and says so.
    pub(crate) fn borrow(
        &self,
        mut turns: Turns,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Services, Ended> {
        let spec = self.spec;
        // Each is read before any is taken: a service is not stopped for a check that is
        // then refused.
        let mut wanted = vec![];
        for (name, mode) in &spec.borrows {
            let how = match mode.as_str() {
                "stopped" => service::Mode::Stopped,
                "running" => service::Mode::Running,
                other => {
                    let summary = format!(
                        "{}: borrows.{name} is {other:?}; a service is borrowed \"stopped\" or \"running\"",
                        spec.name
                    );
                    let details = json!({ "borrows": spec.borrows });
                    return Err(Ended::failed("borrows_refused", summary, details));
                }
            };
            wanted.push((name, mode, how));
        }
        let (mut borrowed, mut held) = (Vec::<Borrowed>::new(), vec![]);
        for (name, mode, how) in wanted {
            match phases.time("borrow", || {
                service::borrow_in(name, how, &self.of_check(), turns.remove(name))
            }) {
                Ok(service) => {
                    let mut said = json!({ "service": name, "mode": mode, "here": service.here() });
                    if let Some(stop) = service.stop() {
                        said["stop"] = stop.into();
                    }
                    held.push(said);
                    borrowed.push(service);
                }
                Err(why) => {
                    // What was taken before it is given back, and one that is not as it was
                    // is as much the reader's to know as why the check did not start.
                    let not_returned = give_back((borrowed, held), true, record, phases);
                    let mut summary = format!("{} did not start: {why}", spec.name);
                    for why in &not_returned {
                        summary.push_str(&format!("; and {why}"));
                    }
                    let details = match not_returned.is_empty() {
                        true => json!({ "service": name }),
                        false => json!({ "service": name, "not_returned": not_returned }),
                    };
                    return Err(Ended::not_started("service_not_ready", summary, details));
                }
            }
        }
        Ok((borrowed, held))
    }
}

/// Keep `machine` for the step, and record it where it says something: that the step had the
/// machine alone, or waited for one that did.
fn held_machine(machine: locks::Machine, prepared: &mut Prepared, record: &mut StepRecord) {
    if machine.exclusive || machine.waited.is_some() {
        let held = json!({
            "exclusive": machine.exclusive,
            "waited_seconds": machine.waited,
            "waited_for": machine.waited_for,
        });
        record.observe("machine", held);
    }
    prepared.machine = Some(machine);
}
