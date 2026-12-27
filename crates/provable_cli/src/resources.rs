//! What a step holds of the machine it runs on, from before its command starts until it has
//! ended: the machine itself, named locks, and services it borrows and gives back
//! (docs/design.md, Resources and cleanup).

use crate::locks::{self, ExclusiveError};
use crate::phases::Phases;
use crate::prepared::Prepared;
use crate::step::{Ended, Step};
use provable_effect::service::{self, Borrowed, Holder};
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

    /// The machine, held shared by every step whose command runs, and alone by an exclusive
    /// one, from here to the end of the step: an exclusive check's command runs with no other
    /// step's of provable's on this machine. What it waited for is said, and an exclusive one
    /// says so.
    pub(crate) fn hold_machine(
        &self,
        prepared: &mut Prepared,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<(), Ended> {
        let spec = self.spec;
        let asked = Instant::now();
        let root = &self.cache.root;
        match locks::machine(root, spec.alone, &self.holder(), Some(self.interrupted)) {
            Ok(machine) => {
                if machine.exclusive || machine.waited.is_some() {
                    // A phase where it counts: an exclusive check's, or one that waited for one.
                    phases.since("machine", asked);
                    let held = json!({
                        "exclusive": machine.exclusive,
                        "waited_seconds": machine.waited,
                        "waited_for": machine.waited_for,
                    });
                    record.observe("machine", held);
                }
                prepared.machine = Some(machine);
                Ok(())
            }
            Err(ExclusiveError::Interrupted(_)) => {
                Err(self.interrupted(" while it waited for the machine", json!({ "machine": spec.alone })))
            }
            // Where the cache folder cannot hold the lock, a step that need not be alone runs as
            // it would and says the machine was not held; an exclusive one cannot, and fails.
            Err(ExclusiveError::Io(_, error)) if !spec.alone => {
                record.observe("machine", json!({ "unheld": error.to_string() }));
                Ok(())
            }
            Err(ExclusiveError::Name(_) | ExclusiveError::Io(..)) => {
                let summary = format!(
                    "{}: the machine's lock under {} could not be taken, so it cannot have the machine to itself",
                    spec.name,
                    root.display()
                );
                let details = json!({ "exclusive": spec.alone });
                Err(Ended::failed("machine_lock_failed", summary, details))
            }
        }
    }

    /// The machine-wide locks it names, held from here to the end of the step. Waiting for
    /// one is no part of the command's time, so none of its timeout.
    pub(crate) fn hold_locks(
        &self,
        prepared: &mut Prepared,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<(), Ended> {
        let (spec, root) = (self.spec, &self.cache.root);
        if spec.exclusive.is_empty() {
            return Ok(());
        }
        let held = phases.time("exclusive", || {
            locks::exclusive(root, &spec.exclusive, &self.holder(), Some(self.interrupted))
        });
        prepared.exclusive = held.map_err(|error| match error {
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
            ExclusiveError::Io(name, error) => {
                let summary = format!(
                    "{}: the lock {name:?} under {} could not be taken: {error}",
                    spec.name,
                    root.display()
                );
                Ended::failed("exclusive_failed", summary, json!({ "exclusive": name }))
            }
        })?;
        let taken: Vec<Value> = prepared
            .exclusive
            .iter()
            .map(|lock| json!({ "name": lock.name, "waited_seconds": lock.waited, "holder": lock.holder }))
            .collect();
        record.observe("exclusive", json!(taken));
        Ok(())
    }

    /// The services of the machine it holds while its command runs, and what is said of
    /// them: each is taken in its turn, asked its health, and stopped when the check wants
    /// it stopped. What is wrong with one before the command is the machine's, not the
    /// commit's: the check does not start, and says so.
    pub(crate) fn borrow(&self, record: &mut StepRecord, phases: &mut Phases) -> Result<Services, Ended> {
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
            // A wait for the service's turn is said among the step's events while it lasts,
            // with who holds it, before the command starts (time to explain, case 29).
            let mut waiting = |holder: Option<&Holder>| self.waits("service", json!({ "service": name }), holder);
            match phases.time("borrow", || service::borrow(name, how, &self.of_check(), &mut waiting)) {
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
