//! A step's events: what changed while it ran, as a record of its own that only provable
//! writes (docs/design.md, Sampling a run, and when to look).
//!
//! `runs/<run>/events/<check>.jsonl` holds one JSON object to a line, in the order the events
//! were recorded. Each says when (`at`), how much of the step's log there was then
//! (`log_bytes`, so an event has its place in the command's output without any line of that
//! output meaning anything), who said it (`by`: `provable`, or `command` for one the step's
//! command sent), and the event itself, an object with a `kind`. The step's log holds the
//! command's output and nothing else.
//!
//! The file is added to and never rewritten. A line is one write, so a reader sees whole
//! events; the last may still be being written, and a reader that finds it cut short leaves
//! it for its next read.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// One recorded event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// When it happened, as `provable_steps::timestamp` writes a time.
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

/// Where the events of `check` are recorded in the run kept in `run_dir`.
pub fn file(run_dir: &Path, check: &str) -> PathBuf {
    run_dir.join("events").join(format!("{check}.jsonl"))
}

/// Where the log of `check` is in that run.
pub fn log(run_dir: &Path, check: &str) -> PathBuf {
    run_dir.join("logs").join(format!("{check}.log"))
}

/// Add `entry` to the events of `check`: one line, in one write.
pub fn record(run_dir: &Path, check: &str, entry: &Entry) -> std::io::Result<()> {
    let path = file(run_dir, check);
    fs::create_dir_all(path.parent().expect("events/<check>.jsonl"))?;
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}

/// Record what provable itself says of the step, now, at the place its log has reached.
pub fn say(run_dir: &Path, check: &str, event: Value) -> std::io::Result<()> {
    let entry = Entry {
        at: provable_steps::timestamp(SystemTime::now()),
        log_bytes: fs::metadata(log(run_dir, check)).map(|meta| meta.len()).unwrap_or(0),
        by: "provable".into(),
        event: Some(event),
        unreadable: None,
    };
    record(run_dir, check, &entry)
}

/// What a step's command said of its tests, each event read into the type it was sent as
/// (`provable_events::testing`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tests {
    /// How many tests ended, and which of them failed.
    pub ended: usize,
    pub failed: Vec<String>,
    /// The tests that started and have not ended, in the order they started, each with
    /// when: running now, or never finished if the step is over.
    pub running: Vec<(String, String)>,
    /// How long each test that passed took, in seconds.
    pub took: Vec<(String, f64)>,
    /// How many events said they were a test's and do not read as one.
    pub unread: usize,
}

/// What `entries` say of a step's tests; none when its command said nothing of any.
pub fn tests(entries: &[Entry]) -> Option<Tests> {
    use provable_events::testing::{KINDS, Outcome, TestEvent};
    let mut found = Tests::default();
    let mut any = false;
    for entry in entries.iter().filter(|entry| entry.by == "command") {
        let Some(event) = &entry.event else { continue };
        if !event["kind"].as_str().is_some_and(|kind| KINDS.contains(&kind)) {
            continue;
        }
        any = true;
        match serde_json::from_value::<TestEvent>(event.clone()) {
            Ok(TestEvent::TestStarted { name }) => found.running.push((name, entry.at.clone())),
            Ok(TestEvent::Test { name, outcome, seconds }) => {
                // It ended: the earliest start of that name is the one that did.
                if let Some(started) = found.running.iter().position(|(running, _)| *running == name) {
                    found.running.remove(started);
                }
                found.ended += 1;
                match (outcome, seconds) {
                    (Outcome::Failed, _) => found.failed.push(name),
                    (Outcome::Passed, Some(seconds)) => found.took.push((name, seconds)),
                    _ => {}
                }
            }
            Ok(TestEvent::Tests { .. }) => {}
            Err(_) => found.unread += 1,
        }
    }
    any.then_some(found)
}

/// How each test ended, by its runner's name for it, from a step's events as they are kept
/// (`file`); a test that ended twice is said to have ended as it did when it did not pass.
pub fn outcomes(events: &str) -> std::collections::BTreeMap<String, String> {
    use provable_events::testing::{Outcome, TestEvent};
    // Said here and not by the type: its crate is part of the event tools, and a change to
    // them runs every Cargo test of every project again (nix/lib.nix, `eventTools`).
    let said = |outcome| match outcome {
        Outcome::Passed => "passed",
        Outcome::Failed => "failed",
        Outcome::Ignored => "ignored",
    };
    let mut ended = std::collections::BTreeMap::new();
    for line in events.lines() {
        let Ok(mut sent) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Ok(TestEvent::Test { name, outcome, .. }) = serde_json::from_value(sent["event"].take()) else {
            continue;
        };
        let kept = ended.entry(name).or_insert_with(|| said(outcome).to_owned());
        if outcome != Outcome::Passed {
            *kept = said(outcome).to_owned();
        }
    }
    ended
}

/// The channel a step's command is given (`provable_events::VARIABLE`): a file in its scratch
/// folder that it adds events to, which provable follows while the command runs.
pub fn channel(scratch: &Path) -> PathBuf {
    scratch.join(".provable").join("events.jsonl")
}

/// Make the channel in `scratch`, empty: it is there whenever a command is given its name,
/// so a send never fails for want of it.
pub fn open(scratch: &Path) -> std::io::Result<PathBuf> {
    let path = channel(scratch);
    fs::create_dir_all(path.parent().expect(".provable/events.jsonl"))?;
    fs::write(&path, "")?;
    Ok(path)
}

/// What follows a channel while a step's command runs, recording what is sent on it.
pub struct Follow {
    stop: std::sync::mpsc::Sender<()>,
    follower: std::thread::JoinHandle<()>,
}

impl Follow {
    /// How often the channel is looked at for more.
    const EVERY: std::time::Duration = std::time::Duration::from_millis(50);

    /// Follow `channel` for the step of `check` in the run kept in `run_dir`, whose log is
    /// there already: the channel is told which file the log is, so a sender whose standard
    /// output is that file says where in it each event falls.
    pub fn start(channel: &Path, run_dir: &Path, check: &str) -> std::io::Result<Follow> {
        let named = provable_events::names(&fs::metadata(log(run_dir, check))?);
        fs::write(provable_events::log_named(channel), named)?;
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (channel, run_dir, check) = (channel.to_path_buf(), run_dir.to_path_buf(), check.to_owned());
        let follower = std::thread::spawn(move || {
            let mut read_to = 0u64;
            loop {
                // Told to stop, or whoever would tell is gone: what was sent is read once
                // more, so nothing sent before the command ended is left behind.
                let over = !matches!(
                    stopped.recv_timeout(Self::EVERY),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                );
                read_to = take(&channel, read_to, &run_dir, &check);
                if over {
                    return;
                }
            }
        });
        Ok(Follow { stop, follower })
    }

    /// Stop following, once everything sent so far is recorded.
    pub fn finish(self) {
        let _ = self.stop.send(());
        let _ = self.follower.join();
    }
}

/// Record each whole line of `channel` from `read_to` on; how far it has now been read. A
/// line with no end is still being written, and is left.
fn take(channel: &Path, read_to: u64, run_dir: &Path, check: &str) -> u64 {
    use std::io::{Read, Seek, SeekFrom};
    let mut more = vec![];
    let read = fs::File::open(channel).and_then(|mut file| {
        file.seek(SeekFrom::Start(read_to))?;
        file.read_to_end(&mut more)
    });
    if read.is_err() {
        return read_to;
    }
    let whole = more.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
    for line in String::from_utf8_lossy(&more[..whole]).lines() {
        // A step whose events cannot be recorded goes on: what it said is lost here, and
        // the step's own end, which is recorded the same way, says so in its record.
        let _ = record(run_dir, check, &received(line, run_dir, check));
    }
    read_to + whole as u64
}

/// What a line a command sent is recorded as. The sender's own word for when and where is
/// taken where it can be so (a time not after now, a place not past the log's end); else
/// the event is placed where provable found it. What is no event is kept as that.
fn received(line: &str, run_dir: &Path, check: &str) -> Entry {
    let now = SystemTime::now();
    let held = fs::metadata(log(run_dir, check)).map(|meta| meta.len()).unwrap_or(0);
    let arrived = |unreadable: Option<String>, event: Option<Value>| Entry {
        at: provable_steps::timestamp(now),
        log_bytes: held,
        by: "command".into(),
        event,
        unreadable,
    };
    let sent = match serde_json::from_str::<provable_events::Sent>(line) {
        Ok(sent) => sent,
        Err(error) => return arrived(Some(format!("{error}: {line}")), None),
    };
    if !matches!(sent.event.get("kind"), Some(Value::String(kind)) if !kind.is_empty()) {
        return arrived(Some(format!("not an object with a kind: {}", sent.event)), None);
    }
    let said_at = SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(sent.at_ms);
    Entry {
        at: provable_steps::timestamp(if said_at <= now { said_at } else { now }),
        log_bytes: sent.log_bytes.filter(|bytes| *bytes <= held).unwrap_or(held),
        ..arrived(None, Some(sent.event))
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
