//! What a machine knows of itself, kept in a file, for when no variable says.
//!
//! Where a machine's binary cache is, how it has each authority and which machines it
//! tells to look are facts of the machine, not of any repository: no flake attribute names
//! them. They were variables alone (`PROVABLE_BINARY_CACHE`, `PROVABLE_AUTHORITIES`,
//! `PROVABLE_HINTS`), which whoever starts provable must remember to set, in every shell,
//! service and agent. The file says them once: `provable/machine.json` in the user's
//! configuration folder (`XDG_CONFIG_HOME`, else `~/.config`). A variable that is set, and
//! not empty, is taken over the file's word.

use provable_records::Schema;
use serde::Deserialize;
use std::path::PathBuf;

/// `provable/machine.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Machine {
    /// This machine's binary cache, as `PROVABLE_BINARY_CACHE` holds it.
    #[serde(default)]
    pub binary_cache: Option<String>,
    /// How it has each authority, as `PROVABLE_AUTHORITIES` holds it: the routes
    /// themselves, or the file they are in.
    #[serde(default)]
    pub authorities: Option<String>,
    /// The machines it tells to look, `host:port` each, as `PROVABLE_HINTS` lists them.
    #[serde(default)]
    pub hints: Vec<String>,
}

impl Schema for Machine {
    const SCHEMA: &'static str = "provable.machine.v1";
}

/// The file, when the user has a configuration folder.
pub fn file() -> Option<PathBuf> {
    let folder = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(folder.join("provable/machine.json"))
}

/// What `file` holds: nothing when it is not there, and why when it cannot be read as one.
pub fn read(file: &std::path::Path) -> Result<Machine, String> {
    match std::fs::read(file) {
        Ok(bytes) => provable_records::decode(&bytes).map_err(|error| format!("{}: {error}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Machine::default()),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// What the machine is told by `variable`: the variable when it is set and not empty, else
/// the file's word for it. A file that cannot be read is said on standard error, once for
/// each ask, and gives nothing.
pub fn told(variable: &str) -> Option<String> {
    if let Some(set) = std::env::var(variable).ok().filter(|set| !set.is_empty()) {
        return Some(set);
    }
    let machine = match read(&file()?) {
        Ok(machine) => machine,
        Err(why) => {
            eprintln!("provable: {why}");
            return None;
        }
    };
    match variable {
        "PROVABLE_BINARY_CACHE" => machine.binary_cache,
        "PROVABLE_AUTHORITIES" => machine.authorities,
        "PROVABLE_HINTS" => Some(machine.hints.join(",")).filter(|hints| !hints.is_empty()),
        _ => None,
    }
    .filter(|word| !word.is_empty())
}
