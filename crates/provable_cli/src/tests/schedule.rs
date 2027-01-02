//! What runs when: the order of steps, the locks they wait for, the machine's turns.

use super::*;

/// The machine-wide lock `name`, held by `holder` until it is dropped; none when another has it.
fn lock_of(cache: &Path, name: &str, holder: &str) -> Option<fs::File> {
    let path = cache.join("locks").join(format!("exclusive-{name}"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let options = fs::File::options().create(true).truncate(false).write(true).clone();
    let lock = options.open(&path).unwrap();
    lock.try_lock().ok()?;
    fs::write(&path, format!("{holder}\n")).unwrap();
    Some(lock)
}

#[test]
fn a_manual_run_holds_the_host_shared_with_a_device_or_alone() {
    use crate::locks::{ExclusiveError, machine};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &[]);
    let options = RunOptions {
        flake: flake.path().into(),
        check: "measure".into(),
        command: vec![],
        state: flake.path().join("state"),
        cache: cache_in(cache.path()),
    };
    // An interrupted contender can take a free lock but never waits for a held one.
    let stop = std::sync::atomic::AtomicBool::new(true);
    let host = |alone| machine(cache.path(), alone, "other check", Some(&stop));
    let device = || lock_of(cache.path(), "phone", "other check");
    for alone in [false, true] {
        let nix = FakeNix::new(
            store.path(),
            vec![Spec {
                alone,
                exclusive: if alone { vec![] } else { vec!["phone".into()] },
                ..spec("measure", &tool, &src)
            }],
        );
        let prepared = prepare_run(&nix, &options).unwrap();
        assert!(matches!(host(true), Err(ExclusiveError::Interrupted(_))));
        if alone {
            assert!(matches!(host(false), Err(ExclusiveError::Interrupted(_))));
        } else {
            drop(host(false).unwrap());
            assert!(device().is_none());
        }
        drop(prepared);
        drop(host(true).unwrap());
        drop(device().unwrap());
    }
    // Failure partway through acquisition must release both the host and the first lock.
    fs::create_dir(cache.path().join("locks/exclusive-screen")).unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            exclusive: vec!["phone".into(), "screen".into()],
            ..spec("measure", &tool, &src)
        }],
    );
    assert!(prepare_run(&nix, &options).unwrap_err().contains("screen"));
    drop(host(true).unwrap());
    drop(device().unwrap());
}

/// A check that names a machine-wide lock holds it while its command runs: a second check
/// naming it, in any checkout, waits, and its record says how long and for whom. The wait
/// is no part of the command's timeout, and an interrupt ends it.
#[test]
fn a_check_holds_the_machine_wide_locks_it_names() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let tool = acts(store.path(), "tool", &[]);
    let locking = |names: &[&str]| Spec {
        exclusive: names.iter().map(|name| name.to_string()).collect(),
        // Shorter than the wait below: waiting for a lock does not use it up.
        timeout: Some(1),
        ..spec("measure", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![locking(&["screen", "app"])]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };

    // Another check holds one of the locks until this check has begun, and for longer than
    // this check's timeout after that.
    let held = lock_of(cache.path(), "screen", "run earlier, check other, in /elsewhere").unwrap();
    let runs = state.path().join("runs");
    let holder = std::thread::spawn(move || {
        while !runs.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(3000));
        drop(held);
    });
    let report = check(&nix, &options).unwrap();
    holder.join().unwrap();
    assert_eq!(states(&report), [("measure".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    // In sorted order: `app` was free, `screen` was waited for.
    let taken = record.output["exclusive"].as_array().unwrap();
    assert_eq!(
        taken[0],
        serde_json::json!({ "name": "app", "waited_seconds": null, "holder": null })
    );
    assert_eq!(taken[1]["name"], "screen");
    assert!(taken[1]["waited_seconds"].as_f64().unwrap() >= 1.0, "{taken:?}");
    assert_eq!(taken[1]["holder"], "run earlier, check other, in /elsewhere");
    assert!(phase_names(record).contains(&"exclusive".to_string()));
    // The lock names who held it last, and is not in the key: the pass is reused.
    let named = fs::read_to_string(cache.path().join("locks/exclusive-screen")).unwrap();
    assert!(
        named.starts_with(&format!("run {}, check measure, in ", report.run)),
        "{named}"
    );
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);
    *nix.specs.borrow_mut() = vec![locking(&["screen"])];
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);

    // An interrupt while waiting: the check, changed so that it has no pass, did not start.
    *nix.specs.borrow_mut() = vec![Spec {
        command: vec![tool.clone(), "again".into()],
        ..locking(&["screen"])
    }];
    let held = lock_of(cache.path(), "screen", "another").unwrap();
    let flag = options.interrupted.clone();
    let interrupter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let report = check(&nix, &options).unwrap();
    interrupter.join().unwrap();
    drop(held);
    assert_eq!(states(&report), [("measure".into(), State::NotStarted)], "{report:#?}");
    assert_eq!(report.outcomes[0].record.cause.as_ref().unwrap().code, "interrupted");

    // A name that cannot name a lock is refused.
    options.interrupted.store(false, std::sync::atomic::Ordering::SeqCst);
    *nix.specs.borrow_mut() = vec![Spec {
        command: vec![tool.clone(), "again".into()],
        ..locking(&["../screen"])
    }];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "exclusive_refused");
}

/// A check that waits for one of the things it names holds none of them meanwhile, nor the
/// machine: a check that needs only another of them runs, and so does one that wants the
/// whole machine. The first runs once all it names is free.
#[test]
fn a_check_that_waits_for_one_thing_holds_back_nothing_else() {
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &[]);
    // One check in a checkout of its own. It stops waiting after so many seconds.
    let run = |names: &[&str], alone: bool, at_most: u64| {
        let state = tempfile::tempdir().unwrap();
        let declared = Spec {
            exclusive: names.iter().map(|name| name.to_string()).collect(),
            alone,
            // Each is a command of its own, so that none finds another's pass.
            command: vec![tool.clone(), format!("{names:?} {alone}")],
            ..spec("measure", &tool, &src)
        };
        let nix = FakeNix::new(store.path(), vec![declared]);
        let options = Options {
            cache: cache_in(cache.path()),
            ..plain_options(state.path())
        };
        let (flag, (ended, end)) = (options.interrupted.clone(), std::sync::mpsc::channel::<()>());
        let bound = std::thread::spawn(move || {
            if end.recv_timeout(Duration::from_secs(at_most)).is_err() {
                flag.store(true, Ordering::SeqCst);
            }
        });
        let report = check(&nix, &options).unwrap();
        let _ = ended.send(());
        bound.join().unwrap();
        states(&report)[0].1
    };
    let held = lock_of(cache.path(), "phone", "another").unwrap();
    std::thread::scope(|scope| {
        let both = scope.spawn(|| run(&["gpu", "phone"], false, 60));
        std::thread::sleep(Duration::from_secs(1));
        let (gpu, machine) = (run(&["gpu"], false, 5), run(&[], true, 5));
        assert!(!both.is_finished(), "it waits for the phone");
        drop(held);
        assert_eq!(both.join().unwrap(), State::Succeeded);
        assert_eq!(
            (gpu, machine),
            (State::Succeeded, State::Succeeded),
            "each ran while another waited for the phone"
        );
    });
}

/// A step says it waited for an exclusive check only when one held it back. Two ordinary
/// steps starting at the same moment pass through the gate together: one that finds the
/// other in it does not wait, and records no wait.
#[test]
fn a_step_passing_the_gate_beside_another_does_not_wait() {
    use crate::locks::machine;
    use std::sync::mpsc;
    use std::time::Duration;
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path().to_path_buf();
    // Another ordinary step, stopped where it passes through the gate.
    fs::create_dir_all(root.join("machine")).unwrap();
    let gate = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("machine/gate"))
        .unwrap();
    gate.try_lock_shared().unwrap();

    let (has_it, had_it) = mpsc::channel();
    let step = std::thread::spawn(move || {
        let held = machine(&root, false, "a step", None).unwrap();
        has_it.send((held.waited, held.waited_for.clone())).unwrap();
    });
    let (waited, waited_for) = had_it
        .recv_timeout(Duration::from_secs(5))
        .expect("a step held back by another that only passes the gate");
    assert_eq!((waited, waited_for), (None, vec![]));
    step.join().unwrap();
}

/// Who holds the machine or the store is said of the living: a holder that was killed leaves
/// its note and holds nothing. Such a note was given beside the one that did hold the store,
/// for days, and nothing in it told them apart. The lock a holder keeps on its note goes with
/// its process, however that ends, so a note nobody locks is nobody's, and is removed.
#[test]
fn a_holder_that_was_killed_is_not_said_to_hold_anything() {
    let cache = tempfile::tempdir().unwrap();
    let live = crate::locks::store(cache.path(), "run live in /repo").unwrap();
    let step = crate::locks::machine(cache.path(), false, "a live step", None).unwrap();
    let folders = ["store/held", "held", "waiting"].map(|name| cache.path().join("machine").join(name));
    for folder in &folders {
        fs::create_dir_all(folder).unwrap();
        // As a process that was killed leaves it: its text, and no lock.
        fs::write(folder.join("99999-7"), "run dead in .\n").unwrap();
    }
    let said = |folder: &Path| crate::locks::notes_in(folder);
    assert!(matches!(said(&folders[0]).as_slice(), [one] if one.starts_with("run live in /repo, since 20")));
    assert_eq!(said(&folders[1]), ["a live step"]);
    assert!(said(&folders[2]).is_empty());
    for folder in &folders {
        assert!(!folder.join("99999-7").exists(), "{}", folder.display());
    }
    // Read by many at once, a living holder's note stays.
    assert_eq!(said(&folders[1]), ["a live step"]);
    drop((live, step));
    assert!(folders.iter().all(|folder| said(folder).is_empty()));
}

/// A quiet step that waits for the machine is certain of its turn: while it waits, no step
/// that starts after it takes the machine, however long the step it waits for holds it.
/// When that one lets go, the quiet step has the machine alone, and the step that came
/// after it has it only once the quiet one is done.
#[test]
fn an_exclusive_step_that_waits_is_certain_of_its_turn() {
    use crate::locks::machine;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path().to_path_buf();
    // A step holds the machine for as long as it likes.
    let long_step = machine(&root, false, "a long step", None).unwrap();

    // A quiet step waits for it, and stays with the machine until it is told to let go.
    let (quiet_has_it, quiet_had_it) = mpsc::channel();
    let (let_go, told_to_let_go) = mpsc::channel::<()>();
    let quiet = {
        let root = root.clone();
        std::thread::spawn(move || {
            let held = machine(&root, true, "a quiet step", None).unwrap();
            quiet_has_it.send(held.waited_for.clone()).unwrap();
            told_to_let_go.recv().unwrap();
            drop(held);
        })
    };
    // It is at the gate, and says so.
    let waiting = root.join("machine").join("waiting");
    let began = Instant::now();
    while crate::locks::notes_in(&waiting).is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "the quiet step never waited");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Another step starts behind it, and does not get the machine: not while the quiet
    // step waits, though the machine is held shared and it would share it.
    let (started, had_started) = mpsc::channel();
    let behind = {
        let root = root.clone();
        std::thread::spawn(move || {
            let held = machine(&root, false, "a step behind it", None).unwrap();
            started.send(held.waited_for.clone()).unwrap();
            drop(held);
        })
    };
    assert!(had_started.recv_timeout(Duration::from_millis(400)).is_err());
    assert!(quiet_had_it.try_recv().is_err());

    // The long step lets go: the quiet step has the machine, alone, and names what it
    // waited for. The step behind it still waits, for as long as the quiet one runs.
    drop(long_step);
    let waited_for = quiet_had_it.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(
        waited_for.iter().any(|holder| holder == "a long step"),
        "{waited_for:?}"
    );
    assert!(had_started.recv_timeout(Duration::from_millis(400)).is_err());

    // The quiet step is done: the step behind it runs, and says it waited for a quiet one.
    let_go.send(()).unwrap();
    let waited_for = had_started.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(
        waited_for.iter().any(|holder| holder == "a quiet step"),
        "{waited_for:?}"
    );
    quiet.join().unwrap();
    behind.join().unwrap();
}

/// Of the checks that may run next, the one that failed in its newest run goes first, so
/// that whether it still fails is known soonest; checks quicker than `QUICK` keep their order
/// by name, whatever their timing happened to be. The first run, with nothing recorded, goes
/// by name; a reused check keeps the time its last run took. (Which of two slower checks goes
/// first is held where the times are given: `a_check_with_more_work_behind_it_goes_first`.)
#[test]
fn what_failed_last_runs_first_then_the_quickest() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src-1");
    fs::create_dir(&src).unwrap();
    // Slower than the others, and still quick: it keeps its place by name.
    let slow = acts(store.path(), "slow", &["sleep 1.2", "say slow"]);
    let fails = acts(store.path(), "fails", &["exit 1"]);
    let quick = acts(store.path(), "quick", &["say quick"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("a_slow", &slow, &src),
            spec("b_fails", &fails, &src),
            spec("c_quick", &quick, &src),
        ],
    );
    let options = plain_options(state.path());
    let names = |report: &crate::report::Report| -> Vec<String> {
        report.outcomes.iter().map(|outcome| outcome.name.clone()).collect()
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(names(&first), ["a_slow", "b_fails", "c_quick"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(names(&second), ["b_fails", "a_slow", "c_quick"]);
    assert_eq!(
        states(&second),
        [
            ("b_fails".into(), State::Failed),
            ("a_slow".into(), State::Reused),
            ("c_quick".into(), State::Reused),
        ]
    );
    let ranks = provable_judgement::order::ranks(state.path(), &["a_slow".into(), "b_fails".into(), "c_quick".into()]);
    assert!(ranks["b_fails"].failed && !ranks["a_slow"].failed);
    assert!(ranks["a_slow"].seconds.unwrap() >= 1.2, "{ranks:?}");
}

/// A commit's claims say what it predicts: a fix's named test, a performance change's
/// metric. The check whose recent runs observed it runs first, before one that failed
/// last, so a claim that misses is said first; a commit that claims nothing is ordered as
/// before.
#[test]
fn a_check_that_observes_what_the_commit_predicts_runs_first() {
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "Start"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let fails = acts(store.path(), "fails", &["exit 1"]);
    let tests = acts(
        store.path(),
        "tests",
        &["event test name=app::tests::guards outcome=passed"],
    );
    let measures = acts(store.path(), "measures", &["event metric name=wakeups value:=3"]);
    let always = |name: &str, program: &str| Spec {
        reuse: false,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            always("a_fails", &fails),
            always("m_measures", &measures),
            always("t_tests", &tests),
        ],
    );
    let run = |message: &str| -> Vec<String> {
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        *nix.head.borrow_mut() = Some(git(&["rev-parse", "HEAD"]));
        let report = check(
            &nix,
            &Options {
                flake: repo.path().into(),
                ..plain_options(&state)
            },
        )
        .unwrap();
        report.outcomes.iter().map(|o| o.name.clone()).collect()
    };
    // Nothing recorded yet: by name. Then what failed last goes first.
    assert_eq!(run("One"), ["a_fails", "m_measures", "t_tests"]);
    assert_eq!(run("Two"), ["a_fails", "m_measures", "t_tests"]);
    // A fix naming a test t_tests observed: it goes first.
    assert_eq!(
        run("Guard\n\nChange: fix\nRule: r\nTest: guards"),
        ["t_tests", "a_fails", "m_measures"]
    );
    // A performance change naming a metric, with its way.
    assert_eq!(
        run("Wake less\n\nChange: performance\nMetric: wakeups down"),
        ["m_measures", "a_fails", "t_tests"]
    );
    // Claiming nothing: as before.
    assert_eq!(run("Three"), ["a_fails", "m_measures", "t_tests"]);
}

/// Whatever the checks need of each other and whatever their runs recorded, every check runs
/// once and after each check it needs; a check that observes what the commit's claims
/// predict and needs nothing runs before every check that does not and needs nothing; and
/// of those alike in that, one that failed last runs before one that did not.
#[test]
fn the_order_keeps_what_a_check_needs_whatever_was_recorded() {
    use proptest::prelude::*;
    use provable_judgement::order::{Rank, order_by};
    let inputs = prop::collection::vec(
        (
            prop::collection::vec(any::<bool>(), 8),
            any::<bool>(),
            prop::option::of(0u16..600),
            any::<bool>(),
        ),
        1..8,
    );
    crate::properties::holds(&inputs, |checks| {
        let src = Path::new("/nix/store/src");
        let specs: Vec<Spec> = checks
            .iter()
            .enumerate()
            .map(|(index, (needs, _, _, _))| {
                let mut made = spec(&format!("c{index}"), "/nix/store/tool", src);
                // Only checks declared before it, so the declarations can be ordered.
                made.needs = (0..index).filter(|n| needs[*n]).map(|n| format!("c{n}")).collect();
                made
            })
            .collect();
        let ranks = checks
            .iter()
            .enumerate()
            .map(|(index, (_, failed, seconds, predicted))| {
                (
                    format!("c{index}"),
                    Rank {
                        predicted: *predicted,
                        failed: *failed,
                        seconds: seconds.map(|s| f64::from(s) / 10.0),
                    },
                )
            })
            .collect();
        let order = order_by(&specs, &ranks).unwrap();
        let mut sorted = order.clone();
        sorted.sort();
        prop_assert_eq!(sorted, (0..specs.len()).collect::<Vec<_>>());
        let at = |index: usize| order.iter().position(|placed| *placed == index).unwrap();
        for (index, spec) in specs.iter().enumerate() {
            for need in &spec.needs {
                let needed: usize = need[1..].parse().unwrap();
                prop_assert!(
                    at(needed) < at(index),
                    "{:?} before {:?} in {:?}",
                    need,
                    spec.name,
                    order
                );
            }
        }
        let free: Vec<usize> = (0..specs.len())
            .filter(|index| specs[*index].needs.is_empty())
            .collect();
        for predicted in free.iter().filter(|index| checks[**index].3) {
            for other in free.iter().filter(|index| !checks[**index].3) {
                prop_assert!(at(*predicted) < at(*other), "{:?}", order);
            }
        }
        for failed in free.iter().filter(|index| checks[**index].1) {
            for other in free
                .iter()
                .filter(|index| !checks[**index].1 && checks[**index].3 == checks[*failed].3)
            {
                prop_assert!(at(*failed) < at(*other), "{:?}", order);
            }
        }
        Ok(())
    });
}

/// Nothing takes a run's folder away while the run lasts, however often it is tried: a step
/// that ended, or another run that let a kept scratch folder go, tries it whenever nothing
/// may be left there. Here one does nothing else, and every step has its folder all the same.
#[test]
fn a_runs_folder_is_there_for_each_step_however_often_its_removal_is_tried() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let passes = acts(store.path(), "passes", &["say passed"]);
    let names: Vec<String> = (0..24).map(|n| format!("step{n:02}")).collect();
    let nix = FakeNix::new(
        store.path(),
        names.iter().map(|name| spec(name, &passes, &src)).collect(),
    );
    let options = Options {
        jobs: 4,
        ..plain_options(state.path())
    };
    let done = AtomicBool::new(false);
    let report = std::thread::scope(|threads| {
        threads.spawn(|| {
            // The run is known by its record, which is there before its first step.
            let runs = state.path().join("runs");
            let run = || {
                let run = fs::read_dir(&runs).ok()?.next()?.ok()?;
                run.path().join("run.json").exists().then_some(())?;
                run.file_name().into_string().ok()
            };
            let mut folder = None;
            while !done.load(Ordering::Relaxed) {
                match &folder {
                    None => folder = run().map(|run| crate::scratch::temporary().join(format!("provable-{run}"))),
                    Some(folder) => drop(fs::remove_dir(folder)),
                }
            }
        });
        let report = check(&nix, &options);
        done.store(true, Ordering::Relaxed);
        report.unwrap()
    });
    let failed: Vec<_> = report
        .outcomes
        .iter()
        .filter_map(|outcome| outcome.record.cause.as_ref())
        .map(|cause| &cause.summary)
        .collect();
    assert_eq!(failed, Vec::<&String>::new());
    assert_eq!(report.outcomes.len(), names.len());
    // And it is gone once the run is over.
    assert!(
        !crate::scratch::temporary()
            .join(format!("provable-{}", report.run))
            .exists()
    );
}

/// Steps that need nothing of each other run at once, as many as the run allows; two that
/// keep their folders in one cache slot never do, the second waiting for the first. Each
/// step's record says what ran beside it and what it waited for.
#[test]
fn steps_that_need_nothing_of_each_other_run_at_once_and_a_shared_slot_one_at_a_time() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let sleeps = acts(store.path(), "sleeps", &["sleep 1"]);
    let slotted = |name: &str| Spec {
        cache: vec!["BUILD_CACHE".into()],
        cache_slot: Some("shared".into()),
        ..spec(name, &sleeps, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("a_free", &sleeps, &src),
            spec("b_free", &sleeps, &src),
            slotted("c_slot"),
            slotted("d_slot"),
        ],
    );
    let options = Options {
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        jobs: 4,
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    let window = |name: &str| {
        let process = &record(name).processes[0];
        (
            provable_steps::millis(&process.started).unwrap(),
            provable_steps::millis(process.ended.as_deref().unwrap()).unwrap(),
        )
    };
    let overlap = |a: &str, b: &str| {
        let ((a0, a1), (b0, b1)) = (window(a), window(b));
        a0 < b1 && b0 < a1
    };
    assert!(
        overlap("a_free", "b_free"),
        "{:?} {:?}",
        window("a_free"),
        window("b_free")
    );
    assert!(overlap("a_free", "c_slot"));
    assert!(
        !overlap("c_slot", "d_slot"),
        "{:?} {:?}",
        window("c_slot"),
        window("d_slot")
    );
    let scheduled = &record("d_slot").output["scheduled"];
    assert_eq!(
        scheduled["waited_for"],
        serde_json::json!([{ "for": "resource", "resource": "slot:shared", "held_by": "c_slot" }]),
        "{scheduled}"
    );
    assert!(scheduled["waited_seconds"].as_f64().unwrap() >= 1.0, "{scheduled}");
    let beside = record("b_free").output["scheduled"]["beside"].clone();
    assert!(beside.as_array().unwrap().contains(&"a_free".into()), "{beside}");
    assert_eq!(record("a_free").output["scheduled"]["capacity"], 4);
    // Positions are given as steps start, each once.
    let mut positions: Vec<u32> = report.outcomes.iter().map(|o| o.record.position).collect();
    positions.sort();
    assert_eq!(positions, [1, 2, 3, 4]);
}

/// A check that others follow goes before a quicker one that nothing follows, when the
/// checks after it took longer: what waits on it starts sooner, and the run ends sooner.
#[test]
fn a_check_with_more_work_behind_it_goes_first() {
    use provable_judgement::order::{Rank, order_by};
    let src = Path::new("/nix/store/src");
    let tests = Spec {
        needs: vec!["compile".into()],
        ..spec("tests", "/nix/store/tool", src)
    };
    let specs = vec![
        spec("clippy", "/nix/store/tool", src),
        spec("compile", "/nix/store/tool", src),
        tests,
    ];
    let took = |seconds: f64| Rank {
        predicted: false,
        failed: false,
        seconds: Some(seconds),
    };
    let ranks = [("clippy", 20.0), ("compile", 70.0), ("tests", 440.0)]
        .into_iter()
        .map(|(name, seconds)| (name.to_string(), took(seconds)))
        .collect();
    let names = |order: Vec<usize>| -> Vec<&str> { order.into_iter().map(|i| specs[i].name.as_str()).collect() };
    assert_eq!(names(order_by(&specs, &ranks).unwrap()), ["compile", "clippy", "tests"]);
    // With nothing after it, the quicker goes first.
    let alone: Vec<Spec> = specs[..2].to_vec();
    let order: Vec<&str> = order_by(&alone, &ranks)
        .unwrap()
        .into_iter()
        .map(|i| alone[i].name.as_str())
        .collect();
    assert_eq!(order, ["clippy", "compile"]);
    // What failed last still goes first.
    let mut failed = ranks.clone();
    failed.insert(
        "clippy".into(),
        Rank {
            failed: true,
            ..took(20.0)
        },
    );
    assert_eq!(
        names(order_by(&specs, &failed).unwrap()),
        ["clippy", "compile", "tests"]
    );
}

/// A check that runs of itself (`on.every`) is left out of a run of every check; it runs
/// when it is due, which is when it has never run here or its newest run here ended longer
/// ago than its `every`, read from the step records; and it runs when named.
#[test]
fn a_check_that_runs_of_itself_runs_when_due_and_not_with_every_check() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let collect = acts(store.path(), "collect", &["say collected"]);
    let weekly = Spec {
        on: provable_judgement::declared::On {
            every: Some(7 * 86_400),
            ..Default::default()
        },
        reuse: false,
        ..spec("collect", &collect, &src)
    };
    let nix = FakeNix::new(store.path(), vec![weekly, spec("unit", &pass, &src)]);
    let options = plain_options(state.path());
    let every = check(&nix, &options).unwrap();
    assert_eq!(states(&every), [("unit".into(), State::Succeeded)]);
    assert_eq!(last_ran(state.path(), "collect"), None);

    // Never run here: due now.
    let Ok(Due::Ran(ran)) = due(&nix, &options) else {
        panic!("collect was due")
    };
    assert_eq!(states(&ran), [("collect".into(), State::Succeeded)]);
    let ended = last_ran(state.path(), "collect").expect("it ran");
    // Run a moment ago: not due for a week, and nothing runs.
    let Ok(Due::Nothing(next)) = due(&nix, &options) else {
        panic!("nothing was due")
    };
    assert_eq!(next.len(), 1);
    assert!(next[0].1 > 7 * 86_400 - 60 && next[0].1 <= 7 * 86_400, "{next:?}");
    // The records say when it ran: a week and a day later it is due again.
    let later = ended + 8 * 86_400 * 1000;
    let specs = nix.checks(Path::new("."), "test-system").unwrap();
    let scheduled = crate::due::schedule(state.path(), &specs, later);
    assert_eq!(scheduled.len(), 1);
    assert!(scheduled[0].2.unwrap() < 0, "{scheduled:?}");
    // Named, it runs whenever asked.
    let named = check(
        &nix,
        &Options {
            only: vec!["collect".into()],
            ..plain_options(state.path())
        },
    )
    .unwrap();
    assert_eq!(states(&named), [("collect".into(), State::Succeeded)]);
    let passed = last_ran(state.path(), "collect").unwrap();

    // A run that fails does not hold the schedule: what it was to do is not done, so it is
    // due again at the next look, and the run before it that passed still says when it last
    // did.
    let broken = acts(store.path(), "broken", &["exit 1"]);
    *nix.specs.borrow_mut() = vec![
        Spec {
            on: provable_judgement::declared::On {
                every: Some(7 * 86_400),
                ..Default::default()
            },
            reuse: false,
            ..spec("collect", &broken, &src)
        },
        spec("unit", &pass, &src),
    ];
    let failed = check(
        &nix,
        &Options {
            only: vec!["collect".into()],
            ..options
        },
    )
    .unwrap();
    assert_eq!(states(&failed), [("collect".into(), State::Failed)]);
    assert_eq!(last_ran(state.path(), "collect"), Some(passed));
}

/// A check that runs only when named (`on.named`): left out of a run of every check, never
/// due, run when named and reused when named again with nothing it reads changed. Its
/// status says when it last passed, and it is never overdue.
#[test]
fn a_check_that_runs_only_when_named_is_never_due_and_runs_when_asked() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    let state = repository.path().join(".provable");
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let measure = acts(store.path(), "measure", &["say measured"]);
    let on_demand = Spec {
        on: provable_judgement::declared::On {
            named: true,
            ..Default::default()
        },
        ..spec("view_cost", &measure, &src)
    };
    let nix = FakeNix::new(store.path(), vec![on_demand, spec("unit", &pass, &src)]);
    let options = plain_options(&state);
    // A run of every check leaves it out, and nothing makes it due.
    let every = check(&nix, &options).unwrap();
    assert_eq!(states(&every), [("unit".into(), State::Succeeded)]);
    let Ok(Due::Nothing(scheduled)) = due(&nix, &options) else {
        panic!("a check that runs only when named is never due")
    };
    assert!(scheduled.is_empty(), "{scheduled:?}");
    assert_eq!(last_ran(&state, "view_cost"), None);

    // Named, it runs; named again with nothing changed, its pass is reused.
    let named = Options {
        only: vec!["view_cost".into()],
        ..options
    };
    let ran = check(&nix, &named).unwrap();
    assert_eq!(states(&ran), [("view_cost".into(), State::Succeeded)]);
    assert_eq!(
        ran.outcomes[0].record.output["on"],
        serde_json::json!({ "named": true })
    );
    let again = check(&nix, &named).unwrap();
    assert_eq!(states(&again), [("view_cost".into(), State::Reused)]);
    let Ok(Due::Nothing(_)) = due(&nix, &named) else {
        panic!("still never due")
    };

    // Its status says when it last passed, and it is never overdue, however long ago.
    let years_later = last_ran(&state, "view_cost").unwrap() + 3 * 365 * 86_400 * 1000;
    let status = crate::status::status(&[repository.path().to_path_buf()], None, years_later);
    let seen = status.repositories[0]
        .checks
        .iter()
        .find(|c| c.check == "view_cost")
        .expect("its newest outcome is shown");
    assert_eq!(seen.level, crate::status::Level::Ok);
    assert!(seen.last_passed.is_some() && seen.due_in_seconds.is_none(), "{seen:?}");
}

/// A check that declares the exit code by which it says it could not observe now (`notNow`)
/// and exits with it is not started: no failure, no pass, and no hold on its schedule, so it
/// is due again at the next look. Any other code of it fails, and the same code from a check
/// that declares none is a failure as any other.
#[test]
fn a_check_that_could_not_observe_now_is_due_again_and_failed_nothing() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measure = acts(store.path(), "measure", &["fail 75 the display sleeps"]);
    let hourly = |name: &str, program: &str, not_now: Option<i32>| Spec {
        on: provable_judgement::declared::On {
            every: Some(3600),
            ..Default::default()
        },
        reuse: false,
        not_now,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(store.path(), vec![hourly("idle", &measure, Some(75))]);
    let options = plain_options(state.path());
    let Ok(Due::Ran(asleep)) = due(&nix, &options) else {
        panic!("idle was due")
    };
    assert_eq!(states(&asleep), [("idle".into(), State::NotStarted)]);
    let cause = asleep.outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "not_now", "{cause:?}");
    assert!(cause.summary.contains("could not observe now"), "{cause:?}");
    assert!(
        cause.details["log_tail"].to_string().contains("the display sleeps"),
        "{cause:?}"
    );
    assert!(!asleep.all_passed() && asleep.only_not_now());
    // It holds no schedule: due again at once, and run again.
    assert_eq!(last_ran(state.path(), "idle"), None);
    let Ok(Due::Ran(again)) = due(&nix, &options) else {
        panic!("idle was due again")
    };
    assert_eq!(states(&again), [("idle".into(), State::NotStarted)]);
    // Awake, it observes, and that holds the schedule.
    fs::write(format!("{measure}.steps"), "say measured").unwrap();
    let Ok(Due::Ran(awake)) = due(&nix, &options) else {
        panic!("idle was due until it observed")
    };
    assert_eq!(states(&awake), [("idle".into(), State::Succeeded)]);
    assert!(last_ran(state.path(), "idle").is_some());
    let Ok(Due::Nothing(_)) = due(&nix, &options) else {
        panic!("nothing was due")
    };

    // Another code of a check that declares one, or its code from a check that declares
    // none, is a failure.
    let broken = acts(store.path(), "broken", &["fail 3 no such display"]);
    let undeclared = acts(store.path(), "undeclared", &["fail 75 the display sleeps"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            hourly("broken", &broken, Some(75)),
            hourly("undeclared", &undeclared, None),
        ],
    );
    let Ok(Due::Ran(failed)) = due(&nix, &options) else {
        panic!("both were due")
    };
    let mut ended = states(&failed);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [("broken".into(), State::Failed), ("undeclared".into(), State::Failed)]
    );
    assert!(!failed.only_not_now());
}

/// A quiet check runs while no other step of provable's runs its command on the machine, of
/// any run that shares the cache folder: it waits for the steps running and says which, and
/// a step that starts while it runs waits for it. Nothing of the two overlaps.
#[test]
fn an_exclusive_check_runs_alone_on_the_machine_and_says_what_it_waited_for() {
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let sleeps = acts(store.path(), "sleeps", &["sleep 1"]);
    let quiet = FakeNix::new(
        store.path(),
        vec![Spec {
            alone: true,
            reuse: false,
            ..spec("measure", &sleeps, &src)
        }],
    );
    let busy = FakeNix::new(
        store.path(),
        vec![Spec {
            reuse: false,
            ..spec("heavy", &sleeps, &src)
        }],
    );
    let options = |state: &Path| Options {
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        jobs: 4,
        ..plain_options(state)
    };
    let window = |report: &crate::report::Report| {
        let process = &report.outcomes[0].record.processes[0];
        (
            provable_steps::millis(&process.started).unwrap(),
            provable_steps::millis(process.ended.as_deref().unwrap()).unwrap(),
        )
    };
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());

    // The heavy step runs first; the quiet one, started while it runs, waits for it.
    let (heavy, measured) = std::thread::scope(|scope| {
        let heavy = scope.spawn(|| check(&busy, &options(one.path())).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(400));
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        (heavy.join().unwrap(), measured.join().unwrap())
    });
    let ((h0, h1), (m0, m1)) = (window(&heavy), window(&measured));
    assert!(h1 <= m0 || m1 <= h0, "heavy {h0}..{h1}, measure {m0}..{m1}");
    let machine = &measured.outcomes[0].record.output["machine"];
    assert_eq!(machine["exclusive"], true, "{machine}");
    assert!(machine["waited_seconds"].as_f64().unwrap() > 0.3, "{machine}");
    assert!(
        machine["waited_for"][0].as_str().unwrap().contains("check heavy"),
        "{machine}"
    );
    assert!(!heavy.outcomes[0].record.output.contains_key("machine"));

    // The quiet one runs first; the heavy one, started while it runs, waits for it.
    let (measured, heavy) = std::thread::scope(|scope| {
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(400));
        let heavy = scope.spawn(|| check(&busy, &options(one.path())).unwrap());
        (measured.join().unwrap(), heavy.join().unwrap())
    });
    let ((h0, h1), (m0, m1)) = (window(&heavy), window(&measured));
    assert!(h1 <= m0 || m1 <= h0, "heavy {h0}..{h1}, measure {m0}..{m1}");
    let machine = &heavy.outcomes[0].record.output["machine"];
    assert_eq!(machine["exclusive"], false, "{machine}");
    assert!(machine["waited_seconds"].as_f64().unwrap() > 0.3, "{machine}");

    // A heavy step runs; a quiet one waits for it, holding the gate; a second heavy one,
    // held at the gate, names the quiet one it waits for first, then what that waits for.
    // The first holds the machine until the test lets it go, so each comes in its turn
    // however slowly the machine starts them: each is started once the one before is seen.
    let three = tempfile::tempdir().unwrap();
    let release = store.path().join("release");
    let holds = acts(store.path(), "holds", &[&format!("await {}", release.display())]);
    let holding = FakeNix::new(
        store.path(),
        vec![Spec {
            reuse: false,
            ..spec("heavy", &holds, &src)
        }],
    );
    let seen = |what: &dyn Fn() -> bool| {
        let began = std::time::Instant::now();
        while !what() {
            assert!(began.elapsed().as_secs() < 30, "never seen");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let notes = |name: &str| crate::locks::notes_in(&cache.path().join("machine").join(name));
    let (_, _, later) = std::thread::scope(|scope| {
        let first = scope.spawn(|| check(&holding, &options(one.path())).unwrap());
        seen(&|| !notes("held").is_empty());
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        seen(&|| !notes("waiting").is_empty());
        let later = scope.spawn(|| check(&busy, &options(three.path())).unwrap());
        // Begun, it is at the gate in a moment: only its first step lies between.
        seen(&|| fs::read_dir(three.path().join("runs")).is_ok_and(|mut runs| runs.next().is_some()));
        std::thread::sleep(std::time::Duration::from_millis(500));
        fs::write(&release, "").unwrap();
        (first.join().unwrap(), measured.join().unwrap(), later.join().unwrap())
    });
    let waited_for = &later.outcomes[0].record.output["machine"]["waited_for"];
    assert!(
        waited_for[0].as_str().unwrap().contains("check measure"),
        "{waited_for}"
    );
    assert!(waited_for[1].as_str().unwrap().contains("check heavy"), "{waited_for}");
    // And the notes go with their holders.
    assert_eq!(fs::read_dir(cache.path().join("machine/held")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(cache.path().join("machine/waiting")).unwrap().count(), 0);
}

/// Two runs that need one key run its check once: the second waits for the first, says for
/// whom, and takes the pass the first made. A first that failed made none, so the second
/// runs the check itself. A wait ends when its run is interrupted.
#[test]
fn two_runs_that_need_one_key_run_its_check_once() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let options = |interrupted: &std::sync::Arc<std::sync::atomic::AtomicBool>| Options {
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        interrupted: interrupted.clone(),
        ..plain_options(state.path())
    };
    let seen = |what: &dyn Fn() -> bool| {
        let began = std::time::Instant::now();
        while !what() {
            assert!(began.elapsed().as_secs() < 30, "never seen");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    // What the runs here said of the check, each run's events as one text.
    let said = |check: &str| -> Vec<String> {
        fs::read_dir(state.path().join("runs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|run| fs::read_to_string(run.path().join(format!("events/{check}.jsonl"))).ok())
            .collect()
    };
    let started = |check: &str| said(check).iter().any(|events| events.contains("\"started\""));
    let waits = |check: &str| said(check).iter().any(|events| events.contains("\"for\":\"pass\""));
    // The check of this name holds until it is let go, and then ends as `ends` says. Two
    // runs of it, the second begun while the first runs, and let go once it waits.
    let two = |name: &str, ends: &[&str]| {
        let release = store.path().join(format!("{name}-release"));
        let mut steps = vec![format!("await {}", release.display())];
        steps.extend(ends.iter().map(|step| (*step).to_owned()));
        let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
        let command = acts(store.path(), name, &steps);
        let nix = || FakeNix::new(store.path(), vec![spec(name, &command, &src)]);
        let going = Default::default();
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        std::thread::scope(|scope| {
            let first = scope.spawn(|| check(&nix(), &options(&going)).unwrap());
            seen(&|| started(name));
            let second = scope.spawn(|| check(&nix(), &options(&going)).unwrap());
            seen(&|| waits(name));
            // A third is interrupted while it waits: it starts nothing and holds nobody.
            let third = scope.spawn(|| check(&nix(), &options(&stopped)).unwrap());
            seen(&|| {
                said(name)
                    .iter()
                    .filter(|events| events.contains("\"for\":\"pass\""))
                    .count()
                    == 2
            });
            stopped.store(true, std::sync::atomic::Ordering::SeqCst);
            let third = third.join().unwrap();
            assert_eq!(third.outcomes[0].record.state, State::NotStarted);
            assert_eq!(third.outcomes[0].record.cause.as_ref().unwrap().code, "interrupted");
            fs::write(&release, "").unwrap();
            (first.join().unwrap(), second.join().unwrap())
        })
    };

    let (first, second) = two("passes", &[]);
    let (first, second) = (&first.outcomes[0].record, &second.outcomes[0].record);
    assert_eq!((first.state, second.state), (State::Succeeded, State::Reused));
    assert!(second.processes.is_empty() && first.key == second.key);
    assert_eq!(second.output["reuse"]["run"], first.run, "{:?}", second.output);
    let turn = &second.output["turn"];
    assert!(
        turn["waited_seconds"].as_f64().unwrap() > 0.0
            && turn["waited_for"]["purpose"] == format!("check passes in run {}", first.run),
        "{turn}"
    );
    assert!(!first.output.contains_key("turn"), "it waited for nobody");

    let (first, second) = two("fails", &["exit 1"]);
    let (first, second) = (&first.outcomes[0].record, &second.outcomes[0].record);
    assert_eq!((first.state, second.state), (State::Failed, State::Failed));
    assert_eq!(second.processes.len(), 1, "a failure stands for no other run");
    // Nothing is left of any turn.
    assert_eq!(fs::read_dir(cache.path().join("turns")).unwrap().count(), 0);
}

/// A place is kept for the first job in line, so that job is back for it within a minute
/// however seldom it starts: an hourly one that waited kept a place empty for two hours,
/// and the machine ran one job at a time meanwhile.
#[test]
fn a_place_is_not_kept_empty_for_a_job_that_seldom_starts() {
    use crate::turn::{AGAIN, Asked, turn, turn_soon};
    let root = tempfile::tempdir().unwrap();
    let asking = |name: &str, interval: u64, now: u64| Asked {
        root: root.path().into(),
        name: name.into(),
        asked: false,
        holds: vec![],
        capacity: 1,
        interval,
        now,
    };
    let mut running = Some(turn(&asking("gate", 30, 1000)).unwrap().unwrap());
    let mut now = 1000;
    let mut said = 0;
    // The gate ends while the hourly job waits. It has the place at its next asking, and
    // another job that asked in between did not take it.
    let had = turn_soon(
        &asking("collect", 3600, now),
        |_, _| said += 1,
        |seconds| {
            now += seconds;
            if now == 1000 + 2 * AGAIN {
                running.take().unwrap().end();
                assert!(turn(&asking("other", 30, now)).unwrap().is_err());
            }
            now
        },
    )
    .unwrap()
    .expect("it has its turn");
    assert_eq!(
        (now, said),
        (1000 + 2 * AGAIN, 1),
        "asked each minute, and said once why"
    );
    had.end();

    // Its process gone while it waits, it is out of the line two minutes after it last asked.
    let gate = turn(&asking("gate", 30, now)).unwrap().unwrap();
    let gone = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        turn_soon(&asking("collect", 3600, now), |_, _| {}, |_| panic!("killed"))
    }));
    assert!(gone.is_err());
    gate.end();
    assert!(turn(&asking("other", 30, now + AGAIN)).unwrap().is_err());
    assert!(turn(&asking("other", 30, now + 2 * AGAIN + 1)).unwrap().is_ok());

    // One that comes back soon of itself is told once and does not stay.
    let gate = turn(&asking("gate", 30, now + 500)).unwrap();
    assert!(gate.is_ok());
    let told = turn_soon(
        &asking("take", 30, now + 500),
        |_, _| {},
        |_| panic!("it does not stay"),
    );
    assert!(told.unwrap().is_err());
}

/// A machine's jobs are separate processes that each ask for a turn, and the answers are
/// one schedule: as many run as the machine's capacity, a job another machine waits for
/// goes before one nobody waits for however long that has wanted, a place that comes free
/// is kept for whoever is first, and no job runs beside itself or beside one that holds
/// what it holds. A job that stopped asking stops being waited for, and one whose process
/// ended without saying so is not running.
#[test]
fn a_machines_jobs_take_turns_and_what_another_machine_waits_for_goes_first() {
    use crate::turn::{Asked, said, turn, wanted};
    use provable_judgement::schedule::Wait;
    let root = tempfile::tempdir().unwrap();
    let asking = |name: &str, asked: bool, holds: &[&str], now: u64| Asked {
        root: root.path().into(),
        name: name.into(),
        asked,
        holds: holds.iter().map(|held| (*held).to_owned()).collect(),
        capacity: 2,
        interval: 30,
        now,
    };
    let asks = |name: &str, asked: bool, holds: &[&str], now: u64| turn(&asking(name, asked, holds, now)).unwrap();
    let ask = |name: &str, asked: bool, now: u64| asks(name, asked, &[], now);
    let full = Wait::Capacity { running: 2 };

    // Two takes run, which is all this machine runs at a time: a third waits, and so does
    // a build another machine asked for. Each says why in its file.
    let one = ask("take-one", false, 100).unwrap();
    let two = ask("take-two", false, 100).unwrap();
    assert_eq!(ask("take-three", false, 101).unwrap_err(), full);
    assert_eq!(ask("build-app", true, 102).unwrap_err(), full);
    let kept: Vec<(String, bool, bool)> = {
        let mut all = wanted(root.path(), 102);
        all.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        all.into_iter()
            .map(|(job, runs)| (job.name, runs, job.waits.is_some()))
            .collect()
    };
    assert_eq!(
        kept,
        [
            ("build-app".to_owned(), false, true),
            ("take-one".to_owned(), true, false),
            ("take-three".to_owned(), false, true),
            ("take-two".to_owned(), true, false),
        ]
    );
    // A take ends. The place is the build's, though the third take wanted one first and
    // asks first: it is kept until the build asks again.
    // Who has the places, and who is before it, is said by name.
    assert_eq!(
        said(&asking("build-app", true, &[], 102), &full),
        "this machine runs 2 jobs at a time; running: take-one, take-two; first in line: none"
    );
    one.end();
    assert_eq!(ask("take-three", false, 103).unwrap_err(), full);
    assert_eq!(
        said(&asking("take-three", false, &[], 103), &full),
        "this machine runs 2 jobs at a time; running: take-two; first in line: build-app"
    );
    let build = ask("build-app", true, 104).unwrap();
    // A job does not run beside itself.
    assert_eq!(
        ask("take-two", false, 105).unwrap_err(),
        Wait::Resource {
            resource: "take-two".into(),
            held_by: "take-two".into()
        }
    );
    // The build ends, and the take that waited has its turn.
    build.end();
    let three = ask("take-three", false, 106).unwrap();
    two.end();

    // Two jobs that hold one thing do not run at once, whatever the capacity.
    assert_eq!(asks("take-four", false, &["/checkout"], 107).map(drop), Ok(()));
    three.end();
    let held = asks("due-four", false, &["/checkout"], 108);
    assert!(
        matches!(&held, Err(Wait::Resource { resource, held_by }) if resource == "/checkout" && held_by == "take-four"),
        "{held:?}"
    );
    // That take's turn was dropped without its end being said, as when its process is
    // stopped: it is not running, and it starts again when it next asks. Until then it
    // still wants its turn and wanted it first, so the other goes after it.
    assert!(asks("due-four", false, &["/checkout"], 109).is_err());
    asks("take-four", false, &["/checkout"], 109).unwrap().end();
    let due = asks("due-four", false, &["/checkout"], 109).unwrap();

    // A build that wanted a turn and never asked again (its job was removed) is waited for
    // only as long as two of its intervals.
    let other = ask("take-five", false, 110).unwrap();
    assert_eq!(ask("build-gone", true, 111).unwrap_err(), full);
    due.end();
    assert_eq!(ask("take-six", false, 112).unwrap_err(), full);
    let six = ask("take-six", false, 111 + 61).unwrap();
    other.end();

    // What a removed job left is gone once it lapsed: the build that only waited, and the
    // takes that ended long ago. A job that runs keeps its files, and so does one that
    // still waits; and one that asks again makes its files anew.
    let left = || {
        let mut names: Vec<String> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "deciding" && name != "took")
            .collect();
        names.sort();
        names
    };
    assert_eq!(ask("take-seven", false, 111 + 62).map(drop), Ok(()));
    assert_eq!(
        left(),
        ["take-seven.json", "take-seven.lock", "take-six.json", "take-six.lock"],
        "the files of every job that neither runs nor wants a turn are gone"
    );
    six.end();
}

/// A job that waits is told for how long at most, by the longest turn that each job before
/// it had of late: those that run go on for what is left of theirs, and those that wait and
/// its own earlier requests take their whole. Where one never ended before, or already takes
/// longer than it did, no length is said, and one from long ago is not gone by.
#[test]
fn a_wait_says_how_long_it_may_be_by_what_turns_took() {
    use crate::turn::{ANOTHER, Asked, Turn, told, turn};
    let root = tempfile::tempdir().unwrap();
    let asking = |name: &str, now: u64| Asked {
        root: root.path().into(),
        name: name.into(),
        asked: true,
        holds: vec![],
        capacity: 1,
        interval: 600,
        now,
    };
    let runs = |name: &str, now: u64| -> Turn { turn(&asking(name, now)).unwrap().unwrap() };
    let waits = |name: &str, now: u64| turn(&asking(name, now)).unwrap().unwrap_err();
    let told = |name: &str, now: u64, ahead: usize| told(&asking(name, now), ahead);
    let for_at_most = |minutes: u64| format!(": for {minutes} min at most, if none takes longer than it has of late");

    let first = runs("app", 0);
    waits("tool", 1);
    let next = "1 job runs there and it is next";
    assert_eq!(told("tool", 1, 0), next, "nobody knows how long the job takes");
    first.end_after(1200);
    // A shorter turn after it does not make the next one shorter.
    runs("app", 2000).end_after(60);
    runs("tool", 3000).end_after(300);

    let app = runs("app", 10_000);
    waits("tool", 10_001);
    waits("late", 10_002);
    assert_eq!(told("tool", 10_600, 0), format!("{next}{}", for_at_most(10)));
    // The one behind it waits for its turn too, and its own second request for its first.
    let behind = "1 job runs there and 1 goes before it";
    assert_eq!(told("late", 10_600, 0), format!("{behind}{}", for_at_most(15)));
    assert_eq!(told("late", 10_600, 1), behind, "its own turn has no length yet");
    // A request behind the one the job is at.
    assert_eq!(told("app", 10_600, 0), format!("{ANOTHER}{}", for_at_most(10)));
    assert_eq!(told("app", 10_600, 1), format!("{ANOTHER}{}", for_at_most(30)));
    // It takes longer than it ever did: how much is not known.
    assert_eq!(told("app", 11_201, 0), ANOTHER);
    app.end_after(1300);

    // Weeks later the turns of then say nothing of the next.
    let later = 10_000 + 1300 + 15 * 24 * 60 * 60;
    let app = runs("app", later);
    assert_eq!(told("app", later, 0), ANOTHER);
    app.end_after(90);
    assert_eq!(fs::read_dir(root.path().join("took")).unwrap().count(), 1);
}
