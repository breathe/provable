//! One command of a step, run to its end and watched: its output and its standard error go to
//! the step's log, what it sends on its channel is recorded among the step's events, and how
//! long it was silent, what it used and what it wrote to its standard error are measured. A
//! check's command and a deployment's are both run here.

use crate::detached::{self, Job};
use crate::events::Follow;
use crate::stderr::{self, Wrote};
use crate::usage::History;
use provable_supervise::{Guard, Left, Limits, Supervision, lend, run_telling};
use serde_json::json;
use std::fs::{self, File};
use std::io;
use std::os::fd::OwnedFd;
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
    /// The locks it must have to itself, which it is given (`provable_steps::held`); a
    /// guard then stops it if this process is killed. None for a deployment's command, which
    /// is let run to its end: stopped half way, it would leave more to put right. It is
    /// given its turn as its standard input instead.
    pub lent: Option<Vec<OwnedFd>>,
    pub limits: Limits,
    pub interrupted: &'a AtomicBool,
}

/// What was seen of a command.
pub struct Seen {
    /// How it ended, or why it could not be started.
    pub supervised: io::Result<Supervision>,
    /// Whether every process of it is known to have ended, so that what it had to itself may
    /// go to another.
    pub gone: bool,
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
    let guard = match how.lent {
        Some(lent) => guarded(&mut command, lent, how.run_dir, how.step, how.detached.as_ref())?,
        None => None,
    };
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
    let gone = supervised.as_ref().ok().map(|ended| ended.gone);
    let gone = match guard {
        Some(guard) => guard.end(gone),
        // An error is nearly always that it never started.
        None => gone.unwrap_or(true),
    };
    if let Some(following) = how.following {
        following.finish();
    }
    Ok(Seen {
        supervised,
        gone,
        quiet: watching.longest(),
        wrote: copying.and_then(stderr::Copy::finish),
    })
}

/// Give `command` what it is `lent`, and start its guard: this program again, as `provable
/// machine command stop`. A guard that cannot be started is said and is no reason not to
/// run: were this process killed, the command would run to its end with what it was lent.
fn guarded(
    command: &mut Command,
    lent: Vec<OwnedFd>,
    run_dir: &Path,
    step: &str,
    job: Option<&Job>,
) -> io::Result<Option<Guard>> {
    let shared = lent.iter().map(OwnedFd::try_clone).collect::<io::Result<_>>()?;
    lend(command, lent);
    let started = provable_steps::provable().and_then(|provable| {
        let mut stops = Command::new(provable);
        stops.args(["machine", "command", "stop", "--check", step, "--run"]);
        stops.arg(run_dir);
        if let Some(job) = job {
            stops.args(["--job", &job.label]);
        }
        Guard::start(stops, shared).map_err(|error| error.to_string())
    });
    match started {
        Ok(guard) => {
            guard.told_by(command)?;
            Ok(Some(guard))
        }
        Err(why) => {
            eprintln!("provable: nothing will stop {step} if this process is killed: {why}");
            Ok(None)
        }
    }
}

/// Wait for standard input to end, then stop the command of the step `step` whose run is kept
/// in `run_dir`, unless what was read says that it ended (`provable machine command stop`).
/// `job`: what the machine's service manager started it as. What was done is recorded among
/// the step's events, since the run itself says nothing more. Whether all of it has ended.
pub fn stop_when_left(run_dir: &Path, step: &str, job: Option<&str>) -> io::Result<bool> {
    let (signals, gone) = match (provable_supervise::left(io::stdin().lock())?, job) {
        (Left::Nothing, _) => return Ok(true),
        (Left::Unsaid, None) => return Ok(true),
        (Left::Unsaid, Some(job)) => {
            detached::stop_left(job);
            (vec!["bootout"], true)
        }
        (Left::Group(group), _) => provable_supervise::stop_left(group, Limits::default().grace)?,
    };
    let stopped = json!({
        "kind": "step",
        "check": step,
        "phase": "stopped",
        "why": "the provable that ran it was killed",
        "signals": signals,
        "gone": gone,
    });
    crate::events::say(run_dir, step, stopped)?;
    Ok(gone)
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
