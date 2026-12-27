//! One watched run: the kernel's records in, the run's lines out.
//!
//! The rules it keeps:
//! - a path is written whole only when the kernel said it was (its own path of an open
//!   file, or a walk that arrived at the process's root); anything else is written as far
//!   as it is known, with `"resolved":false`;
//! - an open that failed, and a file asked about that was not there, is written with the
//!   file that was asked for, placed when the folder it was asked from is, and said to be
//!   as it was asked (`as_asked`): no link along the name was followed;
//! - records the kernel dropped are a `lost` line, and counted in the last line;
//! - a record that cannot be read is counted as lost too: it is not left out in silence.

use crate::line::{Came, why};
use crate::record::{self, Record};
use crate::{line, path};

pub struct Watch {
    from_ms: i64,
    events: u64,
    lost: u64,
    /// How many records the kernel had dropped when this watch began.
    dropped_before: u64,
    /// When that was last counted.
    counted_ms: i64,
}

/// How a file was opened, from the flags of the open.
fn mode(flags: u32) -> &'static str {
    match flags & 3 {
        0 => "r",
        1 => "w",
        _ => "rw",
    }
}

impl Watch {
    /// A watch that begins now, when the kernel has dropped `dropped` records in all.
    pub fn begin(from_ms: i64, dropped: u64) -> Watch {
        Watch {
            from_ms,
            events: 0,
            lost: 0,
            dropped_before: dropped,
            counted_ms: from_ms,
        }
    }

    /// A process that was in the tree before the watch began.
    pub fn already(&mut self, out: &mut Vec<u8>, at_ms: i64, pid: u32, ppid: u32) {
        self.events += 1;
        line::fork(out, at_ms, pid, ppid);
    }

    /// The line of one record, which happened at `at_ms`.
    pub fn record(&mut self, out: &mut Vec<u8>, at_ms: i64, bytes: &[u8]) {
        let Some(record) = record::read(bytes) else {
            self.lost += 1;
            line::lost(out, at_ms, at_ms, 1);
            return;
        };
        self.events += 1;
        match record.kind {
            record::FORK => line::fork(out, at_ms, record.pid, record.other),
            record::EXEC => line::exec(out, at_ms, record.pid, &program(&record)),
            record::EXIT => line::exit(out, at_ms, record.pid),
            record::OPEN | record::OPEN_UNNAMED => {
                let (path, not_whole) = opened(&record);
                line::open(out, at_ms, record.pid, &path, mode(record.other), Came::Well, not_whole);
            }
            record::OPEN_FAILED | record::OPEN_UNSEEN => {
                let (path, not_whole) = asked_for(&record);
                line::open(
                    out,
                    at_ms,
                    record.pid,
                    &path,
                    mode(record.other),
                    came(&record),
                    not_whole,
                );
            }
            record::LOOK => {
                let (path, not_whole) = opened(&record);
                line::look(out, at_ms, record.pid, &path, Came::Well, not_whole);
            }
            record::LOOK_FAILED | record::LOOK_UNSEEN => {
                let (path, not_whole) = asked_for(&record);
                line::look(out, at_ms, record.pid, &path, came(&record), not_whole);
            }
            _ => {
                self.events -= 1;
                self.lost += 1;
                line::lost(out, at_ms, at_ms, 1);
            }
        }
    }

    /// Say what the kernel dropped, when it has dropped `dropped` records in all as counted
    /// at `at_ms` or later. It was dropped at some time since it was last counted.
    pub fn dropped(&mut self, out: &mut Vec<u8>, at_ms: i64, dropped: u64) {
        let more = dropped.saturating_sub(self.dropped_before);
        if more > 0 {
            self.dropped_before = dropped;
            self.lost += more;
            line::lost(out, self.counted_ms, at_ms, more);
        }
        self.counted_ms = at_ms;
    }

    /// Say that `records` records of the time between the two were not told, because the run
    /// was too far behind in reading.
    pub fn untold(&mut self, out: &mut Vec<u8>, from_ms: i64, to_ms: i64, records: u64) {
        self.lost += records;
        line::lost(out, from_ms, to_ms, records);
    }

    /// The last line, with why the watch ended.
    pub fn end(&self, out: &mut Vec<u8>, to_ms: i64, ended: &str) {
        line::observed(out, self.from_ms, to_ms, self.events, self.lost, ended);
    }
}

/// The program a process now runs: the file the kernel opened for it when its path is
/// whole, and otherwise the name the process gave.
fn program(record: &Record<'_>) -> Vec<u8> {
    if record.whole() {
        path::from_walk(record.walk)
    } else if record.name.first() == Some(&b'/') {
        path::clean(record.name)
    } else {
        record.name.to_vec()
    }
}

/// The path of a file that was opened or found, and why it is not whole when it is not.
fn opened(record: &Record<'_>) -> (Vec<u8>, Option<&'static str>) {
    if !record.name.is_empty() {
        // The kernel's own path. One that does not start at the root is of something that
        // has no place under it (a pipe).
        let not_whole = if record.name[0] != b'/' {
            Some(why::NO_PLACE)
        } else if record.elsewhere() {
            Some(why::OTHER_MOUNTS)
        } else if record.whole() {
            None
        } else {
            Some(why::WALK_CUT)
        };
        return (record.name.to_vec(), not_whole);
    }
    let walked = path::from_walk(record.walk);
    if record.elsewhere() {
        // Its name among the mounts it is in.
        return (walked, Some(why::OTHER_MOUNTS));
    }
    if record.whole() {
        return (walked, None);
    }
    // A walk that did not arrive: the names it passed, which start nowhere.
    (walked[1..].to_vec(), Some(why::WALK_CUT))
}

/// How what is written by the name it was asked for came out.
fn came(record: &Record<'_>) -> Came {
    match record.kind {
        record::OPEN_UNSEEN | record::LOOK_UNSEEN => Came::Unseen,
        _ => Came::Failed(record.result.checked_neg().unwrap_or(0)),
    }
}

/// The file that was asked for and not opened or not found, and why its path is not whole
/// when it is not.
fn asked_for(record: &Record<'_>) -> (Vec<u8>, Option<&'static str>) {
    match record.name.first() {
        None => (vec![], Some(why::NO_NAME)),
        Some(b'/') => (path::clean(record.name), None),
        Some(_) if record.whole() => (path::under(&path::from_walk(record.walk), record.name), None),
        Some(_) => (record.name.to_vec(), Some(why::FOLDER_UNKNOWN)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn sent(kind: u32, pid: u32, other: u32, result: i32, flags: u32, name: &[u8], walk: &[u8]) -> Vec<u8> {
        record::write(&Record {
            ktime_ns: 0,
            kind,
            pid,
            other,
            result,
            flags,
            watches: 1,
            name,
            walk,
        })
    }

    fn lines(out: &[u8]) -> Vec<Value> {
        std::str::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_run_is_written_as_its_lines() {
        let mut watch = Watch::begin(90, 0);
        let mut out = vec![];
        watch.already(&mut out, 90, 8, 7);
        for (at_ms, bytes) in [
            (100, sent(record::FORK, 10, 7, 0, 0, b"", b"")),
            // The file the kernel opened for the program, not the name it was asked by.
            (
                101,
                sent(
                    record::EXEC,
                    10,
                    0,
                    0,
                    record::WHOLE,
                    b"./tool",
                    b"tool\0bin\0abc\0store\0nix\0",
                ),
            ),
            // No file was walked: the name as it was given.
            (102, sent(record::EXEC, 10, 0, 0, 0, b"/bin/../bin/sh", b"")),
            (103, sent(record::OPEN, 10, 0, 0, record::WHOLE, b"/etc/hosts", b"")),
            (104, sent(record::OPEN, 10, 1, 0, record::WHOLE, b"/scratch/out", b"")),
            (105, sent(record::OPEN, 10, 2, 0, record::WHOLE, b"/scratch/both", b"")),
            (106, sent(record::EXIT, 10, 0, 0, 0, b"", b"")),
        ] {
            watch.record(&mut out, at_ms, &bytes);
        }
        watch.end(&mut out, 110, "lease");
        assert_eq!(
            lines(&out),
            [
                json!({"kind":"fork","at_ms":90,"pid":8,"ppid":7}),
                json!({"kind":"fork","at_ms":100,"pid":10,"ppid":7}),
                json!({"kind":"exec","at_ms":101,"pid":10,"path":"/nix/store/abc/bin/tool"}),
                json!({"kind":"exec","at_ms":102,"pid":10,"path":"/bin/sh"}),
                json!({"kind":"open","at_ms":103,"pid":10,"path":"/etc/hosts","mode":"r"}),
                json!({"kind":"open","at_ms":104,"pid":10,"path":"/scratch/out","mode":"w"}),
                json!({"kind":"open","at_ms":105,"pid":10,"path":"/scratch/both","mode":"rw"}),
                json!({"kind":"exit","at_ms":106,"pid":10}),
                json!({"kind":"observed","from_ms":90,"to_ms":110,"events":8,"lost":0,"ended":"lease"}),
            ]
        );
    }

    #[test]
    fn a_path_is_whole_only_when_the_kernel_said_so() {
        let mut watch = Watch::begin(0, 0);
        let mut out = vec![];
        for bytes in [
            // The kernel's path of something with no place under the root.
            sent(record::OPEN, 10, 0, 0, record::WHOLE, b"pipe:[41]", b""),
            // The kernel gave no path, and the walk arrived at the root.
            sent(record::OPEN, 10, 0, 0, record::WHOLE, b"", b"hosts\0etc\0"),
            // The walk did not arrive.
            sent(record::OPEN, 10, 0, 0, 0, b"", b"deep\0deeper\0"),
            // A file among another's mounts: the kernel's path of it is its name there.
            sent(record::OPEN, 10, 2, 0, record::ELSEWHERE, b"/proc/41/uid_map", b""),
            // Asked about and found, and asked about and not there.
            sent(record::LOOK, 10, 0, 0, record::WHOLE, b"", b"passwd\0etc\0"),
            sent(record::LOOK, 10, 0, 0, record::ELSEWHERE, b"", b"fd\x0041\0proc\0"),
            sent(
                record::LOOK_FAILED,
                10,
                0,
                -2,
                record::WHOLE,
                b"gone",
                b"unit\0scratch\0",
            ),
        ] {
            watch.record(&mut out, 5, &bytes);
        }
        assert_eq!(
            lines(&out),
            [
                json!({"kind":"open","at_ms":5,"pid":10,"path":"pipe:[41]","mode":"r","resolved":false,"why":"no_place"}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"/etc/hosts","mode":"r"}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"deeper/deep","mode":"r","resolved":false,"why":"walk_cut"}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"/proc/41/uid_map","mode":"rw","resolved":false,"why":"other_mounts"}),
                json!({"kind":"look","at_ms":5,"pid":10,"path":"/etc/passwd"}),
                json!({"kind":"look","at_ms":5,"pid":10,"path":"/proc/41/fd","resolved":false,"why":"other_mounts"}),
                json!({"kind":"look","at_ms":5,"pid":10,"path":"/scratch/unit/gone","ok":false,"errno":2,"as_asked":true}),
            ]
        );
    }

    #[test]
    fn an_open_that_failed_is_written_with_the_file_asked_for() {
        let mut watch = Watch::begin(0, 0);
        let mut out = vec![];
        for bytes in [
            sent(record::OPEN_FAILED, 10, 0, -2, 0, b"/etc//absent", b""),
            // Asked for from a folder that was walked to the root.
            sent(
                record::OPEN_FAILED,
                10,
                1,
                -13,
                record::WHOLE,
                b"../rel/name",
                b"unit\0scratch\0",
            ),
            // Asked for from a folder that could not be told.
            sent(record::OPEN_FAILED, 10, 0, -2, 0, b"rel/name", b"somewhere\0"),
            // No name could be read.
            sent(record::OPEN_FAILED, 10, 0, -2, 0, b"", b""),
            // How it came out was not seen: it may be there, and may not.
            sent(record::OPEN_UNSEEN, 10, 2, 0, 0, b"/etc/either", b""),
            sent(record::LOOK_UNSEEN, 10, 0, 0, record::WHOLE, b"name", b"scratch\0"),
        ] {
            watch.record(&mut out, 5, &bytes);
        }
        assert_eq!(
            lines(&out),
            [
                json!({"kind":"open","at_ms":5,"pid":10,"path":"/etc/absent","mode":"r","ok":false,"errno":2,"as_asked":true}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"/scratch/rel/name","mode":"w","ok":false,"errno":13,"as_asked":true}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"rel/name","mode":"r","ok":false,"errno":2,"resolved":false,"why":"folder_unknown"}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"","mode":"r","ok":false,"errno":2,"resolved":false,"why":"no_name"}),
                json!({"kind":"open","at_ms":5,"pid":10,"path":"/etc/either","mode":"rw","as_asked":true}),
                json!({"kind":"look","at_ms":5,"pid":10,"path":"/scratch/name","as_asked":true}),
            ]
        );
    }

    #[test]
    fn what_was_dropped_or_could_not_be_read_is_said_and_counted() {
        // The kernel had dropped 5 records before this watch: those are not this watch's.
        let mut watch = Watch::begin(0, 5);
        let mut out = vec![];
        watch.dropped(&mut out, 1, 5);
        watch.dropped(&mut out, 2, 9);
        watch.dropped(&mut out, 3, 9);
        watch.record(&mut out, 4, b"short");
        watch.record(&mut out, 5, &sent(99, 10, 0, 0, 0, b"", b""));
        watch.end(&mut out, 6, "backstop");
        assert_eq!(
            lines(&out),
            [
                // At some time since the count before it.
                json!({"kind":"lost","from_ms":1,"at_ms":2,"records":4}),
                json!({"kind":"lost","from_ms":4,"at_ms":4,"records":1}),
                json!({"kind":"lost","from_ms":5,"at_ms":5,"records":1}),
                json!({"kind":"observed","from_ms":0,"to_ms":6,"events":0,"lost":6,"ended":"backstop"}),
            ]
        );
    }
}
