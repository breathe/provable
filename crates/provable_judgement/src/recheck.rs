//! Runs of a check again under a key that has a pass: the record of each, and what is read
//! back of them.
//!
//! Each is a measurement of what reuse predicts, that the check would pass again. What the
//! runs since a pass come to is `standing`'s to say ([`since`]).

use crate::{Since, since};
use provable_records::{Name, Schema, Store};
use provable_steps::output::Said;
use provable_steps::{State, StepRecord};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::Path;

/// How many passes were run again, and how many of those runs failed under the pass's key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub rechecked: usize,
    pub contradicted: usize,
    /// How many passed again and made outputs that are not the pass's.
    pub outputs_differed: usize,
}

/// A pass run again: `rechecks/<key>/<run>.json`. Reuse claims that a check with a pass
/// under its key would pass if it ran; this is one test of that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recheck {
    pub key: String,
    pub check: String,
    /// The run that made the pass.
    pub pass_run: String,
    /// The run that ran it again, and its step's state.
    pub run: String,
    pub state: String,
    /// Whether it ended as the pass says. `false` only when the command itself failed: a
    /// run that was interrupted, timed out or could not start observed nothing.
    pub agreed: bool,
    /// For a check with outputs that passed again: whether it made the outputs the pass
    /// names, byte for byte. The pass's are kept either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs_agreed: Option<bool>,
    /// What the machine's observer saw of the run's command, when the run had one (see
    /// `observe`): the files its processes opened outside the step's own folders. It is
    /// held here, with the run of the pass again, so that it goes where that goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<provable_steps::output::Observed>,
    /// The version of the system it ran on, as a pass says its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_version: Option<String>,
}

impl Schema for Recheck {
    const SCHEMA: &'static str = "provable.recheck.v3";
    /// v2 says nothing of the system's version, and v1 nothing of an observer either.
    const BEFORE: &'static [&'static str] = &["provable.recheck.v2", "provable.recheck.v1"];
}

/// Why a check is not run by a run that is for trying passes again, in a time it was given.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NotTried {
    /// It has no pass to try: such a run runs nothing for the first time.
    NoPass,
    /// The time is used.
    TimeUsed,
    /// It took this many seconds when it passed, which is more than are left.
    TooLong { expected: f64 },
}

/// Whether such a run takes a check. `passed` says whether it has a pass, and `again` whether
/// that is to be tried: one that is only read takes no time. `expected` is how long it took,
/// where that is known, and `overrun` whether one that is not expected to end in the seconds
/// `left` may start all the same.
pub fn judge_trying(
    passed: bool,
    again: bool,
    left: f64,
    expected: Option<f64>,
    overrun: bool,
) -> Result<(), NotTried> {
    match expected {
        _ if !passed => Err(NotTried::NoPass),
        _ if !again => Ok(()),
        _ if left <= 0.0 => Err(NotTried::TimeUsed),
        Some(expected) if !overrun && expected > left => Err(NotTried::TooLong { expected }),
        _ => Ok(()),
    }
}

/// What this store's runs of the check again under `key` come to. A record that cannot be
/// read is not counted.
pub fn seen_since(store: &dyn Store, key: &str) -> Since {
    since(
        rechecks(store, key)
            .into_iter()
            .map(|(_, recheck)| (recheck.run, recheck.agreed)),
    )
}

/// Each run of a pass again that `rechecks/<key>/` holds, with its record's name, in the
/// order the runs began.
pub fn rechecks(store: &dyn Store, key: &str) -> Vec<(Name, Recheck)> {
    let Ok(prefix) = Name::new(format!("rechecks/{key}")) else {
        return vec![];
    };
    let mut names = store.list(&prefix).unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let recheck = provable_records::read::<Recheck>(store, &name).ok()??;
            Some((name, recheck))
        })
        .collect()
}

/// Record what a step that ran a pass again observed, and when its command failed, say so
/// in its cause. A step that reused or had no pass is left.
pub fn rechecked(store: &dyn Store, run: &str, record: &mut StepRecord, now: &mut Tally) -> Result<(), String> {
    let reuse = record.output.get("reuse").cloned().unwrap_or_default();
    if !matches!(
        reuse["outcome"].as_str(),
        Some("recheck" | "contradicted" | "system_updated")
    ) {
        return Ok(());
    }
    let (Some(key), Some(pass_run)) = (record.key.clone(), reuse["run"].as_str().map(str::to_owned)) else {
        return Ok(());
    };
    let failed = record.state == State::Failed && record.cause.as_ref().is_some_and(|c| c.code == "check_failed");
    if !failed && record.state != State::Succeeded {
        return Ok(());
    }
    now.rechecked += 1;
    let outputs_agreed = match record.output.get("outputs") {
        Some(outputs) if !failed => Some(outputs.get("made_again").is_none()),
        _ => None,
    };
    now.outputs_differed += usize::from(outputs_agreed == Some(false));
    let observed = Recheck {
        key: key.clone(),
        check: record.step.clone(),
        pass_run: pass_run.clone(),
        run: run.into(),
        state: format!("{:?}", record.state),
        agreed: !failed,
        outputs_agreed,
        // A step that says it was not observed holds a reason there and nothing seen.
        observed: record.seen().ok().and_then(Said::seen),
        system_version: record.ran_on().ok().flatten().and_then(|on| on.version),
    };
    record.observe("recheck", json!({ "pass_run": pass_run, "agreed": !failed }));
    let name = Name::new(format!("rechecks/{key}/{run}.json")).map_err(|e| e.to_string())?;
    provable_records::create(store, &name, &observed).map_err(|e| format!("{name}: {e}"))?;
    if failed {
        now.contradicted += 1;
        // The one thing known to differ, when it does: the first place to look.
        let updated = match (reuse["outcome"].as_str(), reuse["now"].as_str()) {
            (Some("system_updated"), Some(version)) => format!(
                " This was its first run on {version}; {}.",
                reuse["was"]
                    .as_str()
                    .map_or("its pass does not say what it was made on".into(), |was| format!(
                        "its pass was made on {was}"
                    ))
            ),
            _ => String::new(),
        };
        if let Some(cause) = &mut record.cause {
            cause.summary = format!(
                "{} passed in run {pass_run} and failed now under the same key, so what it does is not fixed by what \
                 its key holds; its pass is not taken again until it passes under this key.{updated} {}",
                record.step, cause.summary
            );
            cause.details["contradicts"] = json!({ "pass_run": pass_run, "key": key });
        }
    }
    Ok(())
}

/// Every recheck recorded in the state folder, counted.
pub fn tally(state: &Path) -> Tally {
    let mut all = Tally::default();
    let Ok(keys) = fs::read_dir(state.join("rechecks")) else {
        return all;
    };
    for key in keys.flatten() {
        let Ok(runs) = fs::read_dir(key.path()) else { continue };
        for run in runs.flatten() {
            let read = fs::read(run.path())
                .ok()
                .and_then(|bytes| provable_records::decode::<Recheck>(&bytes).ok());
            if let Some(recheck) = read {
                all.rechecked += 1;
                all.contradicted += usize::from(!recheck.agreed);
                all.outputs_differed += usize::from(recheck.outputs_agreed == Some(false));
            }
        }
    }
    all
}
