//! What a step leaves behind: one [`StepRecord`] (`provable.step.v1`) per attempt of each
//! declared step, reached or not.
//!
//! A step's [`State`] is one of six words. A success ([`State::Succeeded`], [`State::Reused`])
//! has no cause; every other state has a [`Cause`] holding a stable code, one line a person
//! can act on, the facts, and the files that say more. [`StepRecord::check`] holds those
//! rules, and a record that breaks them is never written.
//!
//! The sequence runner that declares steps and writes these records comes next; this crate
//! starts with the record it writes.

use provable_records::Schema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// The step did its work.
    Succeeded,
    /// It did not.
    Failed,
    /// A stored pass under the step's key stood in for it.
    Reused,
    /// An earlier step did not succeed; the cause names that step.
    Blocked,
    /// What the step was to do was not begun: the run was stopped first, the step was told to
    /// do nothing, or its command said it could not observe now (cause `not_now`).
    NotStarted,
    /// A change that is not confirmed, or one the run stopped part-way.
    Uncertain,
}

impl State {
    pub fn is_success(self) -> bool {
        matches!(self, State::Succeeded | State::Reused)
    }
}

/// What a step does, which decides what may be reused and what must be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Build,
    Test,
    /// Changes something outside the run: a reference, a deployment, a published object.
    Change,
    Read,
}

/// Whom a step acts as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActsAs {
    Nobody,
    /// A person, by their sign-in name at the provider that authenticated them.
    Person {
        provider: String,
        login: String,
    },
    /// A catalogued authority.
    Authority {
        name: String,
    },
}

/// Why a step is not a success.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cause {
    /// A stable snake_case code, for example `tests_failed` or `blocked`.
    pub code: String,
    /// One line a person can act on.
    pub summary: String,
    /// The facts, including the original error as it was given.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub details: serde_json::Value,
    /// Files that say more, relative to the run's evidence directory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub see: Vec<String>,
}

/// A child process the step started. Never its environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub program: String,
    pub arguments: Vec<String>,
    pub directory: String,
    pub started: String,
    pub ended: Option<String>,
    /// The exit code, or `None` when a signal ended it or it never ended.
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<String>,
}

/// One attempt of one declared step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    /// The run this step belongs to.
    pub run: String,
    /// The step's place in its sequence, from 1.
    pub position: u32,
    pub step: String,
    pub attempt: u32,
    pub kind: Kind,
    pub acts_as: ActsAs,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    /// The reuse key, for a step whose pass may stand in for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The record name of the pass a `Reused` step stands on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused_from: Option<String>,
    /// Small facts the step passes on. Never logs.
    #[serde(default)]
    pub output: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub processes: Vec<Process>,
    /// The audit ids of the credential acquisitions and uses made during the step.
    #[serde(default)]
    pub trust: Vec<String>,
    pub started: Option<String>,
    pub ended: Option<String>,
}

impl Schema for StepRecord {
    const SCHEMA: &'static str = "provable.step.v1";
}

/// A record that breaks the state rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid step record: {}", self.0)
    }
}

impl std::error::Error for Invalid {}

impl StepRecord {
    /// The state rules every written record keeps.
    pub fn check(&self) -> Result<(), Invalid> {
        if self.position == 0 || self.attempt == 0 {
            return Err(Invalid("position and attempt count from 1"));
        }
        match (self.state.is_success(), &self.cause) {
            (true, Some(_)) => return Err(Invalid("a success has no cause")),
            (false, None) => return Err(Invalid("a state that is not a success has a cause")),
            _ => {}
        }
        match (self.state, &self.reused_from) {
            (State::Reused, None) => return Err(Invalid("a Reused step names the pass it stands on")),
            (State::Reused, Some(_)) if self.key.is_none() => return Err(Invalid("a Reused step has a key")),
            (state, Some(_)) if state != State::Reused => return Err(Invalid("only a Reused step names a pass")),
            _ => {}
        }
        if self.state == State::Reused && !self.processes.is_empty() {
            return Err(Invalid("a Reused step started no process"));
        }
        if self.state == State::Blocked {
            let blocked_by = self.cause.as_ref().and_then(|c| c.details.get("blocked_by"));
            if !matches!(blocked_by, Some(serde_json::Value::String(_))) {
                return Err(Invalid(
                    "a Blocked step's cause names the step it waited on in details.blocked_by",
                ));
            }
        }
        Ok(())
    }

    /// The record's canonical bytes, refused when it breaks the state rules.
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        self.check().map_err(EncodeError::Invalid)?;
        provable_records::encode(self).map_err(EncodeError::Record)
    }
}

#[derive(Debug)]
pub enum EncodeError {
    Invalid(Invalid),
    Record(provable_records::Error),
}

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EncodeError::Invalid(error) => error.fmt(f),
            EncodeError::Record(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for EncodeError {}

/// `time` as an RFC 3339 UTC timestamp with milliseconds, `2026-11-23T10:15:00.123Z`. Records
/// use this one form, so timestamps compare in time order as strings.
pub fn timestamp(time: std::time::SystemTime) -> String {
    let since = time.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's days_from_civil, inverted).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
        since.subsec_millis()
    )
}

#[cfg(test)]
mod tests;
