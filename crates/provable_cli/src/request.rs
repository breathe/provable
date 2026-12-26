//! What a gate asks other machines to prove.
//!
//! A machine that builds for a system the gating one cannot is asked by a commit on a ref of
//! its own ([`reference`]), where the target's channel is published, signed as the channel's
//! commits are. It stands until it is withdrawn.

use crate::git::{git, is_after, tip};
use crate::project;
use crate::refs::{Publication, file_at, push, record_at, tree_of};
use crate::signing::{Cosignature, Pinned, commit_signed, cosigner_for, signer_for};
use provable_records::{Schema, hash};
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
fn in_order(checks: &[String]) -> Vec<String> {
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
        // A gate that has not moved to this provable still calls it `wanted.sig`.
        let held = ["request.sig", "wanted.sig"]
            .iter()
            .find_map(|file| record_at::<Cosignature>(repository, at, file).ok());
        let message = cosigned(target, &record);
        if !held.is_some_and(|held| matches!(pinned.cosigner(&held, &message), Ok(Some(_)))) {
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
fn checks_reference(target: &str, commit: &str, checks: &[String]) -> String {
    let whole = reference(target, commit);
    if checks.is_empty() {
        return whole;
    }
    let set = &hash(checks.join("\n"))[..12];
    format!("{whole}.{set}")
}

/// How long a request stands whose commit was never admitted, nor one after it.
const REQUEST_STANDS_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Withdraw the requests this repository made for `target` that nobody waits for now that
/// `admitted` is: those for it and for each commit before it, and any a week old. One that
/// could not be withdrawn is, at the next admission. How many were.
pub fn withdraw(flake: &Path, target: &str, admitted: &str, remote: &str) -> Result<usize, String> {
    let now = provable_observe::now_ms() / 1000;
    let listed = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(refname) %(committerdate:unix)",
            &format!("refs/provable/requests/{target}/"),
        ],
    )?;
    let over: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(reference, made)| {
            let name = reference.rsplit('/').next().unwrap_or_default();
            let commit = name.split('.').next().unwrap_or_default();
            made.parse::<i64>()
                .is_ok_and(|made| now - made > REQUEST_STANDS_SECONDS)
                || is_after(flake, commit, admitted)
        })
        .map(|(reference, _)| reference)
        .collect();
    drop_requests(flake, &over, remote)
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

/// Withdraw this repository's request for `checks` of `commit` (for all of it when none is
/// named). Whether there was one.
pub fn unask(flake: &Path, target: &str, commit: &str, checks: &[String], remote: &str) -> Result<bool, String> {
    if standing(flake, target, commit, checks).is_none() {
        return Ok(false);
    }
    let reference = checks_reference(target, commit, &in_order(checks));
    drop_requests(flake, &[&reference], remote).map(|_| true)
}

/// Remove the requests at `over`, where they were asked and then here. How many.
fn drop_requests(flake: &Path, over: &[&str], remote: &str) -> Result<usize, String> {
    if over.is_empty() {
        return Ok(0);
    }
    push(flake, &[&[remote, "--delete"], over].concat(), None)
        .map_err(|error| format!("requests could not be withdrawn from {remote}: {error}"))?;
    for reference in over {
        git(flake, &["update-ref", "-d", reference])?;
    }
    Ok(over.len())
}

/// Ask, where the channel of `target` is published, that `checks` of `commit` be proven, or
/// all the target requires of it when none is named: a commit on a ref of its own
/// ([`reference`]) that holds the record, has `commit` as its parent (so pushing it
/// carries the source), and is signed as the channel's commits are. A machine that builds
/// for a system this one cannot is thereby asked, by whoever may sign the channel and by no
/// one else, to build that commit and no other. It stands until [`withdraw`]. The ref moves
/// here too. Its commit.
///
/// `after` says each refusal the commit is asked again after: such a request is another
/// one, for the same commit, which a machine that answered the one before has not seen.
pub fn ask(
    flake: &Path,
    target: &str,
    commit: &str,
    checks: &[String],
    after: &[String],
    to: &Publication,
) -> Result<String, String> {
    let checks = in_order(checks);
    let reference = checks_reference(target, commit, &checks);
    let Some(remote) = to.remote else {
        return Err(format!(
            "{reference} has nowhere to be asked: the target names no channelRemote"
        ));
    };
    let Some(project) = to.project else {
        return Err(format!(
            "{reference} is not asked: the flake declares no provable.project, so no builder could tell whose it is"
        ));
    };
    let signing = signer_for(to, &reference)?;
    if signing.is_none() || Pinned::of(to.keys).commit.is_empty() {
        return Err(format!(
            "{reference} is not asked unsigned: the target pins no channelKeys, so nothing would tell a builder who asked"
        ));
    }
    // Co-signed as the channel is, where the target names a co-signing key: a request is a
    // decision too, of what a machine builds.
    let cosigner = cosigner_for(to, &reference)?;
    let what = match checks.as_slice() {
        [] => "builds".to_owned(),
        checks => checks.join(", "),
    };
    let message = match after {
        [] => format!("{target}: {what} wanted for {commit}"),
        after => format!("{target}: {what} wanted for {commit} again: {}", after.join("; ")),
    };
    let says = |at: &str| crate::git::message(flake, at).unwrap_or_default();
    // Asked already: the ref here moves only once a request was pushed, so one that names
    // this commit, asked as a builder requires, is the request standing where the channel is
    // published. A gate that asks again for the same commit (one that waited in vain and
    // looks again) signs nothing and pushes nothing.
    if let Some(at) = tip(flake, &reference)
        && requested(flake, project, target, &at, to.keys).is_ok_and(|asked| asked == commit)
        && named_checks(flake, &at).is_ok_and(|named| named == checks)
        && (after.is_empty() || says(&at).trim() == message)
    {
        return Ok(at);
    }
    let record = provable_records::encode(&Request {
        project: Some(project.to_owned()),
        target: target.to_owned(),
        commit: commit.to_owned(),
        checks,
    })
    .map_err(|e| e.to_string())?;
    // A request is no move of the channel, so none is counted.
    let cosignature = match &cosigner {
        Some(cosigner) => Some(cosigner.sign(&cosigned(target, &record), 0)?),
        None => None,
    };
    let mut files: Vec<(&str, &[u8])> = vec![("request.json", &record)];
    if let Some(cosignature) = &cosignature {
        files.push(("request.sig", cosignature));
    }
    let tree = tree_of(flake, "", &files)?;
    let at = commit_signed(flake, &tree, &message, &[commit], &signing)?;
    // One made after a refusal stands in place of the one refused: this ref is no history.
    push(flake, &["--force", remote, &format!("{at}:{reference}")], None)
        .map_err(|error| format!("{reference} could not be pushed to {remote}: {error}"))?;
    git(flake, &["update-ref", &reference, &at])?;
    Ok(at)
}
