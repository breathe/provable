//! Reading a step's event log (`runs/<run>/events/<check>.jsonl`): one JSON object to a
//! line, in the order the events were recorded.
//!
//! Each entry says when (`at`), how much of the step's log there was then (`log_bytes`), who
//! said it (`by`: `provable`, or `command` for one the step's command sent), and the event
//! itself, an object with a `kind`. What writes the log lives in `provable_computation`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

/// One recorded event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// When it happened, as [`crate::timestamp`] writes a time.
    pub at: String,
    /// How many bytes the step's log held then: the event's place in the command's output.
    pub log_bytes: u64,
    /// Who said it: `provable`, or `command`.
    pub by: String,
    /// What changed: an object with a `kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Value>,
    /// What was sent in place of an event, and why it is none: kept, never dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<String>,
}

impl Entry {
    /// The event's `kind`, when it is one.
    pub fn kind(&self) -> Option<&str> {
        self.event.as_ref()?.get("kind")?.as_str()
    }
}

/// The events recorded in `path`, in order; none when nothing was recorded. A line that is
/// not an entry is kept as one that could not be read, but for a last line with no end,
/// which is still being written.
pub fn read(path: &Path) -> std::io::Result<Vec<Entry>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut entries = vec![];
    for line in text.split_inclusive('\n') {
        let Some(line) = line.strip_suffix('\n') else { break };
        entries.push(serde_json::from_str::<Entry>(line).unwrap_or_else(|error| Entry {
            at: String::new(),
            log_bytes: 0,
            by: "provable".into(),
            event: None,
            unreadable: Some(format!("{error}: {line}")),
        }));
    }
    Ok(entries)
}
