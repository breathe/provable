//! `provable sample`: read a check's step, while it runs or after it ends, aimed at what the
//! reader wants to know (docs/design.md, Sampling a run, and when to look).
//!
//! A step's events are a record of their own that only provable writes (see `events`): each
//! is an object with a `kind`, with when it happened and how much of the step's log there was
//! then. The log is the command's output and nothing in it means anything to a sample. A
//! sample reads the events, the log's last lines and the step record, changes none, and
//! records itself (`samples/<run>/<check>/<at>.json`), so what a reader saw, and when, can
//! be judged later from records alone.

use provable_records::{DirectoryStore, Name, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// One event of a step, as a sample holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Its place among the step's events, from 1.
    pub index: usize,
    /// When it happened, and how many bytes the step's log held then.
    pub at: String,
    pub log_bytes: u64,
    /// Who said it: `provable`, or `command`.
    pub by: String,
    /// The object it carries, or what was recorded in place of one and why.
    pub value: Result<Value, String>,
}

impl Event {
    fn kind(&self) -> Option<&str> {
        self.value.as_ref().ok()?.get("kind")?.as_str()
    }

    /// As a sample returns it.
    fn told(&self) -> Value {
        let mut told = json!({ "index": self.index, "at": self.at, "log_bytes": self.log_bytes, "by": self.by });
        match &self.value {
            Ok(value) => told["event"] = value.clone(),
            Err(why) => told["unreadable"] = why.clone().into(),
        }
        told
    }
}

/// The events recorded for a step, in order, each with its place.
pub fn events(recorded: &Path) -> std::io::Result<Vec<Event>> {
    Ok(told(crate::events::read(recorded)?))
}

/// Recorded entries as a sample holds them, each with its place.
fn told(entries: Vec<crate::events::Entry>) -> Vec<Event> {
    entries
        .into_iter()
        .enumerate()
        .map(|(place, entry)| Event {
            index: place + 1,
            value: match (entry.event, entry.unreadable) {
                (Some(event), _) => Ok(event),
                (None, why) => Err(why.unwrap_or_else(|| "an entry with no event".into())),
            },
            at: entry.at,
            log_bytes: entry.log_bytes,
            by: entry.by,
        })
        .collect()
}

/// What a sample asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selector {
    /// Only events whose `kind` is this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Only events after the `after`-th: what is new to a reader that has seen that many.
    pub after: usize,
    /// How many of the log's last lines to return.
    pub lines: usize,
    /// How long to wait for a selected event or the step's end, in seconds; none returns at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<u64>,
}

/// What a sample was asked of: a check, in a run or in its newest run.
#[derive(Debug, Clone)]
pub struct Asked {
    pub state: PathBuf,
    pub check: String,
    pub run: Option<String>,
    pub selector: Selector,
}

/// A sample as recorded: what was asked, how far it read, and what it returned, by place
/// and count. The log is the source of what was returned; the record holds no copy of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleRecord {
    pub run: String,
    pub check: String,
    /// When the read that answered was made (after any wait).
    pub at: String,
    pub selector: Selector,
    /// How far into the log the read went: its size then, and its events then.
    pub log_bytes: u64,
    pub log_events: usize,
    /// The places (`index`) of the events returned: the selected ones, and any that could not
    /// be read, after `after`.
    pub returned: Vec<usize>,
    /// The step's state from its record, or none while no record of its end exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_state: Option<String>,
    /// Why the sample returned: `now` (no wait), `reused` (the step said nothing runs in this
    /// run), `event`, `end`, `gone` (the run's process ended and the step never did),
    /// `silence` (it is past what its recorded runs make normal: see `wake`), or `time`.
    pub woke: String,
    pub waited_ms: u64,
    /// For a wait: how much of `waited_ms` went before any run had the step to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_awaited_ms: Option<u64>,
    /// For a wait: what its silence was compared with, or why with nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// For a sample that woke on silence (`woke` is `silence`): which, and by how much.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<Wake>,
}

impl Schema for SampleRecord {
    const SCHEMA: &'static str = "provable.sample.v6";
}

/// What a check's recorded runs make normal: of its runs in this state folder that ran its
/// command and passed, the newest few.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct History {
    /// How many such runs were found.
    pub runs: usize,
    /// The longest its command took, in seconds.
    pub longest_seconds: Option<f64>,
    /// The longest its command went without adding to its log, in seconds, of the runs that
    /// measured it.
    pub longest_quiet_seconds: Option<f64>,
    /// The longest its command went from one of its own events to the next (or from its
    /// start to the first, or the last to its end), in seconds, of the runs whose command
    /// sent any: a command may print all the while and say nothing has changed.
    pub longest_event_gap_seconds: Option<f64>,
    /// Each test its command said the result of, when it passed: in how many of the runs,
    /// and the longest it took, in seconds.
    pub tests: std::collections::BTreeMap<String, (usize, f64)>,
}

/// Why a wait ended on silence: the step has run longer than its recorded runs make normal
/// (`overdue`), has printed nothing for longer than they did (`quiet`), or has sent no event
/// for longer than they went between two (`eventless`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wake {
    pub reason: String,
    pub observed_ms: u64,
    pub threshold_ms: u64,
    /// Where the threshold came from, in words.
    pub from: String,
    /// The test that has run too long, when that is why (`test_overdue`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
}

/// How many of a check's recorded runs a wait compares with, and how many runs back it looks
/// for them.
const HISTORY_RUNS: usize = 20;
const HISTORY_LOOKS: usize = 400;

/// What the recorded runs of `check` make normal, the run `but` aside.
pub fn history(state: &Path, check: &str, but: &str) -> History {
    let runs = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&runs)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut found = History::default();
    let longer = |held: Option<f64>, seen: f64| Some(held.map_or(seen, |held: f64| held.max(seen)));
    for run in names.iter().rev().filter(|run| *run != but).take(HISTORY_LOOKS) {
        if found.runs == HISTORY_RUNS {
            break;
        }
        let Ok(located) = locate(state, check, Some(run)) else {
            continue;
        };
        let Some(record) = located
            .step
            .as_deref()
            .and_then(|step| serde_json::from_slice::<Value>(&fs::read(step).ok()?).ok())
        else {
            continue;
        };
        // Only a run whose command ran and passed says what is normal: a reused step ran
        // nothing, and a failed one may be the hang a wait is there to notice.
        let process = &record["processes"][0];
        let took = match (
            process["started"].as_str().and_then(millis),
            process["ended"].as_str().and_then(millis),
        ) {
            (Some(started), Some(ended)) if record["state"] == "Succeeded" => (ended - started) as f64 / 1000.0,
            _ => continue,
        };
        found.runs += 1;
        found.longest_seconds = longer(found.longest_seconds, took);
        if let Some(quiet) = record["output"]["quiet_seconds"].as_f64() {
            found.longest_quiet_seconds = longer(found.longest_quiet_seconds, quiet);
        }
        // The times of what the step and its command said, in order: the longest stretch
        // between them, where the command said anything.
        let said = crate::events::read(&located.events).unwrap_or_default();
        if said.iter().any(|event| event.by == "command") {
            let times: Vec<i64> = said.iter().filter_map(|event| millis(&event.at)).collect();
            if let Some(gap) = times.windows(2).map(|pair| pair[1] - pair[0]).max() {
                found.longest_event_gap_seconds = longer(found.longest_event_gap_seconds, gap as f64 / 1000.0);
            }
        }
        // And how long each of its tests took, where it said: the longest of each.
        for (test, seconds) in crate::events::tests(&said).map(|tests| tests.took).unwrap_or_default() {
            let (runs, longest) = found.tests.entry(test).or_insert((0, 0.0));
            (*runs, *longest) = (*runs + 1, longest.max(seconds));
        }
    }
    found
}

/// The least a quiet stretch is before it is worth a look, whatever the history says: a
/// command that has always been chatty is not looked at for pausing a few seconds.
const QUIET_FLOOR: Duration = Duration::from_secs(10);
/// What is added to a step's longest run before it is overdue, beside half again.
const OVERDUE_SLACK: Duration = Duration::from_secs(5);

/// When a running step's silence is worth a look: how long its command may run, how long
/// it may print nothing, and how long it may go without an event, each none where the
/// recorded runs did not measure it; and where they came from, in words.
#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    pub overdue: Option<Duration>,
    pub quiet: Option<Duration>,
    pub eventless: Option<Duration>,
    pub from: String,
}

/// What a running step is doing now, as far as silence goes: how long its command has run,
/// how long its log has not grown, and how long since its last event.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Silence {
    pub elapsed: Option<Duration>,
    pub quiet: Option<Duration>,
    pub eventless: Option<Duration>,
}

/// When a running step's silence is worth a look, from what its recorded runs make normal.
/// Each earlier wake of this step doubles every threshold, so a reader that looked and went
/// back to waiting is not woken again at once.
pub fn thresholds(history: &History, earlier: u32) -> Thresholds {
    let again = 2f64.powi(earlier.min(16) as i32);
    let at_least = |longest: f64| Duration::from_secs_f64((longest * 2.0).max(QUIET_FLOOR.as_secs_f64()) * again);
    let said = |seconds: Option<f64>| seconds.map_or("unmeasured".to_owned(), |seconds| format!("{seconds:.1} s"));
    let from = match history.runs {
        0 => "none: no recorded run of this check ran its command and passed here, so the wait ends only on what \
              was asked for, the step's end, or its time"
            .to_owned(),
        runs => format!(
            "{runs} recorded runs that passed: the longest took {}, the longest went {} without output, and the \
             longest went {} between events; overdue past half again the first plus {} s, quiet past twice the \
             second and eventless past twice the third (each at least {} s){}",
            said(history.longest_seconds),
            said(history.longest_quiet_seconds),
            said(history.longest_event_gap_seconds),
            OVERDUE_SLACK.as_secs(),
            QUIET_FLOOR.as_secs(),
            match earlier {
                0 => String::new(),
                earlier => format!(", each doubled {earlier} times for the earlier wakes of this step"),
            }
        ),
    };
    Thresholds {
        overdue: history
            .longest_seconds
            .map(|longest| Duration::from_secs_f64((longest * 1.5 + OVERDUE_SLACK.as_secs_f64()) * again)),
        quiet: history.longest_quiet_seconds.map(at_least),
        eventless: history.longest_event_gap_seconds.map(at_least),
        from,
    }
}

/// Whether a running step's silence is worth a look now: its command has run too long
/// (`overdue`), has printed nothing for too long (`quiet`), or prints and has sent no event
/// for too long (`eventless`).
pub fn due(history: &History, earlier: u32, now: &Silence) -> Option<Wake> {
    let after = thresholds(history, earlier);
    let past = |reason: &str, observed: Option<Duration>, threshold: Option<Duration>| match (observed, threshold) {
        (Some(observed), Some(threshold)) if observed > threshold => Some(Wake {
            reason: reason.to_owned(),
            observed_ms: observed.as_millis() as u64,
            threshold_ms: threshold.as_millis() as u64,
            from: after.from.clone(),
            test: None,
        }),
        _ => None,
    };
    past("overdue", now.elapsed, after.overdue)
        .or_else(|| past("quiet", now.quiet, after.quiet))
        .or_else(|| past("eventless", now.eventless, after.eventless))
}

/// Whether one test of a running step has run too long (`test_overdue`): of the tests that
/// started and have not ended, each with how long it has run, the one furthest past twice
/// the longest it took in the check's recorded runs (and no less than the floor). A test
/// with no recorded run has nothing to be compared with. A step's other tests go on while
/// one hangs, so this is noticed long before the step is overdue, and it names the test.
pub fn test_overdue(history: &History, earlier: u32, running: &[(String, Duration)]) -> Option<Wake> {
    let again = 2f64.powi(earlier.min(16) as i32);
    running
        .iter()
        .filter_map(|(test, ran)| {
            let (runs, longest) = history.tests.get(test)?;
            let threshold = Duration::from_secs_f64((longest * 2.0).max(QUIET_FLOOR.as_secs_f64()) * again);
            (*ran > threshold).then(|| {
                let wake = Wake {
                    reason: "test_overdue".into(),
                    observed_ms: ran.as_millis() as u64,
                    threshold_ms: threshold.as_millis() as u64,
                    from: format!(
                        "{test} has run {:.1} s; the longest it took in the {runs} recorded runs where it passed is \
                         {longest:.1} s, and a test is overdue past twice that (at least {} s){}",
                        ran.as_secs_f64(),
                        QUIET_FLOOR.as_secs(),
                        match earlier {
                            0 => String::new(),
                            earlier => format!(", doubled {earlier} times for the earlier wakes of this step"),
                        }
                    ),
                    test: Some(test.clone()),
                };
                (*ran - threshold, wake)
            })
        })
        .max_by_key(|(over, _)| *over)
        .map(|(_, wake)| wake)
}

/// How often a wait reads the step's log.
const POLL: Duration = Duration::from_millis(200);

/// What a run says of itself when it starts (`runs/<run>/run.json`): which process runs it,
/// for which provable command, and which checks it means to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run: String,
    pub pid: u32,
    pub started: String,
    /// The provable command that made the run: `check`, `admit`, `recheck`, ...
    pub command: String,
    /// The checks the run means to run, by declared name (a family by its own name).
    pub checks: Vec<String>,
    /// What the run is of: what was asked for, and the commit or snapshot it came to
    /// (docs/design.md, A run's subject). None for a run of no Git repository's source, and
    /// in the first version, which did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<crate::subject::Subject>,
}

impl Schema for RunRecord {
    const SCHEMA: &'static str = "provable.run.v2";
    const BEFORE: &'static [&'static str] = &["provable.run.v1"];
}

/// What a run says the moment its process starts on it (`runs/<run>/beginning.json`), before
/// it evaluates the flake and so before it can say which checks it means to run: that it is
/// beginning, and which process it is. A reader waiting for the run finds it by this, tells
/// a run that is beginning from one that never started, and learns from the two records how
/// long beginnings take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBeginning {
    pub run: String,
    pub pid: u32,
    pub started: String,
    pub command: String,
}

impl Schema for RunBeginning {
    const SCHEMA: &'static str = "provable.run_beginning.v1";
}

/// Why a run ended without a report (`runs/<run>/stopped.json`): what it said as it failed,
/// which until then only whoever started it read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStopped {
    pub run: String,
    pub at: String,
    pub why: String,
}

impl Schema for RunStopped {
    const SCHEMA: &'static str = "provable.run_stopped.v1";
}

/// What this process was asked to do, as a run says it of itself: `prove`, `due`,
/// `recheck`, `admit` and so on. It is the kind of run, not the words typed: `provable
/// prove --due` is a `due` run. Said once, when the command line is read.
static MADE_BY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Say what kind of run this process makes (see [`MADE_BY`]).
pub fn made_by(command: &str) {
    let _ = MADE_BY.set(command.to_owned());
}

/// The kind of run this process makes: as said, else the first word it was given.
pub fn made() -> String {
    MADE_BY
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::args().nth(1).unwrap_or_default())
}

/// Begin a run in `state`: make the folder, which is never anyone's source, name the run,
/// and say that it is beginning. The state folder as resolved, and the run's id.
pub fn begin(state: &Path) -> Result<(PathBuf, String), String> {
    begin_as(state, &made())
}

/// [`begin`], for a run of the kind `command` inside a process that makes others: the builds
/// of an `admit` are a `build` run.
pub fn begin_as(state: &Path, command: &str) -> Result<(PathBuf, String), String> {
    fs::create_dir_all(state).map_err(|e| format!("{}: {e}", state.display()))?;
    // Absolute, so every path a check is given (HOME, TMPDIR, its scratch folder) still
    // names the same place after the check changes directory.
    let state = state.canonicalize().map_err(|e| format!("{}: {e}", state.display()))?;
    let ignore = state.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n").map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    let run = crate::check::run_id(SystemTime::now());
    let beginning = RunBeginning {
        run: run.clone(),
        pid: std::process::id(),
        started: provable_steps::timestamp(SystemTime::now()),
        command: command.to_owned(),
    };
    let name = Name::new(format!("runs/{run}/beginning.json")).map_err(|e| e.to_string())?;
    provable_records::create(&DirectoryStore::new(&state), &name, &beginning).map_err(|e| format!("{name}: {e}"))?;
    Ok((state, run))
}

/// Say why the run ended without a report. That it could not be said changes nothing: the
/// run's own error is what its caller is given.
pub fn stopped(state: &Path, run: &str, why: &str) {
    let record = RunStopped {
        run: run.to_owned(),
        at: provable_steps::timestamp(SystemTime::now()),
        why: why.to_owned(),
    };
    if let Ok(name) = Name::new(format!("runs/{run}/stopped.json")) {
        let _ = provable_records::create(&DirectoryStore::new(state), &name, &record);
    }
}

fn run_beginning(runs: &Path, run: &str) -> Option<RunBeginning> {
    provable_records::decode(&fs::read(runs.join(run).join("beginning.json")).ok()?).ok()
}

fn run_stopped(runs: &Path, run: &str) -> Option<String> {
    let stopped: RunStopped = provable_records::decode(&fs::read(runs.join(run).join("stopped.json")).ok()?).ok()?;
    Some(stopped.why)
}

/// A run that is beginning: it has said so, and has not yet said what it runs.
fn beginning(runs: &Path, run: &str) -> Option<RunBeginning> {
    match run_record(runs, run) {
        Some(_) => None,
        None => run_beginning(runs, run),
    }
}

/// How long the newest runs of `state` took to begin, the run `but` aside: from each one's
/// word that it was beginning to its word of what it runs, in seconds; how many, and the
/// longest.
fn beginnings(state: &Path, but: &str) -> (usize, f64) {
    let runs = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&runs)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let took: Vec<f64> = names
        .iter()
        .rev()
        .filter(|run| *run != but)
        .take(HISTORY_LOOKS)
        .filter_map(|run| {
            let began = millis(&run_beginning(&runs, run)?.started)?;
            let said = millis(&run_record(&runs, run)?.started)?;
            Some((said - began).max(0) as f64 / 1000.0)
        })
        .take(HISTORY_RUNS)
        .collect();
    (took.len(), took.iter().copied().fold(0.0, f64::max))
}

/// When a run that is beginning has been at it too long: past twice the longest of `runs`
/// recorded beginnings, and no less than the floor, doubled for each earlier wake.
pub fn beginning_threshold(longest: f64, earlier: u32) -> Duration {
    let again = 2f64.powi(earlier.min(16) as i32);
    Duration::from_secs_f64((longest * 2.0).max(QUIET_FLOOR.as_secs_f64()) * again)
}

/// Whether the run at `located` has been beginning for too long, at the read made at
/// `read_at` (`beginning_overdue`). With no recorded beginning there is nothing to compare
/// with, and the wait goes on.
fn beginning_overdue(state: &Path, run: &str, read_at: &str, earlier: u32) -> Option<Wake> {
    let began = beginning(&state.join("runs"), run)?;
    let (runs, longest) = beginnings(state, run);
    if runs == 0 {
        return None;
    }
    let at = Duration::from_millis((millis(read_at)? - millis(&began.started)?).max(0) as u64);
    let threshold = beginning_threshold(longest, earlier);
    (at > threshold).then(|| Wake {
        reason: "beginning_overdue".into(),
        observed_ms: at.as_millis() as u64,
        threshold_ms: threshold.as_millis() as u64,
        from: format!(
            "the run said it was beginning {:.1} s ago and has not said what it runs; the longest of the {runs} \
             recorded runs here took {longest:.1} s to, and a beginning is overdue past twice that (at least {} s)",
            at.as_secs_f64(),
            QUIET_FLOOR.as_secs()
        ),
        test: None,
    })
}

/// Whether a run means to run `check`: by its name, or as a member of a family it names.
fn plans(record: &RunRecord, check: &str) -> bool {
    record.checks.iter().any(|name| {
        name == check
            || check
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// Whether the process `pid` exists (one that may not be signalled still counts).
pub(crate) fn alive(pid: u32) -> bool {
    // A record may name any number: one no process can have names none.
    let Some(pid) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else {
        return false;
    };
    !matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH))
}

fn run_record(runs: &Path, run: &str) -> Option<RunRecord> {
    provable_records::decode(&fs::read(runs.join(run).join("run.json")).ok()?).ok()
}

/// Where a check's step is in a run: its log, and the record of its end if there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub run: String,
    pub log: PathBuf,
    /// Where its events are recorded.
    pub events: PathBuf,
    pub step: Option<PathBuf>,
}

/// The step of `check` in `run`, or in the newest run that recorded anything of it.
pub fn locate(state: &Path, check: &str, run: Option<&str>) -> Result<Located, String> {
    if check.is_empty() || check.contains('/') {
        return Err(format!("{check:?} is not a check's name"));
    }
    let runs = state.join("runs");
    let log_of = |run: &str| crate::events::log(&runs.join(run), check);
    let events_of = |run: &str| crate::events::file(&runs.join(run), check);
    // A run has the step when it recorded an event of it, or its command wrote a log.
    let has = |run: &str| events_of(run).is_file() || log_of(run).is_file();
    let run = match run {
        Some(run) => {
            // A run that is beginning has not said what it runs: it may yet mean this check.
            let said = run_record(&runs, run);
            let planned = match &said {
                Some(record) => plans(record, check),
                None => run_beginning(&runs, run).is_some(),
            };
            if !has(run) && !planned {
                return Err(format!(
                    "run {run} recorded nothing of {check} (looked for {}){}",
                    events_of(run).display(),
                    match said {
                        Some(record) => format!("; it means to run {}", record.checks.join(", ")),
                        None => String::new(),
                    }
                ));
            }
            run.to_owned()
        }
        None => {
            let mut names: Vec<String> = fs::read_dir(&runs)
                .map_err(|e| format!("no runs under {}: {e}", runs.display()))?
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect();
            // A run's id starts with its time, so the newest sorts last.
            names.sort();
            // The run a reader means is one still running that means to run the check, even
            // before the check's step has started: not a recheck started behind another
            // run, and not an older run that has a log already. Only when none is running is
            // it the newest run with a log.
            // One that is beginning has not said what it runs, and is the run a reader that
            // started it means, before an earlier run that has the step already.
            let running = names.iter().rev().find(|run| match run_record(&runs, run) {
                Some(record) => record.command != "recheck" && plans(&record, check) && alive(record.pid),
                None => run_beginning(&runs, run)
                    .is_some_and(|beginning| beginning.command != "recheck" && alive(beginning.pid)),
            });
            match running {
                Some(run) => run.clone(),
                // Or a newer one that ended while beginning: it never said what it runs, it
                // is the run last asked for, and why it ended is what a reader needs.
                None => names
                    .into_iter()
                    .rev()
                    .find(|run| {
                        has(run) || beginning(&runs, run).is_some_and(|beginning| beginning.command != "recheck")
                    })
                    .ok_or_else(|| format!("no run under {} recorded anything of {check}", runs.display()))?,
            }
        }
    };
    let steps = runs.join(&run).join("steps");
    let step = fs::read_dir(&steps).ok().and_then(|entries| {
        entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    return false;
                };
                // `NN_<check>.json`: the position, then exactly this check's name.
                name.split_once('_').is_some_and(|(position, rest)| {
                    !position.is_empty()
                        && position.bytes().all(|b| b.is_ascii_digit())
                        && rest == format!("{check}.json")
                })
            })
    });
    Ok(Located {
        log: log_of(&run),
        events: events_of(&run),
        run,
        step,
    })
}

/// Whether the step of `check` will never be in the run a reader named: the run has said
/// what it is, does not mean to run the check, recorded nothing of it, and its process is
/// gone. A run that has not said what it is yet may still begin.
fn never(state: &Path, check: &str, run: Option<&str>) -> bool {
    let (Some(run), runs) = (run, state.join("runs")) else {
        return false;
    };
    run_record(&runs, run).is_some_and(|record| !plans(&record, check) && !alive(record.pid))
}

/// How many of the newest runs are read to say what is there, when the one asked for is not.
const NOTHING_LOOKS: usize = 20;

/// What is in a state folder where no run has the step of `check`, in words: whether the
/// folder and its runs exist, the newest run with its command and whether its process is
/// alive, and the steps the newest runs mean to run. It tells apart a wrong folder, a wrong
/// name, a run that never began and one that began and is not the one meant.
fn nothing_yet(state: &Path, check: &str) -> String {
    let runs = state.join("runs");
    if !state.is_dir() {
        return format!("Nothing is at {}: no run has used this state folder", state.display());
    }
    let mut names: Vec<String> = match fs::read_dir(&runs) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect(),
        Err(_) => return format!("{} holds no runs: none has begun here", state.display()),
    };
    names.sort();
    let Some(newest) = names.last() else {
        return format!("{} is empty: no run has begun here", runs.display());
    };
    let of_newest = match run_record(&runs, newest) {
        Some(record) => format!(
            "{} ({}, started {}, its process {} {})",
            newest,
            record.command,
            record.started,
            record.pid,
            match alive(record.pid) {
                true => "still running",
                false => "gone",
            }
        ),
        None => format!("{newest} (which has not said what it is)"),
    };
    let mut planned: Vec<String> = names
        .iter()
        .rev()
        .take(NOTHING_LOOKS)
        .filter_map(|run| run_record(&runs, run))
        .flat_map(|record| record.checks)
        .collect();
    planned.sort();
    planned.dedup();
    let named = match planned.is_empty() {
        true => "none of them names a step it means to run".to_owned(),
        false => format!(
            "they mean to run {} and not {check}",
            planned.iter().take(30).cloned().collect::<Vec<_>>().join(", ")
        ),
    };
    format!(
        "{} runs are under {}, the newest {of_newest}; of the newest {}, {named}",
        names.len(),
        runs.display(),
        names.len().min(NOTHING_LOOKS)
    )
}

/// The state a step record ended in.
fn step_state(step: &Path) -> Option<String> {
    let record: Value = serde_json::from_slice(&fs::read(step).ok()?).ok()?;
    record.get("state")?.as_str().map(str::to_owned)
}

/// What one read of a step found.
struct Read {
    log: String,
    events: Vec<Event>,
    /// What its command said of its tests, when it said anything of any.
    tests: Option<crate::events::Tests>,
    step_state: Option<String>,
}

fn read(located: &Located) -> Result<Read, String> {
    // The record first: a step whose record exists has said its end, so a read that sees
    // the record never sees fewer events than the step's.
    let step_state = located.step.as_deref().and_then(step_state);
    // A run that means to run the check may not have reached it, and a step whose command
    // never ran has no log: neither is there to read.
    let bytes = match fs::read(&located.log) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(format!("{}: {error}", located.log.display())),
    };
    let log = String::from_utf8_lossy(&bytes).into_owned();
    let entries =
        crate::events::read(&located.events).map_err(|error| format!("{}: {error}", located.events.display()))?;
    Ok(Read {
        log,
        tests: crate::events::tests(&entries),
        events: told(entries),
        step_state,
    })
}

fn selected<'a>(events: &'a [Event], selector: &Selector) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|event| event.index > selector.after)
        .filter(|event| match (&selector.kind, &event.value) {
            (_, Err(_)) => true,
            (None, Ok(_)) => true,
            (Some(kind), Ok(_)) => event.kind() == Some(kind.as_str()),
        })
        .collect()
}

/// What a reused step says of itself: nothing ran in its run, and its evidence is a pass
/// made by another.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reused {
    /// The run that made the pass.
    run: String,
    pass: String,
}

/// The step's own word that it was reused: its `reused` event.
fn reused(events: &[Event]) -> Option<Reused> {
    // Only provable says so: a command's event of that kind is a command's.
    let event = events
        .iter()
        .find(|event| event.by == "provable" && event.kind() == Some("reused"))?;
    let value = event.value.as_ref().ok()?;
    Some(Reused {
        run: value.get("run")?.as_str()?.to_owned(),
        pass: value.get("pass").and_then(Value::as_str).unwrap_or_default().to_owned(),
    })
}

/// What a reader is told of a reused step: that nothing ran, where its evidence is, when that
/// run's step ended, and that run's events, each said to be of that run and not this one.
fn evidence(state: &Path, check: &str, stands: &Reused) -> Value {
    let there = locate(state, check, Some(&stands.run)).ok();
    let ended = there
        .as_ref()
        .and_then(|there| there.step.as_deref())
        .and_then(|step| serde_json::from_slice::<Value>(&fs::read(step).ok()?).ok())
        .and_then(|record| record.get("ended")?.as_str().map(str::to_owned));
    let events = there.as_ref().and_then(|there| read(there).ok()).map(|read| {
        read.events
            .iter()
            .map(|event| match &event.value {
                Ok(value) => json!({ "from_run": stands.run, "index": event.index, "at": event.at, "event": value }),
                Err(why) => json!({ "from_run": stands.run, "index": event.index, "at": event.at, "unreadable": why }),
            })
            .collect::<Vec<_>>()
    });
    json!({
        "run": stands.run,
        "pass": stands.pass,
        "ended": ended,
        "said": format!(
            "nothing ran in this run and nothing will: its evidence is the pass made in run {}{}",
            stands.run,
            match &ended {
                Some(ended) => format!(", which ended {ended}"),
                None => String::new(),
            }
        ),
        // That run's events, when its log is on this machine: of that run, not of this one.
        "events": events,
    })
}

/// A step's state as a reader is told it first: `reused` (nothing ran in this run), `ended`
/// (its record is written), `running` (its log has begun), or `not started`.
fn step_word(found: &Read, stands: Option<&Reused>) -> &'static str {
    match (stands, &found.step_state) {
        (Some(_), _) => "reused",
        (None, Some(state)) if state == "Reused" => "reused",
        (None, Some(_)) => "ended",
        (None, None) if found.log.is_empty() => "not started",
        (None, None) => "running",
    }
}

/// Whether a running step's silence is worth a look, at the read made at `read_at`: how long
/// its command has run, from its own `started` event, and how long its log has not grown,
/// from the file's time, against what its recorded runs make normal. A step whose command
/// has not started, or that has ended, has no silence to judge.
fn silence(located: &Located, found: &Read, read_at: &str, normal: &History, earlier: u32) -> Option<Wake> {
    if found.step_state.is_some() {
        return None;
    }
    let started = found.events.iter().find_map(|event| {
        let value = event.value.as_ref().ok()?;
        (event.by == "provable" && value["kind"] == "step" && value["phase"] == "started").then(|| millis(&event.at))?
    })?;
    let now = millis(read_at)?;
    let elapsed = Duration::from_millis(now.saturating_sub(started).max(0) as u64);
    let quiet = fs::metadata(&located.log)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|changed| SystemTime::now().duration_since(changed).ok());
    // Since the last thing said among its events, its own start included.
    let eventless = found
        .events
        .iter()
        .filter_map(|event| millis(&event.at))
        .max()
        .map(|last| Duration::from_millis(now.saturating_sub(last).max(0) as u64));
    // A test that hangs is said before the step it hangs: it is the narrower fact.
    test_overdue(normal, earlier, &running(found, now)).or_else(|| {
        due(
            normal,
            earlier,
            &Silence {
                elapsed: Some(elapsed),
                quiet,
                eventless,
            },
        )
    })
}

/// The step's tests that started and have not ended, each with how long it has run at
/// `now` (milliseconds since 1970), the longest first.
fn running(found: &Read, now: i64) -> Vec<(String, Duration)> {
    let mut running: Vec<(String, Duration)> = found
        .tests
        .iter()
        .flat_map(|tests| &tests.running)
        .filter_map(|(test, started)| {
            let ran = now.saturating_sub(millis(started)?).max(0) as u64;
            Some((test.clone(), Duration::from_millis(ran)))
        })
        .collect();
    running.sort_by_key(|test| std::cmp::Reverse(test.1));
    running
}

/// What a reader is told first, before anything it asked for: the check, the run that was
/// chosen for it, and the step's state there. A step where nothing ran says so here, where
/// it cannot be read past. From what a sample or a report returned.
pub fn first_line(found: &Value) -> String {
    let text = |field: &str| found[field].as_str().unwrap_or_default();
    let state = match (text("step"), found["state"].as_str()) {
        ("reused", _) => found["reused"]["said"]
            .as_str()
            .map(|said| format!("reused: {said}"))
            .unwrap_or_else(|| "reused: nothing ran in this run".to_owned()),
        // How long before this read it ended, where that is more than a moment: a step
        // that ended hours ago is an earlier run's, and is not taken for one just started.
        ("ended", Some(state)) => {
            let ago = found["ended_at"]
                .as_str()
                .and_then(millis)
                .zip(found["at"].as_str().and_then(millis))
                .map(|(ended, read)| (read - ended) / 1000)
                .filter(|seconds| *seconds >= 60);
            match ago {
                Some(seconds) if seconds >= 7200 => format!("ended ({state}) {} h before this read", seconds / 3600),
                Some(seconds) => format!("ended ({state}) {} min before this read", seconds / 60),
                None => format!("ended ({state})"),
            }
        }
        // A step that has not started, in a run that never got to it or has not yet.
        ("not started", _) => match (found["run_stopped"].as_str(), found["run_beginning"].as_bool()) {
            (Some(why), _) => format!("not started: the run ended with no report, saying: {why}"),
            (None, Some(true)) => "not started: the run is beginning and has not said what it runs".to_owned(),
            _ => "not started".to_owned(),
        },
        (word, _) => word.to_owned(),
    };
    // And of its tests, what a reader most needs: which is running longest, while it runs;
    // which never finished, once it is over.
    let names = |tests: &Value| {
        let named: Vec<&str> = tests
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|test| test.as_str().or(test["name"].as_str()))
            .collect();
        (named.len(), named.into_iter().take(3).collect::<Vec<_>>().join(", "))
    };
    let tests = match (&found["tests"]["running"], &found["tests"]["unfinished"]) {
        (running, _) if running.as_array().is_some_and(|running| !running.is_empty()) => format!(
            "; {} tests running, the longest {} for {:.1} s",
            names(running).0,
            running[0]["name"].as_str().unwrap_or_default(),
            running[0]["running_ms"].as_u64().unwrap_or(0) as f64 / 1000.0
        ),
        (_, unfinished) if unfinished.as_array().is_some_and(|unfinished| !unfinished.is_empty()) => {
            let (count, named) = names(unfinished);
            format!(
                "; {count} tests did not finish: {named}{}",
                if count > 3 { ", …" } else { "" }
            )
        }
        _ => String::new(),
    };
    let used = match serde_json::from_value::<provable_supervise::Usage>(found["usage"].clone()) {
        Ok(used) => {
            let how_much = match (found["running"].as_bool(), used.whole) {
                (Some(true), _) => "so far used",
                (_, true) => "used",
                (_, false) => "used at least",
            };
            format!("; {how_much} {}", crate::usage::said(&used))
        }
        Err(_) => String::new(),
    };
    let removed = found["removed"]
        .as_str()
        .map(|said| format!("; {said}"))
        .unwrap_or_default();
    format!(
        "provable sample: {} in run {}: {state}{tests}{used}{removed}",
        text("check"),
        text("run")
    )
}

static SAMPLES: AtomicUsize = AtomicUsize::new(0);

/// Take a sample: read the step, waiting with `selector.wait` for a selected event or the
/// step's end, record what was read, and return it as JSON.
pub fn sample(asked: &Asked) -> Result<Value, String> {
    // The run is chosen once; within it, the step's record is looked for on each read, since
    // it is written only when the step ends.
    let started = Instant::now();
    let deadline = asked
        .selector
        .wait
        .map(|seconds| started + Duration::from_secs(seconds));
    // A wait that begins before any run has said what it is (a reader started beside the
    // run it means to read) waits for one, as it would for anything else, and does not end
    // on there being nothing yet.
    let first = loop {
        match (locate(&asked.state, &asked.check, asked.run.as_deref()), deadline) {
            (Ok(first), _) => break first,
            // A run that was named, has said what it is, does not mean to run the step and
            // is over will never have it: that is known now, not when the time is up.
            (Err(why), Some(_)) if never(&asked.state, &asked.check, asked.run.as_deref()) => return Err(why),
            (Err(_), Some(deadline)) if Instant::now() < deadline => std::thread::sleep(POLL),
            (Err(why), None) => return Err(why),
            // The time is up and no run began: what was there instead says which of the
            // ways of there being none this was.
            (Err(why), Some(_)) => {
                return Err(format!(
                    "waited {:.1} s and no run began that has {}: {why}. {}",
                    started.elapsed().as_secs_f64(),
                    asked.check,
                    nothing_yet(&asked.state, &asked.check)
                ));
            }
        }
    };
    // How long the wait went before there was a run to read: none of it is the step's.
    let run_awaited_ms = started.elapsed().as_millis() as u64;
    // What a wait's silence is compared with: the check's recorded runs, and how often this
    // step has woken a reader for silence already.
    let waits = deadline.is_some();
    let normal = match waits {
        true => history(&asked.state, &asked.check, &first.run),
        false => History::default(),
    };
    let earlier = fs::read_dir(asked.state.join("samples").join(&first.run).join(&asked.check))
        .map(|entries| {
            entries
                .filter_map(|entry| serde_json::from_slice::<Value>(&fs::read(entry.ok()?.path()).ok()?).ok())
                .filter(|sample| sample["woke"] == "silence")
                .count() as u32
        })
        .unwrap_or(0);
    let policy = waits.then(|| thresholds(&normal, earlier).from);
    let mut wake: Option<Wake> = None;
    let (located, found, woke) = loop {
        let located = locate(&asked.state, &asked.check, Some(&first.run))?;
        let read_at = provable_steps::timestamp(SystemTime::now());
        // Whether the process running the run is gone, read before the step: a run that
        // ended normally has written the step's record by then.
        let runs = asked.state.join("runs");
        let gone = match run_record(&runs, &located.run) {
            Some(record) => !alive(record.pid),
            // A run that ended while it was beginning never said what it runs.
            None => run_beginning(&runs, &located.run).is_some_and(|beginning| !alive(beginning.pid)),
        };
        let found = read(&located)?;
        let any = !selected(&found.events, &asked.selector).is_empty();
        match deadline {
            None => break (located, found, "now"),
            // A reused step will say nothing more, whatever was asked for: a wait ends on
            // its word that nothing runs here, and is not left to the step's record.
            Some(_) if reused(&found.events).is_some() => break (located, found, "reused"),
            Some(_) if any => break (located, found, "event"),
            Some(_) if found.step_state.is_some() => break (located, found, "end"),
            // The run's process is gone and the step never ended: it will not end now. A
            // slow step and a dead one are told apart here, not at the timeout.
            Some(_) if gone => break (located, found, "gone"),
            Some(deadline) if Instant::now() >= deadline => break (located, found, "time"),
            Some(_) => {
                // Silence that its recorded runs do not make normal is worth a look before
                // the time is up: a slow step and a stuck one part ways here.
                wake = silence(&located, &found, &read_at, &normal, earlier)
                    .or_else(|| beginning_overdue(&asked.state, &located.run, &read_at, earlier));
                if wake.is_some() {
                    break (located, found, "silence");
                }
                std::thread::sleep(POLL)
            }
        }
    };
    let waited_ms = started.elapsed().as_millis() as u64;
    let chosen = selected(&found.events, &asked.selector);
    let tail: Vec<&str> = {
        let lines: Vec<&str> = found.log.lines().collect();
        lines[lines.len().saturating_sub(asked.selector.lines)..].to_vec()
    };
    let at = provable_steps::timestamp(SystemTime::now());
    let record = SampleRecord {
        run: located.run.clone(),
        check: asked.check.clone(),
        at: at.clone(),
        selector: asked.selector.clone(),
        log_bytes: found.log.len() as u64,
        log_events: found.events.len(),
        returned: chosen.iter().map(|event| event.index).collect(),
        step_state: found.step_state.clone(),
        woke: woke.to_owned(),
        waited_ms,
        run_awaited_ms: waits.then_some(run_awaited_ms),
        policy: policy.clone(),
        wake: wake.clone(),
    };
    let store = DirectoryStore::new(&asked.state);
    let stamp: String = at.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let name = Name::new(format!(
        "samples/{}/{}/{stamp}-{}-{}.json",
        located.run,
        asked.check,
        std::process::id(),
        SAMPLES.fetch_add(1, Ordering::Relaxed)
    ))
    .map_err(|e| e.to_string())?;
    provable_records::create(&store, &name, &record).map_err(|e| format!("{name}: {e}"))?;

    let stands = reused(&found.events);
    // When the step ended, from its record: a step that ended long before the read is an
    // earlier run's, which a reader waiting for a run of its own must not take for it.
    let ended_at = located
        .step
        .as_deref()
        .and_then(|step| serde_json::from_slice::<Value>(&fs::read(step).ok()?).ok())
        .and_then(|record| record.get("ended")?.as_str().map(str::to_owned));
    // What its processes used of the machine: all of it once the step is over, from its
    // record, and so far while its command runs.
    let usage = match &found.step_state {
        Some(_) => located
            .step
            .as_deref()
            .and_then(|step| serde_json::from_slice::<Value>(&fs::read(step).ok()?).ok())
            .map(|mut record| record["output"]["usage"].take())
            .filter(|usage| !usage.is_null()),
        None => crate::usage::newest(&asked.state.join("runs").join(&located.run), &asked.check)
            .and_then(|reading| serde_json::to_value(reading).ok()),
    };
    // What its command said of its tests: how many ended, which failed, and which started
    // and have not ended: running now with how long each has, or, the step being over,
    // never finished.
    let in_flight = running(&found, millis(&at).unwrap_or(0));
    let tests = found.tests.as_ref().map(|tests| {
        let mut said = json!({ "ended": tests.ended, "failed": tests.failed, "unread": tests.unread });
        match found.step_state {
            None => {
                said["running"] = in_flight
                    .iter()
                    .map(|(test, ran)| json!({ "name": test, "running_ms": ran.as_millis() as u64 }))
                    .collect()
            }
            Some(_) => said["unfinished"] = in_flight.iter().map(|(test, _)| json!(test)).collect(),
        }
        said
    });
    Ok(json!({
        "run": located.run,
        "check": asked.check,
        "at": at,
        "tests": tests,
        "step": step_word(&found, stands.as_ref()),
        "reused": stands.as_ref().map(|stands| evidence(&asked.state, &asked.check, stands)),
        "running": found.step_state.is_none() && stands.is_none(),
        "state": found.step_state,
        "woke": woke,
        "wake": wake,
        "policy": policy,
        "waited_ms": waited_ms,
        "run_awaited_ms": record.run_awaited_ms,
        // The run itself, where the step has not started: whether it is still beginning
        // (it has not said what it runs), and why it ended, when it ended with no report.
        "run_beginning": beginning(&asked.state.join("runs"), &located.run).is_some(),
        "run_stopped": run_stopped(&asked.state.join("runs"), &located.run),
        "ended_at": ended_at,
        // What the run printed, when it was old and went.
        "removed": crate::old_runs::removed(&asked.state, &located.run).map(|removed| removed.said()),
        "usage": usage,
        "log": located.log.display().to_string(),
        "log_bytes": record.log_bytes,
        "log_events": record.log_events,
        "events": chosen.iter().map(|event| event.told()).collect::<Vec<_>>(),
        "tail": tail,
        "record": name.to_string(),
    }))
}

/// A test's step in `run`: each line of `text` that starts `! ` is an event recorded at that
/// place in the command's output (a JSON object follows, or anything else, for one that could
/// not be read); every other line is the command's output.
#[cfg(test)]
fn fixture(state: &Path, run: &str, check: &str, text: &str) {
    let dir = state.join("runs").join(run);
    let log = crate::events::log(&dir, check);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut output = String::new();
    for line in text.lines() {
        match line.strip_prefix("! ") {
            Some(event) => {
                fs::write(&log, &output).unwrap();
                fixture_event(state, run, check, event);
            }
            None => output.push_str(&format!("{line}\n")),
        }
    }
    match output.is_empty() {
        true => drop(fs::remove_file(&log)),
        false => fs::write(&log, &output).unwrap(),
    }
}

/// One more event of a test's step, recorded now at the place its log has reached.
#[cfg(test)]
fn fixture_event(state: &Path, run: &str, check: &str, event: &str) {
    let dir = state.join("runs").join(run);
    let said = serde_json::from_str::<Value>(event).ok().filter(Value::is_object);
    let entry = crate::events::Entry {
        at: provable_steps::timestamp(SystemTime::now()),
        log_bytes: fs::metadata(crate::events::log(&dir, check))
            .map(|m| m.len())
            .unwrap_or(0),
        by: "command".into(),
        unreadable: said.is_none().then(|| format!("not a JSON object: {event}")),
        event: said,
    };
    crate::events::record(&dir, check, &entry).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A state folder with one run of `check` as `text` says it (see [`fixture`]), and, when
    /// `ended` names a state, the step's record of its end.
    fn state_with(run: &str, check: &str, log: &str, ended: Option<&str>) -> tempfile::TempDir {
        let state = tempfile::tempdir().unwrap();
        add_run(state.path(), run, check, log, ended);
        state
    }

    fn add_run(state: &Path, run: &str, check: &str, log: &str, ended: Option<&str>) {
        let dir = state.join("runs").join(run);
        fixture(state, run, check, log);
        if let Some(state_name) = ended {
            fs::create_dir_all(dir.join("steps")).unwrap();
            fs::write(
                dir.join("steps").join(format!("01_{check}.json")),
                json!({ "schema": "provable.step.v1", "state": state_name }).to_string(),
            )
            .unwrap();
        }
    }

    fn asked(state: &Path, check: &str, selector: Selector) -> Asked {
        Asked {
            state: state.to_owned(),
            check: check.into(),
            run: None,
            selector,
        }
    }

    fn selector() -> Selector {
        Selector {
            kind: None,
            after: 0,
            lines: 5,
            wait: None,
        }
    }

    fn indices(found: &Value) -> Vec<u64> {
        found["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["index"].as_u64().unwrap())
            .collect()
    }

    #[test]
    fn events_are_read_in_order_each_with_its_time_and_its_place_in_the_output() {
        let run = "20261206T010000000Z-1";
        let text = "# provable prove c\nplain line\n! {\"kind\": \"state\", \"state\": \"A\"}\n\
                    ! not json\n! [1, 2]\nmore output\n! {\"kind\": \"progress\", \"n\": 3}";
        let state = state_with(run, "c", text, None);
        let recorded = crate::events::file(&state.path().join("runs").join(run), "c");
        let found = events(&recorded).unwrap();
        assert_eq!(found.iter().map(|e| e.index).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert_eq!(found[0].kind(), Some("state"));
        // Its place is how much output there was when it happened, and it says when.
        assert_eq!(found[0].log_bytes, "# provable prove c\nplain line\n".len() as u64);
        assert_eq!(
            found[3].log_bytes,
            "# provable prove c\nplain line\nmore output\n".len() as u64
        );
        assert!(millis(&found[0].at).is_some() && found[0].by == "command");
        // What was recorded in place of an event is kept as one that could not be read.
        assert!(found[1].value.as_ref().unwrap_err().contains("not json"));
        assert!(found[2].value.as_ref().unwrap_err().contains("not a JSON object"));
        // A last line with no end is still being written: it is left for the next read.
        let mut file = fs::OpenOptions::new().append(true).open(&recorded).unwrap();
        std::io::Write::write_all(&mut file, b"{\"at\": \"2026").unwrap();
        assert_eq!(events(&recorded).unwrap().len(), 4);
    }

    #[test]
    fn nothing_in_the_output_is_an_event() {
        // Case 27: a loop matched `held` in `"held": null` and reported a state never reached.
        // And a line that looks like an event is output like any other: only what is
        // recorded as an event is one.
        let log = "{\"held\": null, \"deployed\": null, \"pending\": true}\nheld\n\
                   provable-event: {\"kind\": \"held\"}\n";
        let state = state_with("20261206T010000000Z-1", "deploy", log, None);
        let mut chosen = selector();
        chosen.kind = Some("held".into());
        let found = sample(&asked(state.path(), "deploy", chosen)).unwrap();
        assert_eq!(indices(&found), Vec::<u64>::new());
        assert_eq!(found["log_events"], 0);
        assert_eq!(found["running"], true);
    }

    #[test]
    fn a_sample_selects_by_kind_and_place_and_records_what_it_returned() {
        let log = "! {\"kind\": \"state\", \"state\": \"Creating\"}\n\
                   ! {\"kind\": \"progress\", \"progress\": 50}\n\
                   ! {\"kind\": \"state\", \"state\": \"Succeeded\"}\n\
                   ! oops\ndone\n";
        let state = state_with("20261206T010000000Z-1", "image", log, Some("Succeeded"));
        let mut chosen = selector();
        chosen.kind = Some("state".into());
        chosen.after = 1;
        let found = sample(&asked(state.path(), "image", chosen.clone())).unwrap();
        // The second state change, and the event that could not be read; not the first state
        // (already seen) nor the progress (another kind).
        assert_eq!(indices(&found), vec![3, 4]);
        assert_eq!(found["events"][0]["event"]["state"], "Succeeded");
        assert!(found["events"][1]["unreadable"].is_string());
        assert_eq!(found["running"], false);
        assert_eq!(found["state"], "Succeeded");
        assert_eq!(found["woke"], "now");
        assert_eq!(found["tail"].as_array().unwrap().last().unwrap(), "done");

        let record: SampleRecord =
            provable_records::decode(&fs::read(state.path().join(found["record"].as_str().unwrap())).unwrap()).unwrap();
        assert_eq!(record.returned, vec![3, 4]);
        assert_eq!(record.log_events, 4);
        assert_eq!(record.log_bytes, "done\n".len() as u64);
        assert_eq!(record.selector, chosen);
        assert_eq!(record.step_state.as_deref(), Some("Succeeded"));

        // Each sample is its own record; a second does not overwrite the first.
        let again = sample(&asked(state.path(), "image", selector())).unwrap();
        assert_ne!(again["record"], found["record"]);
    }

    #[test]
    fn the_newest_run_that_recorded_the_check_is_read() {
        let state = state_with("20261206T010000000Z-1", "c", "! {\"kind\": \"old\"}\n", Some("Failed"));
        add_run(
            state.path(),
            "20261206T020000000Z-2",
            "c",
            "! {\"kind\": \"new\"}\n",
            None,
        );
        add_run(state.path(), "20261206T030000000Z-3", "other", "x\n", None);
        let found = sample(&asked(state.path(), "c", selector())).unwrap();
        assert_eq!(found["run"], "20261206T020000000Z-2");
        assert_eq!(found["events"][0]["event"]["kind"], "new");

        let mut earlier = asked(state.path(), "c", selector());
        earlier.run = Some("20261206T010000000Z-1".into());
        assert_eq!(sample(&earlier).unwrap()["state"], "Failed");

        let missing = sample(&asked(state.path(), "absent", selector())).unwrap_err();
        assert!(missing.contains("no run under"), "{missing}");
    }

    #[test]
    fn a_wait_returns_when_a_selected_event_is_written() {
        let run = "20261206T010000000Z-1";
        let state = state_with(run, "slow", "starting\n! {\"kind\": \"progress\", \"n\": 1}\n", None);
        let folder = state.path().to_owned();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            // Another progress event first: not what the reader waits for.
            fixture_event(&folder, run, "slow", "{\"kind\": \"progress\", \"n\": 2}");
            std::thread::sleep(Duration::from_millis(400));
            fixture_event(&folder, run, "slow", "{\"kind\": \"state\", \"state\": \"Failed\"}");
        });
        let mut chosen = selector();
        chosen.kind = Some("state".into());
        chosen.wait = Some(30);
        let found = sample(&asked(state.path(), "slow", chosen)).unwrap();
        writer.join().unwrap();
        assert_eq!(found["woke"], "event");
        assert_eq!(indices(&found), vec![3]);
        let waited = found["waited_ms"].as_u64().unwrap();
        assert!((700..10_000).contains(&waited), "waited {waited} ms");
    }

    #[test]
    fn a_wait_returns_when_the_step_ends_or_the_time_is_up() {
        let run = "20261206T010000000Z-1";
        let state = state_with(run, "quiet", "nothing to say\n", None);
        let steps = state.path().join("runs").join(run).join("steps");
        let mut chosen = selector();
        chosen.wait = Some(1);
        let found = sample(&asked(state.path(), "quiet", chosen.clone())).unwrap();
        assert_eq!(found["woke"], "time");
        assert_eq!(found["running"], true);

        let ender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            fs::create_dir_all(&steps).unwrap();
            fs::write(steps.join("03_quiet.json"), json!({ "state": "Succeeded" }).to_string()).unwrap();
        });
        chosen.wait = Some(30);
        let found = sample(&asked(state.path(), "quiet", chosen)).unwrap();
        ender.join().unwrap();
        assert_eq!(found["woke"], "end");
        assert_eq!(found["state"], "Succeeded");
    }
}

#[cfg(test)]
mod runs {
    use super::*;

    fn write_run(state: &Path, run: &str, pid: u32, command: &str, checks: &[&str]) {
        let dir = state.join("runs").join(run);
        fs::create_dir_all(&dir).unwrap();
        let record = RunRecord {
            run: run.into(),
            pid,
            started: "2026-12-06T04:00:00.000Z".into(),
            command: command.into(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
            subject: None,
        };
        fs::write(dir.join("run.json"), provable_records::encode(&record).unwrap()).unwrap();
    }

    fn log(state: &Path, run: &str, check: &str, text: &str) {
        fixture(state, run, check, text);
    }

    /// A run that said it was beginning `ago` before now.
    fn write_beginning(state: &Path, run: &str, pid: u32, command: &str, ago: Duration) {
        let dir = state.join("runs").join(run);
        fs::create_dir_all(&dir).unwrap();
        let record = RunBeginning {
            run: run.into(),
            pid,
            started: provable_steps::timestamp(SystemTime::now() - ago),
            command: command.into(),
        };
        fs::write(dir.join("beginning.json"), provable_records::encode(&record).unwrap()).unwrap();
    }

    #[test]
    fn a_run_that_is_beginning_is_the_one_a_reader_means_before_it_says_what_it_runs() {
        let state = tempfile::tempdir().unwrap();
        // An earlier run has the step, ended.
        let earlier = "20261206T030000000Z-1";
        write_run(state.path(), earlier, u32::MAX, "check", &["slow"]);
        log(state.path(), earlier, "slow", "then\n");
        // A run is beginning: it is read, and said to be beginning.
        let run = "20261206T040000000Z-1";
        write_beginning(state.path(), run, std::process::id(), "check", Duration::ZERO);
        let found = sample(&asked(state.path(), "slow", None)).unwrap();
        assert_eq!(
            (found["run"].as_str(), found["step"].as_str()),
            (Some(run), Some("not started"))
        );
        assert_eq!(found["run_beginning"], true, "{found}");
        assert!(first_line(&found).ends_with("the run is beginning and has not said what it runs"));
        // A recheck that is beginning is not what a reader means.
        write_beginning(
            state.path(),
            "20261206T050000000Z-1",
            std::process::id(),
            "recheck",
            Duration::ZERO,
        );
        assert_eq!(sample(&asked(state.path(), "slow", None)).unwrap()["run"], run);
        // It says what it runs, and the step starts: a wait begun before either returns on it.
        let folder = state.path().to_owned();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            write_run(&folder, run, std::process::id(), "check", &["slow"]);
            fixture_event(&folder, run, "slow", "{\"kind\": \"step\", \"phase\": \"started\"}");
        });
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        writer.join().unwrap();
        assert_eq!(
            (found["woke"].as_str(), found["run"].as_str()),
            (Some("event"), Some(run))
        );
        assert_eq!(found["run_beginning"], false, "{found}");
    }

    #[test]
    fn a_run_that_ended_while_beginning_ends_a_wait_and_says_why() {
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T040000000Z-1";
        write_beginning(state.path(), run, u32::MAX, "check", Duration::ZERO);
        stopped(state.path(), run, "error: attribute 'checks' missing");
        let began = Instant::now();
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        assert!(began.elapsed() < Duration::from_secs(5));
        assert_eq!(found["woke"], "gone", "{found}");
        assert_eq!(found["run_stopped"], "error: attribute 'checks' missing");
        assert!(
            first_line(&found)
                .ends_with("not started: the run ended with no report, saying: error: attribute 'checks' missing"),
            "{}",
            first_line(&found)
        );
        // A run that says what it runs, and not this step, is not waited on.
        let other = "20261206T050000000Z-1";
        write_beginning(state.path(), other, std::process::id(), "check", Duration::ZERO);
        let folder = state.path().to_owned();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            write_run(&folder, other, std::process::id(), "check", &["fmt"]);
        });
        let why = sample(&asked(state.path(), "slow", Some(30))).unwrap_err();
        writer.join().unwrap();
        assert!(
            why.contains("recorded nothing of slow") && why.contains("it means to run fmt"),
            "{why}"
        );
    }

    #[test]
    fn a_beginning_longer_than_recorded_beginnings_wakes_a_wait() {
        let state = tempfile::tempdir().unwrap();
        // With no recorded beginning there is nothing to compare with: the wait runs its time.
        let run = "20261206T040000000Z-1";
        write_beginning(state.path(), run, std::process::id(), "check", Duration::from_secs(60));
        assert_eq!(sample(&asked(state.path(), "slow", Some(1))).unwrap()["woke"], "time");
        // One recorded run took two seconds to begin: sixty is long past twice that and the floor.
        let earlier = "20261206T030000000Z-1";
        fs::create_dir_all(state.path().join("runs").join(earlier)).unwrap();
        let began = RunBeginning {
            run: earlier.into(),
            pid: u32::MAX,
            started: "2026-12-06T03:59:58.000Z".into(),
            command: "check".into(),
        };
        fs::write(
            state.path().join("runs").join(earlier).join("beginning.json"),
            provable_records::encode(&began).unwrap(),
        )
        .unwrap();
        write_run(state.path(), earlier, u32::MAX, "check", &["fmt"]);
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        assert_eq!(found["woke"], "silence", "{found}");
        assert_eq!(found["wake"]["reason"], "beginning_overdue", "{found}");
        assert_eq!(found["wake"]["threshold_ms"], 10_000, "{found}");
        assert!(
            found["wake"]["from"]
                .as_str()
                .unwrap()
                .contains("the longest of the 1 recorded runs here took 2.0 s")
        );
    }

    /// The rule the thresholds are held to, over every history and count of earlier wakes: a
    /// wait is never woken sooner for having been woken before, nor sooner than the floor.
    #[test]
    fn no_threshold_falls_for_an_earlier_wake_or_below_the_floor() {
        use proptest::prelude::*;
        let seconds = || prop::option::of(0.0f64..100_000.0);
        crate::properties::holds(
            &(seconds(), seconds(), seconds(), 0u32..40),
            |(longest, quiet, gap, earlier)| {
                let history = History {
                    runs: 1,
                    longest_seconds: longest,
                    longest_quiet_seconds: quiet,
                    longest_event_gap_seconds: gap,
                    tests: Default::default(),
                };
                let (now, next) = (thresholds(&history, earlier), thresholds(&history, earlier + 1));
                for (now, next) in [
                    (now.overdue, next.overdue),
                    (now.quiet, next.quiet),
                    (now.eventless, next.eventless),
                ] {
                    prop_assert_eq!(now.is_some(), next.is_some());
                    if let (Some(now), Some(next)) = (now, next) {
                        prop_assert!(next >= now, "{:?} then {:?}", now, next);
                    }
                }
                prop_assert!(now.quiet.is_none_or(|quiet| quiet >= QUIET_FLOOR));
                prop_assert!(now.eventless.is_none_or(|gap| gap >= QUIET_FLOOR));
                prop_assert!(beginning_threshold(longest.unwrap_or(0.0), earlier) >= QUIET_FLOOR);
                prop_assert!(
                    beginning_threshold(longest.unwrap_or(0.0), earlier + 1)
                        >= beginning_threshold(longest.unwrap_or(0.0), earlier)
                );
                Ok(())
            },
        );
    }

    /// A run record may name any process number and any checks: reading it never panics,
    /// and a run means to run a name only when it names it or the family it is of.
    #[test]
    fn any_run_record_is_read_without_a_panic() {
        use proptest::prelude::*;
        crate::properties::holds(
            &(any::<u32>(), prop::collection::vec("[a-z.]{0,6}", 0..4), "[a-z.]{0,8}"),
            |(pid, checks, check)| {
                let record = RunRecord {
                    run: "r".into(),
                    pid,
                    started: String::new(),
                    command: "check".into(),
                    checks: checks.clone(),
                    subject: None,
                };
                let _ = alive(pid);
                let means = plans(&record, &check);
                let named = checks
                    .iter()
                    .any(|name| *name == check || check.starts_with(&format!("{name}.")));
                prop_assert_eq!(means, named);
                Ok(())
            },
        );
    }

    fn asked(state: &Path, check: &str, wait: Option<u64>) -> Asked {
        Asked {
            state: state.to_owned(),
            check: check.into(),
            run: None,
            selector: Selector {
                kind: None,
                after: 0,
                lines: 5,
                wait,
            },
        }
    }

    /// A process id that no process has now.
    fn ended_pid() -> u32 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[test]
    fn the_run_a_reader_means_is_the_one_running_that_plans_the_check() {
        // Case 30: an admit's run had not reached its tests; a recheck behind it had a log for
        // them, and so did an older run. The reader meant the admit's.
        let state = tempfile::tempdir().unwrap();
        let me = std::process::id();
        write_run(state.path(), "20261206T030000000Z-1", ended_pid(), "check", &["tests"]);
        log(state.path(), "20261206T030000000Z-1", "tests.cli", "old\n");
        write_run(
            state.path(),
            "20261206T032306866Z-2",
            me,
            "admit",
            &["compile", "tests"],
        );
        write_run(state.path(), "20261206T032400000Z-3", me, "recheck", &["tests"]);
        log(state.path(), "20261206T032400000Z-3", "tests.cli", "a recheck\n");

        let found = sample(&asked(state.path(), "tests.cli", None)).unwrap();
        assert_eq!(found["run"], "20261206T032306866Z-2");
        assert_eq!(found["running"], true);
        assert_eq!(found["log_bytes"], 0, "its step has not started: no log yet");

        // A check the running run plans is read from that run, even with no log anywhere yet.
        assert_eq!(
            sample(&asked(state.path(), "compile", None)).unwrap()["run"],
            "20261206T032306866Z-2"
        );

        // Once that run's process is gone, the newest run with a log is read: here the
        // recheck's, since no other has one newer.
        write_run(
            state.path(),
            "20261206T032306866Z-2",
            ended_pid(),
            "admit",
            &["compile", "tests"],
        );
        let found = sample(&asked(state.path(), "tests.cli", None)).unwrap();
        assert_eq!(found["run"], "20261206T032400000Z-3");
        assert!(
            sample(&asked(state.path(), "unplanned", None))
                .unwrap_err()
                .contains("no run under")
        );
    }

    #[test]
    fn a_wait_on_a_step_not_started_yet_returns_when_its_events_come() {
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T040000000Z-1";
        write_run(state.path(), run, std::process::id(), "check", &["slow"]);
        let folder = state.path().to_owned();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            fixture_event(&folder, run, "slow", "{\"kind\": \"step\", \"phase\": \"started\"}");
        });
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        writer.join().unwrap();
        assert_eq!(found["woke"], "event");
        assert_eq!(found["events"][0]["event"]["phase"], "started");
    }

    #[test]
    fn a_wait_begun_before_any_run_reads_the_run_that_begins_and_says_how_long_that_took() {
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T040000000Z-1";
        let folder = state.path().to_owned();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            write_run(&folder, run, std::process::id(), "check", &["slow"]);
            std::thread::sleep(Duration::from_millis(300));
            fixture_event(&folder, run, "slow", "{\"kind\": \"step\", \"phase\": \"started\"}");
        });
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        writer.join().unwrap();
        assert_eq!(found["woke"], "event", "{found}");
        // The time before there was a run is said apart from the time the step took to speak.
        let (before, all) = (
            found["run_awaited_ms"].as_u64().unwrap(),
            found["waited_ms"].as_u64().unwrap(),
        );
        assert!((400..10_000).contains(&before) && all >= before + 200, "{found}");
        // A sample that does not wait has no such time.
        assert!(sample(&asked(state.path(), "slow", None)).unwrap()["run_awaited_ms"].is_null());
    }

    #[test]
    fn a_wait_that_no_run_answers_says_what_was_there_instead() {
        // No state folder at all: the wrong place.
        let state = tempfile::tempdir().unwrap();
        let why = sample(&asked(&state.path().join("absent"), "tests", Some(1))).unwrap_err();
        assert!(why.contains("waited 1.") && why.contains("Nothing is at"), "{why}");
        // Runs that mean to run other steps, the newest over: a wrong name, and the names
        // that would have been right.
        write_run(
            state.path(),
            "20261206T040000000Z-1",
            u32::MAX - 7,
            "check",
            &["test", "fmt"],
        );
        let why = sample(&asked(state.path(), "tests", Some(1))).unwrap_err();
        assert!(why.contains("1 runs are under"), "{why}");
        assert!(why.contains("(check, started"), "{why}");
        assert!(why.contains("gone"), "{why}");
        assert!(why.contains("they mean to run fmt, test and not tests"), "{why}");
        // A run still going that does not mean to run it is said to be running.
        write_run(
            state.path(),
            "20261206T050000000Z-1",
            std::process::id(),
            "check",
            &["fmt"],
        );
        let why = sample(&asked(state.path(), "tests", Some(1))).unwrap_err();
        assert!(
            why.contains("20261206T050000000Z-1 (check") && why.contains("still running"),
            "{why}"
        );
    }

    #[test]
    fn a_wait_on_a_named_run_that_is_over_and_never_meant_the_step_ends_at_once() {
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T040000000Z-1";
        write_run(state.path(), run, u32::MAX - 7, "check", &["fmt"]);
        let mut waiting = asked(state.path(), "tests", Some(30));
        waiting.run = Some(run.into());
        let began = Instant::now();
        let why = sample(&waiting).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(5), "{why}");
        assert!(why.contains("recorded nothing of tests"), "{why}");
        // One that has not said what it is may still begin: the wait goes on to its time.
        waiting.run = Some("20261206T060000000Z-1".into());
        waiting.selector.wait = Some(1);
        let why = sample(&waiting).unwrap_err();
        assert!(why.contains("waited 1."), "{why}");
    }

    #[test]
    fn a_step_that_ended_long_before_the_read_says_so_first() {
        let found = json!({
            "check": "tests", "run": "r", "step": "ended", "state": "Succeeded",
            "ended_at": "2026-12-06T01:00:00.000Z", "at": "2026-12-06T04:30:00.000Z",
        });
        assert_eq!(
            first_line(&found),
            "provable sample: tests in run r: ended (Succeeded) 3 h before this read"
        );
        let mut just = found.clone();
        just["at"] = json!("2026-12-06T01:00:20.000Z");
        assert_eq!(first_line(&just), "provable sample: tests in run r: ended (Succeeded)");
    }

    #[test]
    fn a_wait_on_a_run_whose_process_is_gone_returns_at_once() {
        // Case 24: a slow step and a dead one looked alike until the time was up.
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T040000000Z-1";
        write_run(state.path(), run, ended_pid(), "check", &["dead"]);
        log(
            state.path(),
            run,
            "dead",
            "! {\"kind\": \"step\", \"phase\": \"started\"}\nworking\n",
        );
        let mut waiting = asked(state.path(), "dead", Some(30));
        waiting.run = Some(run.into());
        waiting.selector.after = 1;
        let found = sample(&waiting).unwrap();
        assert_eq!(found["woke"], "gone");
        assert!(found["waited_ms"].as_u64().unwrap() < 5_000, "{found}");
        assert_eq!(found["running"], true, "no record of its end");
    }
}

/// Milliseconds since 1970 of a timestamp as provable writes them
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`); none for anything else.
pub(crate) fn millis(at: &str) -> Option<i64> {
    let b = at.as_bytes();
    if b.len() != 24 || b[4] != b'-' || b[10] != b'T' || b[19] != b'.' || b[23] != b'Z' {
        return None;
    }
    let n = |from: usize, to: usize| at.get(from..to)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hh, mm, ss, ms) = (n(11, 13)?, n(14, 16)?, n(17, 19)?, n(20, 23)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((((days * 24 + hh) * 60 + mm) * 60 + ss) * 1000 + ms)
}

/// How well a step was looked at, from its events and the samples taken of it: which events
/// a reader asked for were seen (recall), which samples found something (precision), and how
/// long each seen event waited to be seen (staleness). From records alone.
pub fn report(state: &Path, check: &str, run: Option<&str>) -> Result<Value, String> {
    let located = locate(state, check, run)?;
    let found = read(&located)?;
    let folder = state.join("samples").join(&located.run).join(check);
    // A step where nothing ran is not scored: zeros would read as a step watched poorly,
    // and there was nothing to watch. It says where the evidence is instead.
    let stands = reused(&found.events);
    if stands.is_some() || found.step_state.as_deref() == Some("Reused") {
        let taken = fs::read_dir(&folder).map(|entries| entries.count()).unwrap_or(0);
        let reused = stands.as_ref().map(|stands| evidence(state, check, stands));
        let why = match &reused {
            Some(reused) => format!(
                "nothing ran in this run; reused from run {}{}",
                reused["run"].as_str().unwrap_or_default(),
                match reused["ended"].as_str() {
                    Some(ended) => format!(" at {ended}"),
                    None => String::new(),
                }
            ),
            None => "nothing ran in this run; it was reused".to_owned(),
        };
        return Ok(json!({
            "run": located.run,
            "check": check,
            "step": "reused",
            "state": found.step_state,
            "scored": false,
            "why": why,
            "reused": reused,
            "samples": taken,
        }));
    }
    let mut samples: Vec<(String, Value)> = fs::read_dir(&folder)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    let value: Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
                    Some((name, value))
                })
                .collect()
        })
        .unwrap_or_default();
    samples.sort_by(|a, b| a.1["at"].as_str().cmp(&b.1["at"].as_str()));

    // What any reader asked for: events of the kinds its selector names, or all.
    let kinds: Vec<Option<String>> = samples
        .iter()
        .map(|(_, s)| s["selector"]["kind"].as_str().map(str::to_owned))
        .collect();
    let wanted = |event: &Event| {
        kinds
            .iter()
            .any(|kind| kind.is_none() || kind.as_deref() == event.kind())
    };
    let mut seen = vec![];
    let mut missed = vec![];
    for event in found.events.iter().filter(|e| wanted(e)) {
        let by = samples.iter().find(|(_, s)| {
            s["returned"]
                .as_array()
                .is_some_and(|r| r.iter().any(|i| i.as_u64() == Some(event.index as u64)))
        });
        let Some((name, s)) = by else {
            missed.push(json!({ "index": event.index, "kind": event.kind() }));
            continue;
        };
        // An event says when it happened and a sample when it read: how long the event
        // waited to be seen is the one from the other, with nothing to bound or guess.
        let staleness_ms = match (millis(&event.at), s["at"].as_str().and_then(millis)) {
            (Some(happened), Some(read)) => Some((read - happened).max(0)),
            _ => None,
        };
        seen.push(json!({
            "index": event.index,
            "kind": event.kind(),
            "at": event.at,
            "seen_by": name,
            "seen_at": s["at"],
            "staleness_ms": staleness_ms,
        }));
    }
    // Each wake on silence, judged by what became of the step: one whose step then passed
    // woke its reader for a step that was only slow, and its threshold was early; one whose
    // step ended any other way, or has not ended, found what it was there to find.
    let ended = located
        .step
        .as_deref()
        .and_then(|step| serde_json::from_slice::<Value>(&fs::read(step).ok()?).ok())
        .and_then(|record| record["ended"].as_str().and_then(millis));
    let wakes: Vec<Value> = samples
        .iter()
        .filter(|(_, s)| s["woke"] == "silence")
        .map(|(name, s)| {
            let later = match (ended, s["at"].as_str().and_then(millis)) {
                (Some(ended), Some(at)) => format!(" {:.1} s later", (ended - at).max(0) as f64 / 1000.0),
                _ => String::new(),
            };
            let (found, then) = match found.step_state.as_deref() {
                None => (true, "the step has not ended: still silent, or stuck".to_owned()),
                Some("Succeeded") => (
                    false,
                    format!("the step passed{later}: it was slow, not stuck, and the threshold was early"),
                ),
                Some(state) => (true, format!("the step ended {state}{later}")),
            };
            json!({
                "sample": name,
                "reason": s["wake"]["reason"],
                "observed_ms": s["wake"]["observed_ms"],
                "threshold_ms": s["wake"]["threshold_ms"],
                "from": s["wake"]["from"],
                "found": found,
                "then": then,
            })
        })
        .collect();
    let found_by_wake = |name: &String| {
        wakes
            .iter()
            .any(|wake| wake["sample"] == name.as_str() && wake["found"] == true)
    };
    let useful: Vec<&String> = samples
        .iter()
        .filter(|(name, s)| {
            s["returned"].as_array().is_some_and(|r| !r.is_empty())
                || matches!(s["woke"].as_str(), Some("end") | Some("gone"))
                || found_by_wake(name)
        })
        .map(|(name, _)| name)
        .collect();
    let empty: Vec<&String> = samples
        .iter()
        .map(|(name, _)| name)
        .filter(|name| !useful.contains(name))
        .collect();
    let wanted_count = seen.len() + missed.len();
    Ok(json!({
        "run": located.run,
        "check": check,
        "step": step_word(&found, None),
        "state": found.step_state,
        "scored": true,
        "samples": samples.len(),
        "events": found.events.len(),
        "recall": { "wanted": wanted_count, "seen": seen.len(), "missed": missed },
        "precision": { "samples": samples.len(), "useful": useful.len(), "empty": empty },
        "wakes": wakes,
        "staleness": seen,
        "staleness_ms_max": seen.iter().filter_map(|s| s["staleness_ms"].as_i64()).max(),
    }))
}

#[cfg(test)]
mod reports {
    use super::*;

    #[test]
    fn timestamps_read_back_as_milliseconds() {
        assert_eq!(millis("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(millis("1970-01-02T00:00:01.250Z"), Some(86_401_250));
        assert_eq!(
            millis("2026-12-06T04:26:49.077Z").unwrap() - millis("2026-12-06T04:26:48.000Z").unwrap(),
            1_077
        );
        assert_eq!(millis("not a time"), None);
    }

    #[test]
    fn a_report_says_what_was_seen_missed_and_how_late() {
        let state = tempfile::tempdir().unwrap();
        let run = "20261206T050000000Z-1";
        fixture(state.path(), run, "job", "! {\"kind\": \"state\", \"state\": \"A\"}\n");
        let append = |event: &str| fixture_event(state.path(), run, "job", event);
        let ask = |kind: Option<&str>, after: usize, wait: Option<u64>| Asked {
            state: state.path().to_owned(),
            check: "job".into(),
            run: Some(run.into()),
            selector: Selector {
                kind: kind.map(str::to_owned),
                after,
                lines: 0,
                wait,
            },
        };

        // Event 1 was there for a while before the first look.
        std::thread::sleep(Duration::from_millis(300));
        sample(&ask(Some("state"), 0, None)).unwrap();
        // A wait that an event written during it ends: event 3 (event 2 is another kind).
        let writer = {
            let folder = state.path().to_owned();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                fixture_event(&folder, run, "job", "{\"kind\": \"progress\", \"n\": 1}");
                fixture_event(&folder, run, "job", "{\"kind\": \"state\", \"state\": \"B\"}");
            })
        };
        sample(&ask(Some("state"), 1, Some(30))).unwrap();
        writer.join().unwrap();
        // Event 4 is written and nobody asks again before a look that finds nothing new of its
        // kind; event 5 is written after every look.
        append("{\"kind\": \"state\", \"state\": \"C\"}");
        sample(&ask(Some("other"), 0, None)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        sample(&ask(Some("state"), 3, None)).unwrap();
        append("{\"kind\": \"state\", \"state\": \"D\"}");

        let found = report(state.path(), "job", Some(run)).unwrap();
        assert_eq!(found["samples"], 4);
        assert_eq!(found["events"], 5);
        // Wanted: the state events (1, 3, 4, 5); the progress event no reader asked for.
        assert_eq!(found["recall"]["wanted"], 4);
        assert_eq!(found["recall"]["seen"], 3);
        assert_eq!(found["recall"]["missed"][0]["index"], 5);
        // The sample asking for "other" found nothing: it is the one empty one.
        assert_eq!(found["precision"]["useful"], 3);
        assert_eq!(found["precision"]["empty"].as_array().unwrap().len(), 1);

        let by_index = |i: u64| {
            found["staleness"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["index"] == i)
                .unwrap()
                .clone()
        };
        // How long each waited to be seen is the read's time less the event's own: event 1
        // sat for as long as nobody looked; event 3 was seen within a poll or so of being
        // written, by the wait; event 4 waited for the next look that asked for its kind.
        let stale = |i: u64| by_index(i)["staleness_ms"].as_i64().unwrap();
        assert!((300..5_000).contains(&stale(1)), "{}", stale(1));
        assert!((0..300).contains(&stale(3)), "{}", stale(3));
        assert!((50..5_000).contains(&stale(4)), "{}", stale(4));
        assert_eq!(found["staleness_ms_max"], stale(1).max(stale(4)));
        assert!(by_index(3)["at"].is_string() && by_index(3)["seen_at"].is_string());
    }
}
