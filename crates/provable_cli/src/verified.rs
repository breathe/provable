//! What a deployment proved of a commit's offer, published for those who follow what was
//! proven there rather than what was admitted.

use crate::channel::{self, Channel};
use crate::refs::{Publication, push_to, record_at, say, tree_of};
use crate::signing::{commit_signed, signed_by, signer_for};
use provable_records::Schema;
use provable_records::project::{self, OfProject};
use provable_supervise::git::{git, is_after, tip};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// What a deployment proved: a commit of a target, the path it offered, and the record of
/// the proof. Published beside the channel's own record on the deployment's verified ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The project whose target it is, as the channel that offered the path names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    /// The admitted commit whose offer was proven.
    pub commit: String,
    /// The store path the deployment's verify command proved.
    pub path: String,
    /// The deployment that proved it, and its record of the proof
    /// (`verifications/<record>` in that deployment's folder).
    pub deployment: String,
    pub record: String,
    /// The channel's commit that offered the path.
    pub channel: String,
}

impl Schema for Verified {
    const SCHEMA: &'static str = "provable.verified.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Verified {
    const UNNAMED: &'static str = "provable.verified.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The record, in the tree of the ref's commit.
pub const FILE: &str = "verification.json";

/// The ref a deployment publishes what it verified to: a channel of its own, for those who
/// follow what was proven there rather than what was admitted.
pub fn reference(target: &str, deployment: &str) -> String {
    format!("refs/provable/verified/{target}/{deployment}")
}

/// What publishing a verification did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifiedRef {
    Moved {
        reference: String,
        at: String,
        pushed: Option<String>,
    },
    /// The ref already named this commit and path, signed by the key.
    Unchanged { reference: String, at: String },
    /// The ref names a commit that the verified one is not after, so it stays.
    NotAfter { reference: String, names: String },
}

/// What a deployment proved, to publish: the target and its admitted commit, the path, the
/// deployment, and its record of the proof.
#[derive(Debug, Clone, Copy)]
pub struct Proved<'a> {
    pub target: &'a str,
    pub commit: &'a str,
    pub path: &'a str,
    pub deployment: &'a str,
    pub record: &'a str,
}

/// How many of a channel's moves back the commit a deployment verified is looked for.
const VERIFIED_SEARCH: usize = 200;

/// Publish that `deployment` proved `path`, which the channel of `target` offered at
/// `commit`, to the deployment's verified ref in `repository`: the channel's own tree at
/// that commit (so the ref is followed as a channel is) with `verification.json`, in a
/// commit signed with `key`, after the ref's last and the channel's commit. Forward only,
/// pushed to `remote` first when one is given, as a channel is.
pub fn publish(repository: &Path, proved: &Proved, to: &Publication) -> Result<VerifiedRef, String> {
    let remote = to.remote;
    let Proved {
        target,
        commit,
        path,
        deployment,
        record,
    } = *proved;
    let reference = reference(target, deployment);
    // The key is had by name, as a channel's is: a key file, a sealed key, or one the
    // machine's hardware holds.
    let signing = signer_for(to, &reference)?;
    let Some((_, public)) = &signing else {
        return Err(format!(
            "{reference} is published signed, and this deployment has no key to sign it with"
        ));
    };
    let public = public.clone();

    // The channel's commit that offered the path at that commit: the newest such.
    let channel = channel::reference(target);
    let limit = format!("--max-count={VERIFIED_SEARCH}");
    let moves = git(repository, &["rev-list", &limit, &channel])
        .map_err(|error| format!("{channel} cannot be read in {}: {error}", repository.display()))?;
    let mut offered = None;
    for at in moves.lines() {
        if channel::names_at(repository, at)?.commit == commit {
            let named = record_at::<Channel>(repository, at, channel::FILE)?;
            let offers = named.systems.values().flat_map(|system| system.offers.values());
            if offers.into_iter().any(|offer| offer.path() == path) {
                offered = Some((at.to_owned(), named.project.clone()));
                break;
            }
        }
    }
    let Some((offered, project)) = offered else {
        return Err(format!(
            "none of the last {VERIFIED_SEARCH} moves of {channel} offers {path} at {commit}, so it cannot be published as verified"
        ));
    };

    let before = tip(repository, &reference);
    if let Some(at) = &before {
        let named = channel::names_at(repository, at)?;
        let proven = record_at::<Verified>(repository, at, FILE);
        let same = named.commit == commit && proven.is_ok_and(|proven| proven.path == path);
        if same && signed_by(repository, at, std::slice::from_ref(&public))? {
            if let Some(remote) = remote {
                push_to(repository, remote, at, &reference, to.turn)?;
            }
            return Ok(VerifiedRef::Unchanged {
                reference,
                at: at.clone(),
            });
        }
        if named.commit != commit && !is_after(repository, &named.commit, commit) {
            return Ok(VerifiedRef::NotAfter {
                reference,
                names: named.commit,
            });
        }
    }

    let verified = Verified {
        project,
        target: target.to_owned(),
        commit: commit.to_owned(),
        path: path.to_owned(),
        deployment: deployment.to_owned(),
        record: record.to_owned(),
        channel: offered.clone(),
    };
    let listed = git(repository, &["ls-tree", &offered])?;
    let tree = tree_of(repository, &listed, &[(FILE, &project::encode(&verified)?)])?;
    let message = format!("{target} at {commit}, verified by {deployment}\n\nProven by {record}.");
    let parents: Vec<&str> = before.iter().map(String::as_str).chain([offered.as_str()]).collect();
    let at = commit_signed(repository, &tree, &message, &parents, &signing)?;
    say(repository, &reference, &at, before.as_deref(), to)?;
    Ok(VerifiedRef::Moved {
        reference,
        at,
        pushed: remote.map(str::to_owned),
    })
}
