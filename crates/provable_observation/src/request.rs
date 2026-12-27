//! What a gate asks other machines to prove, read.
//!
//! A machine that builds for a system the gating one cannot is asked by a commit on a ref of
//! its own ([`reference`]), where the target's channel is published, signed as the channel's
//! commits are. It stands until it is withdrawn.

use crate::refs::{file_at, record_at};
use crate::signed::{Cosignature, Pinned};
use provable_records::{Schema, hash, project};
use provable_supervise::git::{git, tip};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// What a machine is asked to prove of a commit: `request.json` on a request's ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The project that asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    pub commit: String,
    /// The checks asked for, of those the target requires, in order. None named: all the
    /// target requires, and its builds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
}

impl Schema for Request {
    const SCHEMA: &'static str = "provable.request.v1";
}

/// Names as a request has them: each once, in order.
pub fn in_order(checks: &[String]) -> Vec<String> {
    checks.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect()
}

/// What a request's co-signature is over (`request.sig`): the request's record, for
/// `target`. Not what a channel's is over, so neither stands for the other.
pub fn cosigned(target: &str, record: &[u8]) -> Vec<u8> {
    format!("provable-request-v1\n{target}\n{}\n", hash(record)).into_bytes()
}

/// The commit a request at `at`, on one of `target`'s request refs in `repository`, asks to have
/// proven, when one of `keys` asked: the request's commit is signed by one of its SSH keys,
/// and, where a co-signing key is named, its record is co-signed by that key
/// (`request.sig`), as a channel's is; and the record names the request's parent, the
/// commit, and `project`. Why not, otherwise.
pub fn requested(repository: &Path, project: &str, target: &str, at: &str, keys: &[String]) -> Result<String, String> {
    let pinned = Pinned::of(keys);
    if pinned.signer(repository, at)?.is_none() {
        return Err(format!("{at} is not signed by a key named for it"));
    }
    let record = file_at(repository, at, "request.json")?;
    let wanted: Request = provable_records::decode(&record).map_err(|e| format!("{at}: its record: {e}"))?;
    if !pinned.cosign.is_empty() {
        let held = record_at::<Cosignature>(repository, at, "request.sig");
        let message = cosigned(target, &record);
        if !held.is_ok_and(|held| matches!(pinned.cosigner(&held, &message), Ok(Some(_)))) {
            return Err(format!("{at} is not co-signed by a co-signing key named for it"));
        }
    }
    if let Some(why) = project::refused(project, wanted.project.as_deref()) {
        return Err(format!("{at} {why}"));
    }
    let parent = git(repository, &["rev-parse", &format!("{at}^")])?;
    if wanted.target != target || wanted.commit != parent {
        return Err(format!(
            "{at} asks for {} of {}, not its parent {parent} of {target}",
            wanted.commit, wanted.target
        ));
    }
    Ok(parent)
}

/// The checks the request at `at` names; none: it asks for all the target requires. Whose
/// the request is, [`requested`] says.
pub fn named_checks(repository: &Path, at: &str) -> Result<Vec<String>, String> {
    record_at::<Request>(repository, at, "request.json").map(|request| request.checks)
}

/// Where the request to prove `commit` for `target` stands: a ref of its own, so that of two
/// gates that ask at once neither replaces the other's.
pub fn reference(target: &str, commit: &str) -> String {
    format!("refs/provable/requests/{target}/{commit}")
}

/// Where a request for only `checks` of `commit` stands: beside the one for all of it, a ref
/// for each set of checks.
pub fn checks_reference(target: &str, commit: &str, checks: &[String]) -> String {
    let whole = reference(target, commit);
    if checks.is_empty() {
        return whole;
    }
    let set = &hash(checks.join("\n"))[..12];
    format!("{whole}.{set}")
}

/// A request that stands where a target's channel is published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// Its own commit.
    pub at: String,
    pub commit: String,
    /// The checks it names; none: all the target requires.
    pub checks: Vec<String>,
    /// When it was made, in seconds since 1970.
    pub made: i64,
}

impl Standing {
    /// What a machine's word of it is kept under, in the place of a commit: the commit, or,
    /// of one that names checks, the request.
    pub fn about(&self) -> &str {
        if self.checks.is_empty() { &self.commit } else { &self.at }
    }

    /// When it was made, for a person.
    pub fn said_when(&self) -> String {
        let made = std::time::Duration::from_secs(self.made.max(0) as u64);
        provable_steps::timestamp(std::time::UNIX_EPOCH + made)
    }
}

/// Every request for `target` that stands at `remote` and one of `keys` made, read into the
/// refs of the same names here.
pub fn requests(
    flake: &Path,
    project: &str,
    target: &str,
    remote: &str,
    keys: &[String],
) -> Result<Vec<Standing>, String> {
    let all = format!("refs/provable/requests/{target}/*");
    let same = format!("+{all}:{all}");
    git(flake, &["fetch", "--quiet", "--no-tags", "--prune", remote, &same])
        .map_err(|why| format!("{remote} could not be read: {why}"))?;
    let listed = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(objectname) %(committerdate:unix)",
            &format!("refs/provable/requests/{target}/"),
        ],
    )?;
    Ok(listed
        .lines()
        .filter_map(|line| {
            let (at, made) = line.split_once(' ')?;
            Some(Standing {
                at: at.to_owned(),
                commit: requested(flake, project, target, at, keys).ok()?,
                checks: named_checks(flake, at).ok()?,
                made: made.parse().ok()?,
            })
        })
        .collect())
}

/// This repository's request for `checks` of `commit`, for all of it when none is named: its
/// own commit, when there is one.
pub fn standing(flake: &Path, target: &str, commit: &str, checks: &[String]) -> Option<String> {
    let reference = checks_reference(target, commit, &in_order(checks));
    tip(flake, &reference)
}
