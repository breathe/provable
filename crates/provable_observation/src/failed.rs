//! How a check's newest run ended, when it failed, for someone who cannot read the records
//! here: a machine that was asked to prove a commit says this to the gate that asked.

use provable_steps::State;
use provable_steps::runs;
use std::fs;
use std::path::Path;

/// How many of a log's lines are told.
const LINES: usize = 6;

/// Whether the check `name` failed when it was last run under `key` in the state folder
/// `state`. A run that was stopped, or that could not start it, says nothing of the check.
pub fn under(state: &Path, name: &str, key: &str) -> bool {
    let newest = runs::newest(state).unwrap_or_default();
    let mut ended = newest.iter().filter_map(|run| run.step(name).ok()??.read().ok());
    ended
        .find(|record| record.key.as_deref() == Some(key) && matches!(record.state, State::Failed | State::Succeeded))
        .is_some_and(|record| record.state == State::Failed)
}

/// How the newest run of the check `name` in the state folder `state` ended, when it failed:
/// its cause, which names the tests that failed where its command said each test's result;
/// and, where it did not, the lines of its log that name a failure.
pub fn failed(state: &Path, name: &str) -> Option<String> {
    for run in runs::newest(state).ok()? {
        // A recheck tries passes again and says nothing of a check that has none: the run
        // that says how the check ended is the newest that was not one.
        if matches!(run.record(), Ok(Some(said)) if said.command == "recheck") {
            continue;
        }
        let Ok(Some(step)) = run.step(name) else { continue };
        let id = &run.id;
        let record = match step.read() {
            Ok(record) => record,
            Err(error) => return Some(format!("its newest run there (run {id}) cannot be read: {error}")),
        };
        let cause = record.cause.filter(|_| record.state == State::Failed)?;
        let said = format!("its newest run there (run {id}) failed: {}", cause.summary);
        // What it said of its tests is in the cause already, and is what they are: no line
        // that only looks like a failed test is told beside it.
        if cause.details.get("tests").is_some() {
            return Some(said);
        }
        // From the whole log where it is here, else from the end of it the record kept.
        let log = record
            .processes
            .first()
            .and_then(|process| fs::read_to_string(process.logs.first()?).ok());
        let log = log.unwrap_or_else(|| {
            let kept = cause.details["log_tail"].as_array().into_iter().flatten();
            kept.filter_map(|line| line.as_str()).collect::<Vec<_>>().join("\n")
        });
        let mut told: Vec<String> = vec![];
        for line in log.lines().map(str::trim) {
            let names = line.starts_with("FAIL ") || line.contains("panicked at") || line.starts_with("assertion ");
            let line: String = line.chars().take(300).collect();
            if names && !told.contains(&line) && told.len() < LINES {
                told.push(line);
            }
        }
        return Some(match told.is_empty() {
            true => said,
            false => format!("{said}: {}", told.join(" | ")),
        });
    }
    None
}
