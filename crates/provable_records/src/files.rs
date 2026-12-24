//! Files as a reader of what was recorded takes them: what is there and is what it should be,
//! and nothing for the rest. For one that must say why it could not read, there is
//! [`Store`](crate::Store).

use crate::{Schema, decode};
use serde::de::DeserializeOwned;
use std::fs;
use std::path::{Path, PathBuf};

/// The names in `folder`, in their order; none when it is not there.
pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The paths of what is in `folder`, in the order of their names: of records named by when
/// they were made, the oldest first.
pub fn within(folder: &Path) -> Vec<PathBuf> {
    names(folder).into_iter().map(|name| folder.join(name)).collect()
}

/// What the JSON in `file` says.
pub fn json<T: DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

/// The record in `file`.
pub fn record<T: DeserializeOwned + Schema>(file: &Path) -> Option<T> {
    decode(&fs::read(file).ok()?).ok()
}
