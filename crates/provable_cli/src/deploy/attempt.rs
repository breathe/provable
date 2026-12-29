//! One attempt of a deployment: its turn, its run on record, and the call of its command.

use super::{COMMIT_VARIABLE, DEFAULT_TIMEOUT, Deployment, LOG_LIMIT, REPORT_VARIABLE};
use crate::observing::{self, Observing};
use crate::said::cut;
use provable_judgement::Attempted;
use provable_observation::observer::Asked;
use provable_records::files;
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::attempt::Effect;
use provable_steps::held::{Held, lock_file, taken};
use provable_steps::runs::{self, Came, Going, Run, RunRecord, Standing};
use provable_steps::{ActsAs, Cause, Kind, Process, State, StepRecord, timestamp};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How much of a command's output a record keeps: its last lines, each and all bounded in
/// bytes (a progress bar drawn with carriage returns is one very long line otherwise).
const OUTPUT_TAIL_LINES: usize = 40;
const OUTPUT_LINE_BYTES: usize = 400;
const OUTPUT_TAIL_BYTES: usize = 8 * 1024;
/// The largest per-place report a record keeps.
const PLACES_BYTES: u64 = 16 * 1024;

/// The turn to change what the deployment kept in `dir` has in place: a locked file, waited
/// for, saying so. A deploy command is lent it, so the turn is held while the command runs
/// though the run that called it was killed: nobody settles what is still being done, or does
/// it a second time beside it. It is let go when the run ends, whatever the command left
/// running.
pub(super) fn turn(dir: &Path, name: &str) -> Result<Held, String> {
    let failed = |error: std::io::Error| format!("lock {}: {error}", dir.display());
    let lock = lock_file(&dir.join("lock")).map_err(failed)?;
    if !taken(lock.try_lock()).map_err(failed)? {
        eprintln!(
            "provable deploy {name}: waiting for another run of it to end, or for the command of one that was killed"
        );
        lock.lock().map_err(failed)?;
    }
    Ok(Held::new(lock))
}

/// The runs of the deploy command kept in `dir` that have no end, the newest first, each with
/// when it began. To whoever has the deployment's turn, each of them was cut short.
pub(super) fn left_open(dir: &Path) -> Result<Vec<(Run, String)>, String> {
    let mut open = vec![];
    for run in runs::newest(dir).map_err(|e| e.to_string())? {
        let failed = |e: provable_records::Error| format!("run {} of the deployment: {e}", run.id);
        let Some(began) = run.began().map_err(failed)?.filter(|began| began.of == "deploy") else {
            continue;
        };
        if let Some(Standing::GoingOn | Standing::CutShort) = run.standing().map_err(failed)? {
            open.push((run, began.began));
        }
    }
    Ok(open)
}

/// Why the deployment kept in `dir` wants a look though nothing of it failed: its newest run
/// has no end, and its command, which would have been stopped after its timeout, began longer
/// ago than that. provable was killed, and either the command goes on with the deployment's
/// turn, so that no other run of it can begin, or nothing has settled what it left.
pub(crate) fn overdue(dir: &Path, wanted: &Deployment, now: i64) -> Option<String> {
    let (run, began) = left_open(dir).ok()?.into_iter().next()?;
    let may_take = wanted.timeout.map_or(DEFAULT_TIMEOUT, Duration::from_secs);
    let since = now - provable_steps::millis(&began)?;
    // A minute more, for what a run does around its command.
    (since > (may_take + Duration::from_secs(60)).as_millis() as i64).then(|| {
        format!(
            "its run {} began at {began} and has not ended, though its command may take {} s; until that is settled nothing newer is put in place: {}",
            run.id,
            may_take.as_secs(),
            run.folder.join("logs/deploy.log").display()
        )
    })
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

/// An attempt of a deployment as a run of one step, `deploy` or `verify`, in the deployment's
/// own folder: what reads a check's run while it goes on, and after, reads a deployment's
/// (`provable sample --deployment`).
pub(super) struct Attempt {
    pub(super) dir: PathBuf,
    going: Going,
    pub(super) step: &'static str,
    deployment: String,
    started: SystemTime,
    began: Instant,
    processes: std::cell::RefCell<Vec<Process>>,
    /// What was seen of the first command.
    seen: std::cell::RefCell<BTreeMap<String, serde_json::Value>>,
    /// What watches the first command, when it is to be watched.
    observing: Option<Observing>,
}

impl Attempt {
    /// Begin the run of `step` (`deploy` or `verify`) for the deployment kept in `dir`. It is
    /// on record before anything is done, so a run that is killed is found. `observer` is
    /// asked to watch its command: it says only when it cannot, since an agent's output is
    /// its log.
    pub(super) fn begin(
        dir: &Path,
        deployment: &str,
        step: &'static str,
        observer: Option<&Asked>,
    ) -> Result<Attempt, String> {
        let started = SystemTime::now();
        let going = Going::begin(dir, step, None)?;
        let checks = vec![step.to_owned()];
        RunRecord::begin(&DirectoryStore::new(dir), &going.run.id, started, step, checks, None)?;
        let observing =
            observer.map(|asked| Observing::begin(asked, &going.run.folder, std::slice::from_ref(&going.run.folder)));
        if let Some(observing) = observing.as_ref().filter(|observing| !observing.watches()) {
            eprintln!("provable deploy {deployment}: {}", observing.said());
        }
        Ok(Attempt {
            dir: dir.to_path_buf(),
            going,
            step,
            deployment: deployment.to_owned(),
            started,
            began: Instant::now(),
            processes: Default::default(),
            seen: Default::default(),
            observing,
        })
    }

    /// The run's id.
    pub(super) fn run(&self) -> &str {
        &self.going.run.id
    }

    fn run_dir(&self) -> &Path {
        &self.going.run.folder
    }

    fn log(&self) -> PathBuf {
        self.going.run.log(self.step)
    }

    /// Say what was seen of the attempt's first command, `process`, in `group`.
    fn observed(&self, observing: &Observing, place: u64, process: &Process, group: i64) {
        let seen = observing.of(&observing::Ended {
            place,
            process,
            group: Some(group),
            own: vec![self.dir.clone(), "/nix/store".into()],
            reads: false,
            hidden: None,
        });
        let said = match seen {
            Ok((observed, _)) => serde_json::to_value(observed).expect("plain data"),
            Err(why) => serde_json::json!({ "not_observed": why }),
        };
        self.seen.borrow_mut().insert("observed".into(), said);
    }

    /// Say what provable itself did, among the step's events.
    pub(super) fn say(&self, event: serde_json::Value) {
        let _ = crate::events::say(self.run_dir(), self.step, event);
    }

    /// The step's end: its event, its record, then the run's end. `came` is the state its
    /// command's answer means and the code of its cause, and `outcome` is the answer as the
    /// deployment's own records say it. The log is held to its limit, and the attempts before
    /// it to how many are kept.
    pub(super) fn end(mut self, came: (State, &str), outcome: &impl Serialize, called: &Called) {
        if let Some(observing) = self.observing.take() {
            observing.end();
        }
        let outcome = serde_json::to_value(outcome).expect("plain data");
        let was_called = !self.processes.borrow().is_empty();
        let (state, code) = match came {
            (State::Succeeded, _) => (State::Succeeded, None),
            _ if !was_called => (State::NotStarted, Some("not_called")),
            (state, code) => (state, Some(called.stopped.as_deref().unwrap_or(code))),
        };
        self.say(serde_json::json!({
            "kind": "step",
            "check": self.step,
            "phase": "ended",
            "state": state,
            "outcome": outcome,
            "exit": called.exit,
            "seconds": self.began.elapsed().as_secs_f64(),
        }));
        let said = called.output.lines().rfind(|line| !line.trim().is_empty());
        let mut record = StepRecord {
            run: self.run().to_owned(),
            position: 1,
            step: self.step.to_owned(),
            attempt: 1,
            kind: match self.step {
                "verify" => Kind::Observation,
                _ => Kind::Effect,
            },
            acts_as: ActsAs::Nobody,
            state,
            cause: code.map(|code| Cause {
                code: code.to_owned(),
                summary: said.map_or_else(
                    || "its command said nothing".to_owned(),
                    |said| cut(said, OUTPUT_LINE_BYTES),
                ),
                details: serde_json::json!({ "exit": called.exit }),
                see: vec![],
            }),
            key: None,
            reused_from: None,
            output: self.seen.take(),
            processes: self.processes.take(),
            trust: vec![],
            started: Some(timestamp(self.started)),
            ended: Some(timestamp(SystemTime::now())),
        };
        record.observe("deployment", self.deployment.as_str());
        record.observe("outcome", outcome);
        let log = self.log();
        if fs::metadata(&log).is_ok_and(|meta| meta.len() > LOG_LIMIT) && bound_log(&log, LOG_LIMIT).is_ok() {
            record.observe("log_cut", true);
        }
        if let Ok(name) = Name::new(format!("runs/{}/steps/01_{}.json", self.run(), self.step)) {
            let _ = provable_records::create(&DirectoryStore::new(&self.dir), &name, &record);
        }
        let _ = fs::remove_dir_all(self.run_dir().join(".provable"));
        // A verify command changes nothing; nor did a deploy command that was not called.
        let effect = match state {
            _ if self.step == "verify" || !was_called => None,
            State::Succeeded => Some(Effect::Kept),
            _ => Some(Effect::Uncertain),
        };
        let said = record.cause.map(|cause| cause.summary).unwrap_or_default();
        self.going.ended(effect, Came::Reported, said);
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
            .and_then(|ended| ended.read().ok())
            .is_some_and(|record| record.state == State::Succeeded);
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
    turn: Option<&Held>,
    command: &str,
    wanted: &Deployment,
    approved: Option<&str>,
) -> Called {
    let report = attempt.dir.join("report.json");
    let _ = fs::remove_file(&report);
    let log = attempt.log();
    // Where this call's output begins in the log: an attempt may call a command twice.
    let before = fs::metadata(&log).map(|meta| meta.len()).unwrap_or(0);
    let place = attempt.observing.as_ref().map_or(0, Observing::place);
    let started = SystemTime::now();
    let supervised = supervised(attempt, turn, command, wanted, approved, &report);
    let finished = SystemTime::now();
    let (exit, signal, stopped) = match &supervised {
        Ok(s) => (
            s.status.and_then(|status| status.code()),
            s.status.and_then(|status| status.signal()),
            (s.reason == provable_supervise::Reason::TimedOut).then(|| "timed_out".to_owned()),
        ),
        Err(_) => (None, None, None),
    };
    let process = Process {
        program: command.to_owned(),
        arguments: vec![wanted.path.clone()],
        directory: std::env::current_dir()
            .map(|folder| folder.display().to_string())
            .unwrap_or_default(),
        started: timestamp(started),
        ended: Some(timestamp(finished)),
        exit_code: exit,
        signal,
        logs: vec![log.display().to_string()],
    };
    if let (Some(observing), Ok(supervised)) = (&attempt.observing, &supervised)
        && attempt.processes.borrow().is_empty()
    {
        attempt.observed(observing, place, &process, supervised.group.into());
    }
    attempt.processes.borrow_mut().push(process);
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
    turn: Option<&Held>,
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
            Some(turn) => turn.lent()?.into(),
            None => std::process::Stdio::null(),
        });
    // And the run's own lock: it goes on until its command has ended, which nothing stops
    // when this process is killed.
    provable_supervise::lend(&mut program, vec![attempt.going.lent()?]);
    if let Some(id) = approved {
        program.env(crate::hold::APPROVED_VARIABLE, id);
    }
    let channel = crate::events::open(run_dir).ok();
    if let Some(channel) = &channel {
        program.env(provable_events::VARIABLE, channel);
    }
    let limits = provable_supervise::Limits {
        timeout: Some(wanted.timeout.map_or(DEFAULT_TIMEOUT, Duration::from_secs)),
        ..Default::default()
    };
    let following = channel
        .as_deref()
        .and_then(|channel| crate::events::Follow::start(channel, run_dir, attempt.step).ok());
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
        label: format!("provable.deploy.{}.{}", wanted.name, attempt.run()),
        program: command,
        arguments: std::slice::from_ref(&wanted.path),
        directory: &attempt.dir,
        environment: &environment,
        log: &log_path,
        scratch: &scratch,
    });
    let watched = crate::command::Watched {
        run_dir,
        step: attempt.step,
        log_path: &log_path,
        log,
        // A verify command is predicted to write nothing to its standard error. A deploy
        // command's goes to the log as its output does.
        silent: verify,
        following,
        detached,
        lent: None,
        limits,
        interrupted: &std::sync::atomic::AtomicBool::new(false),
    };
    let seen = crate::command::run(program, watched)?;
    if first {
        let ended = seen.supervised.as_ref().ok();
        let used = ended.and_then(|ended| ended.usage.as_ref());
        let mut output = attempt.seen.borrow_mut();
        output.insert("quiet_seconds".into(), seen.quiet.into());
        output.insert("usage".into(), crate::usage::recorded(used));
        if let Some(activity) = ended.and_then(|ended| ended.activity.as_ref()) {
            output.insert(
                "machine_activity".into(),
                serde_json::to_value(activity).expect("plain data"),
            );
        }
        if let Some(wrote) = &seen.wrote {
            output.insert("stderr".into(), serde_json::to_value(wrote).expect("plain data"));
        }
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
