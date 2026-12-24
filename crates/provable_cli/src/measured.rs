//! The measurements of a step ([`Measurement`]), made from what its run recorded, by three
//! projections:
//!
//! - `sent`: the numbers the step's command sent, a `metric` event for each reading
//!   (`provable-event metric`);
//! - `tests`: how long its tests took, from the event its command sent at each one's end;
//! - `used`: what its command used of the machine, from the step's own record.
//!
//! The first two read events, which go before the run's records do (`old_runs`), so they
//! are made as the step ends and kept with those records. The last reads a record that is
//! kept, and is made when it is asked for.

use provable_events::measuring::MetricEvent;
use provable_records::{DirectoryStore, Name};
use provable_steps::measurement::{Conditions, How, Measurement, Of, Projection, SENT, Span, Value};
use provable_steps::output::Said;
use provable_steps::runs::Run;
use provable_steps::{State, StepRecord};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::Path;

/// How many of a step's tests, the slowest, are each a value of `tests`.
pub const TESTS: usize = 20;

type Project = fn(&Path, &StepRecord) -> Result<Option<Measurement>, String>;

/// Those that are written: each by its name and version.
const WRITTEN: [(&str, u32, Project); 2] = [(SENT, 1, sent), ("tests", 1, tests)];

/// Whether an event of `kind` is a reading of a metric. It was sent as a `measure` before
/// 2026-12-22, and is read so while a project that sends one, or a run that recorded one,
/// is about.
pub fn is_reading(kind: Option<&str>) -> bool {
    matches!(kind, Some("metric" | "measure"))
}

/// What a value is named where measurements of every projection are read together: a number
/// a command sent by its own name, any other with its projection.
pub fn named(projection: &str, value: &str) -> String {
    match projection {
        SENT => value.to_owned(),
        projection => format!("{projection}.{value}"),
    }
}

/// Where the measurement of `step` by `projection` is in the state folder.
fn name(run: &str, step: &str, projection: &str) -> Result<Name, String> {
    Name::new(format!("runs/{run}/measurements/{step}.{projection}.json")).map_err(|error| error.to_string())
}

/// Record what will not be there to be read later of the step that `record` is of; nothing
/// for a projection that found nothing.
pub fn keep(state: &Path, record: &StepRecord) -> Result<(), String> {
    for (projection, _, project) in WRITTEN {
        let Some(measurement) = project(state, record)? else {
            continue;
        };
        let name = name(&measurement.of.run, &measurement.of.step, projection)?;
        provable_records::create(&DirectoryStore::new(state), &name, &measurement)
            .map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

/// Every measurement of the step that `record` is of. One that is written is read, or, for
/// a run that recorded none or by an earlier version of the projection, made now from the
/// events while they are there.
pub fn of(state: &Path, record: &StepRecord) -> Result<Vec<Measurement>, String> {
    let mut found = vec![];
    for (projection, version, project) in WRITTEN {
        let name = name(&record.run, &record.step, projection)?;
        let kept: Option<Measurement> =
            provable_records::read(&DirectoryStore::new(state), &name).map_err(|error| format!("{name}: {error}"))?;
        found.extend(match kept {
            Some(kept) if kept.projection.version == version => Some(kept),
            kept => project(state, record)?.or(kept),
        });
    }
    found.extend(used(record));
    Ok(found)
}

/// The events of the step that `record` is of, and where they are in the state folder.
fn events(state: &Path, record: &StepRecord) -> Result<(Vec<provable_steps::events::Entry>, String), String> {
    let file = Run::of(state, &record.run).events(&record.step);
    let entries = provable_steps::events::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
    let there = file.strip_prefix(state).unwrap_or(&file).display().to_string();
    Ok((entries, there))
}

/// The numbers the step's command sent, whatever came of it.
fn sent(state: &Path, record: &StepRecord) -> Result<Option<Measurement>, String> {
    let (entries, recording) = events(state, record)?;
    let mut values: Vec<Value> = vec![];
    let mut unread = 0;
    for entry in entries.into_iter().filter(|entry| entry.by == "command") {
        let reading = is_reading(entry.kind());
        let Some(mut event) = entry.event.filter(|_| reading) else {
            unread += usize::from(entry.unreadable.is_some());
            continue;
        };
        event["kind"] = "metric".into();
        let Ok(MetricEvent::Metric { name, value, unit }) = serde_json::from_value(event) else {
            unread += 1;
            continue;
        };
        match values.iter_mut().find(|known| known.name == name && known.unit == unit) {
            Some(known) => known.readings.push(value),
            None => values.push(Value {
                name,
                unit,
                readings: vec![value],
                how: None,
            }),
        }
    }
    let unseen = (unread > 0).then(|| format!("the events sent that could not be read: {unread}"));
    Ok(measurement(
        record,
        (SENT, 1),
        values,
        unseen.into_iter().collect(),
        Some(recording),
    ))
}

/// How long the tests of a step that succeeded took: how many ran, their seconds in all
/// (each whole, though they run beside one another), and those of the slowest.
fn tests(state: &Path, record: &StepRecord) -> Result<Option<Measurement>, String> {
    if record.state != State::Succeeded {
        return Ok(None);
    }
    let (entries, recording) = events(state, record)?;
    let mut took: BTreeMap<String, f64> = BTreeMap::new();
    let mut untimed = 0;
    for event in entries.iter().filter(|entry| entry.kind() == Some("test")) {
        let event = event.event.as_ref().unwrap_or(&Json::Null);
        match (event["name"].as_str(), event["seconds"].as_f64()) {
            // One tried again is one test, and took what each try did.
            (Some(name), Some(seconds)) => *took.entry(name.to_owned()).or_default() += seconds,
            _ => untimed += 1,
        }
    }
    let mut slowest: Vec<(String, f64)> = took.into_iter().collect();
    slowest.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    if slowest.is_empty() {
        return Ok(None);
    }
    let seconds = |of: &[(String, f64)]| of.iter().map(|(_, seconds)| seconds).sum::<f64>();
    let mut values = vec![
        counted("count", None, slowest.len() as f64),
        counted("seconds", Some("s"), seconds(&slowest)),
    ];
    let (each, rest) = slowest.split_at(slowest.len().min(TESTS));
    values.extend(
        each.iter()
            .map(|(name, seconds)| counted(&format!("seconds/{name}"), Some("s"), *seconds)),
    );
    let mut unseen = vec![];
    if !rest.is_empty() {
        unseen.push(format!(
            "each of the tests but the slowest: {} others, {:.1} s in all",
            rest.len(),
            seconds(rest)
        ));
    }
    if untimed > 0 {
        unseen.push(format!("how long tests took whose events do not say: {untimed}"));
    }
    Ok(measurement(record, ("tests", 1), values, unseen, Some(recording)))
}

/// What the command of a step that succeeded used of the machine. What was not seen, or not
/// to the end, is no value: it is never none used.
fn used(record: &StepRecord) -> Option<Measurement> {
    if record.state != State::Succeeded {
        return None;
    }
    let (mut values, mut unseen) = (vec![], vec![]);
    let usage = record.usage().map(Said::seen).unwrap_or_else(|error| {
        unseen.push(error.to_string());
        None
    });
    let watched = record.seen().map(Said::seen).unwrap_or_else(|error| {
        unseen.push(error.to_string());
        None
    });
    let reckoned = watched.and_then(|seen| seen.used);
    if let Some(usage) = &usage {
        match usage.whole {
            true => values.push(counted(
                "processor_seconds",
                Some("s"),
                usage.user_seconds + usage.system_seconds,
            )),
            false => unseen.push("the processor time, which was not read once the command had ended".into()),
        }
        values.push(Value {
            how: Some(How::Sampled),
            ..counted("memory_peak_bytes", Some("B"), usage.memory_peak_bytes as f64)
        });
        values.push(counted("disk_read_bytes", Some("B"), usage.disk_read_bytes as f64));
        values.push(counted(
            "disk_written_bytes",
            Some("B"),
            usage.disk_written_bytes as f64,
        ));
        if let Some(covered) = usage.covered.filter(|covered| *covered < 0.995) {
            unseen.push(format!(
                "the memory, disk and energy of processes that ended between two readings: they had {:.0}% of the processor time",
                (1.0 - covered) * 100.0
            ));
        }
    }
    if reckoned.as_ref().is_some_and(|used| !used.whole) {
        unseen.push("what the observer counted, which was not counted to the end".into());
    }
    let whole = reckoned.filter(|used| used.whole);
    let whole = whole.as_ref();
    let energy = usage.as_ref().and_then(|usage| usage.energy_joules);
    if let Some(joules) = energy {
        values.push(counted("energy_joules", Some("J"), joules));
    } else if let Some(joules) = whole.and_then(|used| used.energy_joules) {
        values.push(Value {
            how: Some(How::Estimated),
            ..counted("energy_joules", Some("J"), joules)
        });
    }
    for (name, bytes) in [
        ("received_bytes", whole.and_then(|used| used.received_bytes)),
        ("sent_bytes", whole.and_then(|used| used.sent_bytes)),
    ] {
        values.extend(bytes.map(|bytes| counted(name, Some("B"), bytes as f64)));
    }
    // The same work takes a slow core twice the time of a fast one, for less energy.
    unseen.push("which of the processor's cores it ran on, and how fast they ran".into());
    let mut made = measurement(record, ("used", 1), values, unseen, None)?;
    made.conditions.unmatched = record.observed("cache")["slot"]
        .is_string()
        .then(|| "part of its work may have been done in the folder it keeps".into());
    Some(made)
}

fn counted(name: &str, unit: Option<&str>, reading: f64) -> Value {
    Value {
        name: name.to_owned(),
        unit: unit.map(str::to_owned),
        readings: vec![reading],
        how: Some(How::Counted),
    }
}

/// The measurement of the step that `record` is of that holds `values`; none when there
/// are none.
fn measurement(
    record: &StepRecord,
    (projection, version): (&str, u32),
    values: Vec<Value>,
    mut unseen: Vec<String>,
    recording: Option<String>,
) -> Option<Measurement> {
    if values.is_empty() {
        return None;
    }
    unseen.insert(0, "what ran on the machine that was not provable's".to_owned());
    if let Some(why) = record.observed("machine")["unheld"].as_str() {
        unseen.push(format!("whether another step had the machine alone: {why}"));
    }
    Some(Measurement {
        of: Of {
            run: record.run.clone(),
            step: record.step.clone(),
            key: record.key.clone(),
        },
        span: record.processes.first().map(|process| Span {
            from: process.started.clone(),
            to: process.ended.clone(),
        }),
        values,
        unseen,
        conditions: conditions(record),
        projection: Projection {
            name: projection.to_owned(),
            version,
        },
        recording,
    })
}

/// What a step's record says held while its command ran.
fn conditions(record: &StepRecord) -> Conditions {
    let texts = |list: &Json| -> Vec<String> {
        let list = list.as_array().into_iter().flatten();
        list.filter_map(|one| one.as_str().map(str::to_owned)).collect()
    };
    // The record speaks of the machine only when the step had it alone, waited for one that
    // did, or could not hold it: a step that says nothing shared it.
    let alone = match record.observed("machine") {
        machine if machine["unheld"].is_string() => None,
        machine => Some(machine["exclusive"] == true),
    };
    let mut borrowed: Vec<String> = record.observed("borrows")["held"]
        .as_array()
        .into_iter()
        .flatten()
        // One this machine does not declare was not there to be borrowed.
        .filter(|held| held["here"] == true)
        .filter_map(|held| Some(format!("{} {}", held["service"].as_str()?, held["mode"].as_str()?)))
        .collect();
    borrowed.sort();
    let mut selected = texts(record.observed("selected"));
    selected.sort();
    let ran_on = record.ran_on().ok().flatten();
    Conditions {
        // A record from before it said so is of a command run by the provable that wrote it,
        // on the system it is for.
        system: ran_on.as_ref().map_or_else(
            || {
                let os = match std::env::consts::OS {
                    "macos" => "darwin",
                    other => other,
                };
                format!("{}-{os}", std::env::consts::ARCH)
            },
            |on| on.system.clone(),
        ),
        processor: ran_on.and_then(|on| on.processor),
        alone,
        borrowed,
        selected,
        watched: Some(matches!(record.seen(), Ok(Said::Seen(_)))),
        unmatched: None,
        beside: texts(&record.observed("scheduled")["beside"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use provable_steps::output::{Observed, Usage, Used};
    use serde_json::json;

    /// A step's record as one that succeeded, with `output` what it holds.
    fn record(output: Json) -> StepRecord {
        StepRecord {
            run: "r".into(),
            position: 1,
            step: "unit".into(),
            attempt: 1,
            kind: provable_steps::Kind::Computation,
            acts_as: provable_steps::ActsAs::Nobody,
            state: State::Succeeded,
            cause: None,
            key: None,
            reused_from: None,
            output: serde_json::from_value(output).unwrap(),
            processes: vec![],
            trust: vec![],
            started: None,
            ended: None,
        }
    }

    fn read<'a>(made: &'a Measurement, name: &str) -> Option<(&'a [f64], Option<How>)> {
        let value = made.values.iter().find(|value| value.name == name)?;
        Some((&value.readings, value.how))
    }

    /// Whatever was not seen of what a step used is absent and said to be, never none used:
    /// over a supervisor and an observer that each saw it to the end, saw a part, or did
    /// not see it.
    #[test]
    fn what_was_not_seen_of_a_step_is_never_none_used() {
        let usage = |whole: bool| {
            serde_json::to_value(Usage {
                user_seconds: 2.0,
                system_seconds: 1.0,
                memory_peak_bytes: 7,
                whole,
                ..Usage::default()
            })
            .unwrap()
        };
        let observed = |whole: bool| {
            serde_json::to_value(Observed {
                used: Some(Used {
                    energy_joules: Some(5.0),
                    received_bytes: Some(0),
                    sent_bytes: Some(9),
                    whole,
                    ..Used::default()
                }),
                ..Observed::default()
            })
            .unwrap()
        };
        let (none, unseen) = (Json::Null, json!({ "unobserved": "why" }));
        // One that cannot be read is said to be so, and is not one that saw nothing.
        let spoiled = used(&record(
            json!({ "usage": { "whole": true }, "observed": observed(true) }),
        ))
        .unwrap();
        assert!(
            spoiled
                .unseen
                .iter()
                .any(|line| line.contains("`usage` cannot be read")),
            "{spoiled:?}"
        );
        for (usage, supervised) in [(usage(true), Some(true)), (usage(false), Some(false)), (unseen, None)] {
            for (observed, watched) in [
                (observed(true), Some(true)),
                (observed(false), Some(false)),
                (none.clone(), None),
            ] {
                let made = used(&record(json!({ "usage": usage, "observed": observed })));
                let case = format!("{supervised:?} {watched:?} {made:?}");
                let read = |name: &str| {
                    let (readings, how) = read(made.as_ref()?, name)?;
                    Some((readings.to_vec(), how.unwrap()))
                };
                let is = |seen: bool, reading: f64, how: How| seen.then(|| (vec![reading], how));
                let (ended, all) = (supervised == Some(true), watched == Some(true));
                assert_eq!(read("processor_seconds"), is(ended, 3.0, How::Counted), "{case}");
                assert_eq!(
                    read("memory_peak_bytes"),
                    is(supervised.is_some(), 7.0, How::Sampled),
                    "{case}"
                );
                assert_eq!(read("energy_joules"), is(all, 5.0, How::Estimated), "{case}");
                // None received, seen to the end, is a reading of none.
                assert_eq!(read("received_bytes"), is(all, 0.0, How::Counted), "{case}");
                assert_eq!(read("sent_bytes"), is(all, 9.0, How::Counted), "{case}");
                assert_eq!(made.is_some(), supervised.is_some() || all, "{case}");
                if let Some(made) = &made {
                    let said = made.unseen.iter().any(|line| line.starts_with("the processor time"));
                    assert_eq!(said, supervised == Some(false), "{case}");
                    assert_eq!(made.conditions.watched, Some(watched.is_some()), "{case}");
                    assert_eq!(made.conditions.unmatched, None, "{case}");
                }
            }
        }
    }

    /// A step that failed did an unknown part of its work, so nothing is said of what it
    /// used; one with a kept folder may have found part done, so it compares with nothing.
    #[test]
    fn a_part_of_the_work_is_not_compared_with_the_whole() {
        let usage = json!({ "usage": Usage { whole: true, ..Usage::default() } });
        let mut failed = record(usage.clone());
        failed.state = State::Failed;
        assert_eq!(used(&failed), None);
        let mut kept = usage;
        kept["cache"] = json!({ "slot": "/a/folder" });
        assert!(used(&record(kept)).unwrap().conditions.unmatched.is_some());
    }

    /// The slowest tests are each a value, and what the others took is in the total and
    /// said to be: no test's time is lost without a word, and a suite of any size makes a
    /// measurement of a bounded one.
    #[test]
    fn the_time_of_every_test_is_in_the_total_and_the_slowest_are_named() {
        let state = tempfile::tempdir().unwrap();
        let folder = state.path().join("runs/r/events");
        std::fs::create_dir_all(&folder).unwrap();
        let event = |event: Json| json!({ "at": "a", "log_bytes": 0, "by": "command", "event": event }).to_string();
        // The first is tried twice; one does not say how long it took.
        let mut lines: Vec<String> = (0..TESTS + 5)
            .map(|n| event(json!({ "kind": "test", "name": format!("t{n:02}"), "seconds": n as f64 + 1.0 })))
            .collect();
        lines.push(event(json!({ "kind": "test", "name": "t00", "seconds": 99.0 })));
        lines.push(event(json!({ "kind": "test", "name": "untimed" })));
        std::fs::write(folder.join("unit.jsonl"), lines.join("\n") + "\n").unwrap();
        let made = tests(state.path(), &record(json!({}))).unwrap().unwrap();
        let total: f64 = 99.0 + (1..=TESTS + 5).map(|n| n as f64).sum::<f64>();
        assert_eq!(read(&made, "count").unwrap().0, [(TESTS + 5) as f64]);
        assert_eq!(read(&made, "seconds").unwrap().0, [total]);
        assert_eq!(made.values[2].name, "seconds/t00");
        assert_eq!(made.values.len(), 2 + TESTS);
        // The five it leaves out took 2 to 6 seconds.
        let said = made.unseen.join("\n");
        assert!(
            said.contains("each of the tests but the slowest: 5 others, 20.0 s in all"),
            "{said}"
        );
        assert!(said.contains("whose events do not say: 1"), "{said}");
    }
}
