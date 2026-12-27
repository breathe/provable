//! Passes run again to see whether they hold (`crate::recheck`).

use super::*;

/// Reuse claims that a check with a pass under its key would pass if it ran. `--recheck`
/// tries the claim: the check runs though it has a pass, and what it observed is recorded.
/// A command that reads what its key does not hold passes, is reused while that changes,
/// and is caught by the recheck: the failure says it contradicts a pass under the same key,
/// and that pass is not reused here again.
#[test]
fn a_recheck_runs_a_pass_again_and_records_whether_it_held() {
    use crate::gate::gate;
    use provable_judgement::{Tally, seen_since, tally};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // What the command reads is no input of the check: its key does not hold it. It is in
    // the store's folder because a check reads nothing of the home folder, and where a check
    // runs these tests every temporary folder is inside its home.
    let flag = store.path().join("flag");
    let tool = acts(store.path(), "tool", &["file $1 absent"]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            command: vec![tool.clone(), flag.display().to_string()],
            realise: vec![],
            ..spec("unit", &tool, &src)
        }],
    );
    let run = |recheck: bool| {
        check(
            &nix,
            &Options {
                recheck,
                ..plain_options(state.path())
            },
        )
        .unwrap()
    };
    let none = Tally::default();
    let tallied = |rechecked, contradicted| Tally {
        rechecked,
        contradicted,
        outputs_differed: 0,
    };
    // A first run has no pass to recheck, asked or not.
    let first = run(true);
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    assert_eq!(first.rechecked, Some((none, none)));
    let reused = run(false);
    assert_eq!(states(&reused), [("unit".into(), State::Reused)]);
    assert_eq!(reused.rechecked, None);

    // Run again though it has a pass: it holds, and that is recorded.
    let held = run(true);
    let record = &held.outcomes[0].record;
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["reuse"]["outcome"], "recheck");
    assert_eq!(record.output["reuse"]["run"], first.run.as_str());
    assert_eq!(record.output["recheck"]["agreed"], true);
    assert_eq!(held.rechecked, Some((tallied(1, 0), tallied(1, 0))));
    let key = record.key.clone().unwrap();
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("rechecks/{key}/{}.json", held.run))).unwrap())
            .unwrap();
    assert_eq!(recorded["schema"], "provable.recheck.v3");
    // No observer watched it, and it says nothing of one.
    assert!(recorded.get("observed").is_none(), "{recorded}");
    assert_eq!(recorded["pass_run"], first.run.as_str());
    assert_eq!(recorded["agreed"], true);

    // What the command reads changes, and its key does not: the pass is reused, wrongly.
    fs::write(&flag, "").unwrap();
    assert_eq!(states(&run(false)), [("unit".into(), State::Reused)]);

    // The recheck catches it, and says what it means.
    let caught = run(true);
    let record = &caught.outcomes[0].record;
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "check_failed");
    assert!(
        cause.summary.starts_with(&format!(
            "unit passed in run {} and failed now under the same key",
            first.run
        )),
        "{}",
        cause.summary
    );
    assert_eq!(cause.details["contradicts"]["pass_run"], first.run.as_str());
    assert_eq!(caught.rechecked, Some((tallied(1, 1), tallied(2, 1))));
    assert_eq!(tally(state.path()), tallied(2, 1));
    let store_of = provable_records::DirectoryStore::new(state.path());
    let seen = seen_since(&store_of, &key);
    assert_eq!((seen.runs, seen.failed), (2, 1));
    assert_eq!(seen.newest_failed.as_deref(), Some(caught.run.as_str()));

    // The newest run under the key decides, for the gate as for a check. Its newest run
    // failed: the gate refuses the commit by that check, and says what would mend it.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(&nix, &plain_gate_options(Path::new("."), state.path()))
            .unwrap()
            .admission
    };
    let refused = gated();
    assert!(!refused.admitted);
    let why = refused.requirements[0].why.clone().unwrap();
    assert!(
        why.contains(&format!("its newest run under this key failed (run {})", caught.run))
            && why.contains("1 of 2 runs since its pass failed")
            && why.contains("run provable prove unit again"),
        "{why}"
    );

    // The check runs, asked or not, since its pass is not taken, and says why.
    fs::remove_file(&flag).unwrap();
    let after = run(false);
    let record = &after.outcomes[0].record;
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["reuse"]["outcome"], "contradicted");
    assert_eq!(record.output["reuse"]["by"], caught.run.as_str());
    assert!(
        record.output["reuse_summary"]
            .as_str()
            .unwrap()
            .contains("was contradicted by run")
    );
    // That run is one more observation, and the newest: the pass is taken again, by a
    // check and by the gate, which says what the pass has been seen to do.
    assert_eq!(tally(state.path()), tallied(3, 1));
    assert_eq!(seen_since(&store_of, &key).newest_failed, None);
    assert_eq!(states(&run(false)), [("unit".into(), State::Reused)]);
    let admitted = gated();
    assert!(admitted.admitted, "{admitted:#?}");
    let evidence = admitted.requirements[0].evidence.clone().unwrap();
    assert!(
        evidence.ends_with("; of 3 runs under this key since, 1 failed and the newest passed"),
        "{evidence}"
    );
}

/// A recheck behind a run tries passes again in the time it is given, where an answer is
/// worth most: a check whose pass failed a recheck before, then one never tried, then the
/// least tried. It runs nothing for the first time, starts nothing once its time is up, and
/// two of one checkout do not run together.
#[test]
fn a_recheck_behind_a_run_tries_passes_in_the_time_it_is_given() {
    use crate::recheck::{Rechecked, order, run};
    let seen: std::collections::BTreeMap<String, (usize, usize)> = [
        ("fmt".to_owned(), (3, 0)),
        ("clippy".to_owned(), (1, 0)),
        ("tests.one".to_owned(), (2, 1)),
        ("tests.two".to_owned(), (2, 0)),
    ]
    .into();
    let names: Vec<String> = ["clippy", "compile", "fmt", "proofs", "tests"]
        .map(str::to_owned)
        .into();
    assert_eq!(
        order(&names, &seen),
        [vec!["tests"], vec!["compile", "proofs"], vec!["clippy", "fmt"]]
    );

    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![spec("first", &pass, &src), spec("second", &pass, &src)],
    );
    let observer = provable_observation::observer::Asked::Program(store.path().join("no_observer"));
    let options = |only: &[&str]| Options {
        only: only.iter().map(|name| name.to_string()).collect(),
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        observer: Some(observer.clone()),
        ..plain_options(state.path())
    };
    // Only `first` has a pass.
    assert!(check(&nix, &options(&["first"])).unwrap().all_passed());
    let mut reports = vec![];
    let watched = std::cell::RefCell::new(vec![]);
    let behind = |seconds: u64, reports: &mut Vec<Vec<(String, State)>>| {
        run(
            &nix,
            &options(&[]),
            std::time::Duration::from_secs(seconds),
            &mut |report| {
                reports.push(states(report));
                watched.borrow_mut().extend(
                    report
                        .outcomes
                        .iter()
                        .filter_map(|outcome| outcome.record.output.get("observed").cloned()),
                );
            },
        )
        .unwrap()
    };
    // Its pass is tried again; the check that never passed is not run for the first time.
    let done = behind(60, &mut reports);
    assert_eq!((done.tally.rechecked, done.tally.contradicted), (1, 0), "{done:?}");
    // The observer it was given was asked. None is there, which changes nothing but what the
    // step says of it.
    let said = watched.take();
    assert!(said.len() == 1 && said[0]["not_observed"].is_string(), "{said:?}");
    assert_eq!(
        reports,
        [[
            ("first".to_owned(), State::Succeeded),
            ("second".to_owned(), State::NotStarted)
        ]]
    );
    assert!(find_pass_of(state.path(), "second").is_none());
    // No time: nothing is started.
    reports.clear();
    let done = behind(0, &mut reports);
    assert_eq!(done, Rechecked::default());
    assert!(reports.is_empty());

    // While one recheck of the checkout runs, another does nothing; and a run in the
    // checkout stops the one that runs, which here is this test's own process playing it.
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let lock = crate::recheck::lock_file(cache.path(), &flake);
    let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::recheck::a_recheck_that_holds_its_lock",
            "--nocapture",
        ])
        .env(RECHECK_LOCK, &lock)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while fs::read_to_string(&lock).is_ok_and(|named| named.trim() != holder.id().to_string()) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the holder never said so"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(behind(60, &mut reports).another);
    assert!(reports.is_empty());
    assert!(crate::recheck::give_way(cache.path(), &flake).is_some());
    assert!(!holder.wait().unwrap().success(), "it was told to end");
    // Nothing runs now: nothing to stop, and no process is signalled.
    assert_eq!(crate::recheck::give_way(cache.path(), &flake), None);
}

/// The variable that makes this test binary, run again, hold a recheck's lock as a recheck
/// does: the lock's file.
const RECHECK_LOCK: &str = "PROVABLE_TEST_RECHECK_LOCK";

/// No test of its own: what this binary does when a test started it to hold a recheck's
/// lock. Without the variable it does nothing.
#[test]
fn a_recheck_that_holds_its_lock() {
    use std::io::Write as _;
    let Ok(file) = std::env::var(RECHECK_LOCK) else {
        return;
    };
    let mut lock = File::options().read(true).write(true).open(file).unwrap();
    lock.lock().unwrap();
    lock.set_len(0).unwrap();
    writeln!(lock, "{}", std::process::id()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(100));
}

/// A recheck starts first what is expected to end in the time it has: a check that took
/// longer than that when it passed waits, however early its turn, and is then the one thing
/// started that may run past the time, so that it is tried at all.
#[test]
fn a_recheck_starts_what_fits_its_time_before_what_does_not() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let quick = acts(store.path(), "quick", &[]);
    let slow = acts(store.path(), "slow", &["sleep 1.5"]);
    // `a_slow` is declared first, and so reached first: both are quick, in the order checks
    // run in.
    let nix = FakeNix::new(
        store.path(),
        vec![spec("a_slow", &slow, &src), spec("b_quick", &quick, &src)],
    );
    let options = Options {
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        ..plain_options(state.path())
    };
    let passed = check(&nix, &options).unwrap();
    assert!(passed.all_passed());
    // The time left is the test's, and does not pass: between how long the quick check took
    // when it passed and how long the slow one did, as their records say. So the quick one
    // fits and the slow one does not, however busy the machine was or is.
    let took = |name: &str| -> f64 {
        let outcome = passed.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        let phases = outcome.record.output["phases"].as_array().unwrap();
        phases.iter().filter_map(|phase| phase["seconds"].as_f64()).sum()
    };
    let (quick_took, slow_took) = (took("b_quick"), took("a_slow"));
    assert!(
        quick_took < slow_took,
        "the slow check sleeps: {quick_took} {slow_took}"
    );
    let left = (quick_took + slow_took) / 2.0;
    let mut reports = vec![];
    let done = crate::recheck::run_while(&nix, &options, &|| left, &mut |report| {
        let said: Vec<(String, State, String)> = report
            .outcomes
            .iter()
            .map(|outcome| {
                let why = outcome.record.cause.as_ref().map(|cause| cause.summary.clone());
                (outcome.name.clone(), outcome.record.state, why.unwrap_or_default())
            })
            .collect();
        reports.push(said);
    })
    .unwrap();
    assert_eq!(reports.len(), 2, "{reports:#?}");
    // In its turn the slow check is passed over, with why, and the quick one is tried.
    let (name, state_of, why) = &reports[0][0];
    assert_eq!((name.as_str(), *state_of), ("a_slow", State::NotStarted));
    assert!(
        why.contains("was not tried again yet: it took ") && why.contains("s when it passed"),
        "{why}"
    );
    assert_eq!(
        (reports[0][1].0.as_str(), reports[0][1].1),
        ("b_quick", State::Succeeded)
    );
    // Then, with time left, the slow one alone, though it is not expected to end in it.
    assert_eq!(reports[1].len(), 1, "{reports:#?}");
    assert_eq!(
        (reports[1][0].0.as_str(), reports[1][0].1),
        ("a_slow", State::Succeeded)
    );
    assert_eq!(done.tally.rechecked, 2);
}
