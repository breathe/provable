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
    /// Why the sample returned: `now` (no wait), `event`, `end`, `gone` (the run's process
    /// ended and the step never did), or `time`.
    pub woke: String,
    pub waited_ms: u64,
}

impl Schema for SampleRecord {
    const SCHEMA: &'static str = "provable.sample.v1";
}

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
    let (located, found, woke) = loop {
        let located = locate(&asked.state, &asked.check, Some(&first.run))?;
        // Whether the process running the run is gone, read before the step: a run that
        // ended normally has written the step's record by then.
        let gone = run_record(&asked.state.join("runs"), &located.run).is_some_and(|record| !alive(record.pid));
        let found = read(&located)?;
        let any = !selected(&found.events, &asked.selector).is_empty();
        match deadline {
            None => break (located, found, "now"),
            Some(_) if any => break (located, found, "event"),
            Some(_) if found.step_state.is_some() => break (located, found, "end"),
            // The run's process is gone and the step never ended: it will not end now. A
            // slow step and a dead one are told apart here, not at the timeout.
            Some(_) if gone => break (located, found, "gone"),
            Some(deadline) if Instant::now() >= deadline => break (located, found, "time"),
            Some(_) => std::thread::sleep(Duration::from_millis(200)),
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

    Ok(json!({
        "run": located.run,
        "check": asked.check,
        "running": found.step_state.is_none(),
        "state": found.step_state,
        "woke": woke,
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
