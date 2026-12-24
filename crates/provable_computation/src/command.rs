//! One command of a step, run to its end and watched: its output and its standard error go to
//! the step's log, what it sends on its channel is recorded among the step's events, and how
//! long it was silent, what it used and what it wrote to its standard error are measured. A
//! check's command and a deployment's are both run here.

use crate::detached::{self, Job};
use crate::events::Follow;
use crate::stderr::{self, Wrote};
use crate::usage::History;
use provable_supervise::{Limits, Supervision, run_telling};
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// Whose command it is, and how it is run.
pub struct Watched<'a> {
    pub run_dir: &'a Path,
    pub step: &'a str,
    /// The step's log, which is there and open to add to.
    pub log_path: &'a Path,
    pub log: File,
    /// It is predicted to write nothing to its standard error: it is given a pipe for it, and
    /// what comes through is copied to the log and counted.
    pub silent: bool,
    /// The following of its channel, begun; all it sends is recorded before this returns.
    pub following: Option<Follow>,
    /// Started by the machine's service manager as this job, and not as `command`: the
    /// manager writes its output and its standard error to the log itself.
    pub detached: Option<Job<'a>>,
    pub limits: Limits,
    pub interrupted: &'a AtomicBool,
}

/// What was seen of a command.
pub struct Seen {
    /// How it ended, or why it could not be started.
    pub supervised: io::Result<Supervision>,
    /// The longest it went without adding to its log, in seconds.
    pub quiet: f64,
    /// What it wrote to its standard error, when that was watched and it wrote any.
    pub wrote: Option<Wrote>,
}

/// Run `command` to its end. The error is why its output could not be taken, so that it was
/// never started.
pub fn run(mut command: Command, how: Watched) -> io::Result<Seen> {
    let mut copying = None;
    if how.detached.is_none() {
        command.stdout(how.log.try_clone()?);
        if how.silent {
            let (pipe, copy) = stderr::copy(how.log)?;
            command.stderr(pipe);
            copying = Some(copy);
        } else {
            command.stderr(how.log);
        }
    }
    let watching = Quiet::watch(how.log_path);
    let mut history = History::begin(how.run_dir, how.step);
    let mut told = |used: &_| history.told(used);
    let supervised = match &how.detached {
        None => run_telling(command, how.limits, how.interrupted, &mut told),
        Some(job) => {
            // Not started, and nothing of it is left open.
            drop(command);
            detached::run(job, how.limits, how.interrupted, &mut told)
        }
    };
    if let Some(following) = how.following {
        following.finish();
    }
    Ok(Seen {
        supervised,
        quiet: watching.longest(),
        wrote: copying.and_then(stderr::Copy::finish),
    })
}

/// The longest a command goes without adding to its log, measured while it runs: the log's
/// size is looked at a few times a second, by its metadata, and never read. The command is
/// given the file itself, so this is the only place its silences can be timed.
pub struct Quiet {
    stop: std::sync::mpsc::Sender<()>,
    watcher: std::thread::JoinHandle<Duration>,
}

impl Quiet {
    /// How often the log's size is looked at.
    const EVERY: Duration = Duration::from_millis(250);

    pub fn watch(log: &Path) -> Quiet {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let log = log.to_path_buf();
        let watcher = std::thread::spawn(move || {
            let size = || fs::metadata(&log).map(|meta| meta.len()).unwrap_or(0);
            let (mut held, mut since, mut longest) = (size(), Instant::now(), Duration::ZERO);
            loop {
                // Told to stop, or whoever would tell is gone: the last stretch counts too.
                let over = !matches!(
                    stopped.recv_timeout(Self::EVERY),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                );
                let now = size();
                if now != held || over {
                    longest = longest.max(since.elapsed());
                    (held, since) = (now, Instant::now());
                }
                if over {
                    return longest;
                }
            }
        });
        Quiet { stop, watcher }
    }

    /// Stop watching: the longest stretch, in seconds.
    pub fn longest(self) -> f64 {
        let _ = self.stop.send(());
        self.watcher.join().map(|longest| longest.as_secs_f64()).unwrap_or(0.0)
    }
}
