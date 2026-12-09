//! Programs that send events for what cannot send its own.
//!
//! A program written in Rust says what changes with `provable_events`. Two things cannot:
//! a test runner, which reports each test's result in a format of its own, and a shell
//! script, which has words and no types. `provable-nextest-events` runs a test command and
//! sends each result it reports as an event; `provable-event` sends one event made from its
//! arguments. Both are small, hold nothing of provable but the channel, and are built as a
//! package of their own, which a check's command names like any other tool.

use provable_events::Channel;
pub use provable_events::testing::{Outcome, TestEvent};
use serde_json::Value;
use std::io::{BufRead, Write};

/// What a line of a test runner's structured report says, when it says a test started or
/// ended, or a binary's tests all ended: the format libtest writes as JSON, which
/// cargo-nextest writes too (`--message-format libtest-json-plus`). A line that says a
/// binary's tests are starting, or is no such line, says nothing here.
pub fn reported(line: &str) -> Option<TestEvent> {
    let said: Value = serde_json::from_str(line).ok()?;
    let seconds = said["exec_time"].as_f64();
    match (said["type"].as_str()?, said["event"].as_str()?) {
        ("test", "started") => Some(TestEvent::TestStarted {
            name: said["name"].as_str()?.to_owned(),
        }),
        ("test", event) => Some(TestEvent::Test {
            name: said["name"].as_str()?.to_owned(),
            outcome: match event {
                "ok" => Outcome::Passed,
                "failed" | "timeout" => Outcome::Failed,
                "ignored" => Outcome::Ignored,
                _ => return None,
            },
            seconds,
        }),
        ("suite", "ok" | "failed") => Some(TestEvent::Tests {
            binary: said["nextest"]["test_binary"].as_str().map(str::to_owned),
            passed: said["passed"].as_u64()?,
            failed: said["failed"].as_u64()?,
            ignored: said["ignored"].as_u64().unwrap_or(0),
            seconds,
        }),
        _ => None,
    }
}

/// Whether a line is the runner's structured report at all, said or not: such a line is for
/// this program and is not passed on.
fn structured(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|said| said["type"].is_string() && said["event"].is_string())
}

/// Read a test runner's report from `report`: send each result on `channel`, when there is
/// one, and pass every line that is not the report on to `out`. An event that cannot be
/// sent is said once on `problems` and the report read on: a test run does not fail for
/// want of someone to tell.
pub fn relay(
    report: impl BufRead,
    channel: Option<&Channel>,
    mut out: impl Write,
    mut problems: impl Write,
) -> std::io::Result<()> {
    let mut told = false;
    for line in report.lines() {
        let line = line?;
        if !structured(&line) {
            writeln!(out, "{line}")?;
            continue;
        }
        let (Some(event), Some(channel)) = (reported(&line), channel) else {
            continue;
        };
        if let Err(error) = channel.emit(&event)
            && !told
        {
            told = true;
            writeln!(
                problems,
                "provable-nextest-events: {error}; its results are not sent as events"
            )?;
        }
    }
    Ok(())
}

/// Run `command`, a test command told to report as libtest does on its standard output, and
/// relay what it reports. The status to end with: the command's own, or 1 when it was ended
/// by a signal.
pub fn run(command: &[String]) -> Result<u8, String> {
    let Some((program, arguments)) = command.split_first() else {
        return Err("it takes a test command after --".into());
    };
    let mut child = std::process::Command::new(program)
        .args(arguments)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    let report = child.stdout.take().expect("its standard output is piped");
    let channel = Channel::given();
    let relayed = relay(
        std::io::BufReader::new(report),
        channel.as_ref(),
        std::io::stdout().lock(),
        std::io::stderr().lock(),
    );
    let status = child
        .wait()
        .map_err(|error| format!("{program} could not be waited for: {error}"))?;
    relayed.map_err(|error| format!("{program}'s report could not be read: {error}"))?;
    Ok(status.code().map_or(1, |code| code.clamp(0, 255) as u8))
}

/// Send one event made from words: its kind, then `NAME=TEXT` and `NAME:=JSON` fields. With
/// no channel nothing is sent, so a script runs the same by hand. A kind this program knows
/// the type of (a test's result) is read into that type, and is refused when it is no
/// value of it; any other kind is sent as the words say, with no type to hold it to. A
/// project's own kinds are held to its own type by a sender of its own
/// (`provable_events::sender`).
pub fn send(words: &[String]) -> Result<(), String> {
    let Some((kind, fields)) = words.split_first() else {
        return Err("it takes a kind, then its fields: KIND [NAME=TEXT | NAME:=JSON] ...".into());
    };
    if provable_events::testing::KINDS.contains(&kind.as_str()) {
        return provable_events::send_words::<TestEvent>(words).map(drop);
    }
    if provable_events::measuring::KINDS.contains(&kind.as_str()) {
        return provable_events::send_words::<provable_events::measuring::MeasureEvent>(words).map(drop);
    }
    let event = provable_events::from_words(kind, fields)?;
    match Channel::given() {
        Some(channel) => channel.send(event).map_err(|error| error.to_string()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As cargo-nextest 0.9 writes them with `--message-format libtest-json-plus`.
    const REPORT: &str = r#"{"type":"suite","event":"started","test_count":3,"nextest":{"crate":"app","test_binary":"app","kind":"lib"}}
{"type":"test","event":"started","name":"app::app$tests::adds"}
{"type":"test","event":"ok","name":"app::app$tests::adds","exec_time":0.062463666}
   Compiling something, said on the same stream
{"type":"test","event":"failed","name":"app::app$tests::divides","exec_time":1.5,"stdout":"thread panicked"}
{"type":"test","event":"ignored","name":"app::app$tests::slow"}
{"type":"suite","event":"failed","passed":1,"failed":1,"ignored":1,"measured":0,"filtered_out":0,"exec_time":1.6,"nextest":{"crate":"app","test_binary":"app","kind":"lib"}}"#;

    #[test]
    fn each_result_a_runner_reports_is_sent_as_a_typed_event() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("events.jsonl");
        std::fs::write(&path, "").unwrap();
        let (mut out, mut problems) = (vec![], vec![]);
        relay(REPORT.as_bytes(), Some(&Channel::at(&path)), &mut out, &mut problems).unwrap();
        let sent: Vec<Value> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<provable_events::Sent>(line).unwrap().event)
            .collect();
        assert_eq!(
            sent,
            [
                serde_json::json!({ "kind": "test_started", "name": "app::app$tests::adds" }),
                serde_json::json!({ "kind": "test", "name": "app::app$tests::adds", "outcome": "passed", "seconds": 0.062463666 }),
                serde_json::json!({ "kind": "test", "name": "app::app$tests::divides", "outcome": "failed", "seconds": 1.5 }),
                serde_json::json!({ "kind": "test", "name": "app::app$tests::slow", "outcome": "ignored" }),
                serde_json::json!({ "kind": "tests", "binary": "app", "passed": 1, "failed": 1, "ignored": 1, "seconds": 1.6 }),
            ]
        );
        // What is not the report is passed on, and the report itself is not.
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "   Compiling something, said on the same stream\n"
        );
        assert!(problems.is_empty());
    }

    #[test]
    fn with_no_channel_or_one_that_is_gone_the_report_is_still_read_through() {
        let (mut out, mut problems) = (vec![], vec![]);
        relay(REPORT.as_bytes(), None, &mut out, &mut problems).unwrap();
        assert_eq!(String::from_utf8(out).unwrap().lines().count(), 1);
        assert!(problems.is_empty());
        // A channel that cannot be added to is said once, not once a test.
        let gone = Channel::at("/nonexistent/provable/events.jsonl");
        let (mut out, mut problems) = (vec![], vec![]);
        relay(REPORT.as_bytes(), Some(&gone), &mut out, &mut problems).unwrap();
        let problems = String::from_utf8(problems).unwrap();
        assert_eq!(problems.lines().count(), 1, "{problems}");
        assert!(problems.contains("are not sent as events"), "{problems}");
    }

    #[test]
    fn a_line_that_ends_nothing_says_nothing() {
        assert_eq!(reported(r#"{"type":"suite","event":"started","test_count":3}"#), None);
        assert_eq!(
            reported(r#"{"type":"test","event":"started","name":"a"}"#),
            Some(TestEvent::TestStarted { name: "a".into() })
        );
        assert_eq!(reported("not json"), None);
        assert_eq!(reported(r#"{"type":"bench","event":"ok"}"#), None);
        assert!(matches!(
            reported(r#"{"type":"test","event":"timeout","name":"a"}"#),
            Some(TestEvent::Test {
                outcome: Outcome::Failed,
                ..
            })
        ));
    }
}
