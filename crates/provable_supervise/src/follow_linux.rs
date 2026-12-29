//! Following a command's processes on Linux: all of them descend from its holder
//! (`session_linux`), whatever group or session they are in, until they end.
//!
//! What they use is read from `/proc`, for the command's descendants as they are at each
//! reading. The kernel adds what a process used, and what it waited for used, to whoever
//! waits for it. The holder waits for each process whose parent went without, so once all of
//! them have ended its count holds everything.

use crate::Containment;
use crate::usage::Counts;
use std::fs;
use std::io;
use std::time::Duration;

pub const CONTAINMENT: Containment = Containment::Held;

/// The root of a command's processes is its holder, and no part of the command.
pub const HELD: bool = true;

/// How often the processes are read. A reading opens several files for each, and only the
/// memory held between two is missed.
pub const EVERY: Duration = Duration::from_millis(250);

/// The kernel adds what a child read and wrote to its parent's count, as it does its time.
pub const WAITED_DISK: bool = true;

/// How many ticks of processor time `/proc` counts in a second. It is a constant of what
/// the kernel shows programs, on every architecture Rust's standard library runs on.
pub(crate) const TICKS: f64 = 100.0;

#[derive(Default)]
pub struct Follower {
    root: i32,
}

/// The children of `pid` now.
fn children(pid: i32) -> Vec<i32> {
    let threads = fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten();
    let mut found = vec![];
    for thread in threads {
        let children = fs::read_to_string(thread.path().join("children")).unwrap_or_default();
        found.extend(
            children
                .split_whitespace()
                .filter_map(|child| child.parse::<i32>().ok()),
        );
    }
    found
}

impl Follower {
    pub fn new() -> io::Result<Follower> {
        Ok(Follower::default())
    }

    pub fn watch(&mut self, root: i32) {
        self.root = root;
    }

    pub fn wait(&mut self, timeout: Duration) {
        std::thread::sleep(timeout);
    }

    /// The processes of the command that run now.
    pub fn live(&self) -> Vec<i32> {
        let mut found = self.tree();
        found.retain(|pid| *pid != self.root && runs(*pid));
        found
    }

    /// Whether anything of the command is left: its holder ends when nothing is. A list of
    /// processes made while they start and end could miss one.
    pub fn any_left(&self) -> Option<bool> {
        Some(runs(self.root))
    }

    /// The holder, and every process that descends from it now.
    pub fn tree(&self) -> Vec<i32> {
        let mut found = vec![self.root];
        let mut next = 0;
        while let Some(&pid) = found.get(next) {
            next += 1;
            found.extend(children(pid));
        }
        found
    }

    /// Of no process that ended comes any word: its parent's counts hold what it used.
    pub fn take_ended(&mut self) -> Vec<(i32, Counts)> {
        vec![]
    }
}

/// Whether process `pid` is there and has not ended.
fn runs(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !has_ended(&stat))
}

/// Whether a `stat` line is of a process that has ended and is not reaped.
fn has_ended(stat: &str) -> bool {
    matches!(fields(stat).as_deref(), Some(["Z" | "X", ..]))
}

/// What process `pid` has used, while it runs or has ended and is not reaped.
pub fn read(pid: i32) -> Option<Counts> {
    let of = |file: &str| fs::read_to_string(format!("/proc/{pid}/{file}")).ok();
    let mut counts = times(&of("stat")?)?;
    counts.memory = of("status").map(|status| memory(&status)).unwrap_or(0);
    if let Some(io) = of("io") {
        counts.disk_read = field(&io, "read_bytes").unwrap_or(0);
        counts.disk_written = field(&io, "write_bytes").unwrap_or(0);
    }
    Some(counts)
}

/// The number after `name:`.
pub(crate) fn field(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

/// The fields of a `stat` line after the process and its name. The name, in brackets, may
/// hold anything, a bracket too, so they are counted from the last one that closes.
pub(crate) fn fields(stat: &str) -> Option<Vec<&str>> {
    Some(stat.rsplit_once(')')?.1.split_whitespace().collect())
}

/// The processor time of a `stat` line.
fn times(stat: &str) -> Option<Counts> {
    let fields = fields(stat)?;
    // utime, stime, cutime and cstime are the 14th to the 17th of the line, whose first two
    // are the process and its name.
    let seconds = |at: usize| Some(fields.get(at)?.parse::<u64>().ok()? as f64 / TICKS);
    Some(Counts {
        user: seconds(11)?,
        system: seconds(12)?,
        waited_user: seconds(13)?,
        waited_system: seconds(14)?,
        ..Counts::default()
    })
}

/// The memory a process holds that is no file's: what it allocated, and what it shares.
/// Pages of files it maps can be dropped and read again, and are not counted.
fn memory(status: &str) -> u64 {
    let kilobytes = |name| field(status, name).unwrap_or(0);
    (kilobytes("RssAnon") + kilobytes("RssShmem")) * 1024
}

/// The name of process `pid`, or empty when it has gone.
pub fn name(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm")).map_or_else(|_| String::new(), |name| name.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process's time is found whatever its name holds.
    #[test]
    fn a_stat_line_is_read_past_any_name() {
        let line = "42 (a b) 1 (c)) S 1 42 42 0 -1 4194304 9 8 7 6 150 25 300 50 20 0 1 0 5 0 0";
        let counts = times(line).unwrap();
        assert_eq!(
            (counts.user, counts.system, counts.waited_user, counts.waited_system),
            (1.5, 0.25, 3.0, 0.5)
        );
        assert_eq!(times("42 (cut"), None);
        assert!(!has_ended(line));
        assert!(has_ended("7 (a) S) Z 1 7 0 0 -1 0"));
    }

    #[test]
    fn memory_is_what_is_no_files() {
        let status = "Name:\tx\nVmHWM:\t  900 kB\nRssAnon:\t  100 kB\nRssFile:\t  700 kB\nRssShmem:\t  20 kB\n";
        assert_eq!(memory(status), 120 * 1024);
        assert_eq!(memory("State:\tZ (zombie)\n"), 0);
    }
}
