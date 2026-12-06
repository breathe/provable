//! `provable sample`: read a check's step, while it runs or after it ends, aimed at what the
//! reader wants to know (docs/design.md, Sampling a run, and when to look).
//!
//! A command says a change of state as an event: one line of its own output, `provable-event: `
//! and a JSON object with a `kind`. The line reaches the step's log through the descriptor the
//! command already writes to, so the log stays whole and events are a marked subset of it. A
//! sample reads the log and the step record, changes neither, and records itself
//! (`samples/<run>/<check>/<at>.json`), so what a reader saw, and when, can be judged later
//! from records alone.

use provable_records::{DirectoryStore, Name, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// What starts an event line in a step's log.
pub const EVENT_PREFIX: &str = "provable-event: ";

/// One event line of a log.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Its place among the log's events, from 1.
    pub index: usize,
    /// Where its line starts in the log, in bytes.
    pub byte: u64,
    /// The JSON object it carries, or why its line could not be read as one, with the line.
    pub value: Result<Value, String>,
}

impl Event {
    fn kind(&self) -> Option<&str> {
        self.value.as_ref().ok()?.get("kind")?.as_str()
    }
}

/// The events of a log, in order: each line that starts with `provable-event: `. A line with
/// the prefix whose rest is not a JSON object is an event that could not be read, kept with
/// its line rather than skipped.
pub fn events(log: &str) -> Vec<Event> {
    let mut found = vec![];
    let mut byte = 0u64;
    for line in log.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        if let Some(rest) = text.strip_prefix(EVENT_PREFIX) {
            let value = match serde_json::from_str::<Value>(rest) {
                Ok(object @ Value::Object(_)) => Ok(object),
                Ok(_) => Err(format!("not a JSON object: {text}")),
                Err(error) => Err(format!("{error}: {text}")),
            };
            found.push(Event {
                index: found.len() + 1,
                byte,
                value,
            });
        }
        byte += line.len() as u64;
    }
    found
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
    /// The first read, when the sample began: when, and how far into the log it went. An
    /// event past `began_events` was written during the wait, so it was seen within one poll
    /// of being written.
    pub began_at: String,
    pub began_bytes: u64,
    pub began_events: usize,
    /// How often a wait read the log, in milliseconds.
    pub poll_ms: u64,
    /// For a wait: what its silence was compared with, or why with nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// For a sample that woke on silence (`woke` is `silence`): which, and by how much.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<Wake>,
}

impl Schema for SampleRecord {
    const SCHEMA: &'static str = "provable.sample.v3";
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
}

/// Why a wait ended on silence: the step has run longer than its recorded runs make normal
/// (`overdue`), or has said nothing for longer than they did (`quiet`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wake {
    pub reason: String,
    pub observed_ms: u64,
    pub threshold_ms: u64,
    /// Where the threshold came from, in words.
    pub from: String,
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
    }
    found
}

/// The least a quiet stretch is before it is worth a look, whatever the history says: a
/// command that has always been chatty is not looked at for pausing a few seconds.
const QUIET_FLOOR: Duration = Duration::from_secs(10);
/// What is added to a step's longest run before it is overdue, beside half again.
const OVERDUE_SLACK: Duration = Duration::from_secs(5);

/// When a running step's silence is worth a look, from what its recorded runs make normal:
/// how long its command may run before it is overdue, how long it may say nothing, and
/// where each came from. Each earlier wake of this step doubles both, so a reader that
/// looked and went back to waiting is not woken again at once.
pub fn thresholds(history: &History, earlier: u32) -> (Option<Duration>, Option<Duration>, String) {
    let again = 2f64.powi(earlier.min(16) as i32);
    let overdue = history
        .longest_seconds
        .map(|longest| Duration::from_secs_f64((longest * 1.5 + OVERDUE_SLACK.as_secs_f64()) * again));
    let quiet = history
        .longest_quiet_seconds
        .map(|longest| Duration::from_secs_f64((longest * 2.0).max(QUIET_FLOOR.as_secs_f64()) * again));
    let said = |seconds: Option<f64>| seconds.map_or("unmeasured".to_owned(), |seconds| format!("{seconds:.1} s"));
    let from = match history.runs {
        0 => "none: no recorded run of this check ran its command and passed here, so the wait ends only on what \
              was asked for, the step's end, or its time"
            .to_owned(),
        runs => format!(
            "{runs} recorded runs that passed: the longest took {}, and the longest went {} without output; \
             overdue past half again the first plus {} s, quiet past twice the second (at least {} s){}",
            said(history.longest_seconds),
            said(history.longest_quiet_seconds),
            OVERDUE_SLACK.as_secs(),
            QUIET_FLOOR.as_secs(),
            match earlier {
                0 => String::new(),
                earlier => format!(", each doubled {earlier} times for the earlier wakes of this step"),
            }
        ),
    };
    (overdue, quiet, from)
}

/// Whether a running step's silence is worth a look now: it has run for `elapsed` and said
/// nothing for `quiet`.
pub fn due(history: &History, earlier: u32, elapsed: Option<Duration>, quiet: Option<Duration>) -> Option<Wake> {
    let (overdue_after, quiet_after, from) = thresholds(history, earlier);
    let past = |reason: &str, observed: Option<Duration>, threshold: Option<Duration>| match (observed, threshold) {
        (Some(observed), Some(threshold)) if observed > threshold => Some(Wake {
            reason: reason.to_owned(),
            observed_ms: observed.as_millis() as u64,
            threshold_ms: threshold.as_millis() as u64,
            from: from.clone(),
        }),
        _ => None,
    };
    past("overdue", elapsed, overdue_after).or_else(|| past("quiet", quiet, quiet_after))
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
}

impl Schema for RunRecord {
    const SCHEMA: &'static str = "provable.run.v1";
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
fn alive(pid: u32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid as i32) else {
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
    pub step: Option<PathBuf>,
}

/// The step of `check` in `run`, or in the newest run that has a log for it.
pub fn locate(state: &Path, check: &str, run: Option<&str>) -> Result<Located, String> {
    if check.is_empty() || check.contains('/') {
        return Err(format!("{check:?} is not a check's name"));
    }
    let runs = state.join("runs");
    let log_of = |run: &str| runs.join(run).join("logs").join(format!("{check}.log"));
    let run = match run {
        Some(run) => {
            let planned = run_record(&runs, run).is_some_and(|record| plans(&record, check));
            if !log_of(run).is_file() && !planned {
                return Err(format!(
                    "run {run} has no log for {check} (looked for {})",
                    log_of(run).display()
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
            let running = names.iter().rev().find(|run| {
                run_record(&runs, run)
                    .is_some_and(|record| record.command != "recheck" && plans(&record, check) && alive(record.pid))
            });
            match running {
                Some(run) => run.clone(),
                None => names
                    .into_iter()
                    .rev()
                    .find(|run| log_of(run).is_file())
                    .ok_or_else(|| format!("no run under {} has a log for {check}", runs.display()))?,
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
        run,
        step,
    })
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
    step_state: Option<String>,
}

fn read(located: &Located) -> Result<Read, String> {
    // The record first: a step whose record exists has a whole log, so a read that sees the
    // record never sees a log shorter than the step's.
    let step_state = located.step.as_deref().and_then(step_state);
    // A run that means to run the check may not have reached it: its log is not there yet.
    let bytes = match fs::read(&located.log) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(error) => return Err(format!("{}: {error}", located.log.display())),
    };
    let log = String::from_utf8_lossy(&bytes).into_owned();
    let events = events(&log);
    Ok(Read {
        log,
        events,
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
    let event = events.iter().find(|event| event.kind() == Some("reused"))?;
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
                Ok(value) => json!({ "from_run": stands.run, "index": event.index, "event": value }),
                Err(why) => json!({ "from_run": stands.run, "index": event.index, "unreadable": why }),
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
        (value["kind"] == "step" && value["phase"] == "started").then(|| value["at"].as_str().and_then(millis))?
    })?;
    let now = millis(read_at)?;
    let elapsed = Duration::from_millis(now.saturating_sub(started).max(0) as u64);
    let quiet = fs::metadata(&located.log)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|changed| SystemTime::now().duration_since(changed).ok());
    due(normal, earlier, Some(elapsed), quiet)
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
        ("ended", Some(state)) => format!("ended ({state})"),
        (word, _) => word.to_owned(),
    };
    format!("provable sample: {} in run {}: {state}", text("check"), text("run"))
}

static SAMPLES: AtomicUsize = AtomicUsize::new(0);

/// Take a sample: read the step, waiting with `selector.wait` for a selected event or the
/// step's end, record what was read, and return it as JSON.
pub fn sample(asked: &Asked) -> Result<Value, String> {
    // The run is chosen once; within it, the step's record is looked for on each read, since
    // it is written only when the step ends.
    let first = locate(&asked.state, &asked.check, asked.run.as_deref())?;
    let started = Instant::now();
    let deadline = asked
        .selector
        .wait
        .map(|seconds| started + Duration::from_secs(seconds));
    let mut began: Option<(String, u64, usize)> = None;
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
    let policy = waits.then(|| thresholds(&normal, earlier).2);
    let mut wake: Option<Wake> = None;
    let (located, found, woke) = loop {
        let located = locate(&asked.state, &asked.check, Some(&first.run))?;
        let read_at = provable_steps::timestamp(SystemTime::now());
        // Whether the process running the run is gone, read before the step: a run that
        // ended normally has written the step's record by then.
        let gone = run_record(&asked.state.join("runs"), &located.run).is_some_and(|record| !alive(record.pid));
        let found = read(&located)?;
        began.get_or_insert((read_at.clone(), found.log.len() as u64, found.events.len()));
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
                wake = silence(&located, &found, &read_at, &normal, earlier);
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
        began_at: began.as_ref().map(|b| b.0.clone()).unwrap_or_default(),
        began_bytes: began.as_ref().map_or(0, |b| b.1),
        began_events: began.as_ref().map_or(0, |b| b.2),
        poll_ms: POLL.as_millis() as u64,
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
    Ok(json!({
        "run": located.run,
        "check": asked.check,
        "step": step_word(&found, stands.as_ref()),
        "reused": stands.as_ref().map(|stands| evidence(&asked.state, &asked.check, stands)),
        "running": found.step_state.is_none() && stands.is_none(),
        "state": found.step_state,
        "woke": woke,
        "wake": wake,
        "policy": policy,
        "waited_ms": waited_ms,
        "log": located.log.display().to_string(),
        "log_bytes": record.log_bytes,
        "log_events": record.log_events,
        "events": chosen.iter().map(|event| match &event.value {
            Ok(value) => json!({ "index": event.index, "byte": event.byte, "event": value }),
            Err(why) => json!({ "index": event.index, "byte": event.byte, "unreadable": why }),
        }).collect::<Vec<_>>(),
        "tail": tail,
        "record": name.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A state folder with one run of `check` whose log holds `log`, and, when `ended` names a
    /// state, the step's record of its end.
    fn state_with(run: &str, check: &str, log: &str, ended: Option<&str>) -> tempfile::TempDir {
        let state = tempfile::tempdir().unwrap();
        add_run(state.path(), run, check, log, ended);
        state
    }

    fn add_run(state: &Path, run: &str, check: &str, log: &str, ended: Option<&str>) {
        let dir = state.join("runs").join(run);
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::write(dir.join("logs").join(format!("{check}.log")), log).unwrap();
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
    fn events_are_the_marked_lines_in_order_with_their_place() {
        let log = "# provable check c\nplain line\nprovable-event: {\"kind\": \"state\", \"state\": \"A\"}\n\
                   provable-event: not json\nprovable-event: [1, 2]\nprovable-event: {\"kind\": \"progress\", \"n\": 3}";
        let found = events(log);
        assert_eq!(found.iter().map(|e| e.index).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert_eq!(found[0].kind(), Some("state"));
        assert_eq!(found[0].byte, "# provable check c\nplain line\n".len() as u64);
        // A prefixed line that is not a JSON object is an event that could not be read,
        // returned with its line, not skipped.
        assert!(found[1].value.as_ref().unwrap_err().contains("not json"));
        assert!(found[2].value.as_ref().unwrap_err().contains("not a JSON object"));
        // The last line need not end in a newline: a running command may not have finished it.
        assert_eq!(found[3].kind(), Some("progress"));
    }

    #[test]
    fn text_that_merely_contains_a_word_is_not_an_event() {
        // Case 27: a loop matched `held` in `"held": null` and reported a state never reached.
        let log = "{\"held\": null, \"deployed\": null, \"pending\": true}\nheld\n";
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
        let log = "provable-event: {\"kind\": \"state\", \"state\": \"Creating\"}\n\
                   provable-event: {\"kind\": \"progress\", \"progress\": 50}\n\
                   provable-event: {\"kind\": \"state\", \"state\": \"Succeeded\"}\n\
                   provable-event: oops\ndone\n";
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
        assert_eq!(record.log_bytes, log.len() as u64);
        assert_eq!(record.selector, chosen);
        assert_eq!(record.step_state.as_deref(), Some("Succeeded"));

        // Each sample is its own record; a second does not overwrite the first.
        let again = sample(&asked(state.path(), "image", selector())).unwrap();
        assert_ne!(again["record"], found["record"]);
    }

    #[test]
    fn the_newest_run_with_a_log_for_the_check_is_read() {
        let state = state_with(
            "20261206T010000000Z-1",
            "c",
            "provable-event: {\"kind\": \"old\"}\n",
            Some("Failed"),
        );
        add_run(
            state.path(),
            "20261206T020000000Z-2",
            "c",
            "provable-event: {\"kind\": \"new\"}\n",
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
        let state = state_with(
            run,
            "slow",
            "starting\nprovable-event: {\"kind\": \"progress\", \"n\": 1}\n",
            None,
        );
        let log = state.path().join("runs").join(run).join("logs").join("slow.log");
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
            // Another progress event first: not what the reader waits for.
            writeln!(file, "provable-event: {{\"kind\": \"progress\", \"n\": 2}}").unwrap();
            std::thread::sleep(Duration::from_millis(400));
            writeln!(file, "provable-event: {{\"kind\": \"state\", \"state\": \"Failed\"}}").unwrap();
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
    use std::io::Write;

    fn write_run(state: &Path, run: &str, pid: u32, command: &str, checks: &[&str]) {
        let dir = state.join("runs").join(run);
        fs::create_dir_all(&dir).unwrap();
        let record = RunRecord {
            run: run.into(),
            pid,
            started: "2026-12-06T04:00:00.000Z".into(),
            command: command.into(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
        };
        fs::write(dir.join("run.json"), provable_records::encode(&record).unwrap()).unwrap();
    }

    fn log(state: &Path, run: &str, check: &str, text: &str) {
        let logs = state.join("runs").join(run).join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join(format!("{check}.log")), text).unwrap();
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
        let logs = state.path().join("runs").join(run).join("logs");
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            fs::create_dir_all(&logs).unwrap();
            let mut file = fs::File::create(logs.join("slow.log")).unwrap();
            writeln!(file, "provable-event: {{\"kind\": \"step\", \"phase\": \"started\"}}").unwrap();
        });
        let found = sample(&asked(state.path(), "slow", Some(30))).unwrap();
        writer.join().unwrap();
        assert_eq!(found["woke"], "event");
        assert_eq!(found["events"][0]["event"]["phase"], "started");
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
            "provable-event: {\"kind\": \"step\", \"phase\": \"started\"}\nworking\n",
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
fn millis(at: &str) -> Option<i64> {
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

/// How well a step was looked at, from its log and the samples taken of it: which events a
/// reader asked for were seen (recall), which samples found something (precision), and how
/// long each seen event waited to be seen, at most (staleness). From records alone.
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
    // Every read whose extent is known: when, and how many events the log held then.
    let mut reads: Vec<(i64, usize)> = vec![];
    for (_, s) in &samples {
        if let (Some(at), Some(n)) = (s["began_at"].as_str().and_then(millis), s["began_events"].as_u64()) {
            reads.push((at, n as usize));
        }
        if let (Some(at), Some(n)) = (s["at"].as_str().and_then(millis), s["log_events"].as_u64()) {
            reads.push((at, n as usize));
        }
    }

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
        let poll = s["poll_ms"].as_u64();
        let began_events = s["began_events"].as_u64().map(|n| n as usize);
        let waited = s["waited_ms"].as_u64().unwrap_or(0) > 0;
        let looked = s["began_at"]
            .as_str()
            .and_then(millis)
            .or_else(|| s["at"].as_str().and_then(millis));
        // Written during the sample's own wait: seen within one poll of being written.
        // Otherwise: no later than the first look that had it, and no earlier than the last
        // read that did not.
        let (bound_ms, because) = match (began_events, poll) {
            (Some(n), Some(poll)) if waited && event.index > n => (Some(poll as i64), "written during the wait"),
            _ => {
                let absent = looked.and_then(|looked| {
                    reads
                        .iter()
                        .filter(|(at, n)| *at <= looked && *n < event.index)
                        .map(|(at, _)| *at)
                        .max()
                });
                match (looked, absent) {
                    (Some(looked), Some(absent)) => (Some(looked - absent), "since the last read without it"),
                    _ => (None, "written before the first look"),
                }
            }
        };
        seen.push(json!({
            "index": event.index,
            "kind": event.kind(),
            "seen_by": name,
            "staleness_ms_at_most": bound_ms,
            "because": because,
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
        "staleness_ms_at_most": seen.iter().filter_map(|s| s["staleness_ms_at_most"].as_i64()).max(),
    }))
}

#[cfg(test)]
mod reports {
    use super::*;
    use std::io::Write;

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
        let logs = state.path().join("runs").join(run).join("logs");
        fs::create_dir_all(&logs).unwrap();
        let log = logs.join("job.log");
        fs::write(&log, "provable-event: {\"kind\": \"state\", \"state\": \"A\"}\n").unwrap();
        let append = |line: &str| {
            let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
            writeln!(file, "{line}").unwrap();
        };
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

        // Seen at once: event 1, already there before any look.
        sample(&ask(Some("state"), 0, None)).unwrap();
        // A wait that an event written during it ends: event 3 (event 2 is another kind).
        let writer = {
            let log = log.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
                writeln!(file, "provable-event: {{\"kind\": \"progress\", \"n\": 1}}").unwrap();
                writeln!(file, "provable-event: {{\"kind\": \"state\", \"state\": \"B\"}}").unwrap();
            })
        };
        sample(&ask(Some("state"), 1, Some(30))).unwrap();
        writer.join().unwrap();
        // Event 4 is written and nobody asks again before a look that finds nothing new of its
        // kind; event 5 is written after every look.
        append("provable-event: {\"kind\": \"state\", \"state\": \"C\"}");
        sample(&ask(Some("other"), 0, None)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        sample(&ask(Some("state"), 3, None)).unwrap();
        append("provable-event: {\"kind\": \"state\", \"state\": \"D\"}");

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
        assert_eq!(by_index(1)["because"], "written before the first look");
        assert_eq!(by_index(1)["staleness_ms_at_most"], Value::Null);
        // Written during the wait: within one poll.
        assert_eq!(by_index(3)["because"], "written during the wait");
        assert_eq!(by_index(3)["staleness_ms_at_most"], 200);
        // Event 4 was absent at the wait's last read and present at the next look.
        assert_eq!(by_index(4)["because"], "since the last read without it");
        assert!(by_index(4)["staleness_ms_at_most"].as_i64().unwrap() >= 0);
    }
}
