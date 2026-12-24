//! An attempt to admit one commit to one target, by one `provable admit` (docs/design.md, The
//! gate).
//!
//! It is two records, as a [`transaction`](crate::transaction) is: one before anything is
//! proved or judged, one once it ended. While its process lives it holds the lock beside
//! them, and so does a push it began, until that push is over. So an attempt with no end is
//! **running** while its lock is held, and was **cut short** when it is not.
//!
//! Each run that proves or builds for it names it as it begins ([`runs::RunBeginning`]), so
//! its runs are known while it goes on, and of one that was cut short.

use crate::runs::{self, OfAttempt, Run, Unread};
use provable_records::{DirectoryStore, Error, Name, Schema, Store as _};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `attempts/<target>/<name>.began.json`: what is attempted, and what it is to move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Began {
    pub target: String,
    /// What whoever started it calls it, or what provable named it.
    pub name: String,
    pub commit: String,
    pub pid: u32,
    pub began: String,
    /// The target's channel, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    /// The branch the commit lands on, when the target names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<Branch>,
}

impl Began {
    /// What its runs call it.
    pub fn of(&self) -> OfAttempt {
        OfAttempt {
            target: self.target.clone(),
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

impl Schema for Began {
    const SCHEMA: &'static str = "provable.attempt.v1";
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
    /// Off the line of what it was to move, so nothing ran.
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

/// `attempts/<target>/<name>.ended.json`: what it came to. What is true of the commit is on the
/// admission it names; this says what became of trying.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub came: Came,
    /// The same for a person, with what it fell short of.
    pub said: String,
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
    pub ended: String,
    /// The attempt that found this one cut short and said so in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<String>,
}

impl Schema for Ended {
    const SCHEMA: &'static str = "provable.attempt_end.v1";
}

const BEGAN: &str = ".began.json";

/// One attempt, as its records have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    pub began: Began,
    pub ended: Option<Ended>,
    /// Whether its lock is held: it, or a push it began, goes on. Only a lock that was had
    /// says that nobody does: one that could not be asked is an error, which says why.
    pub running: Result<bool, String>,
}

/// The record of attempt `name` on `target`, `what` it is (`began.json`, `ended.json`).
pub fn record(target: &str, name: &str, what: &str) -> Result<Name, Error> {
    Name::new(format!("attempts/{target}/{name}.{what}"))
}

/// Its lock's file, in the state folder `state`.
pub fn lock(state: &Path, target: &str, name: &str) -> PathBuf {
    state.join("attempts").join(target).join(format!("{name}.lock"))
}

/// The attempt `name` on `target` recorded in `state`; nothing when none began.
pub fn read(state: &Path, target: &str, name: &str) -> Result<Option<Attempt>, Error> {
    let store = DirectoryStore::new(state);
    let Some(began) = provable_records::read(&store, &record(target, name, "began.json")?)? else {
        return Ok(None);
    };
    // The lock first: one that ends between the two looks is read as ended, and not as one
    // that was cut short.
    let running = held(&lock(state, target, name));
    let ended = provable_records::read(&store, &record(target, name, "ended.json")?)?;
    Ok(Some(Attempt { began, ended, running }))
}

fn held(lock: &Path) -> Result<bool, String> {
    use std::fs::{File, TryLockError};
    let why = |error: std::io::Error| format!("whether {} is held cannot be told: {error}", lock.display());
    match File::open(lock).map_err(why)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(why(error)),
    }
}

/// The runs in `state` that are a part of `attempt`, in the order they began, and what of
/// the state folder's runs could not be read: any of those may be one.
pub fn runs(state: &Path, attempt: &OfAttempt) -> Result<(Vec<Run>, Unread), Error> {
    let mut unread = Unread::default();
    let mut all = runs::newest(state)?;
    all.reverse();
    all.retain(|run| {
        let beginning = unread.or_count(&run.folder, run.beginning()).flatten();
        beginning.is_some_and(|beginning| beginning.attempt.as_ref() == Some(attempt))
    });
    Ok((all, unread))
}

/// Every attempt on `target` recorded in `state`, oldest first.
pub fn all(state: &Path, target: &str) -> Result<Vec<Attempt>, Error> {
    let folder = Name::new(format!("attempts/{target}"))?;
    let mut all = vec![];
    for listed in DirectoryStore::new(state).list(&folder)? {
        let file = listed.as_str().rsplit_once('/').map_or("", |(_, file)| file);
        if let Some(name) = file.strip_suffix(BEGAN) {
            all.extend(read(state, target, name)?);
        }
    }
    all.sort_by(|a, b| a.began.began.cmp(&b.began.began));
    Ok(all)
}
