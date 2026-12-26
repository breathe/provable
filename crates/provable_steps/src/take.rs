//! One take of an input (docs/design.md, A repository takes what an input's gate admitted):
//! an attempt to move a branch's lock to a commit the input's gate admitted.
//!
//! The commit a take makes is admitted by an attempt of its own ([`crate::admission`]), so a
//! take that ended names that attempt, and most of how it ended is how that one did.

use crate::admission::{self, Has};
use crate::attempt::{Attempts, Began, Ended, Work};
use crate::claims::Span;
use provable_records::{Error, files};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What a take begins with: an attempt to move the branch's lock ([`crate::attempt`]),
/// recorded in `attempts/take/<input>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taking {
    /// The commit the publisher's gate admitted, the commit of its channel that says so,
    /// and the commit the lock named before.
    pub commit: String,
    pub channel_commit: String,
    pub from: String,
    /// The branch, and the commit it was at.
    pub branch: String,
    pub branch_at: String,
    /// The commit made on it that moves the lock. None for a take that ended before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
    /// What the take brings: the input's commits from the one the lock named to the one
    /// taken, each with what it claims ([`crate::claims`]). None when it could not be read,
    /// and why in `span_unread`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_unread: Option<String>,
}

impl Work for Taking {
    const KIND: &'static str = "take";
    type Found = Found;
}

/// The commit a take made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub commit: String,
    /// What it changes: the lock file, and whatever the repository's own command moved.
    pub moved: Vec<String>,
}

/// How a take ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub came: Came,
    /// The attempt that was to admit the commit made ([`admission::Admission`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<String>,
    /// The run of the repository's checks, when its target has any for this system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Those that did not pass in it, when that is how it ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// Those that ended otherwise with the take than at the commit the branch was at (passed
    /// then and not now, or the other way), as its runs here say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<Differed>,
}

/// What a take came to: what the attempt to admit its commit did, or why it made none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Came {
    Unmade(Unmade),
    Attempt(admission::Came),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unmade {
    /// The input's source does not name the commit its channel admitted.
    LockNotMoved,
    /// What else names the input's commit, its crates or what the repository's own command
    /// moves, could not be moved.
    CompanionFailed,
}

/// Whether a take that came to this, by its name, learnt nothing of the two commits (the
/// input's and the branch's), and so is tried again: it was cut short, or the trouble was in
/// carrying it out. Any other that was not admitted is a finding about the two together, and
/// holds until one of them moves.
pub fn tried_again(came: &str) -> bool {
    ["not_published", "off_line", "interrupted", "cut_short", "error"].contains(&came)
}

impl Came {
    pub const ADMITTED: Came = Came::Attempt(admission::Came::Admitted);

    /// The name the record holds for it.
    pub fn name(&self) -> String {
        let name = serde_json::to_value(self).expect("a name");
        name.as_str().expect("a name").to_owned()
    }

    /// Whether the same commit of the input is not tried again from the same commit of the
    /// branch ([`tried_again`]).
    pub fn holds(&self) -> bool {
        *self != Came::ADMITTED && !self.learnt_nothing()
    }

    pub fn learnt_nothing(&self) -> bool {
        tried_again(&self.name())
    }

    /// What the take came to, by how the attempt to admit its commit `ended`. Only an
    /// admitted commit is pushed, so where the branch has it, and the channel too where there
    /// is one, the take was made, whatever came after; and where one of the two has it, it
    /// was admitted.
    pub fn of(ended: &admission::Ended) -> Came {
        use admission::Came::{Admitted, CutShort, Error, NotPublished};
        let found = &ended.found;
        let on_branch = found.branch == Some(Has::Yes);
        Came::Attempt(match found.came {
            CutShort | Error | NotPublished if on_branch && matches!(found.channel, None | Some(Has::Yes)) => Admitted,
            CutShort | Error if on_branch || found.channel == Some(Has::Yes) => NotPublished,
            came => came,
        })
    }
}

/// One take, by its two records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TakeRecord {
    pub began: Began<Taking>,
    pub ended: Ended<Found>,
}

/// A check of the repository's that ended otherwise with a take: its state before, at the
/// commit the branch was at, and after, in the take's run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Differed {
    pub check: String,
    pub before: String,
    pub after: String,
    /// The run before that it is compared with.
    pub run_before: String,
}

impl From<&(String, String, String)> for Differed {
    /// As a repository says it of its takes, which names no run.
    fn from((check, before, after): &(String, String, String)) -> Differed {
        Differed {
            check: check.clone(),
            before: before.clone(),
            after: after.clone(),
            run_before: String::new(),
        }
    }
}

impl Found {
    pub fn of(came: Came) -> Found {
        Found {
            came,
            admission: None,
            run: None,
            failed: vec![],
            differed: vec![],
        }
    }
}

/// The takes of `input` recorded in the state folder `state`: `attempts/take/<input>/`.
pub fn attempts(state: &Path, input: &str) -> Result<Attempts<Taking>, Error> {
    Attempts::new(folder(state), input)
}

fn folder(state: &Path) -> PathBuf {
    state.join("attempts").join(Taking::KIND)
}

/// The inputs that a take is recorded of in `state`.
pub fn inputs(state: &Path) -> Vec<String> {
    files::names(&folder(state))
}

/// The record of how the take `name` of `input` ended.
pub fn recorded_as(state: &Path, input: &str, name: &str) -> PathBuf {
    folder(state).join(input).join(format!("{name}.ended.json"))
}

/// The take of `input` that has begun and has no end: one going on, or one cut short that the
/// next take settles.
pub fn open(state: &Path, input: &str) -> Option<Began<Taking>> {
    Some(attempts(state, input).ok()?.open().ok()?.pop()?.began)
}

/// The attempt that admits the commit of the take that `began`.
pub fn admission_of(began: &Began<Taking>) -> String {
    format!("take-{}-{}", began.of, began.name)
}

/// Every take of `input` that ended, oldest first by when it began.
pub fn takes(state: &Path, input: &str) -> Vec<TakeRecord> {
    let all = attempts(state, input).and_then(|takes| takes.all());
    all.unwrap_or_default()
        .into_iter()
        .filter_map(|take| {
            Some(TakeRecord {
                began: take.began,
                ended: take.ended?,
            })
        })
        .collect()
}
