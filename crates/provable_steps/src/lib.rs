//! What a step leaves behind: one [`StepRecord`] (`provable.step`) per attempt of each
//! declared step, reached or not.
//!
//! A step's [`State`] is one of six words. A success ([`State::Succeeded`], [`State::Reused`])
//! has no cause; every other state has a [`Cause`] holding a stable code, one line a person
//! can act on, the facts, and the files that say more. [`StepRecord::check`] holds those
//! rules, and a record that breaks them is never written.
//!
//! The sequence runner that declares steps and writes these records comes next; this crate
//! starts with the record it writes. An effect is recorded as an [`attempt`], and what was
//! read of a step as a [`measurement`]. The [`runs`] a state folder keeps are read there.

pub mod admission;
pub mod attempt;
pub mod claims;
pub mod events;
pub mod held;
pub mod measurement;
pub mod output;
pub mod runs;
pub mod service;
pub mod take;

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

/// What a step is to the world outside what it declares (docs/design.md, The model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// It reads only what it declares.
    #[serde(alias = "build")]
    Computation,
    /// It reads something of the world, and changes nothing.
    Observation,
    /// It changes something outside the run.
    #[serde(alias = "change")]
    Effect,
    /// A check's, in `provable.step.v1`, which called every check a `test`. Never written.
    #[serde(alias = "test")]
    Unsaid,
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
    /// The run this step belongs to, or the attempt, for a step of an admission.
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
    /// What was observed of the step, by name. Never logs. Each is said as soon as it is
    /// known, so a step that ended early holds what it got to, and one that is absent did
    /// not apply. A type named here says what its fields are.
    ///
    /// Of the run, the same in each of its steps:
    /// - `source`: the commit the flake was at (`provable_judgement::Source`).
    /// - `evaluation_seconds`: the run's evaluation of the flake, before any step.
    /// - `waited_for_run_seconds`: how long the run waited for another in the same checkout;
    ///   `run_lock_error`: why that lock could not be taken.
    /// - `waited_for_collection_seconds`: how long it waited, before its evaluation, for a
    ///   garbage collection of the store to end.
    ///
    /// Why it ran or did not, and when:
    /// - `reuse`: what was found under its key, and when nothing was, what moved it
    ///   (`provable_judgement::Reuse`); `reuse_summary`: the same in a line; `found_in`: for a
    ///   pass made in another checkout here, that one's state folder.
    /// - `selected`: the tests it was told to run, when not all (`selectTests`).
    /// - `turn`: the wait for another run of the same check of the same inputs
    ///   (`waited_seconds`, `waited_for`), or why the turn could not be had (`untaken`).
    /// - `predicted`: that it is expected to end as its last pass did, said before its
    ///   command runs (`provable_observation::reads::Predicted`).
    /// - `scheduled`: `waited_seconds` from when every check it follows had ended to its
    ///   start, each reason it waited (`waited_for`), the steps that ran `beside` it when it
    ///   started, and the run's `capacity`.
    /// - `on`: for a check that runs of itself, how often (`every`, in seconds); for one that
    ///   runs only when named, `named`.
    /// - `recheck`: for a pass run again, the run that made it (`pass_run`) and whether this
    ///   one `agreed`; `recheck_error`: why that could not be recorded.
    ///
    /// What it was given:
    /// - `consumes`: by variable, the outputs of other checks (`check`, `path`, `manifest`,
    ///   and `step`, the record of the step that made or reused them in this run, or
    ///   `given`, the folder that was given in their place).
    /// - `item`: for a member of a family, its item (`provable_judgement::Item`), with where
    ///   it is in the producer's outputs (`from`) and the producer's `step`, or what was
    ///   `given`.
    /// - `shell`: the store path of its development shell.
    /// - `host`: the `home` folder and the `path` a host check was given.
    /// - `confined`: what kept its command to its own folders. `provable`: a sandbox profile
    ///   on macOS, namespaces on Linux; `inherited`: the sandbox provable itself runs in,
    ///   which forbids another; `none`: nothing. A host check says nothing.
    /// - `network`: `cut` by that confinement, `declared` by the check, or `open`. When a
    ///   check whose network was cut fails and its log shows it reached for one, its cause
    ///   lists the lines (`details.network_refused`).
    /// - `reads`: what of the machine it could read, beside the store and its own folders.
    ///   `named`: only the files provable names; `open`: everything, since nothing of
    ///   provable's confined it. (`home_hidden`, in records made on macOS until December
    ///   2026: all but the home folder of whoever ran provable.) When a check
    ///   that was hidden something fails and its log names a path there, its cause lists the
    ///   lines (`details.home_refused`, or `details.not_shown` for one elsewhere on the
    ///   machine).
    /// - `gpu`: the graphics processors it was given (`devices`), and where its shaders are
    ///   kept between runs (`shader_cache`).
    /// - `machine`: the machine's lock, when the step held it alone (`exclusive`) or waited
    ///   for one that did (`waited_seconds`, `waited_for`), or why it was not held
    ///   (`unheld`).
    /// - `exclusive`: each machine-wide lock it held: `name`, and when it waited for one,
    ///   `waited_seconds` and the `holder` it waited for.
    /// - `borrows`: each service it `held` (`service`, `mode`, `here`: whether this machine
    ///   declares it, and `stop`: for one that was stopped, the name of the attempt that
    ///   records that and how it ended), and what is wrong with any that was not given back
    ///   as it was (`not_returned`), which fails the step.
    ///
    /// What its command did:
    /// - `phases`: each part of the step in order, with its `seconds` ([`output::Phase`]).
    /// - `supervision`: how its processes were held together, and how they ended
    ///   (`provable_supervise::Supervision`).
    /// - `ran_on`: the machine: its `system`, that system's `version` and its `processor`, each
    ///   when the system names it ([`output::RanOn`]).
    /// - `usage`: the processor, memory, disk and energy they used
    ///   ([`output::Usage`]), or why that is `unobserved`.
    /// - `quiet_seconds`: the longest the command went without adding to its log, which a
    ///   later run's silence is compared with.
    /// - `inputs_read`: how many `files` its inputs hold and how many it `read`; `by`
    ///   `observer` when one saw it and not the files' access times, and then whether files
    ///   asked about and not opened count (`looks`); or why it is `unobserved`.
    ///   `inputs_read_error`: why what it read could not be kept for a prediction.
    /// - `observed`: what the machine's observer saw of it ([`output::Observed`]),
    ///   or why it was `not_observed`.
    /// - `machine_activity`: how busy the whole machine was while it ran, and which other
    ///   programs used the most ([`output::MachineActivity`]).
    /// - `store`: what the Nix store gained and lost during each part of the step
    ///   (`realise`, its inputs; `prepare`, its shell and copies; `command`), by whoever:
    ///   how many `paths` and `bytes`, `from` where, the `largest`, what was `removed` and
    ///   what it `held` after; or why it is `unread`. Nothing is decided by it.
    /// - `stderr`: what a check that declares `silent` wrote there, when it wrote any
    ///   (`provable_computation::stderr::Wrote`).
    /// - `marks`: what it left was scanned for marked data, and what was seen
    ///   (`provable_judgement::Scanned`). No step fails for it.
    /// - `summary`: the line the check wrote of what it found; `summary_withheld`: why it is
    ///   not kept.
    /// - `event_error`: why one of provable's own events could not be written.
    /// - `measurement_error`: why the numbers its command sent could not be kept as a
    ///   [`measurement::Measurement`].
    ///
    /// What it left:
    /// - `outputs`: those it holds, made or reused (`path`, `manifest`, `root`), or, for a
    ///   pass that stands without them, `held` false. With them, what its root let go
    ///   (`released`), others let go for the budget (`evicted`), and when the bytes were not
    ///   the ones its pass names: `made_again` (a recheck's, set aside), `remade` (they stand
    ///   for the pass's from now on) and `differs_from_pass`.
    /// - `generated`: the `files` a check with `generates` wrote, when all equal the
    ///   committed ones.
    /// - `cache`: its `slot`, what bringing that up to date wrote (`synced`), the `bytes` it
    ///   held at the end, the `budget` and `slot_limit`, and what was `reset` or `evicted`.
    /// - `scratch`: the scratch folder it `kept`, and any it `removed` or that had `expired`.
    /// - `roots`: the folder that keeps what it needs from collection (`root`), and those let
    ///   go for being unused (`expired`).
    ///
    /// A build entry's step says instead:
    /// - `drv`, `outputs` and `binary_cache`: what is built, and where it is kept.
    /// - `missing`: the outputs that cache lacked.
    /// - `fetched_first`: what was fetched before the machine was held (`derivations`,
    ///   `seconds`), or why nothing was (`not`).
    /// - `built`: each derivation built and the machine that built it (null: this one);
    ///   `substituted`: each path fetched, and from where.
    /// - `pushed`: that it was; `read_back`: `verified` when the cache then gave it, signed.
    /// - `read_back_before_push` and `read_back_after_push`: what was wrong with what the
    ///   cache held; `signed_in_place`: that signing what it held put that right.
    /// - `machine` and `quiet_seconds`, as a check's.
    ///
    /// A deployment's step says:
    /// - `deployment`: which; `outcome`: its command's answer, as the deployment's own records
    ///   say it.
    /// - `log_cut`: that its log was over its limit and keeps only its end.
    /// - `quiet_seconds`, `usage`, `machine_activity` and `stderr`, as a check's, of the first
    ///   call of its command.
    ///
    /// A step of an admission, which is kept with its attempt, says:
    /// - `run`: the run that did its work, for `checks` and `builds`.
    /// - `asked`: whether `ask` made a request of other machines, or found one or no need.
    /// - `admission`: the record of what the gate decided, for `look` and `gate`; and each
    ///   system it waited for (`waited_for_systems`: `system`, `seconds`, and whether for its
    ///   `passes` or its builds).
    /// - `phases`: of `publish`, the `channel`, what it `holds` in the binary cache, the
    ///   `request` withdrawn, the `hints` sent and the `branch`.
    /// - `channel`: the `reference` that names the commit, `at` which commit of its own, and
    ///   the one `before`; `landed`: the branch that has it.
    ///
    /// And a collection of the store: `collection` (`provable_cli::collect::Collection`),
    /// or the runs that kept it from starting (`held_by`); and `store`.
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
    const SCHEMA: &'static str = "provable.step.v2";
    const BEFORE: &'static [&'static str] = &["provable.step.v1"];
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
    /// The record of a step that starts now, the first attempt at it: a success, until it is
    /// said not to be one.
    pub fn starting(run: &str, position: u32, step: &str, kind: Kind) -> StepRecord {
        StepRecord {
            run: run.to_owned(),
            position,
            step: step.to_owned(),
            attempt: 1,
            kind,
            acts_as: ActsAs::Nobody,
            state: State::Succeeded,
            cause: None,
            key: None,
            reused_from: None,
            output: BTreeMap::new(),
            processes: vec![],
            trust: vec![],
            started: Some(timestamp(std::time::SystemTime::now())),
            ended: None,
        }
    }

    /// How long the step took, in seconds; none when it did not start, or has no end.
    pub fn seconds(&self) -> Option<f64> {
        let at = |time: &Option<String>| millis(time.as_deref()?);
        Some((at(&self.ended)? - at(&self.started)?) as f64 / 1000.0)
    }

    /// Say what was observed of the step under `name`, which `output` describes.
    pub fn observe(&mut self, name: &str, value: impl Into<serde_json::Value>) {
        self.output.insert(name.into(), value.into());
    }

    /// What was observed of the step under `name` (see `output`); null when nothing was.
    pub fn observed(&self, name: &str) -> &serde_json::Value {
        self.output.get(name).unwrap_or(&serde_json::Value::Null)
    }

    /// How long the step's command took, in seconds; none when it did not run.
    pub fn command_seconds(&self) -> Option<f64> {
        let phases = self.observed("phases").as_array()?;
        phases
            .iter()
            .filter(|phase| phase["phase"] == "command")
            .filter_map(|phase| phase["seconds"].as_f64())
            .reduce(|a, b| a + b)
    }

    /// The state rules every written record keeps.
    pub fn check(&self) -> Result<(), Invalid> {
        if self.position == 0 || self.attempt == 0 {
            return Err(Invalid("position and attempt count from 1"));
        }
        if self.kind == Kind::Unsaid {
            return Err(Invalid("a step says its kind"));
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

/// Where a machine keeps `what` for its user, `~/.local/state/provable-<what>`; none when no
/// `HOME` says whose. No other variable moves it: a deployment's agent, a check and a person's
/// shell are to find the same folder, and each has an environment of its own.
pub fn machine_state(what: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    let state = std::path::Path::new(&home).join(".local/state");
    Some(state.join(format!("provable-{what}")))
}

/// The `provable` command, for what one process starts to outlive it: this program, or the
/// one built beside a program that uses this library, as a test does.
pub fn provable() -> Result<std::path::PathBuf, String> {
    let this = std::env::current_exe().map_err(|error| format!("provable's own executable: {error}"))?;
    this.ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .ok_or_else(|| format!("no provable command is beside {}", this.display()))
}

/// The start of a commit's id or of a check's key, as it is shown.
pub fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

/// `time` as a name has it: [`timestamp`]'s letters and digits, `20261123T101500123Z`, so
/// names that begin with one come in the order of their times.
pub fn stamp(time: std::time::SystemTime) -> String {
    timestamp(time).chars().filter(char::is_ascii_alphanumeric).collect()
}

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

/// Milliseconds since 1970 of a timestamp as provable writes them
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`); none for anything else.
pub fn millis(at: &str) -> Option<i64> {
    let b = at.as_bytes();
    if b.len() != 24 || b[4] != b'-' || b[10] != b'T' || b[19] != b'.' || b[23] != b'Z' {
        return None;
    }
    let n = |from: usize, to: usize| at.get(from..to)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hh, mm, ss, ms) = (n(11, 13)?, n(14, 16)?, n(17, 19)?, n(20, 23)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((((days * 24 + hh) * 60 + mm) * 60 + ss) * 1000 + ms)
}

/// The timestamp of a time in milliseconds since 1970: what [`millis`] reads back.
pub fn timestamp_of(millis: i64) -> String {
    timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_millis(millis.max(0) as u64))
}

#[cfg(test)]
mod tests;
