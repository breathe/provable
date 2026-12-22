//! A transaction: an effect on one resource, the observation that confirms it, and how it
//! ended (docs/design.md, The model).
//!
//! It is two records. The first is written before the effect, the second once what came of
//! it was seen. Between the two the transaction is **open**. What carries one out may be
//! killed anywhere, so an open one is found by whoever next has the resource's turn, who
//! settles it: looks, does what is still to do, and writes the second record.
//!
//! Who has the turn is not kept here. A transaction that is open while somebody has the
//! turn is under way; one that is open while nobody has was cut short.

use provable_records::{DirectoryStore, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::SystemTime;

/// What is about to be done to a resource, written before it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Began {
    pub resource: String,
    /// What is done to it: `stopped`, `replaced`.
    pub effect: String,
    /// For whom: `check <name> in run <run>`, `deployment <name>`.
    pub by: String,
    pub pid: u32,
    pub began: String,
}

impl Schema for Began {
    const SCHEMA: &'static str = "provable.transaction.v1";
}

/// How a transaction ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// The effect holds, and was seen to.
    Kept,
    /// The resource is as it was before, and was seen to be.
    Undone,
    /// What is there could not be told, or not wholly.
    Uncertain,
}

/// What came of it, written once it was seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub end: End,
    /// What was seen.
    pub said: String,
    /// Who ended it, when that is not who began it: it was cut short, and settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<String>,
    pub ended: String,
}

impl Schema for Ended {
    const SCHEMA: &'static str = "provable.transaction_end.v1";
}

const BEGAN: &str = ".began.json";
const ENDED: &str = ".ended.json";

/// The transactions on one resource, under a folder that has those of many.
#[derive(Debug, Clone)]
pub struct Transactions {
    store: DirectoryStore,
    resource: Name,
}

impl Transactions {
    /// Those on `resource`, in `<folder>/<resource>/`.
    pub fn new(folder: impl Into<PathBuf>, resource: &str) -> Result<Transactions, String> {
        Ok(Transactions {
            store: DirectoryStore::new(folder),
            resource: Name::new(resource).map_err(|error| error.to_string())?,
        })
    }

    /// Say what is about to be done. It is on the disk when this returns, so the effect may
    /// begin. Whoever calls has the resource's turn.
    pub fn begin(&self, effect: &str, by: &str) -> Result<Open, String> {
        let mut now = SystemTime::now();
        loop {
            let began = Began {
                resource: self.resource.to_string(),
                effect: effect.to_owned(),
                by: by.to_owned(),
                pid: std::process::id(),
                began: crate::timestamp(now),
            };
            let at: String = began.began.chars().filter(char::is_ascii_alphanumeric).collect();
            let id = format!("{}/{at}-{}", self.resource, began.pid);
            let name = Name::new(format!("{id}{BEGAN}")).map_err(|error| error.to_string())?;
            match provable_records::create(&self.store, &name, &began) {
                Ok(provable_records::Created::New) => {
                    return Ok(Open {
                        store: self.store.clone(),
                        id,
                        began,
                    });
                }
                // This process began one in this same millisecond.
                Ok(provable_records::Created::Confirmed) | Err(provable_records::Error::Conflict { .. }) => {
                    now += std::time::Duration::from_millis(1);
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    /// Those that have no end, oldest first.
    pub fn open(&self) -> Result<Vec<Open>, String> {
        let names = self.store.list(&self.resource).map_err(|error| error.to_string())?;
        let ended: BTreeSet<&str> = names
            .iter()
            .filter_map(|name| name.as_str().strip_suffix(ENDED))
            .collect();
        let mut open = vec![];
        for name in &names {
            let Some(id) = name.as_str().strip_suffix(BEGAN).filter(|id| !ended.contains(id)) else {
                continue;
            };
            let began = provable_records::read(&self.store, name)
                .map_err(|error| format!("{name}: {error}"))?
                .ok_or_else(|| format!("{name}: it was there and is not"))?;
            open.push(Open {
                store: self.store.clone(),
                id: id.to_owned(),
                began,
            });
        }
        Ok(open)
    }
}

/// A transaction with no end yet. Dropped without one, it stays open, as when its process
/// is killed.
#[derive(Debug)]
#[must_use = "a transaction stays open until its end is recorded"]
pub struct Open {
    store: DirectoryStore,
    id: String,
    pub began: Began,
}

impl Open {
    /// Record how it ended, and what was seen; `settled_by`, by whom when it was cut short.
    pub fn end(self, end: End, said: &str, settled_by: Option<&str>) -> Result<(), String> {
        let ended = Ended {
            end,
            said: said.to_owned(),
            settled_by: settled_by.map(str::to_owned),
            ended: crate::timestamp(SystemTime::now()),
        };
        let name = Name::new(format!("{}{ENDED}", self.id)).map_err(|error| error.to_string())?;
        provable_records::create(&self.store, &name, &ended)
            .map(drop)
            .map_err(|error| error.to_string())
    }
}
