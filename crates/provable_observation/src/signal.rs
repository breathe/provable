//! Time to signal: how long a run took to say something of a change, and where that time
//! went, read from the records runs already leave (docs/design.md, One evidence model).
//! It reads and changes nothing.
//!
//! A run's signal is the end of its first step that failed, or, when none did, of its last
//! step. It is measured from the run's beginning. The time is split into the evaluation of
//! the flake, waiting (for another run or a garbage collection, and the `exclusive` phase,
//! for a machine-wide lock),
//! the checks' commands (the `command` phase), provable's part (every other phase), and what
//! no record accounts for. Runs are reported by class, so that one kind does not hide
//! another: runs that ran something, runs where every step was reused, runs cut short (whose
//! unfinished steps record nothing), and rechecks, which run behind and are waited for by no
//! one.

use provable_steps::millis;
use provable_steps::runs::{self, Run, Standing, Unread};
use provable_steps::{State, StepRecord};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// How many of the newest runs are read when no number is given.
pub const RUNS: usize = 100;
/// How many checks and phases a summary names, the largest first.
const NAMED: usize = 5;

/// What a run's time to signal was spent on, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Split {
    pub evaluation: f64,
    pub waited: f64,
    pub command: f64,
    pub provable: f64,
    /// The rest of the time to signal: between steps, and around them, where no phase was
    /// timed. Never below zero.
    pub unaccounted: f64,
    /// How much more the parts add up to than the time to signal: what steps did beside each
    /// other, which a run of one step at a time would have waited for.
    pub overlapped: f64,
}

/// Which runs a run is counted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// Something ran, and every step ended.
    Ran,
    /// Every step was reused.
    Reused,
    /// The run was stopped, or a step did not end: what it did not reach records nothing.
    CutShort,
    /// A recheck, behind another run.
    Behind,
}

/// How a run's signal came.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "said", rename_all = "snake_case")]
pub enum Said {
    /// Its first step that failed ended.
    Failed { step: String },
    /// Every step ended, and none failed.
    Passed,
}

/// One run's time to signal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunSignal {
    pub run: String,
    pub command: String,
    pub started: String,
    pub class: Class,
    /// None when no step ended.
    pub said: Option<Said>,
    pub seconds: Option<f64>,
    pub split: Split,
    /// Each check's command seconds, and each of provable's phases, up to the signal.
    #[serde(skip)]
    pub commands: BTreeMap<String, f64>,
    #[serde(skip)]
    pub phases: BTreeMap<String, f64>,
    /// How long each test that passed took, by its step and name, as the step's events say.
    #[serde(skip)]
    pub tests: BTreeMap<(String, String), f64>,
}

/// The newest `runs` runs in `state`, newest first, each as far as its records say. A run
/// without a beginning is left out; what could not be read is said with them.
pub fn runs(state: &Path, count: usize) -> Result<(Vec<RunSignal>, Unread), String> {
    let mut unread = Unread::default();
    let signals = runs::newest(state)
        .map_err(|error| error.to_string())?
        .iter()
        .filter_map(|run| run_signal(run, &mut unread))
        .take(count)
        .collect();
    Ok((signals, unread))
}

/// When a run began and which command it was, from `began.json`, else `run.json`.
fn beginning(run: &Run, unread: &mut Unread) -> Option<(String, String)> {
    if let Some(began) = unread.or_count(&run.folder, run.began())? {
        return Some((began.began, began.of));
    }
    let record = unread.or_count(&run.folder, run.record())??;
    Some((record.started, record.command))
}

fn run_signal(run: &Run, unread: &mut Unread) -> Option<RunSignal> {
    let (started, command) = beginning(run, unread)?;
    let began = millis(&started)?;
    let mut steps = unread.steps(run);
    let ended = |step: &StepRecord| step.ended.as_deref().and_then(millis);
    steps.sort_by_key(|step| (ended(step).unwrap_or(i64::MAX), step.position));
    // A command the run's interruption stopped has failed, and says nothing of the change.
    let interrupted = |step: &StepRecord| matches!(&step.cause, Some(cause) if cause.code == "interrupted");
    let failed = steps
        .iter()
        .find(|step| step.state == State::Failed && ended(step).is_some() && !interrupted(step));
    let (said, at) = match failed {
        Some(step) => (
            Some(Said::Failed {
                step: step.step.clone(),
            }),
            ended(step),
        ),
        None => match steps.iter().filter_map(ended).max() {
            Some(last) => (Some(Said::Passed), Some(last)),
            None => (None, None),
        },
    };
    // One that is there and cannot be read says that the run stopped, all the same.
    let cut_short = matches!(
        run.standing(),
        Ok(Some(Standing::Stopped(_) | Standing::CutShort)) | Err(_)
    ) || steps.is_empty()
        || (failed.is_none()
            && steps.iter().any(|step| {
                matches!(step.state, State::NotStarted | State::Uncertain) || ended(step).is_none() || interrupted(step)
            }));
    let class = if command == "recheck" {
        Class::Behind
    } else if cut_short {
        Class::CutShort
    } else if steps.iter().all(|step| step.state == State::Reused) {
        Class::Reused
    } else {
        Class::Ran
    };
    let seconds = at.map(|at| (at - began) as f64 / 1000.0);
    let mut split = Split::default();
    // What the run itself waited for, apart from what each of its steps did.
    let mut waited: f64 = 0.0;
    let mut commands = BTreeMap::new();
    let mut phases = BTreeMap::new();
    let mut tests = BTreeMap::new();
    for step in steps
        .iter()
        .filter(|step| at.is_some_and(|at| ended(step).is_some_and(|e| e <= at)))
    {
        // Its tests, where its command said them as events: the slowest of them is the
        // least the step can take.
        let said = provable_steps::events::read(&run.events(&step.step)).unwrap_or_default();
        for (test, took) in crate::events::tests(&said).map(|found| found.took).unwrap_or_default() {
            tests.insert((step.step.clone(), test), took);
        }
        let output = |name: &str| step.output.get(name).and_then(Value::as_f64).unwrap_or(0.0);
        // The run's own, said alike by each of its steps.
        split.evaluation = split.evaluation.max(output("evaluation_seconds"));
        waited = waited.max(output("waited_for_run_seconds") + output("waited_for_collection_seconds"));
        let timed = step
            .output
            .get("phases")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for phase in timed {
            let (Some(name), Some(took)) = (phase["phase"].as_str(), phase["seconds"].as_f64()) else {
                continue;
            };
            match name {
                "command" => {
                    split.command += took;
                    *commands.entry(step.step.clone()).or_insert(0.0) += took;
                }
                "exclusive" | "turn" => split.waited += took,
                _ => {
                    split.provable += took;
                    *phases.entry(name.to_owned()).or_insert(0.0) += took;
                }
            }
        }
    }
    split.waited += waited;
    if let Some(seconds) = seconds {
        let rest = seconds - split.evaluation - split.waited - split.command - split.provable;
        // Steps that ran at once each count their own time, so the parts can add up to more
        // than the run took: that is the time saved, not time unaccounted for.
        split.unaccounted = rest.max(0.0);
        split.overlapped = (-rest).max(0.0);
    }
    Some(RunSignal {
        run: run.id.clone(),
        command,
        started,
        class,
        said,
        seconds,
        split,
        commands,
        phases,
        tests,
    })
}

/// The slowest tests over `signals`, by the median of their passing runs: each with its
/// step, name, how many runs it passed in, and its median and longest seconds.
fn slowest(signals: &[&RunSignal]) -> Vec<Value> {
    let mut seen: BTreeMap<&(String, String), Vec<f64>> = BTreeMap::new();
    for signal in signals {
        for (test, took) in &signal.tests {
            seen.entry(test).or_default().push(*took);
        }
    }
    let mut ranked: Vec<(f64, f64, usize, &(String, String))> = seen
        .into_iter()
        .map(|(test, mut took)| {
            took.sort_by(f64::total_cmp);
            let median = quantile(&took, 0.5).unwrap_or(0.0);
            (median, took[took.len() - 1], took.len(), test)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.3.cmp(b.3)));
    ranked
        .into_iter()
        .take(NAMED)
        .map(|(median, longest, runs, (step, name))| {
            json!({
                "step": step,
                "name": name,
                "runs": runs,
                "median_seconds": rounded(median),
                "longest_seconds": rounded(longest),
            })
        })
        .collect()
}

/// The value at fraction `q` of `sorted`, by nearest rank.
fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    Some(sorted[rank - 1])
}

fn largest(totals: BTreeMap<String, f64>) -> Vec<(String, f64)> {
    let mut named: Vec<(String, f64)> = totals.into_iter().collect();
    named.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    named.truncate(NAMED);
    named
}

fn rounded(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

/// The report (`provable.signal.v1`), by the provable command that made each run, since a
/// build's runs and a check's say different things and one would hide the other: for each,
/// each class's count, median and 90th percentile, and for its runs that ran, where their
/// time went: the split, the checks whose commands took most, and provable's phases that
/// took most. `unread` says what could not be read, when something could not.
pub fn json(state: &Path, signals: &[RunSignal], unread: &Unread) -> Value {
    let mut commands: Vec<&str> = signals.iter().map(|signal| signal.command.as_str()).collect();
    commands.sort();
    commands.dedup();
    let by_command: Vec<Value> = commands
        .into_iter()
        .map(|command| {
            let mine: Vec<&RunSignal> = signals.iter().filter(|signal| signal.command == command).collect();
            let mut group = of(&mine);
            group["command"] = json!(command);
            group
        })
        .collect();
    let mut report = json!({
        "schema": "provable.signal.v1",
        "state": state.display().to_string(),
        "by_command": by_command,
        "runs": signals,
    });
    if let Some(unread) = unread.said() {
        report["unread"] = unread.into();
    }
    report
}

/// One command's runs: their classes, and where the time of those that ran went.
fn of(signals: &[&RunSignal]) -> Value {
    let mut classes = serde_json::Map::new();
    for class in [Class::Ran, Class::Reused, Class::CutShort, Class::Behind] {
        let mut seconds: Vec<f64> = signals
            .iter()
            .filter(|signal| signal.class == class)
            .filter_map(|signal| signal.seconds)
            .collect();
        seconds.sort_by(f64::total_cmp);
        let count = signals.iter().filter(|signal| signal.class == class).count();
        let name = serde_json::to_value(class)
            .expect("a class")
            .as_str()
            .expect("a name")
            .to_owned();
        classes.insert(
            name,
            json!({
                "runs": count,
                "median_seconds": quantile(&seconds, 0.5).map(rounded),
                "p90_seconds": quantile(&seconds, 0.9).map(rounded),
            }),
        );
    }
    let mut split = Split::default();
    let mut commands = BTreeMap::new();
    let mut phases = BTreeMap::new();
    let ran: Vec<&RunSignal> = signals
        .iter()
        .copied()
        .filter(|signal| signal.class == Class::Ran)
        .collect();
    for signal in &ran {
        split.evaluation += signal.split.evaluation;
        split.waited += signal.split.waited;
        split.command += signal.split.command;
        split.provable += signal.split.provable;
        split.unaccounted += signal.split.unaccounted;
        split.overlapped += signal.split.overlapped;
        for (step, took) in &signal.commands {
            *commands.entry(step.clone()).or_insert(0.0) += took;
        }
        for (phase, took) in &signal.phases {
            *phases.entry(phase.clone()).or_insert(0.0) += took;
        }
    }
    let named = |totals| {
        largest(totals)
            .into_iter()
            .map(|(name, seconds)| json!({ "name": name, "seconds": rounded(seconds) }))
            .collect::<Vec<_>>()
    };
    json!({
        "classes": classes,
        "ran": {
            "split": {
                "evaluation": rounded(split.evaluation),
                "waited": rounded(split.waited),
                "command": rounded(split.command),
                "provable": rounded(split.provable),
                "unaccounted": rounded(split.unaccounted),
                "overlapped": rounded(split.overlapped),
            },
            "commands": named(commands),
            "phases": named(phases),
            "tests": slowest(&ran),
        },
    })
}

/// The report in a few lines, for a person: a block for each command.
pub fn said(report: &Value) -> String {
    let groups = report["by_command"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut lines = vec![format!(
        "time to signal, the newest {} runs in {}",
        report["runs"].as_array().map_or(0, Vec::len),
        report["state"].as_str().unwrap_or_default(),
    )];
    lines.extend(report["unread"].as_str().map(str::to_owned));
    for group in groups {
        let classes = &group["classes"];
        let count = |class: &str| classes[class]["runs"].as_u64().unwrap_or(0);
        lines.push(format!(
            "{}: {} ran, {} reused, {} cut short, {} behind",
            group["command"].as_str().unwrap_or_default(),
            count("ran"),
            count("reused"),
            count("cut_short"),
            count("behind"),
        ));
        for (class, word) in [
            ("ran", "ran"),
            ("reused", "reused"),
            ("cut_short", "cut short"),
            ("behind", "behind"),
        ] {
            if let (Some(median), Some(p90)) = (
                classes[class]["median_seconds"].as_f64(),
                classes[class]["p90_seconds"].as_f64(),
            ) {
                lines.push(format!("  {word}: median {median:.1}s, 90th percentile {p90:.1}s"));
            }
        }
        let split = &group["ran"]["split"];
        let part = |name: &str| split[name].as_f64().unwrap_or(0.0);
        let whole: f64 = ["evaluation", "waited", "command", "provable", "unaccounted"]
            .iter()
            .map(|name| part(name))
            .sum();
        if whole <= 0.0 {
            continue;
        }
        let share = |seconds: f64| 100.0 * seconds / whole;
        let listed = |key: &str| {
            group["ran"][key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|named| {
                    format!(
                        "{} {:.0}%",
                        named["name"].as_str().unwrap_or_default(),
                        share(named["seconds"].as_f64().unwrap_or(0.0))
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        // The parts are work: with steps at once they add up to more than the runs took, by
        // what was done side by side.
        let overlapped = part("overlapped");
        let beside = if overlapped > 0.0 {
            format!("; {overlapped:.0}s of it ran beside other steps")
        } else {
            String::new()
        };
        lines.push(format!(
            "  of the work in the runs that ran ({whole:.0}s): commands {:.0}% ({}); provable {:.0}% ({}); evaluation {:.0}%; waiting {:.0}%; unaccounted {:.0}%{beside}",
            share(part("command")),
            listed("commands"),
            share(part("provable")),
            listed("phases"),
            share(part("evaluation")),
            share(part("waited")),
            share(part("unaccounted")),
        ));
        let tests: Vec<String> = group["ran"]["tests"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|test| {
                let name = test["name"].as_str().unwrap_or_default();
                let seconds = test["median_seconds"].as_f64().unwrap_or(0.0);
                // Under ten seconds to a tenth, so that quick tests do not all read as none.
                let took = if seconds < 10.0 {
                    format!("{seconds:.1}s")
                } else {
                    format!("{seconds:.0}s")
                };
                format!("{} {took}", name.rsplit("::").next().unwrap_or(name))
            })
            .collect();
        if !tests.is_empty() {
            lines.push(format!("  slowest tests, by median: {}", tests.join(", ")));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use provable_steps::{ActsAs, Kind};
    use std::fs;
    use std::path::PathBuf;

    /// The runs of a state folder whose every record can be read.
    fn runs(state: &Path, count: usize) -> Result<Vec<RunSignal>, String> {
        let (signals, unread) = super::runs(state, count)?;
        assert_eq!(unread, Unread::default());
        Ok(signals)
    }

    fn write(path: PathBuf, value: &Value) {
        fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        fs::write(path, serde_json::to_vec(value).expect("JSON")).expect("write");
    }

    fn begin(state: &Path, run: &str, command: &str, started: &str) {
        write(
            state.join("runs").join(run).join("began.json"),
            &json!({ "schema": "provable.attempt.v2", "kind": "run", "of": command, "name": run, "pid": 1, "began": started }),
        );
        write(
            state.join("runs").join(run).join("ended.json"),
            &json!({ "schema": "provable.attempt_end.v2", "said": "", "ended": started, "came": "reported" }),
        );
    }

    /// A step record of `run`, ended at `ended`, with its phases.
    fn step(
        state: &Path,
        run: &str,
        position: u32,
        name: &str,
        state_of: State,
        ended: Option<&str>,
        phases: &[(&str, f64)],
    ) {
        let mut output = BTreeMap::new();
        output.insert("evaluation_seconds".to_owned(), json!(0.5));
        output.insert(
            "phases".to_owned(),
            Value::Array(
                phases
                    .iter()
                    .map(|(phase, seconds)| json!({ "phase": phase, "seconds": seconds }))
                    .collect(),
            ),
        );
        let record = StepRecord {
            run: run.to_owned(),
            position,
            step: name.to_owned(),
            attempt: 1,
            kind: Kind::Computation,
            acts_as: ActsAs::Nobody,
            state: state_of,
            cause: None,
            key: None,
            reused_from: None,
            output,
            processes: vec![],
            trust: vec![],
            started: None,
            ended: ended.map(str::to_owned),
        };
        let mut value = serde_json::to_value(record).expect("a record");
        value["schema"] = json!("provable.step.v2");
        write(
            state
                .join("runs")
                .join(run)
                .join("steps")
                .join(format!("{position:02}_{name}.json")),
            &value,
        );
    }

    #[test]
    fn a_run_signals_when_its_first_failure_ends_and_says_where_the_time_went() {
        let state = tempfile::tempdir().expect("a folder");
        let s = state.path();
        begin(s, "r1", "check", "2026-12-08T10:00:00.000Z");
        step(
            s,
            "r1",
            1,
            "fmt",
            State::Succeeded,
            Some("2026-12-08T10:00:02.000Z"),
            &[("shell", 0.25), ("command", 1.0)],
        );
        step(
            s,
            "r1",
            2,
            "tests",
            State::Failed,
            Some("2026-12-08T10:00:10.000Z"),
            &[("exclusive", 1.5), ("outputs", 0.75), ("command", 5.0)],
        );
        // A later step that ended after the failure is not part of its signal.
        step(
            s,
            "r1",
            3,
            "zlint",
            State::Succeeded,
            Some("2026-12-08T10:00:30.000Z"),
            &[("command", 20.0)],
        );
        // What the failing step's command said of its tests: one slow, one quick, one failed
        // (which says nothing of how long a passing run takes), and something not a test.
        let events = [
            json!({ "kind": "test", "name": "crate::slow_one", "outcome": "passed", "seconds": 4.0 }),
            json!({ "kind": "test", "name": "crate::quick_one", "outcome": "passed", "seconds": 0.5 }),
            json!({ "kind": "test", "name": "crate::broken", "outcome": "failed", "seconds": 9.0 }),
            json!({ "kind": "progress", "done": 3 }),
        ];
        let lines: String = events
            .iter()
            .map(|event| {
                json!({ "at": "2026-12-08T10:00:09.000Z", "log_bytes": 0, "by": "command", "event": event }).to_string()
                    + "\n"
            })
            .collect();
        fs::create_dir_all(s.join("runs/r1/events")).expect("folder");
        fs::write(s.join("runs/r1/events/tests.jsonl"), lines).expect("events");
        // A record of a later form is said to be unread, and counted as nothing else.
        write(
            s.join("runs/r1/steps/04_later.json"),
            &json!({ "schema": "provable.step.v9", "step": "later" }),
        );

        let (signals, unread) = super::runs(s, RUNS).expect("read");
        let [signal] = signals.as_slice() else {
            panic!("one run: {signals:?}")
        };
        assert_eq!(signal.class, Class::Ran);
        assert_eq!(signal.said, Some(Said::Failed { step: "tests".into() }));
        assert_eq!(signal.seconds, Some(10.0));
        assert_eq!(
            signal.split,
            Split {
                evaluation: 0.5,
                waited: 1.5,
                command: 6.0,
                provable: 1.0,
                unaccounted: 1.0,
                overlapped: 0.0,
            }
        );
        let report = json(s, &signals, &unread);
        assert!(said(&report).contains("1 record could not be read"), "{report}");
        assert_eq!(report["schema"], "provable.signal.v1");
        let check = &report["by_command"][0];
        assert_eq!(check["command"], "check");
        assert_eq!(check["ran"]["commands"][0], json!({ "name": "tests", "seconds": 5.0 }));
        assert_eq!(check["ran"]["phases"][0], json!({ "name": "outputs", "seconds": 0.75 }));
        assert_eq!(check["classes"]["ran"]["median_seconds"], json!(10.0));
        assert_eq!(
            check["ran"]["tests"],
            json!([
                { "step": "tests", "name": "crate::slow_one", "runs": 1, "median_seconds": 4.0, "longest_seconds": 4.0 },
                { "step": "tests", "name": "crate::quick_one", "runs": 1, "median_seconds": 0.5, "longest_seconds": 0.5 },
            ])
        );
        let text = said(&report);
        assert!(text.contains("commands 60% (tests 50%, fmt 10%)"), "{text}");
        assert!(
            text.contains("slowest tests, by median: slow_one 4.0s, quick_one 0.5s"),
            "{text}"
        );
    }

    #[test]
    fn runs_are_counted_by_class_so_reused_and_cut_short_runs_hide_nothing() {
        let state = tempfile::tempdir().expect("a folder");
        let s = state.path();
        begin(s, "r1", "check", "2026-12-08T10:00:00.000Z");
        step(
            s,
            "r1",
            1,
            "fmt",
            State::Succeeded,
            Some("2026-12-08T10:01:00.000Z"),
            &[("command", 59.0)],
        );
        begin(s, "r2", "check", "2026-12-08T11:00:00.000Z");
        step(s, "r2", 1, "fmt", State::Reused, Some("2026-12-08T11:00:01.000Z"), &[]);
        // The next run stopped this one: its second step never started.
        begin(s, "r3", "check", "2026-12-08T12:00:00.000Z");
        step(
            s,
            "r3",
            1,
            "fmt",
            State::Succeeded,
            Some("2026-12-08T12:00:04.000Z"),
            &[("command", 3.0)],
        );
        step(s, "r3", 2, "tests", State::NotStarted, None, &[]);
        begin(s, "r4", "recheck", "2026-12-08T12:00:05.000Z");
        step(
            s,
            "r4",
            1,
            "fmt",
            State::Succeeded,
            Some("2026-12-08T12:00:06.000Z"),
            &[("command", 1.0)],
        );
        // A run that never began is not a run that can be timed.
        fs::create_dir_all(s.join("runs/r5/steps")).expect("folder");
        // A build's run, whose step times no phases: counted with builds, apart.
        begin(s, "r6", "build", "2026-12-08T13:00:00.000Z");
        step(
            s,
            "r6",
            1,
            "provable",
            State::Succeeded,
            Some("2026-12-08T13:00:30.000Z"),
            &[],
        );

        let signals = runs(s, RUNS).expect("read");
        let classes: Vec<(&str, Class)> = signals
            .iter()
            .map(|signal| (signal.run.as_str(), signal.class))
            .collect();
        assert_eq!(
            classes,
            vec![
                ("r6", Class::Ran),
                ("r4", Class::Behind),
                ("r3", Class::CutShort),
                ("r2", Class::Reused),
                ("r1", Class::Ran)
            ]
        );
        let report = json(s, &signals, &Unread::default());
        let commands: Vec<&str> = report["by_command"]
            .as_array()
            .expect("groups")
            .iter()
            .filter_map(|group| group["command"].as_str())
            .collect();
        assert_eq!(commands, ["build", "check", "recheck"]);
        let (build, check) = (&report["by_command"][0], &report["by_command"][1]);
        assert_eq!(check["classes"]["ran"]["median_seconds"], json!(60.0));
        assert_eq!(check["classes"]["reused"]["median_seconds"], json!(1.0));
        assert_eq!(check["classes"]["cut_short"]["runs"], json!(1));
        // Only the runs that ran are split, and a build's untimed time is the build's.
        assert_eq!(check["ran"]["split"]["command"], json!(59.0));
        assert_eq!(check["ran"]["split"]["unaccounted"], json!(0.5));
        // The fixture's steps each say the run evaluated for half a second.
        assert_eq!(build["ran"]["split"]["unaccounted"], json!(29.5));
        // The newest two only.
        assert_eq!(runs(s, 2).expect("read").len(), 2);
    }

    /// Add `value` to what the step file `name` of `run` says, at its top or in its output.
    fn say(state: &Path, run: &str, name: &str, change: impl Fn(&mut Value)) {
        let path = state.join("runs").join(run).join("steps").join(name);
        let mut record: Value = serde_json::from_slice(&fs::read(&path).expect("a step")).expect("JSON");
        change(&mut record);
        write(path, &record);
    }

    /// What a run waited for before its steps is waiting, and neither its evaluation nor
    /// time no record explains.
    #[test]
    fn a_wait_for_a_collection_is_said_as_waiting() {
        let state = tempfile::tempdir().expect("a folder");
        let s = state.path();
        begin(s, "r1", "admit", "2026-12-08T10:00:00.000Z");
        let ended = Some("2026-12-08T10:01:00.000Z");
        let phases = [("exclusive", 2.0), ("command", 7.5)];
        step(s, "r1", 1, "tests", State::Succeeded, ended, &phases);
        step(s, "r1", 2, "lint", State::Reused, ended, &[]);
        let files: Vec<String> = fs::read_dir(s.join("runs/r1/steps"))
            .expect("steps")
            .map(|file| file.expect("a file").file_name().into_string().expect("a name"))
            .collect();
        for file in &files {
            say(s, "r1", file, |record| {
                record["output"]["waited_for_collection_seconds"] = json!(40.0);
                record["output"]["waited_for_run_seconds"] = json!(10.0);
            });
        }
        let signals = runs(s, RUNS).expect("read");
        assert_eq!(signals[0].split.waited, 52.0);
        assert_eq!(signals[0].split.evaluation, 0.5);
        assert_eq!(signals[0].split.unaccounted, 0.0);
    }

    /// A command stopped by the run's interruption has failed, and says nothing of the
    /// change: the run was cut short, and no step of it is the failure it said.
    #[test]
    fn a_run_that_was_interrupted_is_cut_short_and_said_no_failure() {
        let state = tempfile::tempdir().expect("a folder");
        let s = state.path();
        begin(s, "r1", "prove", "2026-12-08T10:00:00.000Z");
        let ended = Some("2026-12-08T10:00:10.000Z");
        step(s, "r1", 1, "tests", State::Failed, ended, &[("command", 9.0)]);
        let file = fs::read_dir(s.join("runs/r1/steps")).expect("steps").next();
        let file = file
            .expect("one")
            .expect("a file")
            .file_name()
            .into_string()
            .expect("a name");
        let because = |code: &str| {
            say(s, "r1", &file, |record| {
                record["cause"] = json!({ "code": code, "summary": "why", "details": {} });
            });
            runs(s, RUNS).expect("read").remove(0)
        };
        let failed = because("command_failed");
        assert_eq!(
            (failed.class, failed.said),
            (Class::Ran, Some(Said::Failed { step: "tests".into() }))
        );
        let stopped = because("interrupted");
        assert_eq!(stopped.class, Class::CutShort);
        assert!(!matches!(stopped.said, Some(Said::Failed { .. })), "{:?}", stopped.said);
    }

    /// Steps that ran at once each count their own time, so their parts add up to more than
    /// the run took: the difference is what ran side by side, and nothing is unaccounted.
    #[test]
    fn steps_at_once_are_said_as_overlapped_and_never_as_negative_time() {
        let state = tempfile::tempdir().expect("a folder");
        let s = state.path();
        begin(s, "r1", "check", "2026-12-08T10:00:00.000Z");
        step(
            s,
            "r1",
            1,
            "tests",
            State::Succeeded,
            Some("2026-12-08T10:00:10.000Z"),
            &[("command", 8.0)],
        );
        step(
            s,
            "r1",
            2,
            "hook",
            State::Succeeded,
            Some("2026-12-08T10:00:10.000Z"),
            &[("command", 8.5)],
        );
        let signals = runs(s, RUNS).expect("read");
        let [signal] = signals.as_slice() else {
            panic!("one run: {signals:?}")
        };
        assert_eq!(signal.split.unaccounted, 0.0);
        assert_eq!(signal.split.overlapped, 7.0);
        let report = json(s, &signals, &Unread::default());
        assert!(
            said(&report).contains("7s of it ran beside other steps"),
            "{}",
            said(&report)
        );
    }

    #[test]
    fn quantiles_are_by_nearest_rank() {
        let sorted = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(quantile(&sorted, 0.5), Some(5.0));
        assert_eq!(quantile(&sorted, 0.9), Some(9.0));
        assert_eq!(quantile(&[3.0], 0.9), Some(3.0));
        assert_eq!(quantile(&[], 0.5), None);
    }
}
