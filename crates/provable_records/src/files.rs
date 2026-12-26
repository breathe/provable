//! Files as a reader of what was recorded takes them: what is there and is what it should be,
//! and nothing for the rest. For one that must say why it could not read, there are
//! [`listed`], [`read`] and [`every`], and [`Store`](crate::Store). And files that say what is
//! so now, which are replaced as that changes.

use crate::{Error, Schema, decode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The names in `folder`, in their order; none when it is not there. What starts with a dot
/// is no record: it is one being written, or a file of the system's.
pub fn listed(folder: &Path) -> Result<Vec<String>, Error> {
    let failed = |source| Error::Io {
        op: "list",
        path: folder.to_path_buf(),
        source,
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(failed(error)),
    };
    let mut names = vec![];
    for entry in entries {
        names.extend(entry.map_err(failed)?.file_name().into_string().ok());
    }
    names.retain(|name| !name.starts_with('.'));
    names.sort();
    Ok(names)
}

/// [`listed`], and none when it cannot be.
pub fn names(folder: &Path) -> Vec<String> {
    listed(folder).unwrap_or_default()
}

/// The record in `file`, or none when there is no such file.
pub fn read<T: DeserializeOwned + Schema>(file: &Path) -> Result<Option<T>, Error> {
    match fs::read(file) {
        Ok(bytes) => decode(&bytes).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            op: "read",
            path: file.to_path_buf(),
            source,
        }),
    }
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

/// The newest record in `folder` that can be read, of records named by when they were made.
pub fn newest<T: DeserializeOwned + Schema>(folder: &Path) -> Option<T> {
    names(folder)
        .into_iter()
        .rev()
        .find_map(|name| record(&folder.join(name)))
}

/// Every record in `folder`, or why one cannot be read: for records that forbid something,
/// where passing one over would allow it. A folder that is not there holds none.
pub fn every<T: DeserializeOwned + Schema>(folder: &Path) -> Result<Vec<T>, String> {
    let names = listed(folder).map_err(|error| error.to_string())?;
    let read = |name: &String| {
        let file = folder.join(name);
        read(&file).map_err(|error| format!("{}: {error}", file.display()))
    };
    names.iter().filter_map(|name| read(name).transpose()).collect()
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

/// Keep `value` as JSON in a file of its own in `folder`, `<started>-<pid>-<number>.json`: two
/// things of one process can begin in one millisecond, so they are numbered within it.
pub fn add_json(folder: &Path, started: &str, value: &impl Serialize) -> Result<(), String> {
    static ADDED: AtomicU64 = AtomicU64::new(0);
    let number = ADDED.fetch_add(1, Ordering::Relaxed);
    replace_json(
        &folder.join(format!("{started}-{}-{number:06}.json", std::process::id())),
        value,
    )
}
