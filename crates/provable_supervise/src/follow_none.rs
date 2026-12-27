//! Where processes are not yet followed out of their group (everywhere but macOS): the
//! process group is the unit. On Linux, cgroup v2 is the planned way to follow them.
//!
//! What they use is read from `/proc`, for the command's descendants as they are at each
//! reading. A process whose parent goes without waiting for it takes what it used, and what
//! every process it waited for did, out of the command's count: the kernel adds it to
//! whoever waits. A program that confines a command does this each time (bubblewrap ends when
//! the command does, and leaves the process above it). So on Linux this process asks for the
//! orphans of what it starts, and one that is still in the command's group is read, and
//! waited for, here. One that left the group is not known to be this command's, and is not
//! counted.

use crate::Containment;
use crate::usage::Counts;
use rustix::process::{Pid, WaitId, WaitIdOptions, WaitOptions, waitid, waitpid};
use std::fs;
use std::io;
use std::time::Duration;

pub const CONTAINMENT: Containment = Containment::Group;

/// How often the processes are read. A reading opens several files for each, and only the
/// memory held between two is missed.
pub const EVERY: Duration = Duration::from_millis(250);

/// The kernel adds what a child read and wrote to its parent's count, as it does its time.
pub const WAITED_DISK: bool = true;
/// The processes whose end is told are those no parent in the command waited for.
pub const ENDED_UNWAITED: bool = true;

/// How many ticks of processor time `/proc` counts in a second. It is a constant of what
/// the kernel shows programs, on every architecture Rust's standard library runs on.
pub(crate) const TICKS: f64 = 100.0;

#[derive(Default)]
pub struct Follower {
    leader: i32,
    /// The orphans waited for here, as they were when they had ended.
    ended: Vec<(i32, Counts)>,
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
        // Of this whole process, and for as long as it runs: it cannot be asked for one
        // command, and other threads may be running others.
        #[cfg(target_os = "linux")]
        rustix::process::set_child_subreaper(Some(rustix::process::getpid()))?;
        Ok(Follower::default())
    }

    pub fn watch(&mut self, pid: i32) {
        self.leader = pid;
    }

    pub fn wait(&mut self, timeout: Duration) {
        std::thread::sleep(timeout);
        self.collect();
    }

    /// This process's children that are in the command's group and are not the command:
    /// those whose own parent has gone.
    fn orphans(&self) -> Vec<i32> {
        children(std::process::id() as i32)
            .into_iter()
            .filter(|pid| *pid != self.leader && self.leader > 0)
            .filter(|pid| belongs(*pid).is_some_and(|(group, _)| group == self.leader))
            .collect()
    }

    /// Read each orphan that has ended and wait for it, so that it is gone. One in another
    /// session is waited for and not counted, unless that is the session of a command being
    /// run: nothing else here starts a session, so it is no child that another part of this
    /// process waits for.
    fn collect(&mut self) {
        let ended = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        let this = std::process::id() as i32;
        let Some((_, here)) = belongs(this) else { return };
        let orphans = self.orphans();
        for number in children(this) {
            let Some(pid) = Pid::from_raw(number) else { continue };
            let counted = orphans.contains(&number);
            let apart = || {
                belongs(number).is_some_and(|(_, session)| session != here && !crate::session::is_a_commands(session))
            };
            if (counted || apart()) && matches!(waitid(WaitId::Pid(pid), ended), Ok(Some(_))) {
                if counted {
                    self.ended.extend(read(number).map(|counts| (number, counts)));
                }
                let _ = waitpid(Some(pid), WaitOptions::NOHANG);
            }
        }
    }

    pub fn live(&self) -> Vec<i32> {
        vec![]
    }

    /// `leader`, the orphans it left, and every process that descends from them now.
    pub fn tree(&self, leader: i32) -> Vec<i32> {
        let mut found = vec![leader];
        found.extend(self.orphans());
        let mut next = 0;
        while let Some(&pid) = found.get(next) {
            next += 1;
            found.extend(children(pid));
        }
        found
    }

    /// The orphans that have ended. Of any other process no word comes: its parent's counts
    /// hold what it used.
    pub fn take_ended(&mut self) -> Vec<(i32, Counts)> {
        std::mem::take(&mut self.ended)
    }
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

/// The group and the session process `pid` is in. Either is 0 where its first process is
/// outside the process namespace this one is in, as each is for a provable that runs in a
/// confined step: an answer like any other here, where the calls that ask the kernel for
/// them are wrapped by types that hold no 0.
fn belongs(pid: i32) -> Option<(i32, i32)> {
    group_and_session(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn group_and_session(stat: &str) -> Option<(i32, i32)> {
    let fields = fields(stat)?;
    Some((fields.get(2)?.parse().ok()?, fields.get(3)?.parse().ok()?))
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

pub fn name(_pid: i32) -> String {
    String::new()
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
        assert_eq!(group_and_session(line), Some((42, 42)));
        // In a process namespace whose session began outside it.
        assert_eq!(group_and_session("7 (sh) S 1 7 0 0 -1 0"), Some((7, 0)));
    }

    #[test]
    fn memory_is_what_is_no_files() {
        let status = "Name:\tx\nVmHWM:\t  900 kB\nRssAnon:\t  100 kB\nRssFile:\t  700 kB\nRssShmem:\t  20 kB\n";
        assert_eq!(memory(status), 120 * 1024);
        assert_eq!(memory("State:\tZ (zombie)\n"), 0);
    }
}
