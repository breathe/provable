//! `provable deploy verify`: look whether each place runs what was deployed.

use super::attempt::{Attempt, Called, call, kept, left_open, tail, turn};
use super::store::hold_verified;
use super::{Deployed, Deployment, NOT_YET, folder, machine_routes, read_json, read_told, read_wanted, undone};
use provable_effect::verified::{self, VerifiedRef};
use provable_effect::{refs, signing};
use provable_judgement::{Before, count_attempt};
use provable_observation::observer::Asked;
use provable_records::Schema;
use provable_records::files::replace_json;
use provable_steps::{State, timestamp};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// What a verify command said of a deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    /// Exit 0: every place runs the path.
    Verified,
    /// Exit 75: it could not tell now (a place out of reach).
    NotYet,
    /// Anything else, or stopped: some place does not run it.
    Failed,
}

impl Proof {
    fn of(called: &Called) -> Proof {
        match (&called.stopped, called.exit) {
            (None, Some(0)) => Proof::Verified,
            (None, Some(NOT_YET)) => Proof::NotYet,
            _ => Proof::Failed,
        }
    }

    /// The state of the step that came to it, and the code of its cause.
    fn state(self) -> (State, &'static str) {
        match self {
            Proof::Verified => (State::Succeeded, ""),
            Proof::NotYet => (State::NotStarted, "not_now"),
            Proof::Failed => (State::Failed, "not_verified"),
        }
    }
}

/// One change of what the verify command says of a deployed path: written once, never changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyRecord {
    pub deployment: String,
    /// The commit that wanted the path when this ran.
    pub commit: String,
    pub path: String,
    /// The verify command.
    pub command: String,
    /// The deploy record that put the path into place, under `records/`.
    pub deployed_by: String,
    pub outcome: Proof,
    pub exit: Option<i32>,
    /// Why its processes were stopped before it exited: `timed_out`.
    pub stopped: Option<String>,
    /// Times the command has run for this path so far, this one included, and the first one.
    pub attempts: u64,
    pub first_attempt: String,
    pub started: String,
    pub finished: String,
    /// `agent` or `hand`.
    pub by: String,
    /// What the command reported each place runs, when it wrote `PROVABLE_DEPLOY_REPORT`.
    pub places: Option<serde_json::Value>,
    pub places_cut: bool,
    pub output_tail: Vec<String>,
    pub output_cut: bool,
}

impl Schema for VerifyRecord {
    const SCHEMA: &'static str = "provable.verify.v1";
}

/// What the verify command last said, updated in place each time it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verification {
    pub path: String,
    pub commit: String,
    pub command: String,
    pub outcome: Proof,
    pub exit: Option<i32>,
    pub attempts: u64,
    pub first_attempt: String,
    pub last_attempt: String,
    /// The record that began this run of answers, under `verifications/`.
    pub record: String,
}

/// What `verify` did.
#[derive(Debug, Clone, PartialEq)]
pub enum Verified {
    /// The verify command was not called, and why: none is declared, nothing is wanted, or
    /// the wanted path is not deployed.
    Nothing(String),
    /// The verify command was called.
    Attempted {
        outcome: Proof,
        exit: Option<i32>,
        /// The record written, when the answer changed; none for a repeated answer.
        record: Option<String>,
        /// The end of what the command printed.
        output: String,
        /// What publishing the proof did, or why it could not be published, when the path
        /// is verified and the deployment has a key to sign with.
        published: Option<Result<provable_effect::verified::VerifiedRef, String>>,
    },
}

/// Prove the deployment: call the verify command with the wanted path, when that path is
/// deployed. It runs each time it is asked, since a place can change after it was proven; a
/// record is written only when its answer for the path changes. Under the deployment's lock,
/// so never while the deploy command runs. `observer` is asked to watch the command.
pub fn verify(root: &Path, name: &str, agent: bool, observer: Option<&Asked>) -> Result<Verified, String> {
    let dir = folder(root, name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _turn = turn(&dir, name)?;

    let Some(wanted) = read_wanted(&dir)? else {
        return Ok(Verified::Nothing("nothing is wanted yet".into()));
    };
    let Some(verify) = &wanted.verify else {
        return Ok(Verified::Nothing("the deployment declares no verify command".into()));
    };
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let settled = !dir.join("pending").exists() && left_open(&dir)?.is_empty();
    let Some(deployed) = deployed.filter(|d| d.path == wanted.path && settled) else {
        return Ok(Verified::Nothing("the wanted path is not deployed yet".into()));
    };

    let attempt = Attempt::begin(&dir, name, "verify", observer)?;
    let called = call(&attempt, None, verify, &wanted, None);
    let outcome = Proof::of(&called);
    attempt.end(outcome.state(), &outcome, &called);

    let (record, holds) = recorded(&dir, &wanted, verify, &deployed, (outcome, &called), agent)?;
    if outcome == Proof::Verified
        && let Err(why) = hold_verified(&dir, &wanted.path)
    {
        eprintln!("provable deploy {name}: verified, but an undo may not find it later: {why}");
    }
    // What is verified is published, signed, for those who follow what was proven here. Each
    // time, since an earlier push may have failed; a ref that names it already stays.
    // A path an undo went back to was published when it first verified, and is not said to
    // be the newest again.
    let back = read_told(&dir)?.map_or(Ok(None), |told| undone(&dir, &told))?.is_some();
    let published = match &wanted.verified_authority {
        Some(authority) if outcome == Proof::Verified && !back => Some(publish(&wanted, authority, &holds)),
        _ => None,
    };
    Ok(Verified::Attempted {
        outcome,
        exit: called.exit,
        record,
        output: called.output,
        published,
    })
}

/// Count this answer, and record it when it is new. Returns the record written, and the one
/// that holds the answer: that one, or the earlier one it repeats.
fn recorded(
    dir: &Path,
    wanted: &Deployment,
    verify: &str,
    deployed: &Deployed,
    (outcome, called): (Proof, &Called),
    agent: bool,
) -> Result<(Option<String>, String), String> {
    let (exit, started) = (called.exit, timestamp(called.started));
    let (output_tail, output_cut) = tail(&called.output);
    let previous: Option<Verification> = read_json(&dir.join("verification.json"))?;
    let before = previous
        .as_ref()
        .filter(|p| p.path == wanted.path && p.command == verify)
        .map(|p| Before {
            attempts: p.attempts,
            first: &p.first_attempt,
            record: &p.record,
            repeated: p.outcome == outcome && p.exit == exit,
        });
    let count = count_attempt(before, &started, false);
    let (written, holds) = kept(dir, "verifications", called.started, &count, || VerifyRecord {
        deployment: wanted.name.clone(),
        commit: wanted.commit.clone(),
        path: wanted.path.clone(),
        command: verify.to_owned(),
        deployed_by: deployed.record.clone(),
        outcome,
        exit,
        stopped: called.stopped.clone(),
        attempts: count.attempts,
        first_attempt: count.first.clone(),
        started: started.clone(),
        finished: timestamp(called.finished),
        by: super::by(agent),
        places: called.places.clone(),
        places_cut: called.places_cut,
        output_tail,
        output_cut,
    })?;
    let verification = Verification {
        path: wanted.path.clone(),
        commit: wanted.commit.clone(),
        command: verify.to_owned(),
        outcome,
        exit,
        attempts: count.attempts,
        first_attempt: count.first,
        last_attempt: started,
        record: holds.clone(),
    };
    replace_json(&dir.join("verification.json"), &verification)?;
    Ok((written, holds))
}

/// Publish that the wanted path verified, as `record` says, signed by `authority`, which is
/// had by name for this one publication.
fn publish(wanted: &Deployment, authority: &str, record: &str) -> Result<VerifiedRef, String> {
    let repository = wanted
        .repository
        .as_ref()
        .ok_or("the channel's repository is not on this machine, and what is verified is published to a ref of it")?;
    let routes = machine_routes(wanted.routes.as_deref())?;
    let held = signing::Held::of(&routes, authority, "the deployment's verified authority")?;
    verified::publish(
        Path::new(repository),
        &verified::Proved {
            target: &wanted.target,
            commit: &wanted.commit,
            path: &wanted.path,
            deployment: &wanted.name,
            record,
        },
        &refs::Publication {
            remote: wanted.verified_remote.as_deref(),
            key: held.key.as_deref(),
            hardware: held.hardware.as_ref(),
            ..Default::default()
        },
    )
}
