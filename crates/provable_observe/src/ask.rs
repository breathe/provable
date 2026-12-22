//! A run's side of a watch: it asks the machine's collector to follow a process, and writes
//! what the collector answers to the run's file as it comes. It has no privilege.
//!
//! The run holds a lease, a pipe:
//! - a line on the pipe renews the lease, or asks for a count of what the tree has used up
//!   to now (`{"count":true}`), and is passed on to the collector;
//! - the pipe's end closes it: the collector is told, writes its last line, and this ends.
//!
//! It always leaves the file saying what happened. Where the collector cannot be reached,
//! the file's one line says so (`"ready":false`). Where the collector is gone before it said
//! its last, this writes a last line in its place, with `"ended":"died"`.

use crate::{line, now_ms};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// The first word of a request: to observe a process, and to have what its tree uses said
/// too.
pub const OBSERVE: &str = "observe";
pub const OBSERVE_WITH_USAGE: &str = "observe+usage";

#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    /// The process whose descendants are followed.
    pub root: u32,
    /// The file the lines are written to.
    pub out: PathBuf,
    /// The run's own folders.
    pub under: Vec<PathBuf>,
    /// Where the collector listens.
    pub socket: PathBuf,
    /// Whether to have what the tree uses said too (`usage` lines).
    pub usage: bool,
}

/// The words sent to the collector: what is asked, the process, each folder, each with an
/// empty byte after it, and one more at the end.
fn request(asked: &Asked) -> Vec<u8> {
    let what = if asked.usage { OBSERVE_WITH_USAGE } else { OBSERVE };
    let mut said = what.as_bytes().to_vec();
    said.push(0);
    said.extend(asked.root.to_string().into_bytes());
    said.push(0);
    for folder in &asked.under {
        said.extend(folder.as_os_str().as_bytes());
        said.push(0);
    }
    said.push(0);
    said
}

/// What an asker says once it is watched for, a byte each: that it is alive, and that it
/// wants what the tree has used counted now.
pub const RENEW: u8 = b'r';
pub const COUNT: u8 = b'c';

/// The bytes that pass on each whole line the run wrote on its lease, which are taken from
/// `said`: `{"count":true}` asks for a count, and any other line renews.
fn passed_on(said: &mut Vec<u8>) -> Vec<u8> {
    let whole = said.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
    said.drain(..whole)
        .collect::<Vec<u8>>()
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| match Written::holds(line, b"\"count\"") {
            true => COUNT,
            false => RENEW,
        })
        .collect()
}

/// What has been written to the file, as far as this needs to know: how its first line
/// starts, and its last whole line.
#[derive(Default)]
struct Written {
    first: Option<Vec<u8>>,
    last: Vec<u8>,
    partial: Vec<u8>,
    /// Whether the bytes so far end in the middle of a line.
    mid_line: bool,
}

/// As much of the start of a line as is kept.
const KEPT: usize = 512;

impl Written {
    fn take(&mut self, bytes: &[u8]) {
        for piece in bytes.split_inclusive(|byte| *byte == b'\n') {
            let room = KEPT.saturating_sub(self.partial.len());
            self.partial.extend(&piece[..piece.len().min(room)]);
            self.mid_line = !piece.ends_with(b"\n");
            if !self.mid_line {
                let line = std::mem::take(&mut self.partial);
                if self.first.is_none() {
                    self.first = Some(line.clone());
                }
                self.last = line;
            }
        }
    }

    fn holds(line: &[u8], words: &[u8]) -> bool {
        line.windows(words.len()).any(|part| part == words)
    }

    /// Whether the collector said it watches.
    fn watched(&self) -> bool {
        self.first
            .as_ref()
            .is_some_and(|first| Self::holds(first, b"\"ready\":true"))
    }

    /// Whether the collector said anything of whether it watches.
    fn answered(&self) -> bool {
        self.first.is_some()
    }

    /// Whether the collector said its last line.
    fn said_its_last(&self) -> bool {
        self.last.starts_with(b"{\"kind\":\"observed\"")
    }
}

/// Ask the collector, and write what it answers to the file until it has said its last.
/// `lease` is the pipe the run holds. The error is one that left the file unwritten.
pub fn run(asked: &Asked, lease: impl Read + Send + 'static) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&asked.out)
        .map_err(|error| format!("{}: {error}", asked.out.display()))?;
    let mut write = |bytes: &[u8]| {
        file.write_all(bytes)
            .map_err(|error| format!("{}: {error}", asked.out.display()))
    };
    let not_ready = |why: String| {
        let mut out = vec![];
        line::not_ready(&mut out, &why);
        out
    };
    let mut collector = match UnixStream::connect(&asked.socket) {
        Ok(collector) => collector,
        Err(error) => {
            return write(&not_ready(format!(
                "this machine's collector could not be reached at {}: {error}",
                asked.socket.display()
            )));
        }
    };
    // One that refuses may close before it has heard the whole request, and has then still
    // said why: what it answered is read either way.
    let sent = collector.write_all(&request(asked));
    // The lease: each line renews it, and its end closes it.
    let mut to_collector = collector
        .try_clone()
        .map_err(|error| format!("{}: {error}", asked.socket.display()))?;
    std::thread::spawn(move || {
        let mut lease = lease;
        let mut some = [0u8; 256];
        let mut said = vec![];
        loop {
            match lease.read(&mut some) {
                Ok(0) => break,
                Ok(count) => {
                    said.extend(&some[..count]);
                    let words = passed_on(&mut said);
                    if !words.is_empty() && to_collector.write_all(&words).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = to_collector.shutdown(std::net::Shutdown::Write);
    });
    let mut written = Written::default();
    let mut some = vec![0u8; 1 << 16];
    loop {
        match collector.read(&mut some) {
            Ok(0) => break,
            Ok(count) => {
                write(&some[..count])?;
                written.take(&some[..count]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // The collector is gone. What it left unsaid is said for it.
    let mut out = vec![];
    if written.mid_line {
        out.push(b'\n');
    }
    if !written.answered() {
        let why = match sent {
            Ok(()) => "this machine's collector closed before it answered".to_owned(),
            Err(error) => format!("this machine's collector did not take the request: {error}"),
        };
        line::not_ready(&mut out, &why);
    } else if written.watched() && !written.said_its_last() {
        line::cut_off(&mut out, now_ms(), "died");
    }
    if out.is_empty() { Ok(()) } else { write(&out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_names_the_process_and_each_folder() {
        let asked = Asked {
            root: 41,
            out: "o".into(),
            under: vec!["/scratch".into(), "/cache dir".into()],
            socket: "s".into(),
            usage: false,
        };
        assert_eq!(request(&asked), b"observe\x0041\0/scratch\0/cache dir\0\0");
        let with_usage = Asked { usage: true, ..asked };
        assert_eq!(request(&with_usage), b"observe+usage\x0041\0/scratch\0/cache dir\0\0");
    }

    #[test]
    fn each_whole_line_of_the_lease_is_passed_on_as_what_it_asks() {
        let mut said = b"{\"renew\":true}\n{\"count\":true}\n{\"cou".to_vec();
        assert_eq!(passed_on(&mut said), [RENEW, COUNT]);
        assert!(passed_on(&mut said).is_empty());
        said.extend(b"nt\":true}\n");
        assert_eq!(passed_on(&mut said), [COUNT]);
        assert!(said.is_empty());
    }

    #[test]
    fn what_was_written_is_known_however_it_arrived() {
        let said = b"{\"kind\":\"observer\",\"ready\":true}\n{\"kind\":\"fork\",\"pid\":1}\n{\"kind\":\"observed\",\"ended\":\"lease\"}\n";
        // In one piece, and a byte at a time.
        for size in [said.len(), 1, 7] {
            let mut written = Written::default();
            for piece in said.chunks(size) {
                written.take(piece);
            }
            assert!(
                written.answered() && written.watched() && written.said_its_last(),
                "{size}"
            );
            assert!(!written.mid_line);
        }
        let mut cut = Written::default();
        cut.take(&said[..said.len() - 20]);
        assert!(cut.watched() && !cut.said_its_last() && cut.mid_line);
        let mut refused = Written::default();
        refused.take(b"{\"kind\":\"observer\",\"ready\":false,\"why\":\"no\"}\n");
        assert!(refused.answered() && !refused.watched());
        assert!(!Written::default().answered());
    }
}
