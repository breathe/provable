//! Other machines asked to prove a commit, and the asking withdrawn
//! ([`provable_observation::request`]).

use crate::refs::{Publication, push, tree_of};
use crate::signing::{commit_signed, cosigner_for, signer_for};
use provable_observation::request::{Request, checks_reference, cosigned, in_order, named_checks, requested, standing};
use provable_observation::signed::Pinned;
use provable_supervise::git::{git, is_after, tip};
use std::path::Path;
use std::time::SystemTime;

/// How long a request stands whose commit was never admitted, nor one after it.
const REQUEST_STANDS_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Withdraw the requests this repository made for `target` that nobody waits for now that
/// `admitted` is: those for it and for each commit before it, and any a week old. One that
/// could not be withdrawn is, at the next admission. How many were.
pub fn withdraw(flake: &Path, target: &str, admitted: &str, remote: &str) -> Result<usize, String> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.map_or(0, |since| since.as_secs() as i64);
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
/// ([`provable_observation::request::reference`]) that holds the record, has `commit` as its parent (so pushing it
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
    let says = |at: &str| provable_supervise::git::message(flake, at).unwrap_or_default();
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
