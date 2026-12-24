//! Files as a reader of what was recorded takes them: what is there and is what it should be,
//! and nothing for the rest. For one that must say why it could not read, there is
//! [`Store`](crate::Store). And files that say what is so now, which are replaced as that
//! changes.

use crate::{Schema, decode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The names in `folder`, in their order; none when it is not there. What starts with a dot
/// is no record: it is one being written, or a file of the system's.
pub fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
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

/// The records in `folder` that can be read, in the order of their names, each with its own.
pub fn records<T: DeserializeOwned + Schema>(folder: &Path) -> Vec<(String, T)> {
    names(folder)
        .into_iter()
        .filter_map(|name| record(&folder.join(&name)).map(|record| (name, record)))
        .collect()
}

/// Every record in `folder`, or why one cannot be read: for records that forbid something,
/// where passing one over would allow it. A folder that is not there holds none.
pub fn every<T: DeserializeOwned + Schema>(folder: &Path) -> Result<Vec<T>, String> {
    let because = |path: &Path, why: &dyn std::fmt::Display| format!("{}: {why}", path.display());
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(because(folder, &error)),
    };
    let mut records = vec![];
    for entry in entries {
        let entry = entry.map_err(|error| because(folder, &error))?;
        // One being written, or the system's, as [`names`] has it.
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let file = entry.path();
        let bytes = fs::read(&file).map_err(|error| because(&file, &error))?;
        records.push(decode(&bytes).map_err(|error| because(&file, &error))?);
    }
    Ok(records)
}

/// A name beside `file`, in its folder, for what will be given its name once it is whole:
/// no other writer's, in this process or another, and one that [`names`] leaves out.
pub(crate) fn beside(file: &Path) -> PathBuf {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let name = file.file_name().and_then(|name| name.to_str()).unwrap_or("file");
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    file.with_file_name(format!(".{name}.{}.{number}.tmp", std::process::id()))
}

/// Have `file` hold `bytes` in place of what it held, and make its folder. A reader finds
/// the old bytes or the new ones, whole; of several writers at once, the last one's stay.
pub fn replace(file: &Path, bytes: impl AsRef<[u8]>) -> Result<(), String> {
    let beside = beside(file);
    fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))
        .and_then(|()| fs::write(&beside, bytes))
        .and_then(|()| fs::rename(&beside, file))
        .map_err(|error| {
            let _ = fs::remove_file(&beside);
            format!("{}: {error}", file.display())
        })
}

/// Have `file` hold `value` as JSON, by [`replace`].
pub fn replace_json(file: &Path, value: &impl Serialize) -> Result<(), String> {
    let mut json = serde_json::to_vec_pretty(value).map_err(|error| format!("{}: {error}", file.display()))?;
    json.push(b'\n');
    replace(file, json)
}
