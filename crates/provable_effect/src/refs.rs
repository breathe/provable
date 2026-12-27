//! Records said on refs of a repository: a tree that holds one, and the ref moved to it, where
//! it is published first. How they are read is `provable_observation::refs`; who signs the
//! commit is `crate::signing`.

use provable_supervise::git::{git, told};
use provable_trust::hardware::Key;
use std::path::Path;
use std::process::Stdio;

/// A turn that is held, as its locked file. A push made in it is given the file as its
/// standard input, so the turn lasts until the push has ended, though what began it was
/// killed: whoever has the turn next finds the ref where the push left it.
#[derive(Debug, Clone)]
pub struct Turn(pub std::sync::Arc<std::fs::File>);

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
