//! One attempt of a deployment: its turn, its run on record, and the call of its command.

use super::{COMMIT_VARIABLE, DEFAULT_TIMEOUT, Deployment, LOG_LIMIT, REPORT_VARIABLE};
use crate::said::cut;
use provable_judgement::Attempted;
use provable_records::files;
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::runs::{self, RunRecord};
use provable_steps::timestamp;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How much of a command's output a record keeps: its last lines, each and all bounded in
/// bytes (a progress bar drawn with carriage returns is one very long line otherwise).
const OUTPUT_TAIL_LINES: usize = 40;
const OUTPUT_LINE_BYTES: usize = 400;
const OUTPUT_TAIL_BYTES: usize = 8 * 1024;
/// The largest per-place report a record keeps.
const PLACES_BYTES: u64 = 16 * 1024;
/// The turn to change what a deployment or a service has in place: a locked file. A deploy
/// command is given it as its standard input, where there is nothing to read, so the turn
/// is held while the command runs though the run that called it was killed: nobody settles
/// what is still being done, or does it a second time beside it. It is let go when the
/// run ends, whatever the command left running.
pub(super) struct InHand(pub(super) File);

impl InHand {
    /// The turn of the deployment kept in `dir`, waited for, saying so.
    pub(super) fn take(dir: &Path, name: &str) -> Result<InHand, String> {
        let failed = |error: std::io::Error| format!("lock {}: {error}", dir.display());
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("lock"))
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                eprintln!(
                    "provable deploy {name}: waiting for another run of it to end, or for the command of one that was killed"
                );
                lock.lock().map_err(failed)?;
            }
            Err(fs::TryLockError::Error(error)) => return Err(failed(error)),
        }
        Ok(InHand(lock))
    }
}

impl Drop for InHand {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The newest run of the deploy command kept in `dir`, when it has no end: an attempt is a
/// transaction, whose beginning is its `run.json` and whose end is its step's record. Read
/// by whoever holds the deployment's lock, so it is not under way: it was cut short. A
/// later run that ended settled it, so only the newest is looked at.
pub(super) fn left_open(dir: &Path) -> Option<RunRecord> {
    let runs = runs::newest(dir).ok()?;
    let (run, record) = runs.iter().find_map(|run| {
        let record = run.record().ok()??;
        (record.checks == ["deploy"]).then_some((run, record))
    })?;
    run.step("deploy").ok()?.is_none().then_some(record)
}

/// What calling a deployment's command gave.
pub(super) struct Called {
    pub(super) started: SystemTime,
    pub(super) finished: SystemTime,
    pub(super) exit: Option<i32>,
    pub(super) stopped: Option<String>,
    /// The end of what it printed.
    pub(super) output: String,
    pub(super) places: Option<serde_json::Value>,
    pub(super) places_cut: bool,
}

impl Called {
    /// What provable itself has to say when it did not call the command, with the status the
    /// command would have said it by.
    pub(super) fn refused(exit: i32, why: &str) -> Called {
        Called {
            started: SystemTime::now(),
            finished: SystemTime::now(),
            exit: Some(exit),
            stopped: None,
            output: format!("provable: {why}\n"),
            places: None,
            places_cut: false,
        }
    }
}

/// How many of a deployment's attempts keep their run (log, events, step record, samples):
/// of each step, the newest that succeeded, which say what is normal for it, and the newest
/// that did not, which are the ones looked at.
const KEPT_SUCCEEDED: usize = 20;
const KEPT_OTHER: usize = 10;

/// One call of a command within an attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptProcess {
    pub command: String,
    pub path: String,
    pub started: String,
    pub ended: String,
    pub exit_code: Option<i32>,
}

/// What an attempt's run says of its one step when it ends
/// (`runs/<run>/steps/01_<step>.json`), in the fields a check's step record has for the
/// same things, so that a sample reads either.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptStep {
    /// `deploy` or `verify`.
    pub name: String,
    pub deployment: String,
    /// `Succeeded` (deployed, or verified), `NotStarted` (no command was called), `NotYet`,
    /// `Held` or `Failed`.
    pub state: String,
    /// The outcome as the deployment's own records say it.
    pub outcome: String,
    pub exit: Option<i32>,
    pub started: String,
    pub ended: String,
    /// Each call of a command, in order: the first is the wanted path's.
    pub processes: Vec<AttemptProcess>,
    /// `quiet_seconds`: the longest the first command went without adding to the log;
    /// `usage`: what it used of the machine;
    /// `log_cut`: the log was over its limit and keeps only its end; `stderr`: what a
    /// verify command wrote to its standard error, when it wrote any.
    pub output: serde_json::Map<String, serde_json::Value>,
}

impl Schema for AttemptStep {
    const SCHEMA: &'static str = "provable.deploy_step.v1";
}

impl AttemptStep {
    /// What the step `ended`, of a deployment's own runs, recorded.
    pub(crate) fn read(ended: &runs::Step) -> Option<AttemptStep> {
        files::record(&ended.path)
    }
}

/// An attempt of a deployment as a run of one step, in the deployment's own folder, laid
/// out as a check's run is (`runs/<run>/`: `run.json`, `logs/<step>.log`,
/// `events/<step>.jsonl`, `steps/01_<step>.json`), so that what reads a check's step while
/// it runs reads a deployment's (`provable sample --deployment`). Nothing here decides an
/// attempt: what cannot be written is left unwritten, and the deployment goes on.
pub(super) struct Attempt {
    pub(super) dir: PathBuf,
    pub(super) run: String,
    pub(super) step: &'static str,
    pub(super) deployment: String,
    pub(super) started: SystemTime,
    pub(super) began: Instant,
    pub(super) processes: std::cell::RefCell<Vec<AttemptProcess>>,
    pub(super) quiet: std::cell::Cell<Option<f64>>,
    /// What the first command used of the machine.
    pub(super) usage: std::cell::RefCell<Option<provable_steps::output::Usage>>,
    /// What the first command wrote to its standard error, for a verify step.
    pub(super) wrote: std::cell::RefCell<Option<crate::stderr::Wrote>>,
}

impl Attempt {
    /// Begin the run of `step` (`deploy` or `verify`) for the deployment kept in `dir`: it
    /// says what it is before anything is done, so a reader finds it while it runs.
    pub(super) fn begin(dir: &Path, deployment: &str, step: &'static str) -> Attempt {
        let started = SystemTime::now();
        let run = provable_steps::runs::run_id(started);
        let begun = RunRecord {
            run: run.clone(),
            pid: std::process::id(),
            started: timestamp(started),
            command: "deploy".into(),
            checks: vec![step.to_owned()],
            subject: None,
        };
        if let Ok(name) = Name::new(format!("runs/{run}/run.json")) {
            let _ = provable_records::create(&DirectoryStore::new(dir), &name, &begun);
        }
        Attempt {
            dir: dir.to_path_buf(),
            run,
            step,
            deployment: deployment.to_owned(),
            started,
            began: Instant::now(),
            processes: Default::default(),
            quiet: Default::default(),
            usage: Default::default(),
            wrote: Default::default(),
        }
    }

    fn run_dir(&self) -> PathBuf {
        self.dir.join("runs").join(&self.run)
    }

    fn log(&self) -> PathBuf {
        crate::events::log(&self.run_dir(), self.step)
    }

    /// Say what provable itself did, among the step's events.
    pub(super) fn say(&self, event: serde_json::Value) {
        let _ = crate::events::say(&self.run_dir(), self.step, event);
    }

    /// The step's end: its event, then its record, with the `outcome` as the deployment's
    /// own records say it; the log held to its limit; and the attempts before it held to how
    /// many are kept.
    pub(super) fn end(self, state: &str, outcome: &impl Serialize, exit: Option<i32>) {
        let outcome = serde_json::to_value(outcome).expect("plain data");
        let outcome = outcome.as_str().unwrap_or_default();
        let state = match self.processes.borrow().is_empty() {
            true if state != "Succeeded" => "NotStarted",
            _ => state,
        };
        self.say(serde_json::json!({
            "kind": "step",
            "check": self.step,
            "phase": "ended",
            "state": state,
            "outcome": outcome,
            "exit": exit,
            "seconds": self.began.elapsed().as_secs_f64(),
        }));
        let mut output = serde_json::Map::new();
        if let Some(quiet) = self.quiet.get() {
            output.insert("quiet_seconds".into(), quiet.into());
            output.insert("usage".into(), crate::usage::recorded(self.usage.take().as_ref()));
        }
        if let Some(wrote) = self.wrote.take() {
            output.insert("stderr".into(), serde_json::to_value(wrote).expect("plain data"));
        }
        let log = self.log();
        if fs::metadata(&log).is_ok_and(|meta| meta.len() > LOG_LIMIT) && bound_log(&log, LOG_LIMIT).is_ok() {
            output.insert("log_cut".into(), true.into());
        }
        let record = AttemptStep {
            name: self.step.to_owned(),
            deployment: self.deployment.clone(),
            state: state.to_owned(),
            outcome: outcome.to_owned(),
            exit,
            started: timestamp(self.started),
            ended: timestamp(SystemTime::now()),
            processes: self.processes.take(),
            output,
        };
        if let Ok(name) = Name::new(format!("runs/{}/steps/01_{}.json", self.run, self.step)) {
            let _ = provable_records::create(&DirectoryStore::new(&self.dir), &name, &record);
        }
        let _ = fs::remove_dir_all(self.run_dir().join(".provable"));
        forget_attempts(&self.dir, self.step);
    }
}

/// Keep the record of an attempt that began at `started`, in `folder` of the deployment's,
/// when `count` says its answer is new. Returns the name of the record written, and of the
/// one that holds the answer: that one, or the earlier one.
pub(super) fn kept<R: Schema + Serialize>(
    dir: &Path,
    folder: &str,
    started: SystemTime,
    count: &Attempted,
    record: impl FnOnce() -> R,
) -> Result<(Option<String>, String), String> {
    if let Some(recorded) = &count.recorded {
        return Ok((None, recorded.clone()));
    }
    let file = format!("{}.json", provable_steps::runs::run_id(started));
    let name = Name::new(file.clone()).map_err(|e| e.to_string())?;
    provable_records::create(&DirectoryStore::new(dir.join(folder)), &name, &record()).map_err(|e| e.to_string())?;
    Ok((Some(file.clone()), file))
}

/// Hold the runs of `step` kept in a deployment's folder to their number: beyond the newest
/// that succeeded and the newest that did not, a run goes, with the samples taken of it.
/// Under the deployment's lock, as every attempt is.
fn forget_attempts(dir: &Path, step: &str) {
    let (mut succeeded, mut other) = (0, 0);
    for run in runs::newest(dir).unwrap_or_default() {
        let ended = run.step(step).ok().flatten();
        if ended.is_none() && !run.events(step).is_file() {
            // Another step's run, or one that has said nothing yet.
            continue;
        }
        let passed = ended
            .and_then(|ended| AttemptStep::read(&ended))
            .is_some_and(|record| record.state == "Succeeded");
        let (kept, limit) = match passed {
            true => (&mut succeeded, KEPT_SUCCEEDED),
            false => (&mut other, KEPT_OTHER),
        };
        *kept += 1;
        if *kept > limit {
            let _ = fs::remove_dir_all(&run.folder);
            let _ = fs::remove_dir_all(dir.join("samples").join(&run.id));
        }
    }
}

/// Call `command` with the wanted path. As a check's command: in its own process group,
/// every process of it stopped on the timeout, so a hung command neither holds the lock nor
/// runs forever. Its output is the log of the attempt's step and nothing else is; it is given
/// a channel for its events (`PROVABLE_EVENTS`), followed while it runs, as a check's command
/// is, and a file to write its report on each place to. It holds `turn`, when given one, for
/// as long as it runs.
pub(super) fn call(
    attempt: &Attempt,
    turn: Option<&InHand>,
    command: &str,
    wanted: &Deployment,
    approved: Option<&str>,
) -> Called {
    let report = attempt.dir.join("report.json");
    let _ = fs::remove_file(&report);
    let log = attempt.log();
    // Where this call's output begins in the log: an attempt may call a command twice.
    let before = fs::metadata(&log).map(|meta| meta.len()).unwrap_or(0);
    let started = SystemTime::now();
    let supervised = supervised(attempt, turn, command, wanted, approved, &report);
    let finished = SystemTime::now();
    let (exit, stopped) = match &supervised {
        Ok(s) => (
            s.status.and_then(|status| status.code()),
            (s.reason == provable_supervise::Reason::TimedOut).then(|| "timed_out".to_owned()),
        ),
        Err(_) => (None, None),
    };
    attempt.processes.borrow_mut().push(AttemptProcess {
        command: command.to_owned(),
        path: wanted.path.clone(),
        started: timestamp(started),
        ended: timestamp(finished),
        exit_code: exit,
    });
    attempt.say(serde_json::json!({
        "kind": "command",
        "phase": "ended",
        "path": wanted.path,
        "exit": exit,
        "stopped": stopped,
    }));
    let mut output = read_from(&log, before, (OUTPUT_TAIL_BYTES * 4) as u64);
    if let Err(e) = &supervised {
        output.push_str(&format!("{command}: could not start: {e}\n"));
    }
    let (places, places_cut) = reported(&report);
    Called {
        started,
        finished,
        exit,
        stopped,
        output,
        places,
        places_cut,
    }
}

/// What the command wrote to its `report`, which is then removed; and whether it wrote
/// something that is not kept, being over the limit or not JSON.
fn reported(report: &Path) -> (Option<serde_json::Value>, bool) {
    let places = match fs::metadata(report) {
        Ok(m) if m.len() <= PLACES_BYTES => match files::json(report) {
            Some(value) => (Some(value), false),
            None => (None, true),
        },
        Ok(_) => (None, true),
        Err(_) => (None, false),
    };
    let _ = fs::remove_file(report);
    places
}

/// Run `command` to its end, its output going to the attempt's log.
fn supervised(
    attempt: &Attempt,
    turn: Option<&InHand>,
    command: &str,
    wanted: &Deployment,
    approved: Option<&str>,
    report: &Path,
) -> std::io::Result<provable_supervise::Supervision> {
    let (run_dir, log_path) = (attempt.run_dir(), attempt.log());
    fs::create_dir_all(log_path.parent().expect("logs/<step>.log"))?;
    let log = fs::OpenOptions::new().create(true).append(true).open(&log_path)?;
    let first = attempt.processes.borrow().is_empty();
    attempt.say(match first {
        true => serde_json::json!({ "kind": "step", "check": attempt.step, "phase": "started" }),
        false => serde_json::json!({ "kind": "command", "phase": "started", "path": wanted.path }),
    });
    let mut program = std::process::Command::new(command);
    program
        .arg(&wanted.path)
        .env(REPORT_VARIABLE, report)
        // The commit whose path it is called with: a command that switches to a
        // configuration tells that configuration's own deployments which commit
        // wants them, so the configuration need not hold its own commit.
        .env(COMMIT_VARIABLE, &wanted.commit)
        .env_remove(crate::hold::APPROVED_VARIABLE)
        .env_remove(provable_events::VARIABLE)
        .stdin(match turn {
            Some(turn) => turn.0.try_clone()?.into(),
            None => std::process::Stdio::null(),
        });
    if let Some(id) = approved {
        program.env(crate::hold::APPROVED_VARIABLE, id);
    }
    let channel = crate::events::open(&run_dir).ok();
    if let Some(channel) = &channel {
        program.env(provable_events::VARIABLE, channel);
    }
    let limits = provable_supervise::Limits {
        timeout: Some(wanted.timeout.map_or(DEFAULT_TIMEOUT, Duration::from_secs)),
        ..Default::default()
    };
    let following = channel
        .as_deref()
        .and_then(|channel| crate::events::Follow::start(channel, &run_dir, attempt.step).ok());
    // A verify may be a job of the service manager's. The job's environment is then the
    // verify's own variables and what launchd gives every job of the user's, never the
    // caller's: it does not differ with who asked.
    let verify = attempt.step == "verify";
    let said = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
    let environment = program
        .get_envs()
        .filter_map(|(name, value)| Some((said(name), said(value?))))
        .collect();
    let scratch = run_dir.join("detached");
    let detached = (verify && wanted.verify_detached).then(|| crate::detached::Job {
        label: format!("provable.deploy.{}.{}", wanted.name, attempt.run),
        program: command,
        arguments: std::slice::from_ref(&wanted.path),
        directory: &attempt.dir,
        environment: &environment,
        log: &log_path,
        scratch: &scratch,
    });
    let watched = crate::command::Watched {
        run_dir: &run_dir,
        step: attempt.step,
        log_path: &log_path,
        log,
        // A verify command is predicted to write nothing to its standard error. A deploy
        // command's goes to the log as its output does.
        silent: verify,
        following,
        detached,
        limits,
        interrupted: &std::sync::atomic::AtomicBool::new(false),
    };
    let seen = crate::command::run(program, watched)?;
    if first {
        attempt.quiet.set(Some(seen.quiet));
        let used = seen.supervised.as_ref().ok().and_then(|ended| ended.usage.clone());
        attempt.usage.replace(used);
        *attempt.wrote.borrow_mut() = seen.wrote;
    }
    seen.supervised
}

/// The last lines of a command's output, split at newlines and carriage returns, each line
/// and the whole bounded in bytes; and whether anything was left out.
pub(crate) fn tail(text: &str) -> (Vec<String>, bool) {
    let all: Vec<&str> = text.split(['\n', '\r']).filter(|l| !l.is_empty()).collect();
    let mut left_out = all.len() > OUTPUT_TAIL_LINES;
    let mut kept: Vec<String> = vec![];
    let mut bytes = 0;
    for line in all[all.len().saturating_sub(OUTPUT_TAIL_LINES)..].iter().rev() {
        left_out |= line.len() > OUTPUT_LINE_BYTES;
        let line = cut(line, OUTPUT_LINE_BYTES);
        if bytes + line.len() > OUTPUT_TAIL_BYTES {
            left_out = true;
            break;
        }
        bytes += line.len();
        kept.push(line);
    }
    kept.reverse();
    (kept, left_out)
}

/// The last `limit` bytes of what a file holds from `from` on, as text; empty when it
/// cannot be read.
fn read_from(path: &Path, from: u64, limit: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(from.max(length.saturating_sub(limit))));
    let mut bytes = vec![];
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Keep a log under `limit` bytes: over it, the log keeps its newest half (from a line start).
pub fn bound_log(log: &Path, limit: u64) -> Result<(), String> {
    let Ok(meta) = fs::metadata(log) else { return Ok(()) };
    if meta.len() <= limit {
        return Ok(());
    }
    let err = |e: std::io::Error| format!("{}: {e}", log.display());
    let mut file = fs::OpenOptions::new().read(true).write(true).open(log).map_err(err)?;
    file.seek(SeekFrom::Start(meta.len() - limit / 2)).map_err(err)?;
    let mut kept = vec![];
    file.read_to_end(&mut kept).map_err(err)?;
    let start = kept.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    file.set_len(0).map_err(err)?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    file.write_all(&kept[start..]).map_err(err)
}
