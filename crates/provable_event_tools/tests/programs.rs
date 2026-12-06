//! The two programs, run as a check's command would run them.

use std::path::Path;
use std::process::Command;

const SENDER: &str = "provable-event";
const RELAY: &str = "provable-nextest-events";

/// A program of this package, where it was built: in the nearest folder above this test
/// program that holds it. Its place when the tests were compiled may not be there when
/// they run, since a check runs them from a copy.
fn built(program: &str) -> std::path::PathBuf {
    let tests = std::env::current_exe().unwrap();
    tests
        .ancestors()
        .map(|folder| folder.join(program))
        .find(|built| built.is_file())
        .unwrap_or_else(|| panic!("{program} is in no folder above {}", tests.display()))
}

/// Run `program` with `words`, given `channel` or none: its status and what it said.
fn ran(program: &str, channel: Option<&Path>, words: &[&str]) -> (Option<i32>, String) {
    let mut command = Command::new(built(program));
    command.args(words).env_remove(provable_events::VARIABLE);
    if let Some(channel) = channel {
        command.env(provable_events::VARIABLE, channel);
    }
    let output = command.output().unwrap();
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn sent(channel: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(channel)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<provable_events::Sent>(line).unwrap().event)
        .collect()
}

#[test]
fn provable_event_sends_one_event_made_from_its_words() {
    let folder = tempfile::tempdir().unwrap();
    let channel = folder.path().join("channel.jsonl");
    std::fs::write(&channel, "").unwrap();
    assert_eq!(
        ran(SENDER, Some(&channel), &["state", "name=Replicating", "progress:=99"]).0,
        Some(0)
    );
    assert_eq!(
        sent(&channel),
        [serde_json::json!({ "kind": "state", "name": "Replicating", "progress": 99 })]
    );
    // With no channel it says nothing and succeeds, so a script runs the same by hand; what
    // is no event, or a channel that is not there, is an error it is told.
    assert_eq!(ran(SENDER, None, &["state", "name=x"]), (Some(0), String::new()));
    let (status, said) = ran(SENDER, Some(&channel), &["state", "progress:=ninety"]);
    assert!(status == Some(2) && said.contains("is not JSON"), "{status:?} {said}");
    // A kind it knows the type of is read into that type: a test's result with a number
    // written plainly is sent, and one that is no value of the type is refused in the
    // type's words, with or without a channel.
    assert_eq!(
        ran(
            SENDER,
            Some(&channel),
            &["test", "name=adds", "outcome=failed", "seconds=1.5"]
        )
        .0,
        Some(0)
    );
    assert_eq!(
        sent(&channel)[1],
        serde_json::json!({ "kind": "test", "name": "adds", "outcome": "failed", "seconds": 1.5 })
    );
    for channel in [Some(channel.as_path()), None] {
        let (status, said) = ran(SENDER, channel, &["test", "name=adds", "outcome=exploded"]);
        assert!(
            status == Some(2) && said.contains("unknown variant `exploded`"),
            "{status:?} {said}"
        );
    }
    let (status, said) = ran(SENDER, Some(&channel), &[]);
    assert!(status == Some(2) && said.contains("takes a kind"), "{status:?} {said}");
    let (status, said) = ran(SENDER, Some(&folder.path().join("none/channel")), &["state"]);
    assert!(
        status == Some(2) && said.contains("the event channel"),
        "{status:?} {said}"
    );
    assert_eq!(sent(&channel).len(), 2);
}

#[test]
fn provable_nextest_events_runs_the_command_and_ends_as_it_does() {
    let folder = tempfile::tempdir().unwrap();
    let channel = folder.path().join("channel.jsonl");
    std::fs::write(&channel, "").unwrap();
    let sender = built(SENDER);
    let sender = sender.to_str().unwrap();
    // The command it runs is given the same channel: here one that sends an event itself.
    assert_eq!(
        ran(RELAY, Some(&channel), &["--", sender, "phase", "name=testing"]).0,
        Some(0)
    );
    assert_eq!(
        sent(&channel),
        [serde_json::json!({ "kind": "phase", "name": "testing" })]
    );
    // A command that fails: its status is the relay's.
    assert_eq!(ran(RELAY, Some(&channel), &["--", sender]).0, Some(2));
    // No command, or one that cannot be started, is said.
    let (status, said) = ran(RELAY, Some(&channel), &["--"]);
    assert!(
        status == Some(2) && said.contains("takes a test command"),
        "{status:?} {said}"
    );
    let (status, said) = ran(RELAY, Some(&channel), &["--", "/nonexistent/provable/command"]);
    assert!(
        status == Some(2) && said.contains("could not be started"),
        "{status:?} {said}"
    );
}
