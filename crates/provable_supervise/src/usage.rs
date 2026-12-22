//! What a command's processes used of the machine: processor time, memory, disk, energy.
//!
//! It is read with no privilege, from what the system lets a user see of their own
//! processes. Two things are exact. The system adds a process's processor time to its
//! parent's when the parent waits for it, so the command itself, read once it has ended and
//! before it is reaped, holds the time of every process that was waited for below it. On
//! Linux the same is so of what was read from and written to disk, and a process whose
//! parent went without waiting for it is waited for here, and added.
//!
//! The rest is of the processes that were read: each at every reading while it runs, and,
//! where the system says that a process ended (macOS), once more then. One that came and
//! went between is missed, and [`Usage::covered`] says how much that is: the part of the
//! exact processor time that belongs to processes that were read.

use crate::follow::{self, Follower};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::{Duration, Instant};

/// What one process has used, as the system says it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Counts {
    /// Its own processor time, in seconds.
    pub user: f64,
    pub system: f64,
    /// That of the children it has waited for, and of theirs.
    pub waited_user: f64,
    pub waited_system: f64,
    /// What it holds now, in bytes. None once it has ended.
    pub memory: u64,
    pub disk_read: u64,
    pub disk_written: u64,
    pub energy: Option<f64>,
}

impl Counts {
    fn own(&self) -> f64 {
        self.user + self.system
    }
}

/// What a command and the processes it started have used so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Processor time in user code and in the system for it: of the command and of every
    /// process waited for below it.
    pub user_seconds: f64,
    pub system_seconds: f64,
    /// The memory the processes held at the newest reading, added up.
    pub memory_bytes: u64,
    /// The most they held at any one reading.
    pub memory_peak_bytes: u64,
    /// What the disk was asked for, and not what was found in the system's cache.
    pub disk_read_bytes: u64,
    pub disk_written_bytes: u64,
    /// The processor's energy, where the system says it (macOS).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub energy_joules: Option<f64>,
    /// Whether the command was read once it had ended, so that its time is all of it. False
    /// while it runs, and for one whose exit another program took first.
    pub whole: bool,
    /// How many processes were read.
    pub processes: usize,
    /// The part of the processor time, from 0 to 1, that belongs to processes that were
    /// read: what the counts that no parent adds up are of. Absent where nothing is missed
    /// by a process ending between two readings.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub covered: Option<f64>,
}

/// Reads what a process and its descendants use, while they run.
pub struct Meter {
    pub(crate) follower: Follower,
    leader: i32,
    /// Each process read, as it was last.
    seen: BTreeMap<i32, Counts>,
    /// Those that ran at the newest reading.
    running: BTreeSet<i32>,
    /// Those that ended and that no process of the command's waited for: what they used is
    /// in no other's count.
    unwaited: BTreeSet<i32>,
    used: Usage,
    read: Option<Instant>,
}

impl Meter {
    /// Follow `leader`, a process of this user's, and what descends from it.
    pub fn of(leader: i32) -> io::Result<Meter> {
        let mut meter = Meter::ready()?;
        meter.follow(leader);
        Ok(meter)
    }

    /// Made before the command starts, so that failing to is known before anything runs.
    pub(crate) fn ready() -> io::Result<Meter> {
        Ok(Meter {
            follower: Follower::new()?,
            leader: 0,
            seen: BTreeMap::new(),
            running: BTreeSet::new(),
            unwaited: BTreeSet::new(),
            used: Usage::default(),
            read: None,
        })
    }

    pub(crate) fn follow(&mut self, leader: i32) {
        self.leader = leader;
        self.follower.watch(leader);
    }

    /// Wait up to `timeout` for something to happen to a process, and read them all when a
    /// reading is due. Whether one was made.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        self.follower.wait(timeout);
        let due = self.read.is_none_or(|last| last.elapsed() >= follow::EVERY);
        if due {
            self.reading();
        }
        due
    }

    /// Read every process now.
    fn reading(&mut self) {
        self.read = Some(Instant::now());
        for (pid, counts) in self.follower.take_ended() {
            self.seen.insert(pid, counts);
            if pid == self.leader {
                self.used.whole = true;
            } else if follow::ENDED_UNWAITED {
                self.unwaited.insert(pid);
            }
        }
        self.running.clear();
        let mut memory = 0;
        for pid in self.follower.tree(self.leader) {
            // Once it has ended and is reaped, its number may be another process's.
            if pid == self.leader && self.used.whole {
                continue;
            }
            if let Some(counts) = follow::read(pid) {
                memory += counts.memory;
                self.seen.insert(pid, counts);
                self.running.insert(pid);
            }
        }
        self.used.memory_bytes = memory;
        self.add_up();
    }

    /// Take what is known of processes that have just ended, the last time this is asked.
    pub fn finish(&mut self) {
        self.follower.wait(Duration::ZERO);
        self.reading();
    }

    /// Read the command itself, which has ended and is not reaped yet: what it says now is
    /// the last there is, and holds what every child it waited for used.
    pub(crate) fn last_of_leader(&mut self) {
        if let Some(counts) = follow::read(self.leader) {
            self.seen.insert(self.leader, counts);
            self.used.whole = true;
        }
        self.settle();
    }

    /// Read what is left once the command has ended, and say its time as it then is.
    pub(crate) fn settle(&mut self) {
        self.reading();
        // Exactly that, and not the most of what was added up before: a child that ended
        // while the others were read may have been counted beside its parent. But never less
        // than the processes read used themselves, each by its own count: one that no other
        // waited for is in no other's.
        if self.used.whole {
            let (user, system, _, _) = self.sums();
            let own = |of: fn(&Counts) -> f64| self.seen.values().map(of).sum::<f64>();
            self.used.user_seconds = user.max(own(|counts| counts.user));
            self.used.system_seconds = system.max(own(|counts| counts.system));
        }
    }

    /// The time and disk counts of the processes that run, of those that ended unwaited for,
    /// and of the command itself.
    fn sums(&self) -> (f64, f64, u64, u64) {
        let leader = self.used.whole.then_some(&self.leader);
        let (mut user, mut system, mut read, mut written) = (0.0, 0.0, 0, 0);
        let each = self.running.iter().chain(&self.unwaited).chain(leader);
        for counts in each.filter_map(|pid| self.seen.get(pid)) {
            user += counts.user + counts.waited_user;
            system += counts.system + counts.waited_system;
            read += counts.disk_read;
            written += counts.disk_written;
        }
        (user, system, read, written)
    }

    /// What has been used, from what was read. A count never goes back: a process that ended
    /// and was not waited for takes its time out of the tree, and it was used all the same.
    fn add_up(&mut self) {
        let (user, system, read, written) = self.sums();
        let used = &mut self.used;
        used.user_seconds = used.user_seconds.max(user);
        used.system_seconds = used.system_seconds.max(system);
        used.memory_peak_bytes = used.memory_peak_bytes.max(used.memory_bytes);
        used.processes = self.seen.len();
        if follow::WAITED_DISK {
            used.disk_read_bytes = used.disk_read_bytes.max(read);
            used.disk_written_bytes = used.disk_written_bytes.max(written);
        } else {
            let all = |of: fn(&Counts) -> u64| self.seen.values().map(of).sum();
            used.disk_read_bytes = used.disk_read_bytes.max(all(|counts| counts.disk_read));
            used.disk_written_bytes = used.disk_written_bytes.max(all(|counts| counts.disk_written));
            let seconds = used.user_seconds + used.system_seconds;
            let own: f64 = self.seen.values().map(Counts::own).sum();
            used.covered = Some(if seconds > 0.0 { (own / seconds).min(1.0) } else { 1.0 });
        }
        used.energy_joules = self
            .seen
            .values()
            .filter_map(|counts| counts.energy)
            .fold(None, |sum, one| Some(sum.unwrap_or(0.0) + one));
    }

    /// What has been used so far, or nothing when no process could be read.
    pub fn usage(&self) -> Option<Usage> {
        (!self.seen.is_empty()).then(|| self.used.clone())
    }
}
