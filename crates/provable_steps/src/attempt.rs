//! An attempt: one try at something, on record from before it does anything until it has
//! ended (docs/design.md, The model and Transactions).
//!
//! It is two records of one form, whatever is attempted: one written before anything is done,
//! which says what is attempted, and one once it ended, which says what came of it. What only
//! one kind of attempt says is a type of its own beside the rest ([`Work`]): an
//! [admission](crate::admission), an act on a [service](crate::service).
//!
//! An attempt holds a lock while it goes on, and what it starts shares that lock. One with no
//! end is **running** while its lock is held, and was **cut short** when it is not. The lock
//! is its own ([`Attempts::begin_locked`]), or the turn on what it changes, which only one
//! attempt has at a time ([`Attempts::begin`]).

use provable_records::{DirectoryStore, Error, Name, Schema, Store as _};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{File, TryLockError};
use std::marker::PhantomData;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// What one kind of attempt says of itself, beside what each says.
pub trait Work: Clone + Serialize + DeserializeOwned {
    /// The kind, as its records name it.
    const KIND: &'static str;
    /// What came of it, beside what each says of its end.
    type Found: Clone + Serialize + DeserializeOwned;
}

/// `<name>.began.json`: what is attempted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Began<W> {
    pub kind: String,
    /// What it is on: a target, a service.
    pub of: String,
    /// What whoever started it calls it, or what provable named it.
    pub name: String,
    /// Its process, for a person to look for. Whether it goes on is asked of its lock.
    pub pid: u32,
    pub began: String,
    #[serde(flatten)]
    pub work: W,
}

impl<W> Schema for Began<W> {
    const SCHEMA: &'static str = "provable.attempt.v2";
}

/// What became of what an attempt changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// The effect holds, and was seen to.
    Kept,
    /// What it was to change is as it was before, and was seen to be.
    Undone,
    /// What is there could not be told, or not wholly.
    Uncertain,
}

/// `<name>.ended.json`: what came of it, written once that was seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended<F> {
    /// None for an attempt that ended before it would change anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// For a person: what was seen.
    pub said: String,
    pub ended: String,
    /// Who ended it, when that is not who began it: it was cut short, and settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<String>,
    #[serde(flatten)]
    pub found: F,
}

impl<F> Schema for Ended<F> {
    const SCHEMA: &'static str = "provable.attempt_end.v2";
}

const BEGAN: &str = ".began.json";
const ENDED: &str = ".ended.json";

/// One attempt, as its records have it.
#[derive(Debug, Clone)]
pub struct Attempt<W: Work> {
    pub began: Began<W>,
    pub ended: Option<Ended<W::Found>>,
    /// Whether its lock is held: it, or something it began, goes on. Only a lock that was had
    /// says that nobody does: one that could not be asked is an error, which says why.
    pub running: Result<bool, String>,
}

/// Why no attempt of a name could begin.
#[derive(Debug)]
pub enum NotBegun {
    /// Another process is beginning one of that name.
    Beginning,
    Failed(String),
}

/// The attempts of one kind on one thing, in `<folder>/<of>/`.
#[derive(Debug, Clone)]
pub struct Attempts<W> {
    folder: PathBuf,
    of: Name,
    kind: PhantomData<W>,
}

impl<W: Work> Attempts<W> {
    pub fn new(folder: impl Into<PathBuf>, of: &str) -> Result<Attempts<W>, Error> {
        Ok(Attempts {
            folder: folder.into(),
            of: Name::new(of)?,
            kind: PhantomData,
        })
    }

    fn store(&self) -> DirectoryStore {
        DirectoryStore::new(&self.folder)
    }

    /// The record of the attempt `name` that ends in `what`.
    fn record(&self, name: &str, what: &str) -> Result<Name, Error> {
        Name::new(format!("{}/{name}{what}", self.of))
    }

    /// The lock of the attempt `name`, for a kind whose attempts have their own.
    pub fn lock(&self, name: &str) -> PathBuf {
        self.folder.join(self.of.as_str()).join(format!("{name}.lock"))
    }

    /// Say what is about to be done. It is on the disk when this returns, so the effect may
    /// begin. Whoever calls has the turn on what is changed, which says how long it goes on.
    pub fn begin(&self, work: W) -> Result<Open<W>, String> {
        let mut now = SystemTime::now();
        loop {
            let name = format!("{}-{}", crate::stamp(now), std::process::id());
            match self.begin_as(name, now, work.clone()) {
                Ok((open, provable_records::Created::New)) => return Ok(open),
                // This process began one in this same millisecond.
                Ok((_, provable_records::Created::Confirmed)) | Err(Error::Conflict { .. }) => {
                    now += Duration::from_millis(1);
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    /// Begin the attempt `name`, which nobody else has begun, with a lock of its own: it goes
    /// on for as long as the lock is held.
    pub fn begin_locked(&self, name: &str, now: SystemTime, work: W) -> Result<(Open<W>, File), NotBegun> {
        let path = self.lock(name);
        let at = |error: std::io::Error| NotBegun::Failed(format!("{}: {error}", path.display()));
        std::fs::create_dir_all(path.parent().expect("it is in a folder")).map_err(at)?;
        let lock = File::create(&path).map_err(at)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(NotBegun::Beginning),
            Err(TryLockError::Error(error)) => return Err(at(error)),
        }
        let (open, _) = self
            .begin_as(name.to_owned(), now, work)
            .map_err(|error| NotBegun::Failed(format!("{name}{BEGAN}: {error}")))?;
        Ok((open, lock))
    }

    /// Begin the attempt `name`, as `begin` does, at the time `now`. Whether it was there already.
    pub fn begin_as(
        &self,
        name: String,
        now: SystemTime,
        work: W,
    ) -> Result<(Open<W>, provable_records::Created), Error> {
        let began = Began {
            kind: W::KIND.to_owned(),
            of: self.of.to_string(),
            name,
            pid: std::process::id(),
            began: crate::timestamp(now),
            work,
        };
        let created = provable_records::create(&self.store(), &self.record(&began.name, BEGAN)?, &began)?;
        let open = Open {
            attempts: self.clone(),
            began,
        };
        Ok((open, created))
    }

    /// The attempt `name`; nothing when none began.
    pub fn read(&self, name: &str) -> Result<Option<Attempt<W>>, Error> {
        let store = self.store();
        let Some(began) = provable_records::read(&store, &self.record(name, BEGAN)?)? else {
            return Ok(None);
        };
        // The lock first: one that ends between the two looks is read as ended, and not as
        // one that was cut short.
        let running = held(&self.lock(name));
        let ended = provable_records::read(&store, &self.record(name, ENDED)?)?;
        Ok(Some(Attempt { began, ended, running }))
    }

    /// Every attempt, oldest first.
    pub fn all(&self) -> Result<Vec<Attempt<W>>, Error> {
        let mut all = vec![];
        for name in self.names(|_| true)? {
            all.extend(self.read(&name)?);
        }
        all.sort_by(|a, b| a.began.began.cmp(&b.began.began));
        Ok(all)
    }

    /// Those that have no end, oldest first. One that cannot be read is an error and is not
    /// passed over: something may be half done.
    pub fn open(&self) -> Result<Vec<Open<W>>, String> {
        let ended = self.names_of(ENDED).map_err(|error| error.to_string())?;
        let mut open = vec![];
        for name in self
            .names(|name| !ended.iter().any(|ended| ended == name))
            .map_err(|error| error.to_string())?
        {
            let record = self.record(&name, BEGAN).map_err(|error| error.to_string())?;
            let began: Began<W> = provable_records::read(&self.store(), &record)
                .map_err(|error| format!("{record}: {error}"))?
                .ok_or_else(|| format!("{record}: it was there and is not"))?;
            open.push(self.opened(began));
        }
        open.sort_by(|a, b| a.began.began.cmp(&b.began.began));
        Ok(open)
    }

    /// The attempt that `began` here, for whoever says how it ended.
    pub fn opened(&self, began: Began<W>) -> Open<W> {
        Open {
            attempts: self.clone(),
            began,
        }
    }

    fn names(&self, keep: impl Fn(&str) -> bool) -> Result<Vec<String>, Error> {
        let mut names = self.names_of(BEGAN)?;
        names.retain(|name| keep(name));
        Ok(names)
    }

    fn names_of(&self, what: &str) -> Result<Vec<String>, Error> {
        let listed = self.store().list(&self.of)?;
        let file = |name: &Name| Some(name.as_str().rsplit_once('/')?.1.strip_suffix(what)?.to_owned());
        Ok(listed.iter().filter_map(file).collect())
    }
}

/// An attempt with no end yet. Dropped without one it stays open, as when its process is
/// killed.
#[derive(Debug)]
#[must_use = "an attempt stays open until its end is recorded"]
pub struct Open<W> {
    attempts: Attempts<W>,
    pub began: Began<W>,
}

impl<W: Work> Open<W> {
    /// Record how it ended.
    pub fn end(self, ended: &Ended<W::Found>) -> Result<(), Error> {
        let name = self.attempts.record(&self.began.name, ENDED)?;
        provable_records::create(&self.attempts.store(), &name, ended).map(drop)
    }
}

fn held(lock: &std::path::Path) -> Result<bool, String> {
    let why = |error: std::io::Error| format!("whether {} is held cannot be told: {error}", lock.display());
    match File::open(lock).map_err(why)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(why(error)),
    }
}

#[cfg(test)]
mod tests;
