//! An act on a service that is an attempt: a check stops one it borrowed, a deployment
//! replaces one, a configuration restarts one (docs/design.md, Transactions). The service's
//! turn is its lock.

use crate::attempt::{self, Effect, Work};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Act {
    /// What is done to it: `stopped`, `replaced`.
    pub act: String,
    /// For whom: `check <name> in run <run>`, `deployment <name>`.
    pub by: String,
    /// The check it is done for, when it is for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<OfCheck>,
}

/// A check of a run, as the run's records name both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfCheck {
    pub run: String,
    /// The name of its step: a member of a family by its own.
    pub step: String,
}

impl std::fmt::Display for OfCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "check {} in run {}", self.step, self.run)
    }
}

impl Work for Act {
    const KIND: &'static str = "service";
    const SCHEMA: &'static str = "provable.attempt.v3";
    /// v2 names the check only in `by`.
    const BEFORE: &'static [&'static str] = &["provable.attempt.v2"];
    type Found = Nothing;
}

/// An act's end says what each attempt's does, and nothing more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nothing {}

pub type Began = attempt::Began<Act>;
pub type Attempts = attempt::Attempts<Act>;
pub type Open = attempt::Open<Act>;

impl Attempts {
    /// Say that `act` is about to be done to the service, for `by`.
    pub fn act(&self, act: &str, by: &str) -> Result<Open, String> {
        self.begin(Act {
            act: act.to_owned(),
            by: by.to_owned(),
            check: None,
        })
    }

    /// The same, for a check of a run.
    pub fn act_for(&self, act: &str, check: &OfCheck) -> Result<Open, String> {
        self.begin(Act {
            act: act.to_owned(),
            by: check.to_string(),
            check: Some(check.clone()),
        })
    }
}

impl Open {
    /// Record what became of the service, and what was seen; `settled_by`, by whom when the
    /// act was cut short.
    pub fn done(self, effect: Effect, said: &str, settled_by: Option<&str>) -> Result<(), String> {
        self.end(&attempt::Ended {
            effect: Some(effect),
            said: said.to_owned(),
            ended: crate::timestamp(std::time::SystemTime::now()),
            settled_by: settled_by.map(str::to_owned),
            found: Nothing {},
        })
        .map_err(|error| error.to_string())
    }
}
