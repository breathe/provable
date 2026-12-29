//! Commands and all they start, stopped and proven gone.
//!
//! [`run`] starts a command as the leader of a new session, which has no terminal, and so of
//! a new process group, and waits for it, until it exits, a timeout passes or an interrupt
//! flag is raised. Every run ends by stopping what the command started: `SIGTERM`, a grace
//! period, then `SIGKILL`, until none of it is left. A command that exits and leaves
//! processes behind (strays) has them stopped the same way, in its group or not.
//!
//! On Linux a process of provable's own, the holder, is above the command, and every process
//! the command starts descends from it until that process ends: see `session_linux`. On macOS
//! the group is stopped whole, and every process seen descending from the command is followed
//! with kqueue. A process that forks and exits before it is seen can leave a child unseen
//! there: see `follow_macos`. [`Supervision::containment`] says which held a run.
//!
//! None of that happens when the process that called [`run`] is killed. A [`Guard`] beside
//! the command then stops it ([`stop_left`]), and the command itself holds what it was lent
//! ([`lend`]) for as long as any of it runs.
//!
//! [`git`] is Git, as every part of provable runs it.

#[cfg(target_os = "macos")]
#[path = "follow_macos.rs"]
mod follow;
#[cfg(target_os = "linux")]
#[path = "follow_linux.rs"]
mod follow;

pub mod git;
mod guard;
mod machine;
mod processor;
#[cfg(target_os = "linux")]
#[path = "session_linux.rs"]
mod session;
#[cfg(target_os = "macos")]
#[path = "session_macos.rs"]
mod session;
mod usage;

pub use guard::{Guard, Left, left, lend};
pub use processor::{processor, system_version};
pub use usage::Meter;

use provable_steps::output::{MachineActivity, Usage};
use rustix::process::{Pid, Signal, getpgid, kill_process, kill_process_group, test_kill_process_group};
use serde::Serialize;
use session::Session;
use std::collections::BTreeMap;
use std::io;
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a run may take, and how long its processes get between `SIGTERM` and `SIGKILL`.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub timeout: Option<Duration>,
    pub grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            timeout: None,
            grace: Duration::from_secs(5),
        }
    }
}

/// Why the command was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The leader exited; whatever it left was stopped.
    Exited,
    TimedOut,
    Interrupted,
}

/// What held a run's processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Containment {
    /// A process above the command, from which all it started descends until it ends.
    Held,
    /// The group, and every process seen descending from the command, in it or not. A
    /// process that forks and exits before it is seen can leave a child unseen.
    Followed,
    /// The machine's service manager, which started the command as a job of its own and
    /// stops the job's processes when the job is removed.
    ServiceManager,
}

/// A process that had left the group and was still running when the run was stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outside {
    pub pid: i32,
    pub name: String,
}

/// How a supervised run ended.
#[derive(Debug, Clone, Serialize)]
pub struct Supervision {
    /// The process group, which is the leader's process id.
    pub group: i32,
    pub containment: Containment,
    pub reason: Reason,
    /// The leader's exit, once reaped. Unset only if it could not be reaped.
    #[serde(skip)]
    pub status: Option<ExitStatus>,
    /// Whether processes were left after the leader exited, in the group or outside it.
    pub strays: bool,
    /// Processes outside the group that were stopped with it.
    pub outside: Vec<Outside>,
    /// The signals sent, in order: `TERM`, `KILL`.
    pub signals: Vec<&'static str>,
    /// What the command and the processes below it used, or nothing when none could be read.
    #[serde(skip)]
    pub usage: Option<Usage>,
    /// How busy the whole machine was meanwhile, where the system says that.
    #[serde(skip)]
    pub activity: Option<MachineActivity>,
    /// Whether nothing the command started is left: on Linux its holder said so, by ending;
    /// on macOS no process is left in the group, nor any followed one.
    pub gone: bool,
}

/// A flag raised by `SIGINT`, `SIGTERM` or `SIGHUP` to this process, for [`run`] to watch.
/// The signals no longer end this process: it stops its children and ends itself.
pub fn interrupt_flag() -> io::Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    for signal in [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGHUP,
    ] {
        signal_hook::flag::register(signal, Arc::clone(&flag))?;
    }
    Ok(flag)
}

const POLL: Duration = Duration::from_millis(20);
/// How long processes may take to be gone after `SIGKILL`.
const KILL_WAIT: Duration = Duration::from_secs(5);

/// Start `command` as the leader of a new session and process group, wait as [`Limits`] and
/// `interrupted` allow, then stop all it started and report how it ended. The error is why it
/// never started.
pub fn run(command: Command, limits: Limits, interrupted: &AtomicBool) -> io::Result<Supervision> {
    run_telling(command, limits, interrupted, &mut |_| ())
}

/// The same, telling `told` what the command and its processes have used, at each reading
/// made while it runs (`follow::EVERY`).
pub fn run_telling(
    mut command: Command,
    limits: Limits,
    interrupted: &AtomicBool,
    told: &mut dyn FnMut(&Usage),
) -> io::Result<Supervision> {
    let mut meter = Meter::ready()?;
    let mut session = Session::start(&mut command)?;
    let group = session.leader();
    meter.follow(session.root());
    let mut tracked = Tracked {
        meter,
        group: Some(group),
        outside: BTreeMap::new(),
    };
    let started = Instant::now();
    let reason = loop {
        if session.ended(&mut tracked.meter)? {
            break Reason::Exited;
        }
        if interrupted.load(Ordering::SeqCst) {
            break Reason::Interrupted;
        }
        if limits.timeout.is_some_and(|t| started.elapsed() >= t) {
            break Reason::TimedOut;
        }
        if tracked.meter.wait(POLL)
            && let Some(usage) = tracked.meter.usage()
        {
            told(&usage);
        }
    };
    let strays = reason == Reason::Exited && tracked.remaining();
    // The leader must be reaped: until then it is a zombie, still in the group.
    let (signals, gone) = stop(&mut tracked, limits.grace, &mut |tracked| {
        let _ = session.ended(&mut tracked.meter);
    });
    let status = session.status();
    // A holder that was killed ended with no word of what it held.
    let gone = session.close(&mut tracked.meter) && gone;
    // What the leader left was still ending when the leader was read.
    tracked.meter.settle();
    Ok(Supervision {
        group,
        containment: follow::CONTAINMENT,
        reason,
        status,
        strays,
        usage: tracked.meter.usage(),
        activity: tracked.meter.activity(),
        outside: tracked
            .outside
            .into_iter()
            .map(|(pid, name)| Outside { pid, name })
            .collect(),
        signals,
        gone,
    })
}

/// Whether any process is in `group`. A group whose leader is unreaped counts as alive.
fn alive(group: i32) -> bool {
    let pid = Pid::from_raw(group).expect("a process id is positive");
    // ESRCH: no process has this group. EPERM would mean one exists that we may not signal.
    !matches!(test_kill_process_group(pid), Err(rustix::io::Errno::SRCH))
}

/// The command's processes, its group where that is known, and those found outside it.
struct Tracked {
    meter: Meter,
    group: Option<i32>,
    outside: BTreeMap<i32, String>,
}

impl Tracked {
    /// The followed processes still running outside the group, each named once found.
    fn outside_live(&mut self) -> Vec<i32> {
        let mut found = vec![];
        for pid in self.meter.follower.live() {
            let Some(raw) = Pid::from_raw(pid) else { continue };
            match getpgid(Some(raw)) {
                Ok(group) if Some(group.as_raw_nonzero().get()) == self.group => {}
                Err(rustix::io::Errno::SRCH) => {}
                _ => {
                    self.outside.entry(pid).or_insert_with(|| follow::name(pid));
                    found.push(pid);
                }
            }
        }
        found
    }

    /// Whether anything is left: what the holder says, or else the group, or a followed
    /// process outside it.
    /// What has ended is taken first: a process that is waited for here is in the group until
    /// it is.
    fn remaining(&mut self) -> bool {
        self.meter.follower.wait(Duration::ZERO);
        let by_what_is_seen =
            |tracked: &mut Tracked| tracked.group.is_some_and(alive) || !tracked.outside_live().is_empty();
        self.meter.follower.any_left().unwrap_or_else(|| by_what_is_seen(self))
    }

    /// Send `signal` to the group and to each followed process outside it; whether any was
    /// sent. Exits are taken first, so a process that has gone is not signalled.
    fn signal(&mut self, signal: Signal) -> bool {
        self.meter.follower.wait(Duration::ZERO);
        let group = self.group.filter(|group| alive(*group)).and_then(Pid::from_raw);
        let mut sent = group.is_some_and(|group| kill_process_group(group, signal).is_ok());
        for pid in self.outside_live() {
            let pid = Pid::from_raw(pid).expect("a live process id is positive");
            sent |= kill_process(pid, signal).is_ok();
        }
        sent
    }
}

/// Stop all of the command whose root is `root`, which is not this process's child: for a
/// [`Guard`], once whoever ran the command is gone. The signals sent, and whether all of it
/// was seen to end.
pub fn stop_left(root: i32, grace: Duration) -> io::Result<(Vec<&'static str>, bool)> {
    let mut tracked = Tracked {
        meter: Meter::ready()?,
        group: (!follow::HELD).then_some(root),
        outside: BTreeMap::new(),
    };
    tracked.meter.follow(root);
    Ok(stop(&mut tracked, grace, &mut |_| ()))
}

/// Stop what `tracked` holds: `SIGTERM`, up to `grace`, then `SIGKILL`. `reap` takes the
/// leader's exit when it is this process's to take.
fn stop(tracked: &mut Tracked, grace: Duration, reap: &mut dyn FnMut(&mut Tracked)) -> (Vec<&'static str>, bool) {
    let mut signals = vec![];
    // `killing`: one that was started while the others were killed is killed at the next look.
    let mut wait_gone = |tracked: &mut Tracked, limit: Duration, killing: bool| {
        let started = Instant::now();
        loop {
            reap(tracked);
            if !tracked.remaining() {
                return true;
            }
            if started.elapsed() >= limit {
                return false;
            }
            tracked.meter.wait(POLL);
            if killing {
                tracked.signal(Signal::KILL);
            }
        }
    };
    if !tracked.remaining() {
        return (signals, true);
    }
    if tracked.signal(Signal::TERM) {
        signals.push("TERM");
    }
    if wait_gone(tracked, grace, false) {
        return (signals, true);
    }
    if tracked.signal(Signal::KILL) {
        signals.push("KILL");
    }
    let gone = wait_gone(tracked, KILL_WAIT, true);
    (signals, gone)
}

#[cfg(test)]
mod tests;
