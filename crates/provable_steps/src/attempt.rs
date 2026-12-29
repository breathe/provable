//! An attempt: one try at something, on record from before it does anything until it has
//! ended (docs/design.md, The model and Transactions).
//!
//! It is two records of one form, whatever is attempted: one written before anything is done,
//! which says what is attempted, and one once it ended, which says what came of it. What only
//! one kind of attempt says is a type of its own beside the rest ([`Work`]): an
//! [admission](crate::admission), a [run](crate::runs::Making), an act on a
//! [service](crate::service).
//!
//! An attempt holds a lock while it goes on, and lends it to what it starts that may go on
//! without it (a push, a deployment's command). One with no
//! end is **running** while its lock is held, and was **cut short** when it is not. The lock
//! is its own ([`Attempts::begin_locked`]), or the turn on what it changes, which only one
//! attempt has at a time ([`Attempts::begin`]).

use crate::StepRecord;
use provable_records::{Created, DirectoryStore, Error, Name, Schema, Store as _};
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
    /// The form of its beginning's record. A field that one kind alone gains makes a version
    /// that only that kind is written as, so what reads the others goes on reading them.
    const SCHEMA: &'static str = "provable.attempt.v2";
    /// The earlier forms that are still read as this one.
    const BEFORE: &'static [&'static str] = &[];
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

impl<W: Work> Schema for Began<W> {
    const SCHEMA: &'static str = W::SCHEMA;
    const BEFORE: &'static [&'static str] = W::BEFORE;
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

const BEGAN: &str = "began.json";
const ENDED: &str = "ended.json";
const LOCK: &str = "lock";
const STEPS: &str = "steps";

/// One attempt, as its records have it.
#[derive(Debug)]
pub struct Attempt<W: Work> {
    pub began: Began<W>,
    pub ended: Option<Ended<W::Found>>,
    /// Whether its lock is held: it, or something it began, goes on. Only a lock that was had
    /// says that nobody does: one that could not be asked is an error, which says why.
    pub running: Result<bool, Error>,
}

/// Why no attempt of a name could begin.
#[derive(Debug)]
pub enum NotBegun {
    /// Another process is beginning one of that name.
    Beginning,
    Failed(String),
}

/// Where the records of one attempt are, and its lock, when it has one of its own: in
/// `folder`, each by its own name after `prefix`.
#[derive(Debug, Clone)]
pub struct Place<W> {
    folder: PathBuf,
    prefix: String,
    kind: PhantomData<W>,
}

impl<W: Work> Place<W> {
    pub fn new(folder: impl Into<PathBuf>, prefix: String) -> Place<W> {
        Place {
            folder: folder.into(),
            prefix,
            kind: PhantomData,
        }
    }

    fn store(&self) -> DirectoryStore {
        DirectoryStore::new(&self.folder)
    }

    fn record(&self, what: &str) -> Result<Name, Error> {
        Name::new(format!("{}{what}", self.prefix))
    }

    pub fn lock(&self) -> PathBuf {
        self.folder.join(format!("{}{LOCK}", self.prefix))
    }

    /// Say that `work` on `of` is about to be done, as the attempt `name`, and whether that
    /// was said already. It is on the disk when this returns, so the effect may begin.
    fn begin(&self, of: &str, name: &str, now: SystemTime, work: W) -> Result<(Open<W>, Created), Error> {
        let began = Began {
            kind: W::KIND.to_owned(),
            of: of.to_owned(),
            name: name.to_owned(),
            pid: std::process::id(),
            began: crate::timestamp(now),
            work,
        };
        let created = provable_records::create(&self.store(), &self.record(BEGAN)?, &began)?;
        Ok((self.opened(began), created))
    }

    /// As `begin`, with a lock of its own: it goes on for as long as the lock is held.
    pub fn begin_locked(&self, of: &str, name: &str, now: SystemTime, work: W) -> Result<(Open<W>, File), NotBegun> {
        let path = self.lock();
        let at = |error: std::io::Error| NotBegun::Failed(format!("{}: {error}", path.display()));
        std::fs::create_dir_all(path.parent().expect("it is in a folder")).map_err(at)?;
        let lock = File::create(&path).map_err(at)?;
        if !crate::held::taken(lock.try_lock()).map_err(at)? {
            return Err(NotBegun::Beginning);
        }
        let (open, _) = self
            .begin(of, name, now, work)
            .map_err(|error| NotBegun::Failed(format!("{}{BEGAN}: {error}", self.prefix)))?;
        Ok((open, lock))
    }

    pub fn began(&self) -> Result<Option<Began<W>>, Error> {
        provable_records::read(&self.store(), &self.record(BEGAN)?)
    }

    pub fn ended(&self) -> Result<Option<Ended<W::Found>>, Error> {
        provable_records::read(&self.store(), &self.record(ENDED)?)
    }

    /// The attempt; nothing when none began.
    pub fn read(&self) -> Result<Option<Attempt<W>>, Error> {
        let Some(began) = self.began()? else { return Ok(None) };
        // The lock first: one that ends between the two looks is read as ended, and not as
        // one that was cut short.
        let running = held(&self.lock());
        let ended = self.ended()?;
        Ok(Some(Attempt { began, ended, running }))
    }

    /// Keep the record of a step of the attempt, once that step has ended. A step is a part of
    /// what the attempt itself does; what a run does for it is in that run's records.
    pub fn keep(&self, step: &StepRecord) -> Result<(), String> {
        step.check().map_err(|error| error.to_string())?;
        let name = format!("{STEPS}/{:02}_{}.json", step.position, step.step);
        self.record(&name)
            .and_then(|name| provable_records::create(&self.store(), &name, step))
            .map(drop)
            .map_err(|error| format!("{}{name}: {error}", self.prefix))
    }

    /// The attempt's own steps that have ended, in their order. None for one made before
    /// attempts kept them.
    pub fn steps(&self) -> Result<Vec<StepRecord>, Error> {
        let folder = self.folder.join(format!("{}{STEPS}", self.prefix));
        let mut steps = vec![];
        for file in provable_records::files::listed(&folder)? {
            // One being written has a name of another form.
            if file.ends_with(".json") {
                steps.extend(provable_records::files::read::<StepRecord>(&folder.join(file))?);
            }
        }
        steps.sort_by_key(|step| step.position);
        Ok(steps)
    }

    /// The attempt that `began` here, for whoever says how it ended.
    pub fn opened(&self, began: Began<W>) -> Open<W> {
        Open {
            place: self.clone(),
            began,
        }
    }
}

/// The attempts of one kind on one thing: `<folder>/<of>/<name>.began.json` and the rest.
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

    /// Where the attempt `name` is.
    pub fn at(&self, name: &str) -> Place<W> {
        Place::new(&self.folder, format!("{}/{name}.", self.of))
    }

    /// Say what is about to be done. Whoever calls has the turn on what is changed, which
    /// says how long the attempt goes on.
    pub fn begin(&self, work: W) -> Result<Open<W>, String> {
        let mut now = SystemTime::now();
        loop {
            let name = format!("{}-{}", crate::stamp(now), std::process::id());
            match self.at(&name).begin(self.of.as_str(), &name, now, work.clone()) {
                Ok((open, Created::New)) => return Ok(open),
                // This process began one in this same millisecond.
                Ok((_, Created::Confirmed)) | Err(Error::Conflict { .. }) => now += Duration::from_millis(1),
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    /// Begin the attempt `name`, which nobody else has begun, with a lock of its own.
    pub fn begin_locked(&self, name: &str, now: SystemTime, work: W) -> Result<(Open<W>, File), NotBegun> {
        self.at(name).begin_locked(self.of.as_str(), name, now, work)
    }

    /// The attempt `name`; nothing when none began.
    pub fn read(&self, name: &str) -> Result<Option<Attempt<W>>, Error> {
        self.at(name).read()
    }

    /// Every attempt, oldest first.
    pub fn all(&self) -> Result<Vec<Attempt<W>>, Error> {
        let mut all = vec![];
        for name in self.names(BEGAN)? {
            all.extend(self.read(&name)?);
        }
        all.sort_by(|a, b| a.began.began.cmp(&b.began.began));
        Ok(all)
    }

    /// Those that have no end, oldest first. One that cannot be read is an error and is not
    /// passed over: something may be half done.
    pub fn open(&self) -> Result<Vec<Open<W>>, String> {
        let names = |what| self.names(what).map_err(|error| error.to_string());
        let ended = names(ENDED)?;
        let mut open = vec![];
        for name in names(BEGAN)?.iter().filter(|name| !ended.contains(name)) {
            let at = self.at(name);
            let began = at
                .began()
                .map_err(|error| format!("{}{BEGAN}: {error}", at.prefix))?
                .ok_or_else(|| format!("{}{BEGAN}: it was there and is not", at.prefix))?;
            open.push(at.opened(began));
        }
        open.sort_by(|a, b| a.began.began.cmp(&b.began.began));
        Ok(open)
    }

    /// The names of the attempts that have the record `what`.
    fn names(&self, what: &str) -> Result<Vec<String>, Error> {
        let listed = DirectoryStore::new(&self.folder).list(&self.of)?;
        let name = |record: &Name| {
            let (_, file) = record.as_str().rsplit_once('/')?;
            Some(file.strip_suffix(what)?.strip_suffix('.')?.to_owned())
        };
        Ok(listed.iter().filter_map(name).collect())
    }
}

/// An attempt with no end yet. Dropped without one it stays open, as when its process is
/// killed.
#[derive(Debug)]
#[must_use = "an attempt stays open until its end is recorded"]
pub struct Open<W> {
    place: Place<W>,
    pub began: Began<W>,
}

impl<W: Work> Open<W> {
    /// Where its records are.
    pub fn place(&self) -> &Place<W> {
        &self.place
    }

    /// Record how it ended.
    pub fn end(self, ended: &Ended<W::Found>) -> Result<(), Error> {
        provable_records::create(&self.place.store(), &self.place.record(ENDED)?, ended).map(drop)
    }
}

/// Whether anyone holds `lock`.
fn held(lock: &std::path::Path) -> Result<bool, Error> {
    let why = |source| Error::Io {
        op: "ask who holds",
        path: lock.to_owned(),
        source,
    };
    match File::open(lock).map_err(why)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(why(error)),
    }
}

#[cfg(test)]
mod tests;
