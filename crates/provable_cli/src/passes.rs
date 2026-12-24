//! Where a state folder keeps this machine's passes, `passes/`, and how one made in another
//! checkout comes to be there ([`Records`]).
//!
//! It was `verdicts/` before 2026-12-22. One state folder is used by more than one provable
//! at a time (the one a session was built with, the one a schedule runs, the one a gate
//! builds), so the old name stays as a link to the new: what an older provable stores is
//! found here, what is stored here is found by it, and a record that names a pass by the
//! old name still names it. No step runs again because of the new name.

use provable_judgement::{Pass, Recheck};
use provable_records::{Created, DirectoryStore, Error, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const BEFORE: &str = "verdicts";
const NOW: &str = "passes";

/// Have the passes in the state folder `state` be in `passes/`, with `verdicts` a link to
/// it. A folder that has them so, or that never had the old one, is left as it is. An older
/// provable that stores a pass in the moment between the move and the link makes the old
/// folder anew: the next call moves what is in it too.
pub fn settle(state: &Path) -> Result<(), String> {
    settled(state).map_err(|error| format!("moving {}/{BEFORE} to {NOW}: {error}", state.display()))
}

fn settled(state: &Path) -> std::io::Result<()> {
    let (before, now) = (state.join(BEFORE), state.join(NOW));
    match fs::symlink_metadata(&before) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::rename(&before, &now) {
        Ok(()) => {}
        // Another run moved it first.
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        // Both are there: what the old one has goes to the new, where a key's first pass stays.
        Err(error) if matches!(error.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists) => {
            for entry in fs::read_dir(&before)? {
                let from = entry?.path();
                // A record being written is not yet one.
                let Some(name) = from
                    .file_name()
                    .filter(|_| from.extension().is_some_and(|e| e == "json"))
                else {
                    continue;
                };
                match fs::hard_link(&from, now.join(name)) {
                    Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
                    _ => fs::remove_file(&from)?,
                }
            }
            match fs::remove_dir(&before) {
                // One came meanwhile: the next call moves it.
                Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => return Ok(()),
                removed => removed?,
            }
        }
        Err(error) => return Err(error),
    }
    match std::os::unix::fs::symlink(NOW, &before) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// That a pass here was made in another checkout on this machine: `found/<key>.json`,
/// written before the pass is copied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub key: String,
    /// The other checkout's state folder, where the run that made the pass is recorded.
    pub state: String,
    pub run: String,
    pub at: String,
}

impl Schema for Found {
    const SCHEMA: &'static str = "provable.found.v1";
}

fn found_name(key: &str) -> Result<Name, Error> {
    Name::new(format!("found/{key}.json"))
}

/// The state folder the pass under `key` in `store` was found in, when it was made in
/// another checkout.
pub fn found_in(store: &dyn Store, key: &str) -> Option<String> {
    let found: Option<Found> = provable_records::read(store, &found_name(key).ok()?).ok()?;
    found.map(|found| found.state)
}

/// The records of a state folder, which have besides their own the passes made in the
/// machine's other checkouts (docs/design.md, A run's subject). A key says all that was run,
/// so it does not matter where that was. A pass that is not here and is there is copied when
/// it is first read, with the manifests it names, and is then as one made here: it stands
/// when the other checkout is gone. The newest run under a key decides whether its pass is
/// taken, whichever checkout that run was in, so the runs made there since the pass are read
/// with those made here.
#[derive(Debug, Clone)]
pub struct Records {
    own: DirectoryStore,
    others: Vec<PathBuf>,
}

impl Records {
    /// Those of `state`, with those of each checkout a run has happened in that uses the
    /// machine's cache folder `cache`.
    pub fn new(state: impl Into<PathBuf>, cache: &Path) -> Records {
        let state = state.into();
        let itself = |other: &PathBuf| other.canonicalize().ok() == state.canonicalize().ok();
        let others = crate::status::registered(cache)
            .into_iter()
            .map(|folder| folder.join(".provable"))
            .filter(|other| !itself(other))
            .collect();
        Records {
            own: DirectoryStore::new(state),
            others,
        }
    }

    /// The state folder.
    pub fn root(&self) -> &Path {
        self.own.root()
    }

    /// The records of the state folder alone.
    pub fn own(&self) -> &DirectoryStore {
        &self.own
    }

    /// Whether the check of `key` has passed on `version` of the system, in this checkout or
    /// another on this machine: when it first passed, or when it ran again.
    pub fn passed_on(&self, key: &str, version: &str) -> bool {
        let Ok(name) = Name::new(format!("{NOW}/{key}.json")) else {
            return false;
        };
        let on = |said: &Option<String>| said.as_deref() == Some(version);
        let in_one = |store: &DirectoryStore| {
            matches!(provable_records::read::<Pass>(store, &name), Ok(Some(pass)) if on(&pass.system_version))
                || provable_judgement::rechecks(store, key)
                    .into_iter()
                    .any(|(_, recheck)| recheck.agreed && on(&recheck.system_version))
        };
        in_one(&self.own) || self.others.iter().any(|other| in_one(&DirectoryStore::new(other)))
    }

    /// The runs of the check of `key` again that the other checkouts have on record and that
    /// began after `pass`, a run: their names, by the order the runs began. One before it
    /// says nothing of it. A run's id begins with its time.
    fn again_elsewhere(&self, key: &str, pass: &str) -> Vec<Name> {
        let Ok(prefix) = Name::new(format!("rechecks/{key}")) else {
            return vec![];
        };
        let run_of = |name: &Name| {
            let text = name.to_string();
            Some(text.rsplit_once('/')?.1.strip_suffix(".json")?.to_owned())
        };
        let mut names: Vec<Name> = self
            .others
            .iter()
            .flat_map(|other| DirectoryStore::new(other).list(&prefix).unwrap_or_default())
            .filter(|name| run_of(name).is_some_and(|run| run.as_str() > pass))
            .collect();
        names.sort();
        names
    }

    /// Copy here the pass under `key`, the newest that another checkout has whole. None is
    /// taken when the newest run under the key failed. What cannot be read there is not
    /// there: the check then runs, as it would have.
    fn find(&self, key: &str) -> Result<bool, Error> {
        let name = Name::new(format!("{NOW}/{key}.json"))?;
        let others: Vec<DirectoryStore> = self.others.iter().map(DirectoryStore::new).collect();
        let mut having: Vec<(&DirectoryStore, Pass)> = others
            .iter()
            .filter_map(|theirs| Some((theirs, provable_records::read::<Pass>(theirs, &name).ok()??)))
            .filter(|(_, pass)| pass.key.to_string() == key)
            .collect();
        having.sort_by(|(_, one), (_, other)| other.run.cmp(&one.run));
        let Some((_, newest)) = having.first() else {
            return Ok(false);
        };
        let last = self.again_elsewhere(key, &newest.run).pop();
        let last = last.and_then(|name| provable_records::read::<Recheck>(self, &name).ok()?);
        if last.is_some_and(|last| !last.agreed) {
            return Ok(false);
        }
        for (theirs, mut pass) in having {
            // With the outputs that stand for the pass's now.
            if let Ok(Some(now)) = provable_judgement::find_pass(theirs, &pass.key) {
                pass = now;
            }
            let manifests = std::iter::once(&pass.inputs_manifest).chain(pass.outputs.iter().map(|o| &o.manifest));
            let read: Option<Vec<(Name, Vec<u8>)>> = manifests
                .map(|manifest| {
                    let name = Name::new(manifest).ok()?;
                    let bytes = theirs.read(&name).ok()??;
                    Some((name, bytes))
                })
                .collect();
            let Some(read) = read else { continue };
            for (name, bytes) in read {
                self.own.create(&name, &bytes)?;
            }
            let found = Found {
                key: key.to_owned(),
                state: theirs.root().display().to_string(),
                run: pass.run.clone(),
                at: provable_steps::timestamp(std::time::SystemTime::now()),
            };
            match provable_records::create(&self.own, &found_name(key)?, &found) {
                // Another run found it at the same moment.
                Err(Error::Conflict { .. }) => {}
                wrote => drop(wrote?),
            }
            provable_judgement::record_pass(&self.own, &pass)?;
            return Ok(true);
        }
        Ok(false)
    }
}

impl Store for Records {
    fn create(&self, name: &Name, bytes: &[u8]) -> Result<Created, Error> {
        self.own.create(name, bytes)
    }

    fn read(&self, name: &Name) -> Result<Option<Vec<u8>>, Error> {
        if let Some(bytes) = self.own.read(name)? {
            return Ok(Some(bytes));
        }
        let text = name.to_string();
        let key = text.strip_prefix("passes/").and_then(|rest| rest.strip_suffix(".json"));
        match key {
            Some(key) if self.find(key)? => self.own.read(name),
            // What another checkout saw of a key, which `list` gives the name of.
            None if text.starts_with("rechecks/") => {
                let mut others = self.others.iter();
                Ok(others.find_map(|other| DirectoryStore::new(other).read(name).ok()?))
            }
            _ => Ok(None),
        }
    }

    fn list(&self, prefix: &Name) -> Result<Vec<Name>, Error> {
        let mut names = self.own.list(prefix)?;
        let text = prefix.to_string();
        // Where there is no pass here, there is nothing for a run elsewhere to contradict.
        if let Some(key) = text.strip_prefix("rechecks/")
            && let Ok(Some(pass)) = provable_records::read::<Pass>(&self.own, &Name::new(format!("{NOW}/{key}.json"))?)
        {
            names.extend(self.again_elsewhere(key, &pass.run));
            names.sort();
            names.dedup();
        }
        Ok(names)
    }
}
