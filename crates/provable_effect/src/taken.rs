//! What a repository says of its takes of an input, said where others can read it.

use crate::refs::{Publication, say, tree_of};
use crate::signing::{commit_signed, signer_for};
use provable_observation::refs::record_at;
use provable_observation::taken::{FILE, Took, reference};
use provable_records::project;
use provable_supervise::git::tip;
use std::path::Path;

/// What saying a take did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TookSaid {
    pub reference: String,
    pub at: String,
    pub pushed: Option<String>,
    pub signed: bool,
}

/// Say `took` on the repository's taken ref for its input: a commit after the ref's last
/// that holds the record, signed as the repository's channel is when it has a key to sign
/// with, and pushed to `to.remote` first when there is one, as a channel is. The same take
/// said twice is said once.
pub fn publish(repository: &Path, took: &Took, to: &Publication) -> Result<TookSaid, String> {
    let took = &Took {
        project: to.project.map(str::to_owned),
        ..took.clone()
    };
    let reference = reference(&took.input);
    let signing = signer_for(to, &reference)?;
    let before = tip(repository, &reference);
    let said = before
        .clone()
        .filter(|at| record_at(repository, at, FILE).as_ref() == Ok(took));
    let at = match said {
        Some(at) => at,
        None => {
            let tree = tree_of(repository, "", &[(FILE, &project::encode(took)?)])?;
            let message = format!("{} at {}: {}", took.input, took.commit, took.ended);
            let parents: Vec<&str> = before.iter().map(String::as_str).collect();
            commit_signed(repository, &tree, &message, &parents, &signing)?
        }
    };
    say(repository, &reference, &at, before.as_deref(), to)?;
    Ok(TookSaid {
        reference,
        at,
        pushed: to.remote.map(str::to_owned),
        signed: signing.is_some(),
    })
}
