use super::*;
use crate::{ActsAs, State, timestamp};
use provable_records::{DirectoryStore, Name, create};
use std::time::SystemTime;

/// A process id no process has: past the most either system gives.
const GONE: u32 = 0x3fff_ffff;

fn said<T: Serialize + Schema>(state: &Path, name: &str, record: &T) {
    create(&DirectoryStore::new(state), &Name::new(name).unwrap(), record).unwrap();
}

/// That the run `run` means to run `checks`, in the process `pid`.
fn begin(state: &Path, run: &str, pid: u32, checks: &[&str]) {
    let record = RunRecord {
        run: run.into(),
        pid,
        started: timestamp(SystemTime::now()),
        command: "prove".into(),
        checks: checks.iter().map(|check| (*check).to_owned()).collect(),
        subject: None,
    };
    said(state, &format!("runs/{run}/run.json"), &record);
}

fn end(state: &Path, run: &str, position: u32, step: &str) {
    let record = StepRecord {
        run: run.into(),
        position,
        step: step.into(),
        attempt: 1,
        kind: crate::Kind::Computation,
        acts_as: ActsAs::Nobody,
        state: State::Succeeded,
        cause: None,
        key: None,
        reused_from: None,
        output: Default::default(),
        processes: vec![],
        trust: vec![],
        started: None,
        ended: None,
    };
    said(state, &format!("runs/{run}/steps/{position:02}_{step}.json"), &record);
}

#[test]
fn a_run_goes_on_ended_stopped_or_was_cut_short() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path();
    let standing = |run: &str| Run::of(state, run).standing().unwrap();

    assert_eq!(standing("none"), None, "nothing was said of it");
    begin(state, "on", std::process::id(), &["unit"]);
    assert_eq!(standing("on"), Some(Standing::GoingOn));
    // A step that has begun is named before it has a record.
    let on = Run::of(state, "on");
    assert!(on.begun().unwrap().is_empty());
    fs::create_dir_all(on.folder.join("events")).unwrap();
    fs::write(on.events("unit"), "").unwrap();
    assert_eq!(
        (on.begun().unwrap(), on.steps().unwrap()),
        (vec!["unit".into()], vec![])
    );
    // An `admit` is still at work when its last step has ended.
    end(state, "on", 1, "unit");
    assert_eq!(standing("on"), Some(Standing::GoingOn));

    begin(state, "cut", GONE, &["unit", "family"]);
    assert_eq!(standing("cut"), Some(Standing::CutShort));
    end(state, "cut", 1, "unit");
    end(state, "cut", 2, "familyless");
    assert_eq!(standing("cut"), Some(Standing::CutShort), "one check has no record");
    end(state, "cut", 3, "family.a");
    assert_eq!(standing("cut"), Some(Standing::Ended));

    // It said why, whatever else is there of it.
    let stopped = RunStopped {
        run: "failed".into(),
        at: timestamp(SystemTime::now()),
        why: "no such flake".into(),
    };
    said(state, "runs/failed/stopped.json", &stopped);
    assert_eq!(standing("failed"), Some(Standing::Stopped(stopped)));

    // One that never came to say what it runs.
    let beginning = |run: &str, says_end| RunBeginning {
        run: run.into(),
        pid: GONE,
        started: timestamp(SystemTime::now()),
        command: "prove".into(),
        attempt: None,
        says_end,
    };
    said(state, "runs/early/beginning.json", &beginning("early", false));
    assert_eq!(standing("early"), Some(Standing::CutShort));

    // One that records its end has ended when it did so, and not when its steps have: this
    // one was killed between two members of a family.
    begin(state, "between", GONE, &["family"]);
    end(state, "between", 1, "family.one");
    assert_eq!(standing("between"), Some(Standing::Ended), "as far as its steps say");
    said(state, "runs/between/beginning.json", &beginning("between", true));
    assert_eq!(standing("between"), Some(Standing::CutShort));
    // And one whose process goes on to make another run has ended all the same.
    let ended = RunEnded {
        run: "on".into(),
        at: timestamp(SystemTime::now()),
    };
    said(state, "runs/on/ended.json", &ended);
    assert_eq!(standing("on"), Some(Standing::Ended));
}

#[test]
fn what_cannot_be_read_is_told_from_what_is_not_there() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path();
    assert_eq!(newest(state).unwrap(), [], "no run has begun here");

    begin(state, "20260101T000000000Z-1", GONE, &[]);
    begin(state, "20260102T000000000Z-1", GONE, &[]);
    let runs = newest(state).unwrap();
    assert_eq!(runs[0].id, "20260102T000000000Z-1", "the newest first");
    let run = &runs[0];
    assert_eq!(run.steps().unwrap(), []);
    assert_eq!(run.stopped().unwrap(), None);

    end(state, &run.id, 100, "last");
    end(state, &run.id, 2, "second.one");
    let steps = run.folder.join("steps");
    // One a later provable wrote, one cut off, one still being written, and no record.
    fs::write(
        steps.join("03_later.json"),
        r#"{"schema":"provable.step.v9","step":"later"}"#,
    )
    .unwrap();
    fs::write(steps.join("04_cut.json"), r#"{"schema":"provable.step.v2","st"#).unwrap();
    fs::write(steps.join(".05_new.json.1.0.tmp"), "{").unwrap();
    let listed: Vec<String> = run.steps().unwrap().into_iter().map(|step| step.step).collect();
    assert_eq!(listed, ["second.one", "later", "cut", "last"]);
    let read = |step: &str| run.step(step).unwrap().unwrap().read();
    assert_eq!(read("last").unwrap().position, 100);
    assert!(matches!(read("later"), Err(Error::Schema { found: Some(found), .. }) if found.contains("v9")));
    assert!(matches!(read("cut"), Err(Error::Json(_))));
    assert_eq!(run.step("second").unwrap(), None);

    // A view reads what it can, and says what it could not.
    let mut unread = Unread::default();
    let read: Vec<String> = unread.steps(run).into_iter().map(|record| record.step).collect();
    assert_eq!(read, ["second.one", "last"]);
    let said = unread.said().unwrap();
    assert!(
        said.starts_with("2 records") && said.contains("03_later.json"),
        "{said}"
    );

    // A run's own record that cannot be read is no run that said nothing.
    fs::write(run.folder.join("run.json"), r#"{"schema":"provable.run.v9"}"#).unwrap();
    assert!(matches!(run.standing(), Err(Error::Schema { .. })));
}

/// Run ids are unique within a process, however fast runs follow each other.
#[test]
fn run_ids_are_unique_within_a_process() {
    let now = std::time::SystemTime::now();
    let ids: Vec<String> = (0..20).map(|_| run_id(now)).collect();
    let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
}
