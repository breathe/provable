//! Records kept on refs of a repository: what provable says where others can read it.
//!
//! A channel, a request, what a deployment proved and what a take came to are each a commit on
//! a ref under `refs/provable/`, whose tree holds a record. They are no branches, so no push or
//! branch listing carries them. This is how such a commit is read and written, whatever the
//! record; who signs it is `crate::signing`.

use crate::nix::Turn;
use provable_records::{Schema, digest};
use provable_supervise::git::{bytes, git, told};
use provable_trust::hardware::Key;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::process::Stdio;

/// How a channel is published beyond the repository's own ref.
#[derive(Debug, Clone, Copy, Default)]
pub struct Publication<'a> {
    /// The project that says it, by the name its flake declares: what a request and a take
    /// are said to be of. A channel names its own, and what is verified its channel's.
    pub project: Option<&'a str>,
    /// The Git remote, by name or URL, the ref is pushed to first.
    pub remote: Option<&'a str>,
    /// The SSH secret key that signs the channel's commit.
    pub key: Option<&'a Path>,
    /// Or a key the machine's hardware holds.
    pub hardware: Option<&'a Key>,
    /// The public keys the target says its channel is signed by: with any, the commit is
    /// signed by one of them or not published. A co-signing key among them (`mldsa65 …`)
    /// asks for the second signature too.
    pub keys: &'a [String],
    /// The key that co-signs the channel, which the machine's hardware holds.
    pub cosign: Option<&'a Key>,
    /// The branch the commit lands on, when one is named: the channel moves with it, or
    /// not at all (docs/design.md, The gate).
    pub onto: Option<&'a provable_judgement::declared::Land>,
    /// The turn the pushes are made in, when whoever publishes has one.
    pub turn: Option<&'a Turn>,
}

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

/// A tree of `files`, each a name and its bytes, beside what `listed` has (as `git ls-tree`
/// lists a tree; empty: nothing).
pub fn tree_of(repository: &Path, listed: &str, files: &[(&str, &[u8])]) -> Result<String, String> {
    let mut tree = String::from(listed);
    if !tree.is_empty() {
        tree.push('\n');
    }
    for (name, bytes) in files {
        let blob = told(repository, &["hash-object", "-w", "--stdin"], bytes)?;
        tree.push_str(&format!("100644 blob {blob}\t{name}\n"));
    }
    told(repository, &["mktree"], tree.as_bytes())
}

/// `git push`, made in `turn` when there is one ([`Turn`]).
pub fn push(repository: &Path, arguments: &[&str], turn: Option<&Turn>) -> Result<(), String> {
    let stdin = match turn {
        Some(Turn(held)) => held.try_clone().map_err(|e| format!("the turn's lock: {e}"))?.into(),
        None => Stdio::null(),
    };
    let mut command = provable_supervise::git::command();
    command.arg("-C").arg(repository).args(["push", "--quiet"]);
    command.args(arguments).stdin(stdin);
    provable_supervise::git::finish(&mut command, &format!("push --quiet {}", arguments.join(" ")), None).map(drop)
}

/// Push the commit `at` to `reference` of `remote` (a remote's name or a URL), never forced: a
/// remote whose ref is not an ancestor of `at` refuses it.
pub fn push_to(repository: &Path, remote: &str, at: &str, reference: &str, turn: Option<&Turn>) -> Result<(), String> {
    push(repository, &[remote, &format!("{at}:{reference}")], turn)
        .map_err(|error| format!("{reference} could not be pushed to {remote}: {error}"))
}

/// Have `reference` name `at`, only from the commit it was judged at (`from`; none: only when
/// there is no such ref): another that moved it meanwhile wins.
pub fn move_ref(repository: &Path, reference: &str, at: &str, from: Option<&str>) -> Result<(), String> {
    let none = "0".repeat(40);
    git(repository, &["update-ref", reference, at, from.unwrap_or(&none)]).map(drop)
}

/// Have `reference` name `at`, where it named `before`: first where it is published `to`, so
/// that it never names here what is not there yet.
pub fn say(repository: &Path, reference: &str, at: &str, before: Option<&str>, to: &Publication) -> Result<(), String> {
    if let Some(remote) = to.remote {
        push_to(repository, remote, at, reference, to.turn)?;
    }
    move_ref(repository, reference, at, before)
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
