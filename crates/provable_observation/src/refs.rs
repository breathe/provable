//! Records kept on refs of a repository, read: what provable says where others can read it.
//!
//! A channel, a request, what a deployment proved and what a take came to are each a commit on
//! a ref under `refs/provable/`, whose tree holds a record. They are no branches, so no push or
//! branch listing carries them.

use provable_records::{Schema, digest};
use provable_supervise::git::{bytes, git};
use serde::de::DeserializeOwned;
use std::path::Path;

/// The record `file` of the commit `at`.
pub fn record_at<T: Schema + DeserializeOwned>(repository: &Path, at: &str, file: &str) -> Result<T, String> {
    let record = file_at(repository, at, file)?;
    provable_records::decode(&record).map_err(|e| format!("{file} of {at}: {e}"))
}

/// The file `file` of the commit `at`, byte for byte: a signature is over what the file
/// hashes to.
pub fn file_at(repository: &Path, at: &str, file: &str) -> Result<Vec<u8>, String> {
    bytes(repository, &[], &["show", &format!("{at}:{file}")])
}

/// Fetch `refs/provable/<what>/*` of `address` to `refs/provable/<under>/<its digest>/*`.
pub fn seen_of(repository: &Path, address: &str, what: &str, under: &str) -> Result<Vec<(String, String)>, String> {
    let seen = format!("refs/provable/{under}/{}", digest(address));
    git(
        repository,
        &[
            "fetch",
            "--quiet",
            "--prune",
            address,
            &format!("+refs/provable/{what}/*:{seen}/*"),
        ],
    )?;
    let listed = git(
        repository,
        &["for-each-ref", "--format=%(refname)", &format!("{seen}/")],
    )?;
    Ok(listed
        .lines()
        .filter_map(|reference| {
            let input = reference.strip_prefix(&format!("{seen}/"))?;
            Some((input.to_owned(), reference.to_owned()))
        })
        .collect())
}
