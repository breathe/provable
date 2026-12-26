use super::*;
use crate::{ActsAs, State, timestamp};
use provable_records::{DirectoryStore, Name, create};
use std::time::SystemTime;

fn said<T: Serialize + Schema>(state: &Path, name: &str, record: &T) {
    create(&DirectoryStore::new(state), &Name::new(name).unwrap(), record).unwrap();
}

/// That the run `run` means to run `checks`.
fn plan(state: &Path, run: &str, checks: &[&str]) {
    let record = RunRecord {
        run: run.into(),
        pid: 1,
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
fn a_run_goes_on_ended_or_stopped() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path();
    let begin = || Going::begin(state, "prove", None).unwrap();

    assert_eq!(
        Run::of(state, "none").standing().unwrap(),
        None,
        "nothing was said of it"
    );
    let going = begin();
    let on = going.run.clone();
    let stands = |run: &Run| (run.standing().unwrap().unwrap(), run.goes_on(), run.is_over());
    assert_eq!(
        stands(&on),
        (Standing::GoingOn, true, false),
        "before it says what it runs"
    );
    plan(state, &on.id, &["unit"]);
    // A step that has begun is named before it has a record.
    assert!(on.begun().unwrap().is_empty());
    fs::create_dir_all(on.folder.join("events")).unwrap();
    fs::write(on.events("unit"), "").unwrap();
    assert_eq!(
        (on.begun().unwrap(), on.steps().unwrap()),
        (vec!["unit".into()], vec![])
    );
    // It is still at work when its last step has ended, until it says so.
    end(state, &on.id, 1, "unit");
    assert_eq!(on.standing().unwrap(), Some(Standing::GoingOn));
    going.end(&Ok(()));
    assert_eq!(
        stands(&on),
        (Standing::Ended, false, true),
        "though this process goes on"
    );

    let failed = begin();
    let run = failed.run.clone();
    failed.end::<()>(&Err("no such flake".into()));
    assert_eq!(stands(&run), (Standing::Stopped("no such flake".into()), false, true));
}

/// A process number is given again, so it says nothing of a run: this test's own process has
/// the number of each here, and nobody holds their locks.
#[test]
fn a_run_that_nobody_carries_out_was_cut_short_whatever_process_has_its_number() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path();
    let cut_short = || Going::begin(state, "prove", None).unwrap().run;
    // One that never came to say what it runs, and one whose steps all ended, which might
    // have run another.
    let early = cut_short();
    let later = cut_short();
    plan(state, &later.id, &["family"]);
    end(state, &later.id, 1, "family.one");
    for run in [early, later] {
        assert_eq!(run.began().unwrap().unwrap().pid, std::process::id());
        assert_eq!(run.standing().unwrap(), Some(Standing::CutShort));
        assert!(run.is_over() && !run.goes_on());
    }
}

#[test]
fn what_cannot_be_read_is_told_from_what_is_not_there() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path();
    assert_eq!(newest(state).unwrap(), [], "no run has begun here");

    plan(state, "20260101T000000000Z-1", &[]);
    plan(state, "20260102T000000000Z-1", &[]);
    let runs = newest(state).unwrap();
    assert_eq!(runs[0].id, "20260102T000000000Z-1", "the newest first");
    let run = &runs[0];
    assert_eq!(run.steps().unwrap(), []);
    assert!(run.began().unwrap().is_none());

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
    fs::write(run.folder.join("began.json"), r#"{"schema":"provable.attempt.v9"}"#).unwrap();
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
