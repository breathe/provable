//! What a repository says of its takes of an input, where others can read it.

use crate::refs::{Publication, record_at, say, seen_of, tree_of};
use crate::signing::{commit_signed, signer_for};
use provable_records::Schema;
use provable_records::project::{self, OfProject};
use provable_steps::take::TakeRecord;
use provable_supervise::git::{git, tip};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;

/// How a take ended, as the repository that took says it where others can read it: the
/// commits and the names of its own checks, and no words of a log or of an error. A take's
/// own record (`takes/`) also holds what was said of it and what the input's commits
/// claim; those are the input's words and a machine's, and are not published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Took {
    /// The project that took, when its flake declares a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub input: String,
    /// The commit the input's gate admitted, the commit of its channel that says so, and
    /// the commit the lock named before.
    pub commit: String,
    pub channel_commit: String,
    pub from: String,
    /// The branch, the commit it was at, and the commit made on it, when one was.
    pub branch: String,
    pub branch_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<String>,
    pub at: String,
    /// How it ended, by the name a take's record has for it (`admitted`, `checks_failed`, …).
    pub ended: String,
    /// The repository's checks that did not pass with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// Its checks that ended otherwise with the take than before it: each with its state
    /// before and after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<(String, String, String)>,
}

impl From<&TakeRecord> for Took {
    /// The commits and the names of its checks, and none of the words said of it.
    fn from(take: &TakeRecord) -> Took {
        let (work, found) = (&take.began.work, &take.ended.found);
        Took {
            // Who took is said where it is published, by the repository that does.
            project: None,
            input: take.began.of.clone(),
            commit: work.commit.clone(),
            channel_commit: work.channel_commit.clone(),
            from: work.from.clone(),
            branch: work.branch.clone(),
            branch_at: work.branch_at.clone(),
            made: work.made.as_ref().map(|made| made.commit.clone()),
            at: take.began.began.clone(),
            ended: found.came.name(),
            failed: found.failed.clone(),
            differed: found
                .differed
                .iter()
                .map(|differed| (differed.check.clone(), differed.before.clone(), differed.after.clone()))
                .collect(),
        }
    }
}

impl Schema for Took {
    const SCHEMA: &'static str = "provable.took.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Took {
    const UNNAMED: &'static str = "provable.took.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The record, in the tree of the ref's commit.
const FILE: &str = "took.json";

/// The ref a repository says its takes of `input` on: one commit for each take, newest
/// last, holding `took.json`.
pub fn reference(input: &str) -> String {
    format!("refs/provable/taken/{input}")
}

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

/// How many of a taken ref's newest commits are read.
pub const TAKEN_READ: usize = 100;

/// The takes said on `reference` in `repository`, newest first, each with the commit of
/// the ref that says it: what a signature is checked of ([`crate::signing::signed_by`]).
pub fn commits(repository: &Path, reference: &str) -> Vec<(String, Took)> {
    let limit = format!("--max-count={TAKEN_READ}");
    let commits = git(repository, &["rev-list", &limit, reference, "--"]).unwrap_or_default();
    let commits: Vec<&str> = commits.lines().collect();
    let asked: String = commits.iter().map(|at| format!("{at}:{FILE}\n")).collect();
    let mut git = provable_supervise::git::command();
    git.arg("-C")
        .arg(repository)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped());
    let Ok(all) = provable_supervise::git::finish(&mut git, "cat-file --batch", Some(asked.as_bytes())) else {
        return vec![];
    };
    // Of each, `<object> <type> <bytes>`, the bytes and a line's end; or `<name> missing`.
    let mut rest = all.as_slice();
    commits
        .into_iter()
        .filter_map(|at| {
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            let head = String::from_utf8_lossy(&rest[..end]).into_owned();
            rest = &rest[end + 1..];
            let length: usize = head.rsplit_once(' ')?.1.parse().ok()?;
            let object = rest.get(..length)?;
            rest = rest.get(length + 1..).unwrap_or_default();
            let took = provable_records::decode::<Took>(object).ok()?;
            Some((at.to_owned(), took))
        })
        .collect()
}

/// Bring the taken refs of the repository at `address` (a folder, or a URL Git fetches)
/// into `repository`, under a name made from the address, and name each ref brought with
/// the input it is of. What they say is that repository's word, read as it was fetched.
pub fn of(repository: &Path, address: &str) -> Result<Vec<(String, String)>, String> {
    seen_of(repository, address, "taken", "seen")
        .map_err(|error| format!("its taken refs could not be fetched: {error}"))
}
