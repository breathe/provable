//! `provable deploy verify`: look whether each place runs what was deployed.

use super::attempt::{Attempt, Called, InHand, call, left_open, tail};
use super::store::hold_verified;
use super::{Deployed, NOT_YET, folder, machine_routes, read_json, read_told, read_wanted, undone};
use provable_records::files::replace_json;
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::timestamp;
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
        published: Option<Result<crate::channel::VerifiedRef, String>>,
    },
}

/// Prove the deployment: call the verify command with the wanted path, when that path is
/// deployed. It runs each time it is asked, since a place can change after it was proven; a
/// record is written only when its answer for the path changes. Under the deployment's lock,
/// so never while the deploy command runs.
pub fn verify(root: &Path, name: &str, agent: bool) -> Result<Verified, String> {
    let dir = folder(root, name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _turn = InHand::take(&dir, name)?;

    let Some(wanted) = read_wanted(&dir)? else {
        return Ok(Verified::Nothing("nothing is wanted yet".into()));
    };
    let Some(verify) = &wanted.verify else {
        return Ok(Verified::Nothing("the deployment declares no verify command".into()));
    };
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let settled = !dir.join("pending").exists() && left_open(&dir).is_none();
    let Some(deployed) = deployed.filter(|d| d.path == wanted.path && settled) else {
        return Ok(Verified::Nothing("the wanted path is not deployed yet".into()));
    };

    let attempt = Attempt::begin(&dir, name, "verify");
    let Called {
        started,
        finished,
        exit,
        stopped,
        output,
        places,
        places_cut,
    } = call(&attempt, None, verify, &wanted, None);
    let outcome = match (&stopped, exit) {
        (None, Some(0)) => Proof::Verified,
        (None, Some(NOT_YET)) => Proof::NotYet,
        _ => Proof::Failed,
    };
    attempt.end(
        match outcome {
            Proof::Verified => "Succeeded",
            Proof::NotYet => "NotYet",
            Proof::Failed => "Failed",
        },
        serde_json::to_value(outcome)
            .ok()
            .as_ref()
            .and_then(|word| word.as_str())
            .unwrap_or_default(),
        exit,
    );
    let (output_tail, output_cut) = tail(&output);

    let previous: Option<Verification> = read_json(&dir.join("verification.json"))?;
    let same = previous
        .as_ref()
        .filter(|p| p.path == wanted.path && p.command == *verify);
    let attempts = same.map_or(0, |p| p.attempts) + 1;
    let first_attempt = same.map_or_else(|| timestamp(started), |p| p.first_attempt.clone());
    let record = if same.is_some_and(|p| p.outcome == outcome && p.exit == exit) {
        None
    } else {
        let file = format!("{}.json", crate::check::run_id(started));
        let record = VerifyRecord {
            deployment: name.to_owned(),
            commit: wanted.commit.clone(),
            path: wanted.path.clone(),
            command: verify.clone(),
            deployed_by: deployed.record.clone(),
            outcome,
            exit,
            stopped,
            attempts,
            first_attempt: first_attempt.clone(),
            started: timestamp(started),
            finished: timestamp(finished),
            by: if agent { "agent" } else { "hand" }.into(),
            places,
            places_cut,
            output_tail,
            output_cut,
        };
        let store = DirectoryStore::new(dir.join("verifications"));
        provable_records::create(&store, &Name::new(file.clone()).map_err(|e| e.to_string())?, &record)
            .map_err(|e| e.to_string())?;
        Some(file)
    };
    // The record that holds this answer: the one just written, or the one before.
    let proven = record
        .clone()
        .or_else(|| same.map(|p| p.record.clone()))
        .unwrap_or_default();
    replace_json(
        &dir.join("verification.json"),
        &Verification {
            path: wanted.path.clone(),
            commit: wanted.commit.clone(),
            command: verify.clone(),
            outcome,
            exit,
            attempts,
            first_attempt,
            last_attempt: timestamp(started),
            record: proven.clone(),
        },
    )?;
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
    let authority = wanted.verified_authority.as_ref().filter(|_| !back);
    let published = match (authority, outcome) {
        (Some(authority), Proof::Verified) => Some(match &wanted.repository {
            // The key is had by name, for this one publication.
            Some(repository) => machine_routes(wanted.routes.as_deref())
                .and_then(|routes| crate::channel::Held::of(&routes, authority, "the deployment's verified authority"))
                .and_then(|held| {
                    crate::channel::publish_verified(
                        Path::new(repository),
                        &crate::channel::Proved {
                            target: &wanted.target,
                            commit: &wanted.commit,
                            path: &wanted.path,
                            deployment: name,
                            record: &proven,
                        },
                        &crate::channel::Publication {
                            remote: wanted.verified_remote.as_deref(),
                            key: held.key.as_deref(),
                            hardware: held.hardware.as_ref(),
                            ..Default::default()
                        },
                    )
                }),
            None => Err(
                "the channel's repository is not on this machine, and what is verified is published to a ref of it"
                    .into(),
            ),
        }),
        _ => None,
    };
    Ok(Verified::Attempted {
        outcome,
        exit,
        record,
        output,
        published,
    })
}
