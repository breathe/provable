//! Say what changed while a task runs, as typed events on the channel provable gives it.
//!
//! A program that provable runs is given a channel in one variable, [`VARIABLE`]. An event
//! sent on it is recorded by provable beside the task's output, with when it happened and
//! where in that output, and is what a reader of the running task is woken by. Nothing a
//! program prints means anything to provable: its output is its own.
//!
//! An event is a value of a type of the program's own that serializes to an object with a
//! `kind`. An enum whose variants are the kinds says a task's events in one place:
//!
//! ```
//! #[derive(serde::Serialize)]
//! #[serde(tag = "kind", rename_all = "snake_case")]
//! enum Deploying {
//!     Phase { name: Phase },
//!     Progress { done: u64, of: u64 },
//! }
//!
//! #[derive(serde::Serialize)]
//! #[serde(rename_all = "snake_case")]
//! enum Phase {
//!     Planning,
//!     Replicating,
//! }
//!
//! // Sent when provable runs this program; nothing happens, and nothing fails, otherwise.
//! provable_events::emit(&Deploying::Phase { name: Phase::Planning }).unwrap();
//! provable_events::emit(&Deploying::Progress { done: 3, of: 10 }).unwrap();
//! ```
//!
//! The channel is a file the program adds a line to and provable follows. So no reader has
//! to be there, a send never waits on one, and a program that outlives what started it keeps
//! its channel. The sender says when the event happened by its own clock and how much it had
//! printed by then, so an event's place among the program's output is exact without the
//! output carrying any mark.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// What a test run says while it runs: the events any test runner's results are sent as,
/// and read back as. Whoever sends them and whoever acts on them share this type, so an
/// event is checked by being read into it, and nothing picks fields out of one.
pub mod testing {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum TestEvent {
        /// One test ended.
        Test {
            /// As the runner names it.
            name: String,
            outcome: Outcome,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            seconds: Option<f64>,
        },
        /// One test binary's tests all ended.
        Tests {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            binary: Option<String>,
            passed: u64,
            failed: u64,
            ignored: u64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            seconds: Option<f64>,
        },
    }

    /// How a test ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Outcome {
        Passed,
        Failed,
        Ignored,
    }

    /// The kinds of event this type is: an event of one of them that does not read as the
    /// type was sent wrongly, and one of any other kind is someone else's.
    pub const KINDS: [&str; 2] = ["test", "tests"];
}

/// The variable that names the channel: the file an event is added to.
pub const VARIABLE: &str = "PROVABLE_EVENTS";

/// One event as it is sent: a line of the channel's file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    /// When it happened, by the sender's clock: milliseconds since 1970.
    pub at_ms: u64,
    /// How many bytes of the task's output the sender had written then, when its standard
    /// output is the task's log; none when it is something else (a program whose output
    /// another captures), and provable then places the event where it finds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_bytes: Option<u64>,
    /// The event: an object with a `kind`.
    pub event: Value,
}

/// Why an event was not sent.
#[derive(Debug)]
pub enum Error {
    /// The value is no event: it does not serialize to an object with a `kind` that is a
    /// string.
    NotAnEvent(String),
    /// The channel could not be added to.
    Channel(PathBuf, std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotAnEvent(why) => write!(f, "not an event: {why}"),
            Error::Channel(path, error) => write!(f, "the event channel {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

/// Whether an event went anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// No channel was given: the program is not run by provable, and says nothing.
    NoChannel,
}

/// Where events go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    path: PathBuf,
}

impl Channel {
    /// The channel this program was given, if it was given one.
    pub fn given() -> Option<Channel> {
        let path = std::env::var_os(VARIABLE).filter(|path| !path.is_empty())?;
        Some(Channel::at(path))
    }

    /// The channel that is the file `path`.
    pub fn at(path: impl Into<PathBuf>) -> Channel {
        Channel { path: path.into() }
    }

    /// Send `event`: a value that serializes to an object with a `kind`.
    pub fn emit<E: Serialize>(&self, event: &E) -> Result<(), Error> {
        let event = serde_json::to_value(event).map_err(|error| Error::NotAnEvent(error.to_string()))?;
        self.send(event)
    }

    /// Send an event already made: an object with a `kind`.
    pub fn send(&self, event: Value) -> Result<(), Error> {
        match event.get("kind") {
            Some(Value::String(kind)) if !kind.is_empty() => {}
            _ => {
                return Err(Error::NotAnEvent(format!(
                    "it must be an object with a `kind` that is a string, and is {event}"
                )));
            }
        }
        let sent = Sent {
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|since| since.as_millis() as u64)
                .unwrap_or(0),
            log_bytes: printed(&self.path),
            event,
        };
        let mut line = serde_json::to_vec(&sent).map_err(|error| Error::NotAnEvent(error.to_string()))?;
        line.push(b'\n');
        // One line, one write, and one sender at a time: lines are whole whoever else sends.
        let add = || -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new().append(true).open(&self.path)?;
            file.lock()?;
            file.write_all(&line)
        };
        add().map_err(|error| Error::Channel(self.path.clone(), error))
    }
}

/// Send `event` on the channel this program was given; with none, do nothing.
pub fn emit<E: Serialize>(event: &E) -> Result<Delivery, Error> {
    match Channel::given() {
        Some(channel) => channel.emit(event).map(|()| Delivery::Sent),
        None => Ok(Delivery::NoChannel),
    }
}

/// An event made from words, as a command line gives them: its kind, then its fields, each
/// `NAME=TEXT` (the text as it is) or `NAME:=JSON` (a number, `true`, a list, an object).
/// For a program that is not written in Rust and has no type to send.
pub fn from_words(kind: &str, fields: &[String]) -> Result<Value, String> {
    let mut event = serde_json::Map::new();
    event.insert("kind".into(), kind.into());
    for field in fields {
        // The first `=` ends the name, which a `:` before it marks as JSON.
        let Some((name, value)) = field.split_once('=') else {
            return Err(format!("{field:?} is not NAME=TEXT or NAME:=JSON"));
        };
        let (name, value) = match name.strip_suffix(':') {
            Some(name) => (
                name,
                serde_json::from_str::<Value>(value)
                    .map_err(|error| format!("{field:?}: {value:?} is not JSON: {error}"))?,
            ),
            None => (name, Value::from(value)),
        };
        if name.is_empty() || name == "kind" {
            return Err(format!("{field:?} names no field of its own"));
        }
        if event.insert(name.to_owned(), value).is_some() {
            return Err(format!("{name:?} is given twice"));
        }
    }
    Ok(Value::Object(event))
}

/// The file beside a channel that names the task's log, as the device and the file number
/// provable found it at: what a sender compares its own standard output with.
pub fn log_named(channel: &Path) -> PathBuf {
    let mut name = channel.as_os_str().to_owned();
    name.push(".log");
    PathBuf::from(name)
}

/// What names a file for [`log_named`]: its device and its number there.
pub fn names(file: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{} {}", file.dev(), file.ino())
}

/// How many bytes this program's standard output holds, once what it has buffered is
/// written, when that output is the task's log; none when it is not, or cannot be told.
fn printed(channel: &Path) -> Option<u64> {
    use std::os::fd::AsFd;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let log = std::fs::read_to_string(log_named(channel)).ok()?;
    let output = std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned().ok()?);
    let found = output.metadata().ok()?;
    (names(&found) == log.trim()).then_some(found.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Building {
        Phase { name: Phase },
        Progress { done: u64, of: u64 },
    }

    #[derive(Serialize)]
    #[serde(rename_all = "snake_case")]
    enum Phase {
        Linking,
    }

    fn lines(path: &Path) -> Vec<Sent> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn an_event_is_a_typed_value_sent_as_one_line_with_its_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("events.jsonl");
        std::fs::write(&path, "").unwrap();
        let channel = Channel::at(&path);
        channel.emit(&Building::Phase { name: Phase::Linking }).unwrap();
        channel.emit(&Building::Progress { done: 3, of: 10 }).unwrap();
        let sent = lines(&path);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].event, serde_json::json!({ "kind": "phase", "name": "linking" }));
        assert_eq!(
            sent[1].event,
            serde_json::json!({ "kind": "progress", "done": 3, "of": 10 })
        );
        assert!(sent[0].at_ms > 1_700_000_000_000 && sent[1].at_ms >= sent[0].at_ms);
        // Nothing beside the channel names a log, so the sender does not say where in its
        // output the event is.
        assert_eq!(sent[0].log_bytes, None);
    }

    #[test]
    fn what_is_no_event_is_refused_and_a_missing_channel_is_said() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("events.jsonl");
        std::fs::write(&path, "").unwrap();
        let channel = Channel::at(&path);
        for not in [
            serde_json::json!(3),
            serde_json::json!({ "name": "x" }),
            serde_json::json!({ "kind": 3 }),
            serde_json::json!({ "kind": "" }),
        ] {
            let refused = channel.send(not).unwrap_err();
            assert!(matches!(refused, Error::NotAnEvent(_)), "{refused}");
        }
        assert!(lines(&path).is_empty());
        // A channel that is not there is an error the sender is told, not a silence.
        let gone = Channel::at(folder.path().join("none/events.jsonl"))
            .send(serde_json::json!({ "kind": "x" }))
            .unwrap_err();
        assert!(matches!(gone, Error::Channel(..)), "{gone}");
    }

    #[test]
    fn an_event_is_made_from_words_with_text_and_json_fields() {
        let words = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        assert_eq!(
            from_words(
                "progress",
                &words(&["done:=3", "of:=10", "phase=linking", "note=a=b", "ok:=true"])
            )
            .unwrap(),
            serde_json::json!({ "kind": "progress", "done": 3, "of": 10, "phase": "linking", "note": "a=b", "ok": true })
        );
        // Text stays text, whatever it looks like.
        assert_eq!(from_words("x", &words(&["n=3"])).unwrap()["n"], "3");
        for wrong in [&["done"][..], &["done:=three"], &["=x"], &["kind=y"], &["a=1", "a=2"]] {
            assert!(from_words("x", &words(wrong)).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn many_senders_at_once_each_add_whole_lines() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("events.jsonl");
        std::fs::write(&path, "").unwrap();
        let long = "x".repeat(8000);
        let senders: Vec<_> = (0..8)
            .map(|sender| {
                let (path, long) = (path.clone(), long.clone());
                std::thread::spawn(move || {
                    for n in 0..25 {
                        Channel::at(&path)
                            .send(serde_json::json!({ "kind": "line", "sender": sender, "n": n, "long": long }))
                            .unwrap();
                    }
                })
            })
            .collect();
        for sender in senders {
            sender.join().unwrap();
        }
        let sent = lines(&path);
        assert_eq!(sent.len(), 200);
        assert!(
            sent.iter()
                .all(|sent| sent.event["long"].as_str().unwrap().len() == 8000)
        );
    }
}
