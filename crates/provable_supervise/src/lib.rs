//! Children as process groups, stopped and proven gone.
//!
//! [`run`] starts a command as the leader of a new process group and waits for it, until it
//! exits, a timeout passes or an interrupt flag is raised. Every run ends by stopping the
//! group: `SIGTERM`, a grace period, then `SIGKILL`, until the system reports no process left
//! in it. A command that exits and leaves processes behind in its group (strays) has them
//! stopped the same way. A process that leaves the group (`setsid`) is not followed.

use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use serde::Serialize;
use std::io;
use std::process::{Child, Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a run may take and how long a group gets between `SIGTERM` and `SIGKILL`.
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

/// Why the group was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The leader exited; whatever it left in the group was stopped.
    Exited,
    TimedOut,
    Interrupted,
}

/// How a supervised run ended.
#[derive(Debug, Clone, Serialize)]
pub struct Supervision {
    /// The process group, which is the leader's process id.
    pub group: i32,
    pub reason: Reason,
    /// The leader's exit, once reaped. Unset only if it could not be reaped.
    #[serde(skip)]
    pub status: Option<ExitStatus>,
    /// Whether processes were left in the group after the leader exited.
    pub strays: bool,
    /// The signals sent to the group, in order: `TERM`, `KILL`.
    pub signals: Vec<&'static str>,
    /// Whether the system reported no process left in the group.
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
/// How long a group may take to be reported gone after `SIGKILL`.
const KILL_WAIT: Duration = Duration::from_secs(5);

/// Start `command` as the leader of a new process group, wait as [`Limits`] and `interrupted`
/// allow, then stop the group and report how it ended. The error is why it never started.
pub fn run(mut command: Command, limits: Limits, interrupted: &AtomicBool) -> io::Result<Supervision> {
    use std::os::unix::process::CommandExt;
    let mut child = command.process_group(0).spawn()?;
    let group = i32::try_from(child.id()).expect("a process id fits an i32");
    let started = Instant::now();
    let mut status = None;
    let reason = loop {
        if let Some(exited) = child.try_wait()? {
            status = Some(exited);
            break Reason::Exited;
        }
        if interrupted.load(Ordering::SeqCst) {
            break Reason::Interrupted;
        }
        if limits.timeout.is_some_and(|t| started.elapsed() >= t) {
            break Reason::TimedOut;
        }
        std::thread::sleep(POLL);
    };
    let strays = reason == Reason::Exited && alive(group);
    let (signals, gone) = stop(&mut child, &mut status, group, limits.grace);
    Ok(Supervision {
        group,
        reason,
        status,
        strays,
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

/// Stop `group` and reap its leader: `SIGTERM`, up to `grace`, then `SIGKILL`.
fn stop(child: &mut Child, status: &mut Option<ExitStatus>, group: i32, grace: Duration) -> (Vec<&'static str>, bool) {
    let pid = Pid::from_raw(group).expect("a process id is positive");
    let mut signals = vec![];
    let wait_gone = |child: &mut Child, status: &mut Option<ExitStatus>, limit: Duration| {
        let started = Instant::now();
        loop {
            // The leader must be reaped: until then it is a zombie, still in the group.
            if status.is_none()
                && let Ok(Some(exited)) = child.try_wait()
            {
                *status = Some(exited);
            }
            if !alive(group) {
                return true;
            }
            if started.elapsed() >= limit {
                return false;
            }
            std::thread::sleep(POLL);
        }
    };
    if !alive(group) {
        return (signals, true);
    }
    if kill_process_group(pid, Signal::TERM).is_ok() {
        signals.push("TERM");
    }
    if wait_gone(child, status, grace) {
        return (signals, true);
    }
    if kill_process_group(pid, Signal::KILL).is_ok() {
        signals.push("KILL");
    }
    let gone = wait_gone(child, status, KILL_WAIT);
    (signals, gone)
}

#[cfg(test)]
mod tests;
