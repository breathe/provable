//! Typed, versioned JSON records in create-only stores.
//!
//! A record is written once under its name. Writing the same bytes again confirms it
//! ([`Created::Confirmed`]); writing other bytes is refused ([`Error::Conflict`]) and changes
//! nothing. A store never overwrites, renames over or deletes a record, so a record read once
//! reads the same forever.
//!
//! A record's bytes are canonical JSON ([`encode`]): object keys sorted, one trailing newline,
//! and a `schema` field naming its type and version (for example `provable.step.v1`), which
//! [`decode`] checks before it reads anything else.

mod directory;
pub mod files;
mod hash;
mod name;
pub mod project;

pub use directory::DirectoryStore;
pub use hash::{digest, hash, hex};
pub use name::Name;

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::path::PathBuf;

/// A record type: its schema names the type and its version, as `<owner>.<type>.v<n>`.
pub trait Schema {
    const SCHEMA: &'static str;
    /// Earlier versions that are still read as this type: each differs from `SCHEMA` only
    /// by fields a record may lack, which read as absent. A record is always written as
    /// `SCHEMA`. None for most types: an earlier version is then not this type.
    const BEFORE: &'static [&'static str] = &[];
}

/// What a create did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// The record did not exist and now does.
    New,
    /// The record already existed with exactly these bytes.
    Confirmed,
}

/// A create-only store of records.
pub trait Store {
    /// Write `bytes` under `name` unless the name exists; confirm identical bytes, refuse others.
    fn create(&self, name: &Name, bytes: &[u8]) -> Result<Created, Error>;
    /// The bytes under `name`, or `None` when no record has that name.
    fn read(&self, name: &Name) -> Result<Option<Vec<u8>>, Error>;
    /// The names of the records directly under the directory `prefix`, sorted; empty when
    /// there is none.
    fn list(&self, prefix: &Name) -> Result<Vec<Name>, Error>;
}

#[derive(Debug)]
pub enum Error {
    /// A name that is not a store name; the reason says which rule it breaks.
    InvalidName { name: String, reason: &'static str },
    /// The name holds other bytes than the ones offered. Nothing was written.
    Conflict { name: Name },
    /// A record whose `schema` is not the expected one.
    Schema {
        expected: &'static str,
        found: Option<String>,
    },
    /// Bytes that are not the record they claim to be.
    Json(serde_json::Error),
    /// The filesystem refused; the operation and path say where.
    Io {
        op: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Whether `found` is a later version than `expected` of the same type. What a later one
/// says that `expected` does not, this program cannot know, so it is never read in part.
fn later(found: &str, expected: &str) -> bool {
    let parts = |schema: &str| {
        let (of, version) = schema.rsplit_once(".v")?;
        Some((of.to_owned(), version.parse::<u32>().ok()?))
    };
    matches!((parts(found), parts(expected)), (Some((a, found)), Some((b, expected))) if a == b && found > expected)
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidName { name, reason } => write!(f, "invalid record name {name:?}: {reason}"),
            Error::Conflict { name } => write!(f, "record {name} already exists with other bytes"),
            Error::Schema {
                expected,
                found: Some(found),
            } if later(found, expected) => write!(
                f,
                "it is a {found}, which a later provable wrote, and this one reads none after {expected}: \
                 read it with that provable or a later one. This says nothing against what it records"
            ),
            Error::Schema {
                expected,
                found: Some(found),
            } => write!(f, "record schema is {found}, expected {expected}"),
            Error::Schema { expected, found: None } => write!(f, "record has no schema field, expected {expected:?}"),
            Error::Json(error) => write!(f, "record JSON: {error}"),
            Error::Io { op, path, source } => write!(f, "{op} {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Json(error) => Some(error),
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The canonical bytes of `record`: its fields with `schema` added, keys sorted, one newline.
/// A record type must not have a field of its own named `schema`.
pub fn encode<T: Serialize + Schema>(record: &T) -> Result<Vec<u8>, Error> {
    let mut value = serde_json::to_value(record).map_err(Error::Json)?;
    let object = value.as_object_mut().ok_or(Error::Schema {
        expected: T::SCHEMA,
        found: None,
    })?;
    if object.contains_key("schema") {
        return Err(Error::Schema {
            expected: T::SCHEMA,
            found: Some("a field of the record itself".into()),
        });
    }
    object.insert("schema".into(), T::SCHEMA.into());
    // serde_json's map is ordered by key unless its preserve_order feature is enabled, which
    // this crate does not enable; the test `encoding_is_canonical` holds that.
    let mut bytes = serde_json::to_vec(&value).map_err(Error::Json)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// The record in `bytes`, refused unless its `schema` is `T`'s, or an earlier one `T` says
/// it still reads.
pub fn decode<T: DeserializeOwned + Schema>(bytes: &[u8]) -> Result<T, Error> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).map_err(Error::Json)?;
    let found = value.as_object_mut().and_then(|object| object.remove("schema"));
    match found {
        Some(serde_json::Value::String(schema)) if schema == T::SCHEMA || T::BEFORE.contains(&schema.as_str()) => {
            serde_json::from_value(value).map_err(Error::Json)
        }
        Some(serde_json::Value::String(schema)) => Err(Error::Schema {
            expected: T::SCHEMA,
            found: Some(schema),
        }),
        Some(other) => Err(Error::Schema {
            expected: T::SCHEMA,
            found: Some(other.to_string()),
        }),
        None => Err(Error::Schema {
            expected: T::SCHEMA,
            found: None,
        }),
    }
}

/// Encode `record` and create it under `name`.
pub fn create<T: Serialize + Schema>(store: &dyn Store, name: &Name, record: &T) -> Result<Created, Error> {
    store.create(name, &encode(record)?)
}

/// Read and decode the record under `name`.
pub fn read<T: DeserializeOwned + Schema>(store: &dyn Store, name: &Name) -> Result<Option<T>, Error> {
    store.read(name)?.map(|bytes| decode(&bytes)).transpose()
}

#[cfg(test)]
mod tests;
