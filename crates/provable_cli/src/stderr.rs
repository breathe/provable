//! What a command wrote to its standard error, seen as it is copied into the step's log.
//!
//! A step that passes and writes to its standard error says something nobody reads: the log
//! of a pass is not opened. So a step predicted to write nothing there (a check's `silent`,
//! and every deployment's verify command) is given a pipe for it; what comes through is
//! copied to the log as it arrives and counted, and the step's record says how much there
//! was, how it began and a digest of the whole (`output.stderr`). `provable status` then
//! says it as a notice, once for the same words however many runs wrote them.
//!
//! The copy is bounded in what it keeps: the first [`KEPT_BYTES`] bytes, a count and a
//! running digest. The log has the rest, under the log's own bound.

use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use std::fs::File;
use std::io::{PipeWriter, Read, Write};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The lines of the beginning a record keeps, and the bytes of each.
pub const FIRST_LINES: usize = 5;
pub const LINE_BYTES: usize = 200;
/// The bytes of the beginning held while the command runs, from which those lines are cut.
const KEPT_BYTES: usize = FIRST_LINES * (LINE_BYTES + 1) * 2;
/// How long the end of the copy is waited for once the command has ended: a process it
/// left behind may hold the pipe open, and the step does not wait on it.
const END_WAIT: Duration = Duration::from_secs(2);

/// What a command wrote to its standard error (`output.stderr` of its step's record).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrote {
    pub lines: u64,
    pub bytes: u64,
    /// Its first lines that say anything, without control characters, each cut to
    /// [`LINE_BYTES`].
    pub first: Vec<String>,
    /// The SHA-256 of all of it, in hex: the same words in a later run have the same one.
    pub digest: String,
}

impl Wrote {
    /// As a step's record holds it, under `stderr` of its output; none when it holds none.
    pub fn of(stderr: &serde_json::Value) -> Option<Wrote> {
        serde_json::from_value(stderr.clone()).ok()
    }
}

#[derive(Default)]
struct Seen {
    bytes: u64,
    newlines: u64,
    last: Option<u8>,
    first: Vec<u8>,
    digest: sha2::Sha256,
}

/// The copy of a command's standard error into its log, going on.
pub struct Copy {
    seen: Arc<Mutex<Seen>>,
    ended: Receiver<()>,
}

/// Begin copying into `log` what is written to the pipe returned: the command is given
/// that end as its standard error. The log is opened for appending, as the command's
/// standard output is, so each write lands at its end.
pub fn copy(mut log: File) -> std::io::Result<(PipeWriter, Copy)> {
    let (mut reader, writer) = std::io::pipe()?;
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (end, ended) = std::sync::mpsc::channel();
    let seeing = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            let part = &buffer[..read];
            let _ = log.write_all(part);
            let mut seen = seeing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            seen.bytes += read as u64;
            seen.newlines += part.iter().filter(|&&byte| byte == b'\n').count() as u64;
            seen.last = part.last().copied();
            let room = KEPT_BYTES.saturating_sub(seen.first.len());
            seen.first.extend_from_slice(&part[..room.min(read)]);
            seen.digest.update(part);
        }
        let _ = end.send(());
    });
    Ok((writer, Copy { seen, ended }))
}

impl Copy {
    /// What was written, once the command has ended and its end of the pipe is closed; none
    /// when nothing was.
    pub fn finish(self) -> Option<Wrote> {
        let _ = self.ended.recv_timeout(END_WAIT);
        let seen = self.seen.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen.bytes == 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&seen.first);
        let first = text
            .split(['\n', '\r'])
            .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .take(FIRST_LINES)
            .map(|mut line| {
                if line.len() > LINE_BYTES {
                    let mut end = LINE_BYTES;
                    while !line.is_char_boundary(end) {
                        end -= 1;
                    }
                    line.truncate(end);
                    line.push('…');
                }
                line
            })
            .collect();
        Some(Wrote {
            // A last line without its newline is a line.
            lines: seen.newlines + u64::from(seen.last != Some(b'\n')),
            bytes: seen.bytes,
            first,
            digest: seen
                .digest
                .clone()
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }
}
