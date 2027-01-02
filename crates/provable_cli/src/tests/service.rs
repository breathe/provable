//! A service borrowed from the machine, and given back whatever happens.

use super::*;

/// The variable that makes this test binary, run again, borrow a service and never give it
/// back: the service's name.
const BORROWS: &str = "PROVABLE_TEST_BORROWS";

/// No test of its own: what this binary does when a test started it to be killed while it
/// has a service borrowed. Without the variable it does nothing.
#[test]
fn a_borrower_that_never_gives_back() {
    let Ok(name) = std::env::var(BORROWS) else {
        return;
    };
    let borrowed = provable_effect::service::borrow(
        &name,
        provable_effect::service::Mode::Stopped,
        &for_check("test"),
        &mut |_| {},
    );
    std::thread::sleep(std::time::Duration::from_secs(100));
    drop(borrowed);
}

/// A service borrowed stopped comes back though its borrower is killed outright, when none
/// of the borrower's own code runs any more. Until it was started nobody else has its turn,
/// and what is started is what the machine declares by then, not what it did when the
/// service was stopped.
#[test]
fn a_service_comes_back_though_its_borrower_is_killed() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join(".local/state/provable-service");
    fs::create_dir_all(&folder).unwrap();
    let (log, go) = (work.path().join("log"), work.path().join("go"));
    let says = |word: &str| format!("append {} {word}", log.display());
    let stop = acts(work.path(), "stop", &[&says("stop")]);
    let old = acts(work.path(), "old", &[&says("old")]);
    let new = acts(
        work.path(),
        "new",
        &[&says("starting"), &format!("await {}", go.display()), &says("new")],
    );
    let declare = |start: &str| {
        let service = serde_json::json!({
            "schema": "provable.service.v1",
            "name": "app",
            "label": "app",
            "stop": [stop],
            "start": [start],
        });
        fs::write(folder.join("app.json"), service.to_string()).unwrap();
    };
    let said = || fs::read_to_string(&log).unwrap_or_default();
    let within = std::time::Duration::from_secs(30);
    let until = |what: &str, there: &dyn Fn() -> bool| {
        let began = std::time::Instant::now();
        while !there() {
            assert!(
                began.elapsed() < within,
                "not in time: {what}; the log says {:?}",
                said()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };

    declare(&old);
    let mut borrower = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::service::a_borrower_that_never_gives_back",
            "--nocapture",
        ])
        .env(BORROWS, "app")
        .env("HOME", work.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    until("the service is stopped", &|| said() == "stop\n");
    declare(&new);
    borrower.kill().unwrap();
    borrower.wait().unwrap();

    until("the service is being started", &|| said() == "stop\nstarting\n");
    let turn = File::options().write(true).open(folder.join("app.lock")).unwrap();
    assert!(
        matches!(turn.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "its turn was free before it was started"
    );
    fs::write(&go, "").unwrap();
    until("its turn is free", &|| turn.try_lock().is_ok());
    assert_eq!(said(), "stop\nstarting\nnew\n");
    let ends = ends_of(&folder, "app");
    assert_eq!(
        (ends.len(), &ends[0]["effect"], &ends[0]["settled_by"]),
        (1, &"undone".into(), &"return of app".into())
    );
}

/// How each transaction on the service `name` ended, oldest first.
fn ends_of(folder: &Path, name: &str) -> Vec<serde_json::Value> {
    let mut ended: Vec<PathBuf> = fs::read_dir(folder.join("transactions").join(name))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".ended.json"))
        .collect();
    ended.sort();
    ended
        .iter()
        .map(|path| serde_json::from_slice(&fs::read(path).unwrap()).unwrap())
        .collect()
}

/// The variable that makes this test binary, run again, run one check and end: the check's
/// program, in the test's folder and by the check's name.
const RUNS: &str = "PROVABLE_TEST_RUNS";

/// No test of its own: what this binary does when a test started it to be killed while a
/// check runs, or to run one after that. Without the variable it does nothing. The check's
/// name says what it has to itself.
#[test]
fn a_run_of_one_check() {
    let Some(program) = std::env::var_os(RUNS).map(PathBuf::from) else {
        return;
    };
    let work = program.parent().unwrap();
    let name = program.file_name().unwrap().to_str().unwrap().to_owned();
    let declared = Spec {
        host: true,
        alone: name.contains("alone"),
        detached: name.contains("detached"),
        exclusive: match name.contains("locked") {
            true => vec!["screen".into()],
            false => vec![],
        },
        borrows: match name.contains("borrows") {
            true => [("app".to_owned(), "stopped".to_owned())].into(),
            false => Default::default(),
        },
        ..spec(&name, program.to_str().unwrap(), &work.join("store/src"))
    };
    let nix = FakeNix::new(&work.join("store"), vec![declared]);
    let options = Options {
        cache: cache_in(&work.join("cache")),
        ..plain_options(&work.join("state").join(&name))
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [(name, State::Succeeded)], "{report:#?}");
}

/// A run is killed outright while its check's command works, and another run then wants what
/// that command had to itself. The second command never begins while the first can still
/// act: not with the machine, not with a lock both name, and not with a service both borrow,
/// which is not even started again before then. A process beside the command stops it at
/// once. Where that and the service's keeper are killed too, the next run waits until the
/// command ends by itself, and then settles the service.
#[test]
fn no_command_starts_beside_one_that_a_killed_run_left() {
    // What the two checks have in common, and whether what is beside a command was killed.
    let mut cases = vec![];
    for shares in ["alone", "locked", "borrows"] {
        cases.extend([(shares, false), (shares, true)]);
    }
    // A command that launchd started is no process of provable's to give a lock to: what is
    // beside it holds them all. A confined process, as this is when it runs as a check of
    // provable's own, can ask launchd for nothing.
    if cfg!(target_os = "macos") && std::env::var(provable_events::VARIABLE).is_err() {
        cases.push(("locked_detached", false));
    }
    for (shares, all_killed) in cases {
        let case = format!("{shares}, {}", if all_killed { "all killed" } else { "the run killed" });
        let folder = tempfile::tempdir().unwrap();
        let work = folder.path().canonicalize().unwrap();
        for made in ["store", "store/src", "state", "cache"] {
            fs::create_dir(work.join(made)).unwrap();
        }
        fs::write(work.join("store/src/file"), "").unwrap();
        let (log, go) = (work.join("log"), work.join("go"));
        let says = |word: &str| format!("append {} {word}", log.display());
        let service = serde_json::json!({
            "schema": "provable.service.v1",
            "name": "app",
            "label": "app",
            "stop": [acts(&work, "stop", &[&says("stop")])],
            "start": [acts(&work, "start", &[&says("start")])],
        });
        let services = work.join(".local/state/provable-service");
        fs::create_dir_all(&services).unwrap();
        fs::write(services.join("app.json"), service.to_string()).unwrap();
        let (first, second) = (format!("first_{shares}"), format!("second_{shares}"));
        let waits = format!("await {}", go.display());
        acts(&work, &first, &[&says("first begins"), &waits, &says("first ends")]);
        acts(&work, &second, &[&says("second")]);
        // The program a run starts beside a command is the `provable` nearest to it. One that
        // ends at once is one that was killed.
        let mut runs = std::env::current_exe().unwrap();
        if all_killed {
            let copy = work.join("runs");
            fs::copy(&runs, &copy).unwrap();
            acts(&work, "provable", &[]);
            runs = copy;
        }
        let run = |check: &str| {
            std::process::Command::new(&runs)
                .args(["--exact", "tests::service::a_run_of_one_check", "--nocapture"])
                .env(RUNS, work.join(check))
                .env("HOME", &work)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let said = || fs::read_to_string(&log).unwrap_or_default();
        let borrows = shares == "borrows";
        let begun = if borrows {
            "stop\nfirst begins\n"
        } else {
            "first begins\n"
        };

        let mut killed = run(&first);
        let began = std::time::Instant::now();
        while said() != begun {
            let runs = killed.try_wait().unwrap().is_none() && began.elapsed().as_secs() < 60;
            assert!(runs, "{case}: never began: {:?}", said());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        killed.kill().unwrap();
        killed.wait().unwrap();
        let next = run(&second);
        if all_killed {
            std::thread::sleep(std::time::Duration::from_millis(800));
            assert_eq!(said(), begun, "{case}: something acted beside the first command");
            fs::write(&go, "").unwrap();
        }
        let next = next.wait_with_output().unwrap();
        let told = String::from_utf8_lossy(&next.stderr);
        assert!(next.status.success(), "{case}: {told}");

        let ended = if all_killed { "first ends\n" } else { "" };
        let (settled, returned) = if borrows {
            ("start\nstop\n", "start\n")
        } else {
            ("", "")
        };
        assert_eq!(
            said(),
            format!("{begun}{ended}{settled}second\n{returned}"),
            "{case}: {told}"
        );
        if all_killed {
            // And whoever waited was told why.
            assert!(
                told.contains("its provable has ended, and something it started still runs"),
                "{case}: {told}"
            );
        } else {
            let runs = work.join("state").join(&first).join("runs");
            let run = fs::read_dir(runs).unwrap().next().unwrap().unwrap().path();
            let events = provable_steps::events::read(&crate::events::file(&run, &first)).unwrap();
            let last = events.last().and_then(|last| last.event.clone()).unwrap();
            assert_eq!(
                (&last["phase"], &last["gone"]),
                (&"stopped".into(), &true.into()),
                "{case}"
            );
        }
    }
}

/// What a borrower does with a service while something its check started still has what it
/// was lent. When the check's command could not be stopped, the service is left to it: not
/// started, and nobody else's, until that has ended. When the command has ended, the service
/// is given back at once, though a process the command meant to leave has the same files.
#[test]
fn a_borrowed_service_waits_for_a_command_that_runs_and_for_no_other() {
    use provable_effect::service::{self, Mode};
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let says = |word: &str| format!("append {} {word}", log.display());
    let name = format!("provable-test-left-{}", std::process::id());
    let folder = service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let declared = folder.join(format!("{name}.json"));
    let service = serde_json::json!({
        "schema": "provable.service.v1",
        "name": name,
        "label": name,
        "stop": [acts(work.path(), "stop", &[&says("stop")])],
        "start": [acts(work.path(), "start", &[&says("start")])],
    });
    fs::write(&declared, service.to_string()).unwrap();
    let said = || fs::read_to_string(&log).unwrap_or_default();
    let borrow = || service::borrow(&name, Mode::Stopped, &for_check("test"), &mut |_| {}).unwrap();

    let borrowed = borrow();
    let server = borrowed.lent().unwrap();
    borrowed.give_back().unwrap();
    assert_eq!((said().as_str(), service::held(&name)), ("stop\nstart\n", None));
    drop(server);

    let borrowed = borrow();
    let command = borrowed.lent().unwrap();
    let why = borrowed.leave();
    assert!(why.contains("until the last of the check's command has ended"), "{why}");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(said(), "stop\nstart\nstop\n");
    assert!(service::held(&name).is_some());
    drop(command);
    // Whoever has the turn next finds it started.
    drop(service::locked(&name, "the next", &mut |_| {}).unwrap());
    assert_eq!(said(), "stop\nstart\nstop\nstart\n");
    let ends = ends_of(&folder, &name);
    assert_eq!(ends[1]["settled_by"], format!("return of {name}"));

    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
    let _ = fs::remove_dir_all(folder.join("transactions").join(&name));
}

/// From every state a service can be left in (what is open on it, up to two, and whether it
/// runs), everything that can come next does what a model of it says: nothing begun is lost,
/// nothing is started that runs, and settling ends with the service running and nothing
/// open, however often it was cut short. What is open and whether it runs is all there is
/// to a state, so what holds of each step holds of every sequence of them. Whoever next
/// borrows a cut-short service also settles it first, recording who settled it.
#[test]
fn a_service_left_in_any_state_is_settled_as_the_model_says() {
    use provable_effect::service::{self, Mode};
    use provable_steps::attempt::Effect;
    #[derive(Debug, Clone, PartialEq)]
    struct Left {
        open: Vec<&'static str>,
        runs: bool,
    }
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Next {
        /// Whoever has the turn is killed: once it said what it would do, or once it did.
        KilledBefore(&'static str),
        KilledAfter(&'static str),
        /// A job settles it; while another has the turn; with a start that fails; or is
        /// killed once it started the service, before it said so.
        Settled,
        SettledWhileHeld,
        SettledInVain,
        SettledAndKilled,
        /// A configuration restarts it, or fails to and leaves it stopped.
        Restarted,
        RestartedInVain,
    }
    /// What `next` makes of `left`, and how many times the service is asked to start.
    fn model(left: &Left, next: Next) -> (Left, usize) {
        let mut then = left.clone();
        let mut starts = 0;
        match next {
            Next::KilledBefore(effect) => then.open.push(effect),
            Next::KilledAfter(effect) => {
                then.open.push(effect);
                then.runs = false;
            }
            Next::SettledWhileHeld => {}
            // One with nothing open that does not run was stopped by someone's choice.
            Next::Settled | Next::SettledInVain | Next::SettledAndKilled if left.open.is_empty() => {}
            Next::Settled => {
                starts = usize::from(!left.runs);
                then = Left {
                    open: vec![],
                    runs: true,
                };
            }
            // It runs already, so no start is asked for that could fail.
            Next::SettledInVain => {
                starts = usize::from(!left.runs);
                if left.runs {
                    then.open.clear();
                }
            }
            Next::SettledAndKilled => then.runs = true,
            Next::Restarted => {
                then = Left {
                    open: vec![],
                    runs: true,
                }
            }
            Next::RestartedInVain => {
                then.open.push("restarted");
                then.runs = false;
            }
        }
        (then, starts)
    }

    let work = tempfile::tempdir().unwrap();
    let (log, runs) = (work.path().join("log"), work.path().join("runs"));
    let says = |word: &str| format!("append {} {word}", log.display());
    let stop = acts(
        work.path(),
        "stop",
        &[&says("stop"), &format!("write {} no", runs.display())],
    );
    let start = acts(
        work.path(),
        "start",
        &[&says("start"), &format!("write {} yes", runs.display())],
    );
    let broken = acts(work.path(), "broken", &[&says("start"), "fail 1 no such program"]);
    let health = acts(work.path(), "health", &[&format!("file {} holds yes", runs.display())]);
    let folder = service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let name = format!("provable-test-model-{}", std::process::id());
    let declared = folder.join(format!("{name}.json"));
    let declare = |start: &str| {
        let service = serde_json::json!({
            "schema": "provable.service.v1",
            "name": name,
            "label": name,
            "stop": [stop],
            "start": [start],
            "health": [health],
        });
        fs::write(&declared, service.to_string()).unwrap();
    };
    let run = |yes: bool| fs::write(&runs, if yes { "yes\n" } else { "no\n" }).unwrap();
    let records = folder.join("transactions").join(&name);
    let begin = |effect: &str| drop(service::acts(&name).unwrap().act(effect, "one killed").unwrap());
    let settle = || service::settle_if_left(&name, "a job");
    let is_left = || {
        let open = service::acts(&name).unwrap().open().unwrap();
        let effects = open.iter().map(|open| open.began.work.act.clone()).collect::<Vec<_>>();
        (effects, fs::read_to_string(&runs).unwrap() == "yes\n")
    };
    let starts = || fs::read_to_string(&log).unwrap_or_default().lines().count();

    let opens = [vec![], vec!["stopped"], vec!["replaced"], vec!["stopped", "replaced"]];
    let nexts = [
        Next::KilledBefore("stopped"),
        Next::KilledAfter("stopped"),
        Next::KilledAfter("replaced"),
        Next::Settled,
        Next::SettledWhileHeld,
        Next::SettledInVain,
        Next::SettledAndKilled,
        Next::Restarted,
        Next::RestartedInVain,
    ];
    for open in &opens {
        for (running, next) in [true, false].into_iter().flat_map(|r| nexts.map(|next| (r, next))) {
            let left = Left {
                open: open.clone(),
                runs: running,
            };
            let case = format!("{left:?}, then {next:?}");
            let _ = fs::remove_dir_all(&records);
            let _ = fs::remove_file(&log);
            declare(&start);
            run(running);
            open.iter().for_each(|effect| begin(effect));

            match next {
                Next::KilledBefore(effect) => begin(effect),
                Next::KilledAfter(effect) => {
                    begin(effect);
                    run(false);
                }
                Next::Settled => {
                    let settled = settle().unwrap();
                    assert_eq!(settled.is_some(), !open.is_empty(), "{case}");
                    if let Some(settled) = settled {
                        assert_eq!(settled.began.work.by, "one killed", "{case}");
                    }
                }
                Next::SettledWhileHeld => {
                    let turn = service::locked(&name, "another", &mut |_| {}).unwrap();
                    assert_eq!(settle(), Ok(None), "{case}");
                    drop(turn);
                }
                Next::SettledInVain => {
                    declare(&broken);
                    let outcome = settle();
                    assert_eq!(outcome.is_err(), !open.is_empty() && !running, "{case}");
                    if let Err(why) = outcome {
                        assert!(why.contains("no such program"), "{case}: {why}");
                    }
                    declare(&start);
                }
                Next::SettledAndKilled => {
                    if !open.is_empty() {
                        run(true);
                    }
                }
                Next::Restarted => {
                    let done = service::restarting(&name, "a configuration", || {
                        assert_eq!(
                            service::acts(&name).unwrap().open().unwrap().len(),
                            open.len() + 1,
                            "{case}"
                        );
                        run(true);
                        Ok(())
                    });
                    done.unwrap().unwrap();
                }
                Next::RestartedInVain => {
                    let done = service::restarting(&name, "a configuration", || -> Result<(), _> {
                        run(false);
                        Err(service::Failed {
                            stage: service::Stage::Swap,
                            why: "no room".into(),
                        })
                    });
                    assert_eq!(done.unwrap().unwrap_err().why, "no room", "{case}");
                }
            }
            let (then, asked) = model(&left, next);
            let expected = then.open.iter().map(|effect| (*effect).to_owned()).collect::<Vec<_>>();
            assert_eq!((is_left(), starts()), ((expected, then.runs), asked), "{case}");

            // Whatever that left, settling it once ends it, and settling it again does nothing.
            let begun = then.open.len();
            settle().unwrap();
            let asked = asked + usize::from(begun > 0 && !then.runs);
            let ends = (vec![], then.runs || begun > 0);
            assert_eq!((is_left(), starts()), (ends.clone(), asked), "{case}, then settled");
            assert_eq!(settle(), Ok(None), "{case}");
            assert_eq!((is_left(), starts()), (ends, asked), "{case}, then settled twice");
            // What was stopped is as it was. Which version runs after anything else was cut
            // short was not looked at, and is said to be uncertain; and each settled
            // transaction names who settled it.
            for path in fs::read_dir(&records)
                .into_iter()
                .flatten()
                .map(|path| path.unwrap().path())
            {
                let Some(id) = path.to_str().unwrap().strip_suffix(".began.json").map(str::to_owned) else {
                    continue;
                };
                let read =
                    |path: &str| -> serde_json::Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() };
                let (began, ended) = (read(path.to_str().unwrap()), read(&format!("{id}.ended.json")));
                let expected = match (began["act"].as_str().unwrap(), ended["settled_by"].is_null()) {
                    ("stopped", false) => Effect::Undone,
                    (_, false) => Effect::Uncertain,
                    (_, true) => Effect::Kept,
                };
                assert_eq!(
                    ended["effect"],
                    serde_json::to_value(expected).unwrap(),
                    "{case}: {began}"
                );
                let expected_settler = match (next, ended["settled_by"].is_null()) {
                    (_, true) => None,
                    (Next::Restarted, false) => Some("a configuration"),
                    (_, false) => Some("a job"),
                };
                assert_eq!(ended["settled_by"].as_str(), expected_settler, "{case}: {began}");
            }
        }
    }

    // The next to borrow a cut-short service settles it first, then borrows a running one,
    // recording itself as `settled_by` (and `None` for its own normal end).
    let _ = fs::remove_dir_all(&records);
    let _ = fs::remove_file(&log);
    declare(&start);
    begin("stopped");
    run(false);
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.split_whitespace().map(str::to_owned).collect::<Vec<_>>()
    };
    let borrowed = service::borrow(&name, Mode::Stopped, &for_check("next"), &mut |_| {}).unwrap();
    assert_eq!(said(), ["start", "stop"]);
    borrowed.give_back().unwrap();
    assert_eq!(said(), ["start"]);
    assert!(service::acts(&name).unwrap().open().unwrap().is_empty());
    let settled_by: Vec<_> = ends_of(&folder, &name)
        .iter()
        .map(|end| end.get("settled_by").and_then(|by| by.as_str()).map(str::to_owned))
        .collect();
    assert_eq!(settled_by, [Some("check next in run S".to_owned()), None]);

    let _ = fs::remove_dir_all(&records);
    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
}

/// A check borrows a service of the machine instead of touching it. provable takes the
/// service's turn, asks its health, stops it when the check wants it stopped, and gives it
/// back whatever became of the check: started again, and asked its health. A service that
/// is not healthy before the check is the machine's fault and the check does not start; one
/// that is not as it was after it fails the step, though the command passed.
#[test]
fn a_check_borrows_a_service_and_it_is_given_back_whatever_happens() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The machine declares the service: how it is stopped, started and asked its health.
    // Each says that it ran, in order; health holds as long as the marker is not there.
    let log = work.path().join("log");
    let unwell = work.path().join("unwell");
    let says = |word: &str| acts(work.path(), word, &[&format!("append {} {word}", log.display())]);
    let stop = says("stop");
    let start = says("start");
    let breaks = acts(
        work.path(),
        "breaks",
        &[
            &format!("append {} start", log.display()),
            &format!("write {} yes", unwell.display()),
        ],
    );
    let health = acts(
        work.path(),
        "health",
        &[
            &format!("append {} health", log.display()),
            &format!("file {} absent", unwell.display()),
        ],
    );
    let name = format!("provable-test-{}", std::process::id());
    let folder = provable_effect::service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let declared = folder.join(format!("{name}.json"));
    let declare = |start: &str| {
        fs::write(
            &declared,
            serde_json::json!({
                "schema": "provable.service.v1",
                "name": name,
                "label": name,
                "stop": [stop],
                "start": [start],
                "health": [health],
            })
            .to_string(),
        )
        .unwrap();
    };
    declare(&start);
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.split_whitespace().map(str::to_owned).collect::<Vec<_>>()
    };

    let passes = acts(store.path(), "passes", &[]);
    let fails = acts(store.path(), "fails", &["exit 3"]);
    let borrowing = |program: &str, service: &str, mode: &str| Spec {
        borrows: [(service.to_owned(), mode.to_owned())].into(),
        ..spec("unit", program, &src)
    };
    let nix = FakeNix::new(store.path(), vec![borrowing(&passes, &name, "stopped")]);
    let options = Options {
        recheck: true,
        ..plain_options(state.path())
    };
    let ran = |spec: Spec| {
        *nix.specs.borrow_mut() = vec![spec];
        let report = check(&nix, &options).unwrap();
        report.outcomes.into_iter().next().unwrap().record
    };

    // Stopped for the check and started after it, its health asked before and after.
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    let acts_on = provable_effect::service::acts(&name).unwrap();
    let stops = acts_on.all().unwrap();
    assert!(stops.last().unwrap().ended.is_some());
    // With the check it was for, as that run's own records name it.
    let of = stops.last().unwrap().began.work.check.clone().unwrap();
    assert_eq!((of.run, of.step), (record.run.clone(), record.step.clone()));
    assert_eq!(
        record.output["borrows"],
        serde_json::json!({ "held": [{ "service": name, "mode": "stopped", "here": true, "stop": stops.last().unwrap().began.name }], "not_returned": [] })
    );

    // Another holds the service's turn (a deployment, say): the check waits for it, and its
    // log says so while it waits, naming who holds it, before the step's start (case 29).
    // The turn is let go once the check has said that it waits, in a run that was not there
    // before: the order is the test's, however slow the machine is.
    let turn = provable_effect::service::locked(&name, "deployment in the test", &mut |_| {}).unwrap();
    let runs = state.path().join("runs");
    let listed = move || -> Vec<PathBuf> {
        fs::read_dir(&runs)
            .map(|runs| runs.flatten().map(|run| run.path()).collect())
            .unwrap_or_default()
    };
    let before = listed();
    let giver = std::thread::spawn(move || {
        let waits = |run: &PathBuf| {
            fs::read_to_string(crate::events::file(run, "unit")).is_ok_and(|events| events.contains("\"wait\""))
        };
        while !listed().iter().any(|run| !before.contains(run) && waits(run)) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(turn);
    });
    let record = ran(borrowing(&passes, &name, "stopped"));
    giver.join().unwrap();
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    let newest = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .max()
        .unwrap();
    let unit_log = fs::read_to_string(newest.join("logs/unit.log")).unwrap();
    let events: Vec<serde_json::Value> = provable_observation::sample::events(&crate::events::file(&newest, "unit"))
        .unwrap()
        .into_iter()
        .map(|event| event.value.unwrap())
        .collect();
    assert_eq!(events[0]["kind"], "wait", "{events:?}");
    assert_eq!(events[0]["service"], name.as_str());
    assert_eq!(events[0]["holder"]["purpose"], "deployment in the test");
    assert_eq!(events[0]["holder"]["pid"], std::process::id());
    assert_eq!(
        (events[1]["kind"].as_str(), events[1]["phase"].as_str()),
        (Some("step"), Some("started"))
    );
    assert!(unit_log.starts_with("# provable prove unit:"), "one header: {unit_log}");
    assert_eq!(unit_log.matches("# provable prove unit:").count(), 1);
    // The wait is a part of the step's time, before the borrowing itself.
    assert_eq!(
        phase_names(&record).iter().filter(|phase| *phase == "borrow").count(),
        2
    );

    // An interrupt ends the wait, and the step says what it waited for.
    let turn = provable_effect::service::locked(&name, "deployment in the test", &mut |_| {}).unwrap();
    let flag = options.interrupted.clone();
    let interrupter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let record = ran(borrowing(&passes, &name, "stopped"));
    interrupter.join().unwrap();
    drop(turn);
    options.interrupted.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(record.state, State::NotStarted);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(
        (
            cause.code.as_str(),
            cause.summary.contains(&format!("its turn with {name}"))
        ),
        ("interrupted", true),
        "{cause:?}"
    );

    // The check fails: the service is given back all the same.
    let record = ran(borrowing(&fails, &name, "stopped"));
    assert_eq!(record.state, State::Failed);
    assert_eq!(record.cause.as_ref().unwrap().code, "check_failed");
    assert_eq!(said(), ["health", "stop", "start", "health"]);

    // Left running: held, and asked its health, and nothing stops or starts it.
    let record = ran(borrowing(&passes, &name, "running"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "health"]);

    // Not healthy before the check: the machine's fault, said as that, and the check's
    // command does not run. Nothing is stopped.
    fs::write(&unwell, "yes").unwrap();
    let record = ran(borrowing(&fails, &name, "stopped"));
    assert_eq!(record.state, State::NotStarted);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_ready");
    assert!(
        cause.summary.contains("was not healthy before the check"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health"]);
    fs::remove_file(&unwell).unwrap();

    // It comes back and is not healthy: the step fails by that, though the command passed.
    declare(&breaks);
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_returned");
    assert!(
        cause.summary.contains("unit passed") && cause.summary.contains("is not healthy after the check"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    fs::remove_file(&unwell).unwrap();
    declare(&start);

    // A service that says it may not be stopped now is not borrowed stopped: the check does
    // not start, nothing stops it, and what it said is why. Borrowed running, it is not asked.
    let refuses = acts(
        work.path(),
        "refuses",
        &[
            &format!("append {} may_stop", log.display()),
            "fail 75 keeping the machine awake for a test run",
        ],
    );
    let asking = serde_json::json!({
        "schema": "provable.service.v1",
        "name": name,
        "label": name,
        "stop": [stop],
        "start": [start],
        "health": [health],
        "may_stop": [refuses],
    });
    fs::write(&declared, asking.to_string()).unwrap();
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::NotStarted);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_ready");
    assert!(
        cause.summary.contains("may not be stopped now") && cause.summary.contains("keeping the machine awake"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health", "may_stop"]);
    let record = ran(borrowing(&passes, &name, "running"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "health"]);
    declare(&start);

    // Of two, the second is not ready and the first, stopped by then, cannot be started: the
    // check did not start, and what is wrong with the first is said as well. The stop it
    // names says who saw to the service since: its keeper, which found it well.
    let stuck = acts(work.path(), "stuck", &["fail 1 no such job"]);
    declare(&stuck);
    let second = format!("{name}-second");
    let ill = acts(work.path(), "ill", &["fail 1 it is ill"]);
    let second_declared = folder.join(format!("{second}.json"));
    fs::write(
        &second_declared,
        serde_json::json!({
            "schema": "provable.service.v1", "name": second, "label": second,
            "stop": [stop], "start": [start], "health": [ill],
        })
        .to_string(),
    )
    .unwrap();
    let mut both = borrowing(&passes, &name, "stopped");
    both.borrows.insert(second.clone(), "running".into());
    let record = ran(both);
    fs::remove_file(second_declared).unwrap();
    assert_eq!(record.state, State::NotStarted, "{record:#?}");
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(
        (cause.code.as_str(), &cause.details["service"]),
        ("service_not_ready", &second.clone().into())
    );
    let borrows = &record.output["borrows"];
    let why = borrows["not_returned"][0].as_str().unwrap();
    assert!(
        why.contains(&name) && why.contains("could not be started again"),
        "{why}"
    );
    assert!(
        cause.summary.contains(&second) && cause.summary.contains(why),
        "{}",
        cause.summary
    );
    let stop = borrows["held"][0]["stop"].as_str().unwrap();
    let ended = acts_on.read(stop).unwrap().unwrap().ended.expect("it was seen to");
    assert!(ended.settled_by.is_some(), "{ended:?}");
    declare(&start);
    said();

    // The copies of a service are the processes of its program started with no arguments,
    // as opening an application starts it: the same program run with arguments is a command
    // of its own, and is not ended as a copy.
    let program = test_tool_as(&work.path().canonicalize().unwrap(), "program");
    fs::write(format!("{}.steps", program.display()), "sleep 30\n").unwrap();
    let mut bare = std::process::Command::new(&program).spawn().unwrap();
    let mut told = std::process::Command::new(&program)
        .args(["--steps", "sleep 30"])
        .spawn()
        .unwrap();
    // Inside a sandbox, macOS lets no process ask `ps` of the others (a check runs these
    // tests in one): there the system cannot be asked, and nothing is found.
    let asked = cfg!(target_os = "linux")
        || std::process::Command::new("/bin/ps")
            .args(["-axo", "pid="])
            .output()
            .is_ok_and(|output| output.status.success());
    let began = std::time::Instant::now();
    let mut copies = provable_effect::service::running_as(&program);
    while asked && copies.is_empty() && began.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
        copies = provable_effect::service::running_as(&program);
    }
    let _ = (bare.kill(), told.kill());
    let _ = (bare.wait(), told.wait());
    match asked {
        true => assert_eq!(copies, [bare.id()], "the one started with arguments is {}", told.id()),
        false => assert!(copies.is_empty()),
    }

    // A service command told that its caller holds the turn does not ask for the lock: the
    // caller has it, and would wait for the command, which would wait for the lock. The
    // real command, while this test holds the turn: it ends, whatever it then finds.
    let held = provable_effect::service::locked(&name, "a test", &mut |_| {}).unwrap();
    let (answered, answer) = std::sync::mpsc::channel();
    let label = name.clone();
    std::thread::spawn(move || {
        answered.send(provable_effect::service::turn(&label, true, "a test").map(|turn| turn.is_none()))
    });
    assert_eq!(
        answer.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(Ok(true)),
        "a command that holds the turn waited for it"
    );
    let provable = built_binary("provable");
    let mut stopping = std::process::Command::new(&provable)
        .args([
            "machine",
            "service",
            "stop",
            "launchd",
            &name,
            "--holding",
            "--within",
            "1",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let began = std::time::Instant::now();
    let ended = loop {
        if stopping.try_wait().unwrap().is_some() {
            break true;
        }
        if began.elapsed() > std::time::Duration::from_secs(30) {
            let _ = stopping.kill();
            let _ = stopping.wait();
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(
        ended,
        "provable machine service stop --holding waited for the turn its caller holds"
    );
    drop(held);

    // A machine that does not have the service: the check runs as it is, and says so.
    let record = ran(borrowing(&passes, "no-such-service-here", "stopped"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["borrows"]["held"][0]["here"], false);
    assert!(said().is_empty());

    // Borrowed some other way: refused, and no service is touched for it, though another was
    // named before it.
    let record = ran(Spec {
        borrows: [
            (name.clone(), "stopped".to_owned()),
            ("the-second".to_owned(), "paused".to_owned()),
        ]
        .into(),
        ..spec("unit", &passes, &src)
    });
    assert_eq!(record.cause.as_ref().unwrap().code, "borrows_refused");
    assert!(said().is_empty());
    let _ = fs::remove_dir_all(folder.join("transactions").join(&name));
    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
}

/// A deployment that names a service of the machine replaces it as a running service must
/// be replaced: stopped while the command runs, started after it, and asked its health, by
/// provable. One that does not come back healthy is a failure and goes back to the version
/// that was deployed before; a command that does not succeed leaves the service running as
/// it was; and a service that will not stop is not replaced at all.
#[test]
fn a_deployment_replaces_a_service_while_it_is_stopped_and_goes_back_when_it_is_not_healthy() {
    use crate::deploy::{Deployment, Outcome, Ran, RunOptions, STATE, run, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let current = work.path().join("current");
    let says = |word: &str| acts(work.path(), word, &[&format!("append {} {word}", log.display())]);
    let (stop, start) = (says("stop"), says("start"));
    let stuck = acts(work.path(), "stuck", &["fail 1 it will not stop"]);
    // Installing a path makes it the current one, but for one path, whose install fails.
    // Only the first version is healthy.
    let install = acts(
        work.path(),
        "install",
        &[
            &format!("append {} install $1", log.display()),
            "is $1 /nix/store/three && fail 3 no such release || say installing",
            &format!("write {} $1", current.display()),
        ],
    );
    let health = acts(
        work.path(),
        "health",
        &[
            &format!("append {} health", log.display()),
            &format!("file {} holds /nix/store/one", current.display()),
        ],
    );
    let name = format!("provable-test-deploy-{}", std::process::id());
    let folder = provable_effect::service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let declared = folder.join(format!("{name}.json"));
    let declare = |stop: &str| {
        fs::write(
            &declared,
            serde_json::json!({
                "schema": "provable.service.v1",
                "name": name,
                "label": name,
                "stop": [stop],
                "start": [start],
                "health": [health],
            })
            .to_string(),
        )
        .unwrap();
    };
    declare(&stop);
    let wanting = |path: &str, service: &str| Deployment {
        name: "app".into(),
        repository: None,
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: install.clone(),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: None,
        verified_authority: None,
        routes: None,
        verified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: Some(service.into()),
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
        observer: None,
    };
    let deploy = |path: &str, service: &str| {
        want(&root, &wanting(path, service)).unwrap();
        match run(&root, "app", &by_hand).unwrap() {
            Ran::Attempted { outcome, output, .. } => (outcome, output),
            other => panic!("{other:?}"),
        }
    };
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.lines().map(str::to_owned).collect::<Vec<_>>()
    };

    // Stopped, installed, started, asked its health: in that order, and healthy.
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["stop", "install /nix/store/one", "start", "health"]);
    assert!(output.contains("runs the new version, and is healthy"), "{output}");
    // And how long each part of the transition took, in the same line.
    let line = output.lines().find(|line| line.contains("is healthy")).unwrap();
    assert!(
        line.contains("(stop ") && line.contains("s, command ") && line.contains("s, start ") && line.ends_with("s)"),
        "{line}"
    );

    // A version that does not come back healthy: a failure, and the one deployed before is
    // put back the same way, which is healthy.
    let (outcome, output) = deploy("/nix/store/two", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(
        said(),
        [
            "stop",
            "install /nix/store/two",
            "start",
            "health",
            "stop",
            "install /nix/store/one",
            "start",
            "health"
        ]
    );
    assert!(
        output.contains("did not come back healthy on the new version")
            && output.contains("it went back to /nix/store/one, which is healthy"),
        "{output}"
    );
    assert_eq!(fs::read_to_string(&current).unwrap().trim(), "/nix/store/one");

    // A command that does not succeed: the service runs again as it was.
    let (outcome, output) = deploy("/nix/store/three", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(said(), ["stop", "install /nix/store/three", "start", "health"]);
    assert!(
        output.contains("no such release") && output.contains("runs again as it was"),
        "{output}"
    );

    // A service that says it may not be stopped now is left running, untouched, asked
    // while it runs: the deployment is not yet, as its own command would say, and what the
    // service said is why. When it may, it is replaced. When it cannot say, that fails.
    let busy = work.path().join("busy");
    let may_stop = acts(
        work.path(),
        "may_stop",
        &[
            &format!("append {} may_stop", log.display()),
            &format!("file {}.broken absent || fail 2 cannot tell", busy.display()),
            &format!(
                "file {} absent || fail 75 keeping the machine awake for a test run",
                busy.display()
            ),
        ],
    );
    let asking = serde_json::json!({
        "schema": "provable.service.v1",
        "name": name,
        "label": name,
        "stop": [stop],
        "start": [start],
        "health": [health],
        "may_stop": [may_stop],
    });
    fs::write(&declared, asking.to_string()).unwrap();
    fs::write(&busy, "yes\n").unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::NotYet, "{output}");
    assert_eq!(said(), ["may_stop"]);
    assert!(
        output.contains("may not be stopped now, so nothing was replaced")
            && output.contains("keeping the machine awake for a test run"),
        "{output}"
    );
    let broken = PathBuf::from(format!("{}.broken", busy.display()));
    fs::write(&broken, "yes\n").unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(said(), ["may_stop"]);
    assert!(
        output.contains("could not be told") && output.contains("cannot tell"),
        "{output}"
    );
    fs::remove_file(&broken).unwrap();
    fs::remove_file(&busy).unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(
        said(),
        ["may_stop", "stop", "install /nix/store/one", "start", "health"]
    );

    // A service that will not stop is not replaced: the command is not called.
    declare(&stuck);
    let (outcome, output) = deploy("/nix/store/four", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(said(), ["health"], "whether it still runs is looked at");
    assert!(
        output.contains("could not be stopped, so nothing was replaced"),
        "{output}"
    );

    // How each of these left the service is on record, and nothing is open.
    let acts = provable_effect::service::acts(&name).unwrap();
    let ends: Vec<serde_json::Value> = ends_of(&folder, &name);
    let words: Vec<_> = ends.iter().map(|end| end["effect"].as_str().unwrap()).collect();
    assert_eq!(words, ["kept", "undone", "undone", "kept", "undone"], "{ends:#?}");
    assert!(ends.iter().all(|end| end.get("settled_by").is_none()), "{ends:#?}");
    assert!(acts.open().unwrap().is_empty());

    // A run killed while the service was stopped, here by its record: the next run starts
    // it, though there is nothing it would deploy.
    declare(&stop);
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    fs::write(&current, "nothing runs\n").unwrap();
    said();
    drop(acts.act("replaced", "deployment app").unwrap());
    let status = crate::deploy::status(&root, "app").unwrap();
    assert_eq!(status.cut_short.unwrap().by, "deployment app");
    assert!(matches!(run(&root, "app", &by_hand).unwrap(), Ran::AlreadyDeployed));
    assert_eq!(said()[..2], ["health", "start"]);
    assert_eq!(ends_of(&folder, &name).last().unwrap()["settled_by"], "deployment app");
    assert!(crate::deploy::status(&root, "app").unwrap().cut_short.is_none());

    // And a machine that declares no such service says so.
    let (outcome, output) = deploy("/nix/store/five", "no-such-service-here");
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert!(output.contains("declares no service"), "{output}");
    let _ = fs::remove_dir_all(folder.join("transactions").join(&name));
    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
}

/// The check `step` of a run, for which a service is borrowed.
fn for_check(step: &str) -> provable_steps::service::OfCheck {
    provable_steps::service::OfCheck {
        run: "S".into(),
        step: step.into(),
    }
}
