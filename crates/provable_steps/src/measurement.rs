//! A measurement: what was read of one thing over a span, and under what conditions
//! (docs/design.md, One evidence model).
//!
//! It is made from a **recording** (what was sent while the thing ran) by a **projection**,
//! a named and versioned computation, and stands when the recording is gone. So it says by
//! itself what it is of, each value, what could not be seen, and what else held then.

use provable_records::Schema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub of: Of,
    /// The span it was read over; none where the step does not say when its command ran.
    pub span: Option<Span>,
    pub values: Vec<Value>,
    /// What it could not see, a line for each: what that is and, after a colon, how much of
    /// it there was or why. What is before the colon is the same words each time, so that two
    /// measurements can be asked whether they missed the same.
    #[serde(default)]
    pub unseen: Vec<String>,
    pub conditions: Conditions,
    pub projection: Projection,
    /// What it was made from: a path in the state folder. That may be gone since. None where
    /// what was read was added up as it came and never written.
    pub recording: Option<String>,
}

impl Schema for Measurement {
    const SCHEMA: &'static str = "provable.measurement.v2";
    /// It said of the machine only its system, and nothing of `selected`, `watched` or
    /// `unmatched`.
    const BEFORE: &'static [&'static str] = &["provable.measurement.v1"];
}

/// What it is of: the command of one step of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Of {
    pub run: String,
    pub step: String,
    /// The step's key, which names all its command was given.
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub from: String,
    pub to: Option<String>,
}

/// One thing that was read, and each time it was, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Value {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub readings: Vec<f64>,
    /// None where whoever read it did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<How>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Every occurrence was seen.
    Counted,
    /// It was looked at now and then.
    Sampled,
    /// It was worked out from something else.
    Estimated,
}

/// What held while it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conditions {
    /// The system it ran on, as Nix names it.
    pub system: String,
    /// The machine's processor, by its maker's name, and how many it has of them; none when
    /// that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processor: Option<String>,
    /// Whether the step had the machine alone among provable's; none when that is not known.
    pub alone: Option<bool>,
    /// The services it had borrowed, and how: `<service> stopped`.
    #[serde(default)]
    pub borrowed: Vec<String>,
    /// The tests it was told to run, when not all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// Whether an observer watched it, which slows it; none when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watched: Option<bool>,
    /// Why it compares with nothing, whatever else held; none when it may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmatched: Option<String>,
    /// The steps of the same run that were running when it started.
    #[serde(default)]
    pub beside: Vec<String>,
}

impl Conditions {
    /// Whether what was read under these was read as what was read under `other`. Which
    /// steps ran beside it differs from run to run and is part of the spread; a condition
    /// that is not known agrees only with one that is not known either.
    pub fn agree(&self, other: &Conditions) -> bool {
        let but_beside = |of: &Conditions| Conditions {
            beside: vec![],
            ..of.clone()
        };
        but_beside(self) == but_beside(other)
    }

    /// The machine in words.
    pub fn machine(&self) -> String {
        match &self.processor {
            Some(processor) => format!("on {processor}"),
            None => format!("on {} of a processor not recorded", self.system),
        }
    }

    /// In words, those that [`Conditions::agree`] compares, but for the machine.
    pub fn said(&self) -> String {
        let mut said = match self.alone {
            Some(true) => "alone on the machine",
            Some(false) => "sharing the machine",
            None => "not known to be alone",
        }
        .to_owned();
        if !self.borrowed.is_empty() {
            said += &format!(", with {}", self.borrowed.join(" and "));
        }
        if !self.selected.is_empty() {
            said += &format!(", {} of its tests", self.selected.len());
        }
        if self.watched == Some(true) {
            said += ", watched by an observer";
        }
        if let Some(why) = &self.unmatched {
            said += &format!(", {why}");
        }
        said
    }
}

/// The projection that takes each number a command sent, as it sent it. What another makes
/// is named with the projection (`used.processor_seconds`), so it is never taken for one.
pub const SENT: &str = "sent";

/// The computation that made it. A version is one computation: one that answers otherwise
/// over the same recording has a new version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projection {
    pub name: String,
    pub version: u32,
}
