//! The measurements of a step ([`Measurement`]), made from what its run recorded.
//!
//! One projection so far: the numbers the step's command sent, a `metric` event for each
//! reading (`provable-event metric`). It is made as the step ends and is kept with the
//! run's records, so a claim can be judged by it after the events are gone (`old_runs`).

use provable_events::measuring::MetricEvent;
use provable_records::{DirectoryStore, Name};
use provable_steps::measurement::{Conditions, Measurement, Of, Projection, Span, Value};
use std::path::Path;

/// The projection that takes each number the command sent, as it sent it.
const SENT: &str = "sent";
const SENT_VERSION: u32 = 1;

/// Whether an event of `kind` is a reading of a metric. It was sent as a `measure` before
/// 2026-12-22, and is read so while a project that sends one, or a run that recorded one,
/// is about.
pub fn is_reading(kind: Option<&str>) -> bool {
    matches!(kind, Some("metric" | "measure"))
}

/// Where the measurement of `step` by `projection` is in the state folder.
fn name(run: &str, step: &str, projection: &str) -> Result<Name, String> {
    Name::new(format!("runs/{run}/measurements/{step}.{projection}.json")).map_err(|error| error.to_string())
}

/// Record what the command of the step that `record` is of sent; nothing when it sent no
/// number.
pub fn keep(state: &Path, record: &serde_json::Value) -> Result<(), String> {
    let Some(measurement) = sent(state, record)? else {
        return Ok(());
    };
    let name = name(&measurement.of.run, &measurement.of.step, SENT)?;
    provable_records::create(&DirectoryStore::new(state), &name, &measurement)
        .map(drop)
        .map_err(|error| format!("{name}: {error}"))
}

/// What the command of the step that `record` is of sent: the measurement recorded, or, for
/// a run that recorded none or by an earlier version of the projection, one made now from
/// the events while they are there. None when it sent no number, or none can be known of.
pub fn of(state: &Path, record: &serde_json::Value) -> Result<Option<Measurement>, String> {
    let (Some(run), Some(step)) = (record["run"].as_str(), record["step"].as_str()) else {
        return Ok(None);
    };
    let name = name(run, step, SENT)?;
    let kept: Option<Measurement> =
        provable_records::read(&DirectoryStore::new(state), &name).map_err(|error| format!("{name}: {error}"))?;
    match kept {
        Some(kept) if kept.projection.version == SENT_VERSION => Ok(Some(kept)),
        kept => Ok(sent(state, record)?.or(kept)),
    }
}

/// The projection itself: over the step's events, with the conditions its record says.
fn sent(state: &Path, record: &serde_json::Value) -> Result<Option<Measurement>, String> {
    let (Some(run), Some(step)) = (record["run"].as_str(), record["step"].as_str()) else {
        return Ok(None);
    };
    let events = crate::events::file(&state.join("runs").join(run), step);
    let entries = crate::events::read(&events).map_err(|error| format!("{}: {error}", events.display()))?;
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
    if values.is_empty() {
        return Ok(None);
    }
    let conditions = conditions(record);
    let mut unseen = vec!["what ran on the machine that was not provable's".to_owned()];
    if unread > 0 {
        unseen.push(format!("{unread} of the events sent, which could not be read"));
    }
    if let Some(why) = record["output"]["machine"]["unheld"].as_str() {
        unseen.push(format!("whether another step had the machine alone: {why}"));
    }
    let process = &record["processes"][0];
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    Ok(Some(Measurement {
        of: Of {
            run: run.to_owned(),
            step: step.to_owned(),
            key: text(&record["key"]),
        },
        span: text(&process["started"]).map(|from| Span {
            from,
            to: text(&process["ended"]),
        }),
        values,
        unseen,
        conditions,
        projection: Projection {
            name: SENT.into(),
            version: SENT_VERSION,
        },
        recording: Some(format!("runs/{run}/events/{step}.jsonl")),
    }))
}

/// What a step's record says held while its command ran.
fn conditions(record: &serde_json::Value) -> Conditions {
    let output = &record["output"];
    // The record speaks of the machine only when the step had it alone, waited for one that
    // did, or could not hold it: a step that says nothing shared it.
    let alone = match &output["machine"] {
        machine if machine["unheld"].is_string() => None,
        machine => Some(machine["exclusive"] == true),
    };
    let mut borrowed: Vec<String> = output["borrows"]["held"]
        .as_array()
        .into_iter()
        .flatten()
        // One this machine does not declare was not there to be borrowed.
        .filter(|held| held["here"] == true)
        .filter_map(|held| Some(format!("{} {}", held["service"].as_str()?, held["mode"].as_str()?)))
        .collect();
    borrowed.sort();
    Conditions {
        // A step's command is run by the provable that records it, on the system it is for.
        system: format!(
            "{}-{}",
            std::env::consts::ARCH,
            match std::env::consts::OS {
                "macos" => "darwin",
                other => other,
            }
        ),
        alone,
        borrowed,
        beside: output["scheduled"]["beside"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|step| step.as_str().map(str::to_owned))
            .collect(),
    }
}
