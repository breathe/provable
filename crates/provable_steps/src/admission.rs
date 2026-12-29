//! The attempt to admit one commit to one target, by one `provable admit` (docs/design.md,
//! The gate).
//!
//! A push it began shares its lock, so it goes on until that push is over. Each run that
//! proves or builds for it names it as it begins ([`runs::Making`]), so its runs are
//! known while it goes on, and of one that was cut short.

use crate::attempt::{self, Attempts, Effect, Work};
use crate::runs::{self, OfAttempt, Run, Unread};
use provable_records::Error;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// What is to be admitted, and what that is to move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    pub commit: String,
    /// The target's channel, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    /// The branch the commit lands on, when the target names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Branch>,
}

impl Work for Admission {
    const KIND: &'static str = "admission";
    type Found = Found;
}

pub type Began = attempt::Began<Admission>;
pub type Ended = attempt::Ended<Found>;
pub type Attempt = attempt::Attempt<Admission>;

impl Began {
    /// What its runs call it.
    pub fn reference(&self) -> OfAttempt {
        OfAttempt {
            target: self.of.clone(),
            name: self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// The Git remote it is published to; none for one that is this repository's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The public keys the target pins for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub remote: String,
    pub branch: String,
}

/// What an attempt came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Came {
    Admitted,
    /// Admitted, and not published or not landed.
    NotPublished,
    /// Judged, and not admitted: its admission says what was not met.
    Refused,
    ChecksFailed,
    BuildsFailed,
    /// Off the line of what it was to move, at the start or while its gate waited, so not judged.
    OffLine,
    /// Told to stop, and it did.
    Interrupted,
    /// It could not go on.
    Error,
    /// Its process ended without saying.
    CutShort,
}

/// Whether a channel has named the commit, or a branch has it. It is what was seen, whoever
/// moved it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Has {
    Yes,
    No,
    /// It could not be asked.
    Unknown,
}

/// What became of trying. What is true of the commit is on the admission's record it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub came: Came,
    /// Whether the channel has named the commit. Nothing for a target that has no channel,
    /// and for an attempt that ended before it would publish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Has>,
    /// Whether the branch has the commit, said when `channel` would be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Has>,
    /// The admission's record, in the state folder, when the commit was judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<String>,
    /// The runs that proved and built for it, in the state folder's `runs`, in the order
    /// they began.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
}

impl Found {
    /// What became of what it was to move: none when neither was asked, since it ended
    /// before it would move either, or was to move nothing.
    pub fn effect(&self) -> Option<Effect> {
        let seen: Vec<Has> = self.channel.into_iter().chain(self.branch).collect();
        match seen.first()? {
            Has::Yes if seen.iter().all(|has| *has == Has::Yes) => Some(Effect::Kept),
            Has::No if seen.iter().all(|has| *has == Has::No) => Some(Effect::Undone),
            _ => Some(Effect::Uncertain),
        }
    }
}

/// Those on `target` recorded in the state folder `state`: `attempts/admission/<target>/`.
pub fn attempts(state: &Path, target: &str) -> Result<Attempts<Admission>, Error> {
    Attempts::new(state.join("attempts").join(Admission::KIND), target)
}

/// The runs in `state` that are a part of `attempt`, in the order they began, and what of
/// the state folder's runs could not be read: any of those may be one.
pub fn runs(state: &Path, attempt: &OfAttempt) -> Result<(Vec<Run>, Unread), Error> {
    let mut unread = Unread::default();
    let mut all = runs::newest(state)?;
    all.reverse();
    all.retain(|run| {
        let began = unread.or_count(&run.folder, run.began()).flatten();
        began.is_some_and(|began| began.work.attempt.as_ref() == Some(attempt))
    });
    Ok((all, unread))
}
