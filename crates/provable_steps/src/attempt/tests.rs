use super::*;
use crate::service::{self, Act};

fn attempts(folder: &std::path::Path) -> service::Attempts {
    Attempts::new(folder, "app").unwrap()
}

/// An attempt is on record before anything is done, and stays open until its end is: whoever
/// comes next finds what it was, and nothing once somebody has said how it ended.
#[test]
fn an_attempt_is_open_from_its_beginning_until_its_end_is_recorded() {
    let folder = tempfile::tempdir().unwrap();
    let on = attempts(folder.path());
    assert!(on.open().unwrap().is_empty());
    // Two in one millisecond are two.
    drop(on.act("stopped", "one").unwrap());
    drop(on.act("replaced", "two").unwrap());
    let open = on.open().unwrap();
    let acts: Vec<_> = open.iter().map(|open| open.began.work.act.as_str()).collect();
    assert_eq!(acts, ["stopped", "replaced"]);
    for open in open {
        open.done(Effect::Undone, "it runs", Some("three")).unwrap();
    }
    assert!(on.open().unwrap().is_empty());
}

/// Two versions of provable may use one service. One that finds an attempt with no end in a
/// form it does not read says so: passed over, a service left stopped would be taken for one
/// that nobody touched. One that ended is no concern of anybody's.
#[test]
fn an_open_attempt_in_another_form_is_an_error_and_an_ended_one_is_not() {
    let folder = tempfile::tempdir().unwrap();
    let on = attempts(folder.path());
    let app = folder.path().join("app");
    std::fs::create_dir(&app).unwrap();
    let other =
        r#"{"schema":"provable.transaction.v1","resource":"app","effect":"stopped","by":"one","pid":1,"began":"t"}"#;
    std::fs::write(app.join("before.began.json"), other).unwrap();
    let why = on.open().unwrap_err();
    assert!(
        why.contains("before.began.json") && why.contains("provable.transaction.v1"),
        "{why}"
    );
    std::fs::write(app.join("before.ended.json"), "{}").unwrap();
    assert!(on.open().unwrap().is_empty());
}

/// Each kind's own facts are beside those that every attempt has, in one flat record.
#[test]
fn a_record_says_its_kind_and_its_facts_side_by_side() {
    let folder = tempfile::tempdir().unwrap();
    let on = attempts(folder.path());
    let (open, lock) = on
        .begin_locked(
            "named",
            SystemTime::now(),
            Act {
                act: "stopped".into(),
                by: "one".into(),
                check: None,
            },
        )
        .unwrap();
    let read = |what: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(folder.path().join("app").join(what)).unwrap()).unwrap()
    };
    let began = read("named.began.json");
    assert_eq!(
        (&began["schema"], &began["kind"], &began["of"], &began["act"]),
        (
            &"provable.attempt.v3".into(),
            &"service".into(),
            &"app".into(),
            &"stopped".into()
        )
    );
    // It goes on while its lock is held, and the lock says when it does not.
    assert!(on.read("named").unwrap().unwrap().running.unwrap());
    let again = on.begin_locked("named", SystemTime::now(), open.began.work.clone());
    assert!(matches!(again, Err(NotBegun::Beginning)));
    drop(lock);
    assert!(!on.read("named").unwrap().unwrap().running.unwrap());
    open.done(Effect::Kept, "seen", None).unwrap();
    assert_eq!(read("named.ended.json")["effect"], "kept");
    assert!(on.read("named").unwrap().unwrap().ended.is_some());
}
