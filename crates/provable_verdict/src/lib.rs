//! A check's key, its stored passes, and why a key missed.
//!
//! A check is a command and the inputs it reads. Its [`KeyInputs`] bind the check's name, the
//! system it runs on, every word of its command and the store path of its inputs. Every one
//! of those that names a file names a store path, so the key covers the bytes of everything
//! the check runs and reads, through Nix, rather than through a list of files someone keeps.
//!
//! When a check passes, a [`Pass`] is created under its key (`verdicts/<key>.json`). A later
//! run with the same key reuses the pass instead of running the check. When the key misses,
//! [`explain`] compares it with the newest pass of the same check and names what moved it:
//! the system, the command, or the inputs, and, for the inputs, the files that changed.

mod explain;

pub use explain::{FileChanges, Reuse, explain};

use provable_records::{Created, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

/// Everything a check's key binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInputs {
    pub check: String,
    pub system: String,
    /// The program and its arguments. The program is a store path.
    pub command: Vec<String>,
    /// The store path of everything the check reads.
    pub inputs: String,
}

impl Schema for KeyInputs {
    const SCHEMA: &'static str = "provable.key.v1";
}

/// A check's key: the SHA-256 of its [`KeyInputs`]' canonical record, in lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Key(String);

impl Key {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Key inputs that cannot be keyed: the reason says which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unkeyable(pub String);

impl fmt::Display for Unkeyable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unkeyable {}

fn in_store(path: &str, store: &str) -> bool {
    path.strip_prefix(store)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| !rest.is_empty() && !rest.split('/').any(|s| s == ".."))
}

impl KeyInputs {
    /// The key, refused unless the program and the inputs are under `store` (for example
    /// `/nix/store`): a key binds only what the store makes immutable.
    pub fn key(&self, store: &str) -> Result<Key, Unkeyable> {
        let Some(program) = self.command.first() else {
            return Err(Unkeyable("the command is empty".into()));
        };
        if !in_store(program, store) {
            return Err(Unkeyable(format!(
                "the program {program:?} is not in the store {store}"
            )));
        }
        if !in_store(&self.inputs, store) {
            return Err(Unkeyable(format!(
                "the inputs {:?} are not in the store {store}",
                self.inputs
            )));
        }
        let bytes = provable_records::encode(self).map_err(|e| Unkeyable(e.to_string()))?;
        let digest = Sha256::digest(&bytes);
        Ok(Key(digest.iter().map(|b| format!("{b:02x}")).collect()))
    }
}

/// A check that passed under its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    pub key: Key,
    pub key_inputs: KeyInputs,
    /// The run that observed the pass, and its step record's name in the store.
    pub run: String,
    pub step_record: String,
    /// When the check passed, as `provable_steps::timestamp` writes it.
    pub at: String,
}

impl Schema for Pass {
    const SCHEMA: &'static str = "provable.pass.v1";
}

const VERDICTS: &str = "verdicts";

/// The name a pass under `key` is stored at.
pub fn pass_name(key: &Key) -> Name {
    Name::new(format!("{VERDICTS}/{key}.json")).expect("a key is lower-case hex")
}

/// The pass stored under `key`, if any. A stored record that is not a pass for that key is
/// an error, never a miss.
pub fn find_pass(store: &dyn Store, key: &Key) -> Result<Option<Pass>, provable_records::Error> {
    let name = pass_name(key);
    let pass: Option<Pass> = provable_records::read(store, &name)?;
    match pass {
        Some(pass) if &pass.key != key => Err(provable_records::Error::Schema {
            expected: Pass::SCHEMA,
            found: Some(format!("a pass for key {} stored under {name}", pass.key)),
        }),
        other => Ok(other),
    }
}

/// Store `pass` under its key. A second pass of the same key keeps the first one's record:
/// the outcome is then a conflict on bytes, reported as `Created::Confirmed` since the key
/// already holds a pass.
pub fn record_pass(store: &dyn Store, pass: &Pass) -> Result<Created, provable_records::Error> {
    match provable_records::create(store, &pass_name(&pass.key), pass) {
        Err(provable_records::Error::Conflict { .. }) => Ok(Created::Confirmed),
        other => other,
    }
}

/// The newest stored pass of `check`, by its `at`.
pub fn newest_pass(store: &dyn Store, check: &str) -> Result<Option<Pass>, provable_records::Error> {
    let mut newest: Option<Pass> = None;
    for name in store.list(&Name::new(VERDICTS).expect("a plain name"))? {
        let Some(pass) = provable_records::read::<Pass>(store, &name)? else {
            continue;
        };
        if pass.key_inputs.check == check && newest.as_ref().is_none_or(|n| pass.at > n.at) {
            newest = Some(pass);
        }
    }
    Ok(newest)
}

#[cfg(test)]
mod tests;
