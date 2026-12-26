//! Reading a step's test events from its recorded event log (`provable_steps::events`).

use provable_steps::events::Entry;
use serde_json::json;
use std::path::Path;

/// What a step's command said of its tests, each event read into the type it was sent as
/// (`provable_events::testing`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tests {
    /// How many tests ended, and which of them failed.
    pub ended: usize,
    pub failed: Vec<String>,
    /// The tests that started and have not ended, in the order they started, each with
    /// when: running now, or never finished if the step is over.
    pub running: Vec<(String, String)>,
    /// How long each test that passed took, in seconds.
    pub took: Vec<(String, f64)>,
    /// How many events said they were a test's and do not read as one.
    pub unread: usize,
}

/// What `entries` say of a step's tests; none when its command said nothing of any.
pub fn tests(entries: &[Entry]) -> Option<Tests> {
    use provable_events::testing::{KINDS, Outcome, TestEvent};
    let mut found = Tests::default();
    let mut any = false;
    for entry in entries.iter().filter(|entry| entry.by == "command") {
        let Some(event) = &entry.event else { continue };
        if !event["kind"].as_str().is_some_and(|kind| KINDS.contains(&kind)) {
            continue;
        }
        any = true;
        match serde_json::from_value::<TestEvent>(event.clone()) {
            Ok(TestEvent::TestStarted { name }) => found.running.push((name, entry.at.clone())),
            Ok(TestEvent::Test { name, outcome, seconds }) => {
                // It ended: the earliest start of that name is the one that did.
                if let Some(started) = found.running.iter().position(|(running, _)| *running == name) {
                    found.running.remove(started);
                }
                found.ended += 1;
                match (outcome, seconds) {
                    (Outcome::Failed, _) => found.failed.push(name),
                    (Outcome::Passed, Some(seconds)) => found.took.push((name, seconds)),
                    _ => {}
                }
            }
            Ok(TestEvent::Tests { .. }) => {}
            Err(_) => found.unread += 1,
        }
    }
    any.then_some(found)
}

/// What a step's command said of its tests, for the cause of a step that did not pass: the
/// tests that failed, the ones that started and never finished, and how many events said they
/// were a test's and do not read as one (they were sent wrongly, and are never passed over),
/// as details and as words. None when there is none of these to say.
pub fn said(run_dir: &Path, check: &str) -> Option<(serde_json::Value, String)> {
    let entries = provable_steps::events::read(&provable_steps::runs::events(run_dir, check)).ok()?;
    let tests = tests(&entries)?;
    let unfinished: Vec<&String> = tests.running.iter().map(|(test, _)| test).collect();
    if tests.failed.is_empty() && unfinished.is_empty() && tests.unread == 0 {
        return None;
    }
    let some = |names: &[&String]| {
        let named: Vec<&str> = names.iter().take(3).map(|name| name.as_str()).collect();
        match names.len().saturating_sub(3) {
            0 => named.join(", "),
            more => format!("{} and {more} more", named.join(", ")),
        }
    };
    let mut words = vec![];
    if !tests.failed.is_empty() {
        let failed: Vec<&String> = tests.failed.iter().collect();
        words.push(format!("{} tests failed: {}", failed.len(), some(&failed)));
    }
    if !unfinished.is_empty() {
        words.push(format!(
            "{} tests did not finish: {}",
            unfinished.len(),
            some(&unfinished)
        ));
    }
    let mut details = json!({ "failed": tests.failed, "unfinished": unfinished });
    if tests.unread > 0 {
        words.push(format!("{} of its test events could not be read as one", tests.unread));
        details["unread"] = json!(tests.unread);
    }
    Some((details, words.join("; ")))
}
