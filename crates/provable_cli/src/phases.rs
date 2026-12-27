//! What each part of a step took, and what the Nix store gained meanwhile.

use crate::nix::Nix;
use provable_steps::StepRecord;
use provable_steps::output::Phase;
use serde::Serialize;
use std::time::Instant;

/// How long each part of a step took, in the order they ran: so a slow step says where its
/// time went (time-to-explain strategy S4) rather than leaving it to be guessed.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Phases(Vec<Phase>);

impl Phases {
    /// Run `f`, recording how long it took as `phase`.
    pub fn time<T>(&mut self, phase: &'static str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let value = f();
        self.0.push(Phase {
            phase: phase.into(),
            seconds: started.elapsed().as_secs_f64(),
        });
        value
    }

    /// Record that `phase` took from `began` to now.
    pub(crate) fn since(&mut self, phase: &'static str, began: Instant) {
        self.0.push(Phase {
            phase: phase.into(),
            seconds: began.elapsed().as_secs_f64(),
        });
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.iter().map(|p| p.phase.as_str()).collect()
    }
}

/// What the Nix store gained while a step ran, phase by phase: a measurement, read from
/// the store's own numbering of what it registered, and no part of the step's key or its
/// pass. Nix fetched or built those paths for whoever asked while the phase ran: the
/// step, or anything else on the machine then, which this cannot tell apart. A path the
/// store had kept is not among them, so after a garbage collection the same step shows
/// what that cost it.
pub struct StoreWatch {
    /// The newest registration read and what the store held then, or why the store could
    /// not be read.
    last: Result<(u64, provable_observation::store::Held), String>,
    said: serde_json::Map<String, serde_json::Value>,
}

impl StoreWatch {
    pub fn start(nix: &dyn Nix) -> StoreWatch {
        StoreWatch {
            last: nix.registered(None).map(|read| (read.newest, read.held)),
            said: Default::default(),
        }
    }

    /// What the store gained and lost since the last mark, as `phase`, written to `record`
    /// at once, so that a step that ends early says what it got to.
    pub fn mark(&mut self, nix: &dyn Nix, phase: &str, record: &mut StepRecord) {
        if let Ok((after, before)) = self.last {
            match nix.registered(Some(after)) {
                Ok(read) => {
                    let added = provable_observation::store::Added::of(&read.after);
                    // What it held, and gained, and holds no more: removed. Which paths
                    // they were is not read, only how many and their bytes.
                    let removed = provable_observation::store::Held {
                        paths: (before.paths + added.paths as u64).saturating_sub(read.held.paths),
                        bytes: (before.bytes + added.bytes).saturating_sub(read.held.bytes),
                    };
                    let mut said = serde_json::to_value(added).expect("JSON");
                    said["removed"] = serde_json::to_value(removed).expect("JSON");
                    said["held"] = serde_json::to_value(read.held).expect("JSON");
                    self.said.insert(phase.into(), said);
                    self.last = Ok((read.newest, read.held));
                }
                Err(why) => self.last = Err(why),
            }
        }
        let mut said = self.said.clone();
        if let Err(why) = &self.last {
            said.insert("unread".into(), why.clone().into());
        }
        record.observe("store", serde_json::Value::Object(said));
    }
}
