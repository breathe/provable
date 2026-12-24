use crate::*;
use serde_json::json;

fn record(state: State) -> StepRecord {
    StepRecord {
        run: "r1".into(),
        position: 2,
        step: "unit_tests".into(),
        attempt: 1,
        kind: Kind::Computation,
        acts_as: ActsAs::Nobody,
        state,
        cause: None,
        key: None,
        reused_from: None,
        output: Default::default(),
        processes: vec![],
        trust: vec![],
        started: Some("2026-11-23T10:00:00Z".into()),
        ended: Some("2026-11-23T10:01:00Z".into()),
    }
}

fn cause(code: &str, details: serde_json::Value) -> Option<Cause> {
    Some(Cause {
        code: code.into(),
        summary: "one line".into(),
        details,
        see: vec![],
    })
}

#[test]
fn a_success_has_no_cause_and_anything_else_has_one() {
    assert_eq!(record(State::Succeeded).check(), Ok(()));
    let mut with_cause = record(State::Succeeded);
    with_cause.cause = cause("x", json!(null));
    assert!(with_cause.check().is_err());

    for state in [State::Failed, State::NotStarted, State::Uncertain] {
        assert!(record(state).check().is_err(), "{state:?} without a cause");
        let mut explained = record(state);
        explained.cause = cause("tests_failed", json!({"failed": ["a::b"]}));
        assert_eq!(explained.check(), Ok(()), "{state:?} with a cause");
    }
}

#[test]
fn a_reused_step_names_its_pass_and_key_and_ran_nothing() {
    let mut reused = record(State::Reused);
    assert!(reused.check().is_err());
    reused.reused_from = Some("verdicts/k1.json".into());
    assert!(reused.check().is_err(), "no key");
    reused.key = Some("k1".into());
    assert_eq!(reused.check(), Ok(()));

    reused.processes.push(Process {
        program: "cargo".into(),
        arguments: vec!["nextest".into()],
        directory: ".".into(),
        started: "t".into(),
        ended: None,
        exit_code: None,
        signal: None,
        logs: vec![],
    });
    assert!(reused.check().is_err(), "a process");

    let mut succeeded = record(State::Succeeded);
    succeeded.reused_from = Some("verdicts/k1.json".into());
    assert!(succeeded.check().is_err(), "only Reused names a pass");
}

#[test]
fn a_blocked_step_names_what_it_waited_on() {
    let mut blocked = record(State::Blocked);
    blocked.cause = cause("blocked", json!({}));
    assert!(blocked.check().is_err());
    blocked.cause = cause("blocked", json!({"blocked_by": "steps/01_build.json"}));
    assert_eq!(blocked.check(), Ok(()));
}

#[test]
fn a_record_round_trips_under_its_schema_and_an_invalid_one_is_not_encoded() {
    let mut failed = record(State::Failed);
    failed.cause = cause("tests_failed", json!({"failed": ["a::b"]}));
    let bytes = failed.encode().unwrap();
    assert!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .contains("\"schema\":\"provable.step.v2\"")
    );
    assert_eq!(provable_records::decode::<StepRecord>(&bytes).unwrap(), failed);
    // The version before is read, its words as the kinds they were of.
    for (before, kind) in [
        ("test", Kind::Unsaid),
        ("build", Kind::Computation),
        ("change", Kind::Effect),
    ] {
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old["schema"] = json!("provable.step.v1");
        old["kind"] = json!(before);
        let read = provable_records::decode::<StepRecord>(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(read, StepRecord { kind, ..failed.clone() });
        assert_eq!(read.encode().is_ok(), kind != Kind::Unsaid);
    }

    assert!(matches!(record(State::Failed).encode(), Err(EncodeError::Invalid(_))));
}

#[test]
fn timestamps_are_rfc3339_utc_with_milliseconds() {
    use std::time::{Duration, UNIX_EPOCH};
    assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    // 2000-02-29 (a leap day in a century leap year) and 2026-11-23.
    assert_eq!(
        timestamp(UNIX_EPOCH + Duration::from_millis(951_782_400_000)),
        "2000-02-29T00:00:00.000Z"
    );
    assert_eq!(
        timestamp(UNIX_EPOCH + Duration::from_millis(1_795_428_930_123)),
        "2026-11-23T10:15:30.123Z"
    );
}

#[test]
fn timestamps_read_back_as_milliseconds() {
    assert_eq!(millis("1970-01-01T00:00:00.000Z"), Some(0));
    assert_eq!(millis("1970-01-02T00:00:01.250Z"), Some(86_401_250));
    assert_eq!(
        millis("2026-12-06T04:26:49.077Z").unwrap() - millis("2026-12-06T04:26:48.000Z").unwrap(),
        1_077
    );
    assert_eq!(millis("not a time"), None);
    let time = "2026-12-06T04:26:49.077Z";
    assert_eq!(timestamp_of(millis(time).unwrap()), time);
}
