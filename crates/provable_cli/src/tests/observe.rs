//! What is recorded of a step while it runs, and what is read from it later.

use super::*;
use provable_observation::observer::Asked;

/// Each thing seen of a step is in its record though the step then ends early: what the
/// store gained while it was made ready, when a lock it names is refused; and the outputs it
/// put in the store and holds, when that they replace the ones of its pass cannot be written.
#[test]
fn a_step_that_ends_early_says_what_it_got_to() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let stamp = acts(store.path(), "stamp", &["write $OUT/where.txt $HOME"]);
    // Its scratch folder is in what it makes, so no two runs make the same.
    let stamps = Spec {
        outputs: Some("OUT".into()),
        always: true,
        ..spec("stamp", &stamp, &src)
    };
    let nix = FakeNix::new(store.path(), vec![stamps.clone()]);
    let options = Options {
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        ..plain_options(state.path())
    };
    let ran = || {
        let report = check(&nix, &options).unwrap();
        report.outcomes.into_iter().next().unwrap().record
    };
    let first = ran();
    assert_eq!(first.state, State::Succeeded, "{first:#?}");
    // Nothing is there to read, and nothing can be written there.
    std::os::unix::fs::symlink("nowhere", state.path().join("remade")).unwrap();
    let record = ran();
    assert_eq!(record.cause.as_ref().unwrap().code, "pass_not_stored", "{record:#?}");
    let made = record.observed("outputs")["path"]
        .as_str()
        .expect("what it made is named");
    assert!(Path::new(made).join("where.txt").exists());
    assert_ne!(made, first.observed("outputs")["path"]);

    *nix.registrations.borrow_mut() = Some(vec![registered(1, 9, true, &[])]);
    nix.registers
        .borrow_mut()
        .extend([vec![], vec![], vec![registered(2, 5000, true, &[])]]);
    *nix.specs.borrow_mut() = vec![Spec {
        exclusive: vec!["no/lock".into()],
        ..stamps
    }];
    let record = ran();
    assert_eq!(record.cause.as_ref().unwrap().code, "exclusive_refused", "{record:#?}");
    assert_eq!(record.observed("store")["prepare"]["bytes"], 5000);
}

/// What the store gained while a step ran is observed phase by phase, from the store's own
/// numbering: what its inputs, its shell and its command had Nix fetch or build, by where
/// each came from. The rule: what Nix did for a step after a garbage collection is
/// evidence, not something a cut network hides.
#[test]
fn a_step_says_what_the_store_gained_while_it_ran() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(store.path(), "tool", &["say ran"]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            realise: vec![],
            ..spec("unit", &tool, &src)
        }],
    );
    // Before anything, the store had registered one path; then its inputs were built here,
    // its shell was fetched, and the command had two paths fetched or copied in.
    *nix.registrations.borrow_mut() = Some(vec![registered(1, 9, true, &[])]);
    nix.registers.borrow_mut().extend([
        vec![],
        vec![registered(2, 100, true, &[])],
        vec![registered(3, 5000, false, &["cache.example-1", "other-1"])],
        vec![
            registered(4, 3, false, &["cache.example-1"]),
            registered(5, 7, false, &[]),
        ],
    ]);
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let said = &report.outcomes[0].record.output["store"];
    assert_eq!(
        said["realise"],
        serde_json::json!({"paths": 1, "bytes": 100, "from": {"built_here": {"paths": 1, "bytes": 100}},
            "largest": [{"path": registered(2, 0, true, &[]).path, "bytes": 100, "from": "built_here"}],
            "removed": {"paths": 0, "bytes": 0}, "held": {"paths": 2, "bytes": 109}})
    );
    // A path is said to come from the first key that signed it.
    assert_eq!(
        said["prepare"]["from"],
        serde_json::json!({"cache.example-1": {"paths": 1, "bytes": 5000}})
    );
    assert_eq!(
        (&said["command"]["paths"], &said["command"]["bytes"]),
        (&2.into(), &10.into())
    );
    assert_eq!(
        said["command"]["from"]["unsigned"],
        serde_json::json!({"paths": 1, "bytes": 7})
    );
    // Largest first.
    assert_eq!(said["command"]["largest"][0]["bytes"], 7);
    assert!(said.get("unread").is_none(), "{said}");

    // Reused, the step runs nothing and fetches nothing, and reads no store.
    let again = check(&nix, &options).unwrap();
    assert_eq!(states(&again), [("unit".into(), State::Reused)]);
    assert!(!again.outcomes[0].record.output.contains_key("store"));

    // A store that cannot be read is said so, and the step is what it would have been.
    *nix.registrations.borrow_mut() = None;
    let other = acts(store.path(), "other", &["say ran"]);
    *nix.specs.borrow_mut() = vec![Spec {
        realise: vec![],
        ..spec("unit", &other, &src)
    }];
    let unread = check(&nix, &options).unwrap();
    assert_eq!(states(&unread), [("unit".into(), State::Succeeded)]);
    assert_eq!(
        unread.outcomes[0].record.output["store"],
        serde_json::json!({"unread": "the store's database could not be read"})
    );

    // A collection: the command took two paths from the store, which the phase says as
    // removed, by how many and their bytes, beside what the store holds after.
    let (kept, gone_a, gone_b) = (
        registered(10, 1000, true, &[]),
        registered(11, 1000, true, &[]),
        registered(12, 500, true, &[]),
    );
    *nix.registrations.borrow_mut() = Some(vec![kept, gone_a.clone(), gone_b.clone()]);
    nix.collects
        .borrow_mut()
        .extend([vec![], vec![], vec![], vec![gone_a.path, gone_b.path]]);
    let collector = acts(store.path(), "collector", &["say collected"]);
    *nix.specs.borrow_mut() = vec![Spec {
        realise: vec![],
        ..spec("unit", &collector, &src)
    }];
    let collected = check(&nix, &options).unwrap();
    let said = &collected.outcomes[0].record.output["store"];
    assert_eq!(
        said["command"]["removed"],
        serde_json::json!({"paths": 2, "bytes": 1500}),
        "{said}"
    );
    assert_eq!(said["command"]["held"], serde_json::json!({"paths": 1, "bytes": 1000}));
    assert_eq!(said["prepare"]["removed"], serde_json::json!({"paths": 0, "bytes": 0}));
}

/// Marked data: a string planted where nothing a flake declares should consume it. A step
/// whose command prints one has it in its record, by hash and place, whatever became of the
/// command; a step that printed none says what was looked through, so that none seen is a
/// statement about something. Nothing is refused for it.
#[test]
fn a_step_says_which_marked_data_was_in_what_its_command_left() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Planted where the command can read it on every system: among one check's inputs. A
    // marker in a place a system's confinement hides never reaches the command, which is the
    // confinement's test and not this one's; what is tested here is what is said of one that
    // does. The other check has the same file and does not print it.
    let ambient = tempfile::tempdir().unwrap();
    let marks = ambient.path().join("marks");
    let planted =
        provable_observation::marks::plant(&marks, &src.join("credentials"), Some("a credentials file")).unwrap();
    let reads = acts(
        store.path(),
        "reads",
        &[
            "say building",
            "take found credentials",
            "say using $found",
            "event progress token=$found",
        ],
    );
    let clean = acts(store.path(), "clean", &["say building"]);
    // And one that prints nothing of it and writes it into what it makes.
    let makes = acts(
        store.path(),
        "makes",
        &[
            "take found credentials",
            "write $OUT/config.txt first",
            "append $OUT/config.txt key=$found",
        ],
    );
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("clean", &clean, &src),
            Spec {
                outputs: Some("OUT".into()),
                ..spec("makes", &makes, &src)
            },
            spec("reads", &reads, &src),
        ],
    );
    let ran = check(
        &nix,
        &Options {
            cache: cache_in(cache.path()),
            ..plain_options(state.path())
        },
    )
    .unwrap();
    // All passed: a finding is recorded, and decides nothing.
    assert_eq!(
        states(&ran),
        [
            ("clean".into(), State::Succeeded),
            ("makes".into(), State::Succeeded),
            ("reads".into(), State::Succeeded)
        ],
        "{ran:#?}"
    );
    // In what a check made: the file of its outputs, and the line. And the pass made from
    // the step says the same, so it is read wherever the pass is taken.
    let made: provable_judgement::Scanned =
        serde_json::from_value(ran.outcomes[1].record.output["marks"].clone()).unwrap();
    assert_eq!(made.scanned, ["log", "events", "outputs"]);
    let places: Vec<(&str, usize)> = made.seen.iter().map(|seen| (seen.within.as_str(), seen.line)).collect();
    assert_eq!(places, [("outputs/config.txt", 2)], "{made:?}");
    let passes: Vec<provable_judgement::Pass> = fs::read_dir(state.path().join("passes"))
        .unwrap()
        .map(|entry| provable_records::decode(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
        .collect();
    assert_eq!(passes.len(), 3);
    assert!(
        passes.iter().any(|pass| pass.marks.as_ref() == Some(&made)),
        "{passes:#?}"
    );
    assert!(passes.iter().all(|pass| pass.marks.is_some()));
    let marks_of = |name: &str| -> provable_judgement::Scanned {
        let outcome = ran.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        serde_json::from_value(outcome.record.output["marks"].clone()).unwrap()
    };
    let clean = marks_of("clean");
    assert_eq!(clean.scanned, ["log", "events"]);
    assert!(clean.seen.is_empty() && clean.bytes > 0, "{clean:?}");
    // In its log where it printed it, and among its events where it sent it.
    let seen = marks_of("reads").seen;
    let places: Vec<(&str, usize)> = seen.iter().map(|seen| (seen.within.as_str(), seen.line)).collect();
    let log = fs::read_to_string(ran.run_dir.join("logs/reads.log")).unwrap();
    let printed = log.lines().position(|line| line.starts_with("using ")).unwrap() + 1;
    assert!(
        places.contains(&("log", printed)) && places.iter().any(|(within, _)| *within == "events"),
        "{seen:?}"
    );
    assert!(seen.iter().all(|seen| seen.marker == planted.marker), "{seen:?}");
    // The record names the marker by its hash, and never holds it.
    let marker = fs::read_to_string(src.join("credentials")).unwrap();
    let record = serde_json::to_string(&ran.outcomes[2].record.output["marks"]).unwrap();
    assert!(!record.contains(marker.trim()), "{record}");
    assert_eq!(
        provable_observation::marks::planted(&marks, &seen[0].marker).as_deref(),
        Some("a credentials file")
    );
}

/// A run given an observer starts it before any step, waits for it to say it is ready, and
/// each step that ran a command says what was observed of it: the files the processes
/// descended from its command opened outside its own folders, those looked for and not
/// there among them. The observer here is scripted; it follows the words in `observe`. When
/// the run ends its lease closes, and it writes its last line. An observer that cannot
/// watch does not stop the run: each step says why it was not observed.
#[test]
fn a_run_says_what_the_machines_observer_saw_of_each_step() {
    let store = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The step runs until the observer has written what it saw of it.
    let watched = store.path().join("watched");
    let watched = watched.to_str().unwrap();
    let unit = acts(store.path(), "unit", &["say running", &format!("await {watched}")]);
    let later = acts(store.path(), "later", &["say after"]);
    let specs = || vec![spec("later", &later, &src), spec("unit", &unit, &src)];
    // Started as `PROGRAM --root PID --out FILE`: $2 is this process, $4 the file. It says
    // it is ready, waits for the step `unit` to start, and says that this process started
    // one that opened three files; then something later than the step's end, so the step
    // is read knowing nothing more is coming for it.
    // Once it is ready this process opens a file with a long name beside `$4`, and the
    // observer has to say so with the path whole before the run takes it as its observer.
    let probe = provable_observation::observer::probe_name();
    let proves = format!(r#"append $4 {{"kind":"open","at_ms":$NOW_MS,"pid":$2,"path":"$logs/{probe}","mode":"r"}}"#);
    let observer = acts(
        store.path(),
        "observer",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true,"covers":["fork","open","look","usage"],"usage":{"every_ms":1000,"energy":"package","network":true}}"#,
            "parent logs $4",
            &proves,
            "await $logs/logs/unit.log",
            r#"append $4 {"kind":"fork","at_ms":$NOW_MS,"pid":4242,"ppid":$2}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/etc/hosts","mode":"r"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/dev/null","mode":"w"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/home/someone/.netrc","mode":"r","ok":false}"#,
            // One the system started for the step, whose program is in a folder of the
            // run's: the observer was told those folders ($5 is `--under`, $6 the first).
            r#"append $4 {"kind":"fork","at_ms":$NOW_MS,"pid":777,"ppid":1,"adopted":"program $5 $6"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":777,"path":"/etc/services","mode":"r"}"#,
            // A file asked about and not opened.
            r#"append $4 {"kind":"look","at_ms":$NOW_MS,"pid":4242,"path":"/etc/resolv.conf"}"#,
            // And one of the step's own inputs asked about, in the folder its command works
            // in ($6 is the run's scratch folder): what it read of its inputs.
            r#"append $4 {"kind":"look","at_ms":$NOW_MS,"pid":4242,"path":"$6/unit/inputs/a.txt"}"#,
            &format!("append {watched} yes"),
            // The run asks for a count as each step ends, and this is the second to.
            "await-input 2 count",
            "sleep 0.01",
            // Nothing more happens in the tree it follows: it says how far it has written.
            r#"append $4 {"kind":"mark","at_ms":$NOW_MS}"#,
            // And what the tree used up to now: 3 of its 4 s were the step's, and 1 this
            // process's. The step waits for it, though its events are all written.
            "sleep 0.2",
            r#"append $4 {"kind":"usage","at_ms":$NOW_MS,"over_ms":1000,"cpu_us":4000000,"machine_cpu_us":8000000,"energy_uj":20000000,"package_uj":40000000,"pids":[[$2,1000000],[4242,2000000],[777,1000000]],"network":[[$2,50,60],[4242,3000000,40],[777,0,2]]}"#,
            "await-input",
            r#"append $4 {"kind":"observed","from_ms":0,"to_ms":$NOW_MS,"events":5}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), specs());
    let program = |path: &str| Some(Asked::Program(path.into()));
    let watched_by = |path: &str, state: &Path| Options {
        observer: program(path),
        ..plain_options(state)
    };
    let ran = crate::check::check(&nix, &watched_by(&observer, state.path())).unwrap();
    assert_eq!(
        states(&ran),
        [("later".into(), State::Succeeded), ("unit".into(), State::Succeeded)],
        "{ran:#?}"
    );
    let observed = |name: &str| -> provable_steps::output::Observed {
        let outcome = ran.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        serde_json::from_value(outcome.record.output["observed"].clone()).unwrap()
    };
    // The step before. Its command ran, and the observer wrote no process of it: that is not a step that
    // opened nothing, and it says it was not observed.
    let before = ran.outcomes.iter().find(|outcome| outcome.name == "later").unwrap();
    let why = before.record.output["observed"]["not_observed"].as_str().unwrap();
    assert!(
        why.contains("the observer wrote no process started by this run while the step's command ran"),
        "{why}"
    );
    let seen = observed("unit");
    // The process this one started, and the one the system started that the observer
    // followed for where its program is: both are the step's.
    assert_eq!(
        (seen.processes, seen.opens, seen.looks, seen.adopted),
        (2, 4, 2, 1),
        "{seen:?}"
    );
    assert_eq!(seen.covers, ["fork", "open", "look", "usage"]);
    // What its processes used: their part of the time, and that part of the energy.
    let used = seen.used.as_ref().unwrap();
    assert_eq!(
        (used.cpu_seconds, used.machine_cpu_seconds, used.energy_joules),
        (3.0, 8.0, Some(15.0)),
        "{used:?}"
    );
    assert_eq!(
        (used.drawn_joules, used.energy_by.as_str(), used.whole),
        (Some(40.0), "package", true)
    );
    // And the bytes that were its own.
    assert_eq!((used.received_bytes, used.sent_bytes), (Some(3_000_000), Some(42)));
    // `provable show costs` says it where the system says none of its own.
    let costs = provable_observation::costs::costs(state.path(), 10);
    let unit_costs = costs.checks.iter().find(|check| check.check == "unit").unwrap();
    assert!(
        unit_costs
            .energy_joules
            .is_some_and(|joules| match cfg!(target_os = "macos") {
                true => joules < 15.0,
                false => joules == 15.0,
            })
    );
    assert_eq!(
        (unit_costs.received_bytes, unit_costs.sent_bytes),
        (Some(3_000_000), Some(42))
    );
    // What the step read of its inputs is what the observer saw it open or ask about in
    // the folder its command worked in, in place of what access times showed (nothing: the
    // command reads no file), and is kept for the check's next run to predict from.
    let unit = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(
        unit.record.output["inputs_read"],
        serde_json::json!({ "files": 1, "read": 1, "by": "observer", "looks": true })
    );
    let kept = provable_observation::reads::kept(state.path(), "unit").unwrap();
    assert_eq!(
        (kept.basis.as_str(), kept.read.as_slice()),
        ("observed", &["a.txt".to_owned()][..])
    );
    // The step that was not observed keeps what access times showed.
    let later = provable_observation::reads::kept(state.path(), "later");
    assert!(later.is_none_or(|reads| reads.basis == "reads_without_a_cache"));
    // The path it was proven to report whole is longer than any the step opened.
    assert!(seen.proven_path_bytes > 240 && seen.longer == 0, "{seen:?}");
    assert!(!ran.run_dir.join(&probe).exists());
    // A file that was not there is among what it reached for, unless its confinement shows
    // it only what is named: that answer is then the same on every machine, and is counted
    // apart.
    let named = unit.record.output["reads"] == "named";
    let mut paths = vec![
        ("/etc/hosts".to_owned(), "r".to_owned()),
        ("/etc/resolv.conf".to_owned(), "s".to_owned()),
        ("/etc/services".to_owned(), "r".to_owned()),
    ];
    if !named {
        paths.push(("/home/someone/.netrc".to_owned(), "-".to_owned()));
    }
    assert_eq!((&seen.paths, seen.refused), (&paths, usize::from(named)), "{seen:?}");
    // `provable show keys` counts it: of the two steps one was watched, and it reached outside
    // what its key holds, by the folders the files are in.
    let keys = provable_observation::keys::keys(state.path(), 50);
    let of = |name: &str| keys.checks.iter().find(|c| c.check == name).unwrap().seen.clone();
    assert_eq!((of("later").watched, of("later").reached_outside), (0, 0));
    let unit_keys = of("unit");
    assert_eq!(
        (unit_keys.watched, unit_keys.reached_outside, unit_keys.outside_opens),
        (1, 1, seen.outside.values().sum::<usize>())
    );
    assert!(unit_keys.outside_opens > 0 && unit_keys.outside == seen.outside);
    assert!(
        provable_observation::keys::said(&keys, state.path())
            .iter()
            .any(|l| l.contains("1 runs watched, 1 opened files outside their key")),
    );
    // The observer was given the run's own scratch folder to follow programs under.
    let told = fs::read_to_string(ran.run_dir.join("observed.jsonl")).unwrap();
    assert!(
        told.contains(r#""adopted":"program --under "#) && told.contains(&format!("provable-{}", ran.run)),
        "{told}"
    );
    assert_eq!(seen.outside["/etc/hosts"], 1);
    // What came after its end was waited for, and was not its own.
    assert!(!seen.behind && !seen.lost, "{seen:?}");
    // The lease closed with the run, and the observer said its last.
    let said = fs::read_to_string(ran.run_dir.join("observed.jsonl")).unwrap();
    assert!(said.lines().last().unwrap().contains(r#""kind":"observed""#), "{said}");

    // One that cannot watch: the run goes on, and each step says why it was not observed.
    let busy = acts(
        store.path(),
        "busy",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":false,"why":"busy: another tool holds the trace"}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let ran = crate::check::check(&nix, &watched_by(&busy, state.path())).unwrap();
    assert!(
        ran.outcomes
            .iter()
            .all(|outcome| outcome.record.state == State::Succeeded)
    );
    let why = ran.outcomes[0].record.output["observed"]["not_observed"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("it cannot watch: busy: another tool holds the trace"),
        "{why}"
    );
    // The passes run again under the observer: what it saw is held with each run of a pass
    // again, which is what is shared and read as evidence, and counted when they are
    // summed. A record of the version before, which could say nothing of it, still reads.
    let again = Options {
        recheck: true,
        ..watched_by(&observer, state.path())
    };
    let ran = crate::check::check(&nix, &again).unwrap();
    let unit_step = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(unit_step.record.output["reuse"]["outcome"], "recheck", "{unit_step:#?}");
    let key = unit_step.record.key.clone().unwrap().to_string();
    let records = DirectoryStore::new(state.path());
    let again = provable_judgement::rechecks(&records, &key);
    assert_eq!(again.len(), 1);
    let watched = again[0].1.observed.as_ref().unwrap();
    assert_eq!(watched.observer, "scripted");
    assert!(
        watched.paths.contains(&("/etc/hosts".to_owned(), "r".to_owned())),
        "{watched:?}"
    );
    let before: provable_judgement::Recheck = provable_records::decode(
        format!(
            r#"{{"schema":"provable.recheck.v1","key":"{key}","check":"unit","pass_run":"a","run":"b","state":"Succeeded","agreed":true}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(before.observed, None);

    // One that stops watching of its own accord while the step `unit` runs, and says so
    // in its last line: the step is not observed, and says why the observer stopped.
    let stops = acts(
        store.path(),
        "stops",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true}"#,
            "parent logs $4",
            &proves,
            "await $logs/logs/unit.log",
            r#"append $4 {"kind":"expiring","at_ms":$NOW_MS,"deadline_ms":$NOW_MS}"#,
            r#"append $4 {"kind":"observed","from_ms":0,"to_ms":$NOW_MS,"events":1,"ended":"backstop"}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let ran = crate::check::check(&nix, &watched_by(&stops, state.path())).unwrap();
    let unit_step = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(unit_step.record.state, State::Succeeded);
    let why = unit_step.record.output["observed"]["not_observed"].as_str().unwrap();
    assert!(
        why.contains("the observer stopped watching before the step's end (backstop)"),
        "{why}"
    );

    // One whose paths come cut short, as a kernel's trace may give them: it says it is
    // ready, and reports this process's open of the long path with part of the name gone.
    // The run is not observed, and says what it opened and what the observer wrote. One
    // that never reports the open is refused the same way.
    let cut = format!(
        r#"append $4 {{"kind":"open","at_ms":$NOW_MS,"pid":$2,"path":"$logs/{}","mode":"r"}}"#,
        &probe[..100]
    );
    for (script, says) in [
        (vec![cut.as_str()], "it did not report a path of"),
        (vec![], "it did not report an open this process made"),
    ] {
        let mut steps = vec![
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true}"#,
            "parent logs $4",
        ];
        steps.extend(script);
        steps.push("await-input");
        let short = acts(store.path(), "short", &steps);
        let state = tempfile::tempdir().unwrap();
        let ran = crate::check::check(&nix, &watched_by(&short, state.path())).unwrap();
        assert!(
            ran.outcomes
                .iter()
                .all(|outcome| outcome.record.state == State::Succeeded)
        );
        let why = ran.outcomes[0].record.output["observed"]["not_observed"]
            .as_str()
            .unwrap();
        assert!(why.contains(says), "{why}");
    }
    // And a run given none says nothing of it.
    let state = tempfile::tempdir().unwrap();
    let ran = check(&nix, &plain_options(state.path())).unwrap();
    assert!(!ran.outcomes[0].record.output.contains_key("observed"));
}

/// Where a socket in `folder` is, as named from the folder the test runs in. A socket's path
/// may hold about a hundred bytes, and a folder of a test's own is near that alone.
fn socket_in(folder: &Path) -> PathBuf {
    let there = folder.canonicalize().unwrap();
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    let shared = here.ancestors().find(|above| there.starts_with(above)).unwrap();
    let mut socket: PathBuf = here.strip_prefix(shared).unwrap().iter().map(|_| "..").collect();
    socket.push(there.strip_prefix(shared).unwrap());
    socket.push("s");
    socket
}

/// A run asks the machine's collector over its socket, with no program between:
/// the collector is told which process to follow and the run's own folders, what it answers
/// is the run's `observed.jsonl`, and its asker's side closing is the lease's end, after
/// which it writes its last line. With no collector there the run goes on, and each step
/// says that none could be reached.
#[test]
fn a_run_asks_the_machines_collector_and_goes_on_without_one() {
    use std::io::{Read, Write};
    let store = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // It says which process it is: what the collector writes of it is told by that.
    let process = store.path().join("process");
    let unit = acts(
        store.path(),
        "unit",
        &[&format!("write {} $PID", process.display()), "sleep 0.5"],
    );
    let state = tempfile::tempdir().unwrap();
    let options = Options {
        recheck: true,
        ..plain_options(state.path())
    };
    let unit = Spec {
        host: true,
        ..spec("unit", &unit, &src)
    };
    let nix = FakeNix::new(store.path(), vec![unit]);
    let folder = tempfile::Builder::new().prefix("s").tempdir().unwrap();
    let socket = socket_in(folder.path());
    let options = Options {
        observer: Some(Asked::Collector(socket.clone())),
        ..options
    };

    let ran = crate::check::check(&nix, &options).unwrap();
    assert_eq!(states(&ran), [("unit".into(), State::Succeeded)], "{ran:#?}");
    let why = ran.outcomes[0].record.output["observed"]["not_observed"]
        .as_str()
        .unwrap();
    assert!(
        why.starts_with("the machine's collector: it cannot watch") && why.contains("could not be reached"),
        "{why}"
    );

    // One that answers. It stands for the kernel too: it writes what it is told of, which
    // here is what the run does, found in the run's folder.
    fs::remove_file(&process).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let runs = state.path().canonicalize().unwrap().join("runs");
    let collector = std::thread::spawn(move || {
        let (mut asker, _) = listener.accept().unwrap();
        let mut said = vec![];
        while !said.ends_with(b"\0\0") {
            let mut some = [0u8; 4096];
            let count = asker.read(&mut some).unwrap();
            assert!(count > 0, "the run closed before it had asked");
            said.extend(&some[..count]);
        }
        let words: Vec<String> = said
            .split(|byte| *byte == 0)
            .map(|word| String::from_utf8(word.to_vec()).unwrap())
            .take_while(|word| !word.is_empty())
            .collect();
        let root = words[1].clone();
        let mut write = |line: serde_json::Value| asker.write_all(format!("{line}\n").as_bytes());
        write(
            serde_json::json!({"kind":"observer","name":"provable-collector","version":"7","ready":true,
            "covers":["fork","open","usage"],"follows":["descendants"],
            "usage":{"every_ms":60000,"energy":"none"}}),
        )
        .unwrap();
        let pid: i64 = root.parse().unwrap();
        // The newest file of a name in any run's folder, once there is one.
        let found = |name: &str| {
            let began = std::time::Instant::now();
            loop {
                let file = fs::read_dir(&runs)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|run| run.path().join(name))
                    .find(|file| file.exists());
                match file {
                    Some(file) => break file,
                    None if began.elapsed().as_secs() > 20 => panic!("no {name} in 20 s"),
                    None => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
        };
        let probe = found(&provable_observation::observer::probe_name());
        write(serde_json::json!({"kind":"open","at_ms":provable_observe::now_ms(),"pid":pid,"path":probe,"mode":"r"}))
            .unwrap();
        let leader: i64 = loop {
            let said = fs::read_to_string(&process).unwrap_or_default();
            match said.trim().parse() {
                Ok(leader) => break leader,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        let now = provable_observe::now_ms();
        write(serde_json::json!({"kind":"fork","at_ms":now,"pid":leader,"ppid":pid})).unwrap();
        write(serde_json::json!({"kind":"open","at_ms":now,"pid":leader,"path":"/etc/hosts","mode":"r"})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        write(serde_json::json!({"kind":"mark","at_ms":provable_observe::now_ms()})).unwrap();
        // The step has ended, and the run asks what was used up to then: it is told.
        let mut asks = [0u8; 1];
        asker.read_exact(&mut asks).unwrap();
        assert_eq!(asks, [provable_observe::ask::COUNT]);
        let used = serde_json::json!({"kind":"usage","at_ms":provable_observe::now_ms(),"over_ms":1200,
            "cpu_us":300_000,"machine_cpu_us":900_000,"pids":[[leader,250_000],[pid,50_000]]});
        asker.write_all(format!("{used}\n").as_bytes()).unwrap();
        // The lease: nothing more is said by the run, and then its side closes.
        let mut rest = vec![];
        asker.read_to_end(&mut rest).unwrap();
        asker
            .write_all(b"{\"kind\":\"observed\",\"ended\":\"lease\",\"events\":3}\n")
            .unwrap();
        (words, rest)
    });
    let ran = crate::check::check(&nix, &options).unwrap();
    let (words, rest) = collector.join().unwrap();
    assert_eq!(words[..2], ["observe+usage".to_owned(), std::process::id().to_string()]);
    assert!(
        words[2..]
            .iter()
            .any(|folder| folder.contains(&format!("provable-{}", ran.run))),
        "{words:?}"
    );
    assert!(rest.is_empty(), "a run this short renews nothing");
    let seen: provable_steps::output::Observed =
        serde_json::from_value(ran.outcomes[0].record.output["observed"].clone()).unwrap();
    assert_eq!(
        (
            seen.observer.as_str(),
            seen.version.as_str(),
            seen.processes,
            seen.opens
        ),
        ("provable-collector", "7", 1, 1),
        "{seen:?}"
    );
    // The step's part of what was counted. This machine counts no energy and its collector
    // no bytes, and none is said: not that there were none.
    let used = seen.used.unwrap();
    assert_eq!((used.received_bytes, used.sent_bytes), (None, None));
    assert_eq!((used.cpu_seconds, used.energy_joules, used.whole), (0.25, None, true));
    assert_eq!(seen.paths, [("/etc/hosts".to_owned(), "r".to_owned())]);
    let said = fs::read_to_string(ran.run_dir.join("observed.jsonl")).unwrap();
    assert!(said.lines().last().unwrap().contains(r#""ended":"lease""#), "{said}");
}

/// Steps run beside one another under an observer that follows by descent, and each says what
/// its own command's processes did, however what the observer writes of them is mixed.
#[test]
fn steps_beside_one_another_are_each_observed_for_what_they_did_themselves() {
    use serde_json::json;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let there = store.path().canonicalize().unwrap();
    let file = |name: &str| there.join(name).display().to_string();
    // Each says which process it is, and ends only once the other runs and both were seen.
    let step = |name: &str, other: &str| {
        let steps = [
            format!("write {} $PID", file(&format!("{name}.part"))),
            format!("link {} {}", file(&format!("{name}.part")), file(name)),
            format!("await {}", file(other)),
            format!("await {}", file("seen")),
        ];
        let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
        let tool = acts(store.path(), &format!("{name}-tool"), &steps);
        // A host check's command is started as it is, with no program between.
        Spec {
            host: true,
            ..spec(name, &tool, &src)
        }
    };
    let nix = FakeNix::new(store.path(), vec![step("one", "two"), step("two", "one")]);
    let state = tempfile::tempdir().unwrap();
    let options = Options {
        jobs: 2,
        ..plain_options(state.path())
    };
    let folder = tempfile::Builder::new().prefix("s").tempdir().unwrap();
    let socket = socket_in(folder.path());
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let runs = state.path().canonicalize().unwrap().join("runs");
    let (one, two, seen) = (there.join("one"), there.join("two"), there.join("seen"));
    let collector = std::thread::spawn(move || {
        let (mut asker, _) = listener.accept().unwrap();
        let mut said = vec![];
        while !said.ends_with(b"\0\0") {
            let mut some = [0u8; 4096];
            let count = asker.read(&mut some).unwrap();
            said.extend(&some[..count]);
        }
        let mut write = |line: serde_json::Value| asker.write_all(format!("{line}\n").as_bytes()).unwrap();
        let until = |there: &dyn Fn() -> Option<PathBuf>| {
            let began = Instant::now();
            loop {
                if let Some(path) = there() {
                    return path;
                }
                assert!(began.elapsed() < Duration::from_secs(60), "it never came");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let now = provable_observe::now_ms;
        let root = std::process::id();
        write(json!({"kind":"observer","name":"fake","version":"1","ready":true,
            "covers":["fork","open"],"follows":["descendants"]}));
        let probe = until(&|| {
            let mut runs = fs::read_dir(&runs).into_iter().flatten().flatten();
            runs.find_map(|run| {
                let probe = run.path().join(provable_observation::observer::probe_name());
                probe.exists().then_some(probe)
            })
        });
        write(json!({"kind":"open","at_ms":now(),"pid":root,"path":probe,"mode":"r"}));
        let pid = |file: &PathBuf| -> i64 {
            until(&|| file.exists().then(|| file.clone()));
            fs::read_to_string(file).unwrap().trim().parse().unwrap()
        };
        let (one, two) = (pid(&one), pid(&two));
        // A child of each is started while the other runs, and provable starts a program of
        // its own, which is neither's.
        write(json!({"kind":"fork","at_ms":now(),"pid":one,"ppid":root}));
        write(json!({"kind":"fork","at_ms":now(),"pid":two,"ppid":root}));
        write(json!({"kind":"fork","at_ms":now(),"pid":900_002,"ppid":two}));
        write(json!({"kind":"fork","at_ms":now(),"pid":900_001,"ppid":one}));
        write(json!({"kind":"fork","at_ms":now(),"pid":900_003,"ppid":root}));
        for (pid, path) in [(two, "/etc/two"), (900_001, "/etc/ones_child"), (one, "/etc/one")] {
            write(json!({"kind":"open","at_ms":now(),"pid":pid,"path":path,"mode":"r"}));
        }
        write(json!({"kind":"open","at_ms":now(),"pid":900_002,"path":"/etc/twos_child","mode":"r"}));
        write(json!({"kind":"open","at_ms":now(),"pid":900_003,"path":"/etc/provables","mode":"r"}));
        fs::write(seen, "").unwrap();
        // Marks until the run lets go, so that each step finds something later than its end.
        asker.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        loop {
            let mut some = [0u8; 64];
            if matches!(asker.read(&mut some), Ok(0)) {
                break;
            }
            let mark = json!({"kind":"mark","at_ms":now()});
            asker.write_all(format!("{mark}\n").as_bytes()).unwrap();
        }
        asker
            .write_all(b"{\"kind\":\"observed\",\"ended\":\"lease\"}\n")
            .unwrap();
    });
    let options = Options {
        observer: Some(Asked::Collector(socket)),
        ..options
    };
    let ran = crate::check::check(&nix, &options).unwrap();
    collector.join().unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let paths = |name: &str| {
        let outcome = ran.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        let seen: provable_steps::output::Observed =
            serde_json::from_value(outcome.record.output["observed"].clone()).unwrap();
        assert_eq!(seen.processes, 2, "{name}: {seen:?}");
        seen.paths.into_iter().map(|(path, _)| path).collect::<Vec<_>>()
    };
    assert_eq!(paths("one"), ["/etc/one", "/etc/ones_child"]);
    assert_eq!(paths("two"), ["/etc/two", "/etc/twos_child"]);
}

/// Over any lines an observer might write: reading them never panics, nothing is
/// listed that is under a folder of the step's own, no more paths are listed than the
/// limit, and the count by folder is the count of opens outside.
#[test]
fn whatever_an_observer_writes_is_read_and_nothing_of_the_steps_own_is_listed() {
    use proptest::prelude::*;
    use provable_observation::observer::{Commanded, Line, PATH_LIMIT, Places, UNPLACED_LIMIT, attributed};
    let pid = || 1i64..6;
    let path = || {
        prop_oneof![
            "/own/[a-c]{1,2}",
            "/dev/[a-c]{1,2}",
            "/[a-c]{1,2}/[a-c]{1,2}/[a-z]{1,3}",
            Just("/".to_owned()),
            Just(String::new()),
        ]
    };
    let line = prop_oneof![
        (0i64..100, pid(), pid(), any::<bool>()).prop_map(|(at_ms, pid, ppid, adopted)| Ok(Line::Fork {
            at_ms,
            pid,
            ppid,
            adopted: adopted.then(|| "program under /own".to_owned())
        })),
        (0i64..100, pid(), path(), "[rwx]{0,2}", any::<bool>(), any::<bool>()).prop_map(
            |(at_ms, pid, path, mode, ok, resolved)| Ok(Line::Open {
                at_ms,
                pid,
                path,
                mode,
                ok,
                resolved,
                as_asked: !ok && resolved,
            })
        ),
        (0i64..100, pid(), path(), any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(at_ms, pid, path, ok, resolved, as_asked)| Ok(Line::Look {
                at_ms,
                pid,
                path,
                ok,
                resolved,
                as_asked,
            })
        ),
        (0i64..100).prop_map(|at_ms| Ok(Line::Mark { at_ms })),
        (0i64..100, proptest::option::of(0i64..100)).prop_map(|(at_ms, from_ms)| Ok(Line::Lost { at_ms, from_ms })),
        Just(Err(())),
    ];
    crate::properties::holds(
        &(
            prop::collection::vec(line, 0..400),
            proptest::option::of(1i64..6),
            0i64..100,
            0i64..100,
            0usize..12,
        ),
        |(lines, leader, from, to, proven)| {
            let ran = Commanded {
                place: 0,
                leader,
                started_ms: from,
                ended_ms: to,
            };
            let places = Places {
                own: &[PathBuf::from("/own")],
                system: &["/a"],
                not_system: &["/a/b"],
                hidden: None,
            };
            let observed = attributed(&lines, 1, &ran, &places, proven, None).0;
            let of_system = observed.system.as_ref().map_or(0, |system| system.opens);
            prop_assert!(observed.outside.values().sum::<usize>() + of_system <= observed.opens);
            prop_assert!(
                observed
                    .paths
                    .iter()
                    .all(|(path, _)| !path.starts_with("/a/") || path.starts_with("/a/b"))
            );
            prop_assert!(observed.paths.len() <= PATH_LIMIT);
            prop_assert!(observed.longer <= observed.opens);
            prop_assert!(observed.unplaced.len() <= UNPLACED_LIMIT);
            prop_assert!(observed.unplaced.iter().map(|kind| kind.opens).sum::<usize>() <= observed.unresolved);
            prop_assert!(observed.unplaced.windows(2).all(|pair| pair[0].opens >= pair[1].opens));
            prop_assert!(
                observed
                    .paths
                    .iter()
                    .all(|(path, _)| !path.starts_with("/own/") && !path.starts_with("/dev/"))
            );
            prop_assert!(observed.outside.values().sum::<usize>() <= observed.opens);
            prop_assert_eq!(observed.unread, lines.iter().filter(|line| line.is_err()).count());
            Ok(())
        },
    );
}

/// `provable mark`: a marker made for a person to plant is printed once and written down by
/// its hash; one planted in a file is found there by a scan, which says where this machine
/// wrote down that it was planted and ends with 1; a file with none ends with 0.
#[test]
fn provable_mark_makes_plants_lists_and_scans() {
    let folder = tempfile::tempdir().unwrap();
    let marks = folder.path().join("marks");
    let provable = built_binary("provable");
    let run = |arguments: &[&str]| {
        let output = std::process::Command::new(&provable)
            .arg("mark")
            .args(arguments)
            .args(["--marks", marks.to_str().unwrap()])
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let (status, marker, said) = run(&["new", "--planted", "a variable of the shell"]);
    assert_eq!(status, Some(0), "{said}");
    let marker = marker.trim();
    assert_eq!(
        provable_observation::marks::find(marker.as_bytes()).len(),
        1,
        "{marker}"
    );
    assert!(
        said.contains("a variable of the shell") && !said.contains(marker),
        "{said}"
    );

    let file = folder.path().join("token");
    let (status, _, said) = run(&["plant", file.to_str().unwrap()]);
    assert_eq!(status, Some(0), "{said}");
    let (status, listed, _) = run(&["list"]);
    assert_eq!(status, Some(0));
    assert!(
        listed.contains("a variable of the shell") && listed.contains("; in place"),
        "{listed}"
    );
    assert!(!listed.contains(marker), "{listed}");

    // A log that holds the first marker, and one that holds none.
    let (log, quiet) = (folder.path().join("a.log"), folder.path().join("b.log"));
    fs::write(&log, format!("start\nKEY={marker}\n")).unwrap();
    fs::write(&quiet, "start\n").unwrap();
    let (status, found, _) = run(&["scan", log.to_str().unwrap(), quiet.to_str().unwrap()]);
    assert_eq!(status, Some(1), "{found}");
    let found: serde_json::Value = serde_json::from_str(&found).unwrap();
    assert_eq!(found["seen"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found["seen"][0]["line"], 2, "{found}");
    assert_eq!(found["seen"][0]["planted"], "a variable of the shell", "{found}");
    assert!(!found.to_string().contains(marker), "{found}");
    assert_eq!(run(&["scan", quiet.to_str().unwrap()]).0, Some(0));
    // A file that is not there is said, not scanned as empty.
    let (status, _, said) = run(&["scan", folder.path().join("absent").to_str().unwrap()]);
    assert!(status == Some(2) && said.contains("is not a file"), "{said}");
}

/// A reused step says so. Nothing ran in its run, and a reader is told that at once and
/// where the evidence is: the step writes one event naming the run that made its pass, a
/// sample of it wakes on that event whatever it asked for and offers that run's events as
/// that run's, and a report declines to score it, since there was nothing to watch.
#[test]
fn a_reused_step_says_so_and_where_its_evidence_is() {
    use provable_observation::sample::{Asked, Selector, first_line, report, sample};
    use serde_json::json;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(store.path(), "tool", &["say done"]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tool, &src)]);
    let options = plain_options(state.path());
    let ran = check(&nix, &options).unwrap();
    assert_eq!(states(&ran), [("unit".into(), State::Succeeded)]);
    let again = check(&nix, &options).unwrap();
    assert_eq!(states(&again), [("unit".into(), State::Reused)]);

    // The reused step's events: that it was reused and from which run, and its end. It has
    // no log, since no command ran to write one.
    let events = provable_observation::sample::events(&crate::events::file(&again.run_dir, "unit")).unwrap();
    let kinds: Vec<_> = events
        .iter()
        .map(|event| event.value.as_ref().unwrap()["kind"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["reused", "step"], "{events:?}");
    let said = events[0].value.as_ref().unwrap();
    assert_eq!(said["run"], ran.run.as_str());
    assert!(said["pass"].as_str().unwrap().starts_with("passes/"), "{said}");
    assert_eq!(events[1].value.as_ref().unwrap()["state"], "Reused");
    assert!(!again.run_dir.join("logs/unit.log").exists(), "nothing ran here");

    // A sample of the newest run, waiting for a kind the step will never say: it wakes at
    // once on the step's word, says what the step is first, and offers the other run's
    // events as that run's.
    let asked = |kind: Option<&str>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run: None,
        selector: Selector {
            kind: kind.map(str::to_owned),
            after: 0,
            lines: 5,
            wait,
        },
    };
    let began = std::time::Instant::now();
    let found = sample(&asked(Some("never"), Some(30))).unwrap();
    assert!(
        began.elapsed() < std::time::Duration::from_secs(10),
        "it waited on a step that will say nothing"
    );
    assert_eq!(found["run"], again.run.as_str());
    assert_eq!(
        (&found["step"], &found["woke"], &found["running"]),
        (&json!("reused"), &json!("reused"), &json!(false))
    );
    assert_eq!(found["reused"]["run"], ran.run.as_str());
    let theirs = found["reused"]["events"].as_array().unwrap();
    assert!(
        theirs
            .iter()
            .any(|event| event["from_run"] == ran.run.as_str() && event["event"]["phase"] == "started"),
        "{found:#}"
    );
    assert!(
        found["events"].as_array().unwrap().is_empty(),
        "this run said nothing of that kind"
    );
    let line = first_line(&found);
    assert!(
        line.starts_with(&format!(
            "provable sample: unit in run {}: reused: nothing ran in this run",
            again.run
        )) && line.contains(&ran.run),
        "{line}"
    );

    // The run that ran is told as that: ended, with its own events.
    let theirs = sample(&Asked {
        run: Some(ran.run.clone()),
        ..asked(Some("step"), None)
    })
    .unwrap();
    assert_eq!(
        (&theirs["step"], &theirs["reused"]),
        (&json!("ended"), &serde_json::Value::Null)
    );
    assert_eq!(theirs["events"][0]["event"]["phase"], "started");
    assert_eq!(theirs["tail"].as_array().unwrap().last().unwrap(), "done");
    assert!(
        first_line(&theirs).contains(": ended (Succeeded); used "),
        "{}",
        first_line(&theirs)
    );

    // A report of the reused step scores nothing and says why; of the run that ran, it scores.
    let unscored = report(state.path(), "unit", None).unwrap();
    assert_eq!(unscored["scored"], false);
    let why = unscored["why"].as_str().unwrap();
    assert!(
        why.starts_with(&format!("nothing ran in this run; reused from run {} at ", ran.run)),
        "{why}"
    );
    assert!(
        unscored.get("recall").is_none() && unscored.get("precision").is_none(),
        "{unscored:#}"
    );
    assert_eq!(unscored["samples"], 1);
    let scored = report(state.path(), "unit", Some(&ran.run)).unwrap();
    assert_eq!(scored["scored"], true);
    // Its start and its end, both seen, each with how long it waited to be.
    assert_eq!(scored["recall"]["seen"], 2, "{scored:#}");
    assert!(scored["staleness_ms_max"].as_i64() >= Some(0), "{scored:#}");
}

/// A check's command says what changes while it runs on the channel it is given, and what
/// it sends is recorded among the step's events with when it happened and where in the
/// command's output it fell, exactly: the sender says how much it had printed. Nothing the
/// command prints is an event.
#[test]
fn a_command_sends_events_on_its_channel_and_they_are_placed_in_its_output() {
    use provable_observation::sample::{Asked, Selector, sample};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(
        store.path(),
        "tool",
        &[
            "say before",
            "event progress done:=3 of:=10",
            r#"say provable-event: {"kind": "progress", "done": 9}"#,
            "event phase name=linking",
            "say after",
        ],
    );
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tool, &src)]);
    let ran = check(&nix, &plain_options(state.path())).unwrap();
    assert_eq!(states(&ran), [("unit".into(), State::Succeeded)], "{ran:#?}");
    let log = fs::read_to_string(ran.run_dir.join("logs/unit.log")).unwrap();
    let events = provable_observation::sample::events(&crate::events::file(&ran.run_dir, "unit")).unwrap();
    let told: Vec<(&str, String)> = events
        .iter()
        .map(|event| {
            let value = event.value.as_ref().unwrap();
            let what = value["phase"].as_str().or(value["name"].as_str()).unwrap_or("");
            (event.by.as_str(), format!("{} {what}", value["kind"].as_str().unwrap()))
        })
        .collect();
    assert_eq!(
        told,
        [
            ("provable", "step started".to_owned()),
            ("command", "progress ".to_owned()),
            ("command", "phase linking".to_owned()),
            ("provable", "step ended".to_owned()),
        ],
        "{events:#?}"
    );
    // Typed as sent: numbers are numbers, text is text.
    assert_eq!(
        events[1].value.as_ref().unwrap(),
        &serde_json::json!({ "kind": "progress", "done": 3, "of": 10 })
    );
    // Each is where it fell in the output: after "before", and after the line that only
    // looks like an event, which is output and nothing more.
    let upto = |text: &str| (log.find(text).unwrap() + text.len()) as u64;
    assert_eq!(events[1].log_bytes, upto("before\n"), "{log}");
    assert_eq!(events[2].log_bytes, upto("\"done\": 9}\n"), "{log}");
    assert_eq!(events[3].log_bytes, log.len() as u64);
    assert!(log.ends_with("after\n") && !log.contains("linking"), "{log}");
    // And in time: each no earlier than the one before.
    assert!(events.windows(2).all(|pair| pair[0].at <= pair[1].at), "{events:#?}");

    // What the run measured of itself for a later wait: how long its command went between
    // one event and the next, since it sent some.
    let normal = provable_observation::sample::history(state.path(), "unit", "another-run");
    assert_eq!(normal.runs, 1);
    assert!(
        normal
            .longest_event_gap_seconds
            .is_some_and(|gap| (0.0..5.0).contains(&gap)),
        "{normal:?}"
    );

    // A sample asks for a kind and is given the command's own event of it.
    let found = sample(&Asked {
        state: state.path().into(),
        check: "unit".into(),
        run: None,
        selector: Selector {
            kind: Some("progress".into()),
            after: 0,
            lines: 0,
            wait: None,
        },
    })
    .unwrap();
    assert_eq!(found["events"].as_array().unwrap().len(), 1, "{found:#}");
    assert_eq!(
        (&found["events"][0]["by"], &found["events"][0]["event"]["done"]),
        (&serde_json::json!("command"), &serde_json::json!(3))
    );
}

/// When a step's silence is worth a look comes from what its recorded runs make normal: it
/// is overdue past half again its longest run and a little, quiet past twice its longest
/// silence and no less than a floor, each doubled for every earlier wake of the step; and
/// with no recorded run there is nothing to compare with, which is said.
#[test]
fn a_steps_silence_is_judged_by_its_recorded_runs() {
    use provable_observation::sample::{History, Silence, due, thresholds};
    use std::time::Duration;
    let seconds = Duration::from_secs_f64;
    // A step that has run for `elapsed`, printed nothing for `quiet`, and sent no event for
    // `eventless`.
    let silent = |elapsed: f64, quiet: f64, eventless: f64| Silence {
        elapsed: Some(seconds(elapsed)),
        quiet: Some(seconds(quiet)),
        eventless: Some(seconds(eventless)),
    };
    let none = History::default();
    let after = thresholds(&none, 0);
    assert!(
        after.overdue.is_none()
            && after.quiet.is_none()
            && after.eventless.is_none()
            && after.from.starts_with("none: no recorded run"),
        "{after:?}"
    );
    assert_eq!(due(&none, 0, &silent(9000.0, 9000.0, 9000.0)), None);

    let normal = History {
        runs: 3,
        longest_seconds: Some(60.0),
        longest_quiet_seconds: Some(20.0),
        longest_event_gap_seconds: Some(15.0),
        // Two tests it said the result of: one quick, one that takes a while.
        tests: [("app::quick".to_owned(), (3, 0.4)), ("app::slow".to_owned(), (3, 14.0))].into(),
    };
    // One test of a running step, past twice the longest it ever took (and no less than the
    // floor), is said by name, long before the step itself is overdue. One never seen
    // before has nothing to be compared with.
    let running = |tests: &[(&str, f64)]| -> Vec<(String, Duration)> {
        tests
            .iter()
            .map(|(test, ran)| (test.to_string(), seconds(*ran)))
            .collect()
    };
    use provable_observation::sample::test_overdue;
    assert_eq!(
        test_overdue(&normal, 0, &running(&[("app::quick", 9.0), ("app::slow", 27.0)])),
        None
    );
    assert_eq!(test_overdue(&normal, 0, &running(&[("app::new", 9000.0)])), None);
    let wake = test_overdue(&normal, 0, &running(&[("app::quick", 11.0), ("app::slow", 20.0)])).unwrap();
    assert_eq!(
        (
            wake.reason.as_str(),
            wake.test.as_deref(),
            wake.observed_ms,
            wake.threshold_ms
        ),
        ("test_overdue", Some("app::quick"), 11_000, 10_000)
    );
    assert!(
        wake.from.contains("app::quick has run 11.0 s")
            && wake.from.contains("3 recorded runs")
            && wake.from.contains("0.4 s"),
        "{}",
        wake.from
    );
    // Of two past theirs, the one furthest past; and doubled for a reader woken before.
    let wake = test_overdue(&normal, 0, &running(&[("app::quick", 11.0), ("app::slow", 60.0)])).unwrap();
    assert_eq!((wake.test.as_deref(), wake.threshold_ms), (Some("app::slow"), 28_000));
    assert_eq!(
        test_overdue(&normal, 1, &running(&[("app::quick", 19.0), ("app::slow", 55.0)])),
        None
    );
    let after = thresholds(&normal, 0);
    assert_eq!(
        (after.overdue, after.quiet, after.eventless),
        (Some(seconds(95.0)), Some(seconds(40.0)), Some(seconds(30.0)))
    );
    assert!(
        ["3 recorded runs", "60.0 s", "20.0 s", "15.0 s"]
            .iter()
            .all(|said| after.from.contains(said)),
        "{}",
        after.from
    );
    // Inside what is normal: no wake. Past any: a wake that says which, and by how much.
    assert_eq!(due(&normal, 0, &silent(94.0, 39.0, 29.0)), None);
    let wake = due(&normal, 0, &silent(50.0, 41.0, 1.0)).unwrap();
    assert_eq!(
        (wake.reason.as_str(), wake.observed_ms, wake.threshold_ms),
        ("quiet", 41_000, 40_000)
    );
    let wake = due(&normal, 0, &silent(96.0, 1.0, 1.0)).unwrap();
    assert_eq!((wake.reason.as_str(), wake.threshold_ms), ("overdue", 95_000));
    // A command that prints all the while and has sent no event for longer than it ever
    // went between two: it is busy saying that nothing has changed.
    let wake = due(&normal, 0, &silent(50.0, 0.5, 31.0)).unwrap();
    assert_eq!(
        (wake.reason.as_str(), wake.observed_ms, wake.threshold_ms),
        ("eventless", 31_000, 30_000)
    );
    // A reader that was woken and went back to waiting is woken next at twice as long.
    assert_eq!(due(&normal, 1, &silent(96.0, 41.0, 31.0)), None);
    let after = thresholds(&normal, 1);
    assert_eq!(
        (after.overdue, after.quiet, after.eventless),
        (Some(seconds(190.0)), Some(seconds(80.0)), Some(seconds(60.0)))
    );
    assert!(after.from.contains("doubled 1 times"), "{}", after.from);
    // A command that was always chatty is not looked at for a pause under the floor, and one
    // whose silences were never measured, or that never sent an event, is judged by the rest.
    let chatty = History {
        longest_quiet_seconds: Some(0.3),
        longest_event_gap_seconds: Some(0.2),
        ..normal.clone()
    };
    let after = thresholds(&chatty, 0);
    assert_eq!(
        (after.quiet, after.eventless),
        (Some(seconds(10.0)), Some(seconds(10.0)))
    );
    let unmeasured = History {
        longest_quiet_seconds: None,
        longest_event_gap_seconds: None,
        ..normal
    };
    assert_eq!(due(&unmeasured, 0, &silent(10.0, 9000.0, 9000.0)), None);
}

/// A test that hangs is said by name. A step's command says when each test starts and
/// ends; one that started and has not ended is running, and a sample says which and for how
/// long. A wait ends when one has run past twice the longest it ever took, naming it, well
/// before the step is overdue. And a step stopped with a test still running says which
/// never finished, in its cause and to whoever reads it after.
#[test]
fn a_test_that_hangs_is_named_while_it_runs_and_after() {
    use provable_observation::sample::{Asked, Selector, first_line, history, sample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Two tests, as a test runner's relay says them: one quick, one that takes four
    // seconds, and hangs when a file its key does not hold is there.
    let hang = store.path().join("hang");
    let tool = acts(
        store.path(),
        "tool",
        &[
            "event test_started name=app::quick",
            "event test name=app::quick outcome=passed seconds:=0.1",
            "event test_started name=app::slow",
            "sleep 4",
            "say still here",
            &format!("file {} absent || sleep 120", hang.display()),
            "event test name=app::slow outcome=passed seconds:=4",
        ],
    );
    let run = |stop: Arc<AtomicBool>| {
        let (store, state, tool, src) = (
            store.path().to_path_buf(),
            state.path().to_path_buf(),
            tool.clone(),
            src.clone(),
        );
        std::thread::spawn(move || {
            let nix = FakeNix::new(&store, vec![spec("unit", &tool, &src)]);
            let options = Options {
                interrupted: stop,
                recheck: true,
                ..plain_options(&state)
            };
            let report = check(&nix, &options).unwrap();
            (report.run.clone(), report.outcomes.into_iter().next().unwrap().record)
        })
    };
    let asked = |run: Option<String>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run,
        selector: Selector {
            kind: Some("never".into()),
            after: 0,
            lines: 5,
            wait,
        },
    };

    // It passes: what each test took is what the next run's are compared with.
    let (_, record) = run(Default::default()).join().unwrap();
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    let normal = history(state.path(), "unit", "another-run");
    assert_eq!(
        normal.tests,
        [("app::quick".to_owned(), (1, 0.1)), ("app::slow".to_owned(), (1, 4.0))].into()
    );

    // It hangs in the slow test. A wait of two minutes ends on that test, by name, when it
    // has run past twice its four seconds and the floor, before the step is overdue.
    fs::write(&hang, "").unwrap();
    let runs = || fs::read_dir(state.path().join("runs")).unwrap().count();
    let before = runs();
    let stop = Arc::new(AtomicBool::new(false));
    let hung = run(stop.clone());
    let began = Instant::now();
    while runs() == before || !sample(&asked(None, None)).is_ok_and(|found| found["step"] == "running") {
        assert!(began.elapsed() < Duration::from_secs(30), "the run never began");
        std::thread::sleep(Duration::from_millis(50));
    }
    let found = sample(&asked(None, Some(120))).unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "it waited out a test that hung"
    );
    assert_eq!(found["woke"], "silence", "{found:#}");
    let wake = &found["wake"];
    assert_eq!(
        (&wake["reason"], &wake["test"]),
        (&serde_json::json!("test_overdue"), &serde_json::json!("app::slow")),
        "{found:#}"
    );
    assert!(
        wake["from"]
            .as_str()
            .unwrap()
            .contains("the longest it took in the 1 recorded runs"),
        "{wake}"
    );
    // What is running, and for how long: the one test, the other having ended.
    let tests = &found["tests"];
    assert_eq!(
        (&tests["ended"], &tests["failed"]),
        (&serde_json::json!(1), &serde_json::json!([]))
    );
    assert_eq!(tests["running"][0]["name"], "app::slow");
    assert!(tests["running"][0]["running_ms"].as_u64() >= Some(10_000), "{tests}");
    let line = first_line(&found);
    assert!(
        line.contains("running; 1 tests running, the longest app::slow for "),
        "{line}"
    );

    // Stopped with it still running: the step's cause names the test that never finished,
    // and so does a reader of it afterwards.
    stop.store(true, Ordering::SeqCst);
    let (stopped, record) = hung.join().unwrap();
    assert_ne!(record.state, State::Succeeded);
    let cause = record.cause.as_ref().unwrap();
    assert!(
        cause.summary.contains("1 tests did not finish: app::slow"),
        "{}",
        cause.summary
    );
    assert_eq!(
        cause.details["tests"],
        serde_json::json!({ "failed": [], "unfinished": ["app::slow"] })
    );
    let after = sample(&asked(Some(stopped), None)).unwrap();
    assert_eq!(after["tests"]["unfinished"], serde_json::json!(["app::slow"]));
    assert!(
        first_line(&after).contains("; 1 tests did not finish: app::slow; used "),
        "{}",
        first_line(&after)
    );
}

/// A wait on a running step ends early when the step has run longer than its recorded runs
/// make normal: the reader is woken to look while a slow step and a stuck one still look
/// alike, and is told the threshold and where it came from. The wake is recorded, and the
/// report judges it by what became of the step: found, when the step did not pass; early,
/// when it was only slow. A step with no recorded run to compare with waits as before, and
/// says so.
#[test]
fn a_wait_ends_when_a_step_is_silent_past_what_its_runs_make_normal() {
    use provable_observation::sample::{Asked, Selector, history, report, sample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // What the command does is told by files its key does not hold: nothing, a hang, or a
    // run slower than any before it that still passes.
    let (hang, slow) = (store.path().join("hang"), store.path().join("slow"));
    let tool = acts(
        store.path(),
        "tool",
        &[
            "say working",
            &format!("file {} absent || sleep 120", hang.display()),
            &format!("file {} absent || sleep 8", slow.display()),
        ],
    );
    let stop = Arc::new(AtomicBool::new(false));
    // A run of the check, from its own thread, though it has a pass: its report's run.
    let run = |stop: Arc<AtomicBool>| {
        let (store, state, tool, src) = (
            store.path().to_path_buf(),
            state.path().to_path_buf(),
            tool.clone(),
            src.clone(),
        );
        std::thread::spawn(move || {
            let nix = FakeNix::new(&store, vec![spec("unit", &tool, &src)]);
            let options = Options {
                interrupted: stop,
                recheck: true,
                ..plain_options(&state)
            };
            let report = check(&nix, &options).unwrap();
            (report.run.clone(), report.outcomes[0].record.state)
        })
    };
    let runs = || {
        fs::read_dir(state.path().join("runs"))
            .map(|runs| runs.count())
            .unwrap_or(0)
    };
    let asked = |run: Option<String>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run,
        selector: Selector {
            kind: Some("never".into()),
            after: 0,
            lines: 5,
            wait,
        },
    };
    // Its next run has begun: a sample without a run would otherwise read the one before.
    let begun = |before: usize| {
        let began = Instant::now();
        while runs() == before || !sample(&asked(None, None)).is_ok_and(|found| found["step"] == "running") {
            assert!(began.elapsed() < Duration::from_secs(30), "the run never began");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // The first run: nothing to compare with. A wait says so, and ends on the step's end.
    let (first, state_of_first) = run(stop.clone()).join().unwrap();
    assert_eq!(state_of_first, State::Succeeded);
    let found = sample(&asked(Some(first.clone()), Some(1))).unwrap();
    assert_eq!(found["woke"], "end");
    assert!(
        found["policy"].as_str().unwrap().starts_with("none: no recorded run"),
        "{found:#}"
    );
    // What it measured of itself is what the next run is compared with.
    let normal = history(state.path(), "unit", "another-run");
    assert_eq!(normal.runs, 1);
    let longest = normal.longest_seconds.unwrap();
    assert!(
        longest < 5.0 && normal.longest_quiet_seconds.is_some_and(|quiet| quiet <= longest + 1.0),
        "{normal:?}"
    );

    // It hangs: a wait of two minutes ends in seconds, on the silence, saying by how much
    // and from what.
    fs::write(&hang, "").unwrap();
    let before = runs();
    let hung = run(stop.clone());
    begun(before);
    let began = Instant::now();
    let found = sample(&asked(None, Some(120))).unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "it waited out a step that hung"
    );
    assert_eq!(
        (&found["woke"], &found["step"]),
        (&serde_json::json!("silence"), &serde_json::json!("running"))
    );
    let wake = &found["wake"];
    assert_eq!(wake["reason"], "overdue");
    assert!(wake["observed_ms"].as_u64() > wake["threshold_ms"].as_u64(), "{wake}");
    assert!(
        wake["from"].as_str().unwrap().contains("1 recorded runs that passed"),
        "{wake}"
    );
    // Woken once, a reader that waits again is not woken at once: the threshold has doubled.
    let again = sample(&asked(None, Some(1))).unwrap();
    assert_eq!(again["woke"], "time", "{again:#}");
    assert!(
        again["policy"].as_str().unwrap().contains("doubled 1 times"),
        "{again:#}"
    );
    stop.store(true, Ordering::SeqCst);
    let (hung, state_of_hung) = hung.join().unwrap();
    assert_ne!(state_of_hung, State::Succeeded);
    // The report: the wake found a step that did not pass.
    let judged = report(state.path(), "unit", Some(&hung)).unwrap();
    let wakes = judged["wakes"].as_array().unwrap();
    assert_eq!(wakes.len(), 1, "{judged:#}");
    assert_eq!(
        (&wakes[0]["found"], &wakes[0]["reason"]),
        (&serde_json::json!(true), &serde_json::json!("overdue"))
    );
    assert!(
        wakes[0]["then"].as_str().unwrap().starts_with("the step ended "),
        "{judged:#}"
    );
    assert!(judged["precision"]["useful"].as_u64() >= Some(1), "{judged:#}");
    fs::remove_file(&hang).unwrap();

    // It is only slow, and passes: the wake was early, and the report says so.
    fs::write(&slow, "").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let before = runs();
    let slower = run(stop);
    begun(before);
    let found = sample(&asked(None, Some(120))).unwrap();
    assert_eq!(found["woke"], "silence", "{found:#}");
    let (slower, state_of_slower) = slower.join().unwrap();
    assert_eq!(state_of_slower, State::Succeeded);
    let judged = report(state.path(), "unit", Some(&slower)).unwrap();
    let wake = &judged["wakes"][0];
    assert_eq!(wake["found"], false, "{judged:#}");
    assert!(
        wake["then"]
            .as_str()
            .unwrap()
            .contains("slow, not stuck, and the threshold was early"),
        "{judged:#}"
    );
    // And the slow run is now part of what is normal: the next one is compared with it.
    assert!(history(state.path(), "unit", "another-run").longest_seconds.unwrap() >= 8.0);
}

/// What a step's command uses of the machine is read while it runs, by whoever samples it,
/// and is in its record once it has ended, where the costs of a repository's checks add it
/// up. A sample of a step that runs says it is so far, and of one that ended that it is all.
#[test]
fn what_a_step_uses_is_read_while_it_runs_and_kept_with_its_record() {
    use provable_observation::sample::{Asked, Selector, first_line, sample};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let release = store.path().join("release");
    let tool = acts(store.path(), "tool", &[&format!("await {}", release.display())]);
    let options = plain_options(state.path());
    let sampled = || {
        sample(&Asked {
            state: state.path().into(),
            check: "unit".into(),
            run: None,
            selector: Selector {
                kind: None,
                after: 0,
                lines: 0,
                wait: None,
            },
        })
    };
    let (during, report) = std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            let nix = FakeNix::new(store.path(), vec![spec("unit", &tool, &src)]);
            check(&nix, &options).unwrap()
        });
        let began = Instant::now();
        let during = loop {
            match sampled() {
                Ok(found) if !found["usage"].is_null() => break found,
                _ => assert!(
                    began.elapsed() < Duration::from_secs(20),
                    "nothing was read of the step"
                ),
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        fs::write(&release, "").unwrap();
        (during, running.join().unwrap())
    });
    assert_eq!(
        (&during["step"], &during["usage"]["whole"]),
        (&"running".into(), &false.into())
    );
    assert!(during["usage"]["memory_bytes"].as_u64().unwrap() > 0, "{during:#}");
    assert!(during["usage"]["seconds"].as_f64().unwrap() >= 1.0, "{during:#}");
    assert!(
        first_line(&during).contains("; so far used "),
        "{}",
        first_line(&during)
    );

    assert!(report.all_passed());
    let recorded = &report.outcomes[0].record.output["usage"];
    assert_eq!(recorded["whole"], true, "{recorded}");
    // With no observer asked, the step says how busy the machine was, and names what else ran.
    let activity: provable_steps::output::MachineActivity =
        serde_json::from_value(report.outcomes[0].record.output["machine_activity"].clone()).unwrap();
    assert!(
        activity.step_seconds >= 1.0 && activity.memory.is_some(),
        "{activity:?}"
    );
    let others = activity.other_programs.unwrap();
    assert!(!others.most.is_empty(), "{others:?}");
    let ended = sampled().unwrap();
    // As the record has it. (A number read back from text may differ in its last digit.)
    for field in ["memory_peak_bytes", "processes", "whole"] {
        assert_eq!(ended["usage"][field], recorded[field], "{ended:#}");
    }
    assert!(first_line(&ended).contains("; used "), "{}", first_line(&ended));
    // At least as much as was read on the way.
    let most = |found: &serde_json::Value| found["memory_peak_bytes"].as_u64().unwrap();
    assert!(most(recorded) >= most(&during["usage"]), "{recorded} {during:#}");
    let costs = provable_observation::costs::costs(state.path(), 10);
    assert_eq!(costs.checks[0].memory_peak_bytes, Some(most(recorded)));
    assert!(costs.checks[0].processor_seconds.is_some());
}

/// `provable show costs` says where the time of a repository's checks goes, from its records
/// alone: each check by what its command took in all, with how often a pass stood in for
/// it, and each test a command said the end of, the slowest first. A check's tests are
/// summed apart from its longest test. Of one check it says what each run cost.
#[test]
fn costs_say_which_checks_and_tests_the_time_is_in() {
    use provable_observation::costs::{costs, said};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let tree = |name: &str| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), name).unwrap();
        src
    };
    // A suite that says how each of its tests ended and how long it took, and a check that
    // says nothing of tests.
    let suite = acts(
        store.path(),
        "suite",
        &[
            "event test name=quick outcome=passed seconds:=0.5",
            "event test name=slow outcome=passed seconds:=4",
            "event test name=middling outcome=passed seconds:=1.5",
        ],
    );
    let lint = acts(store.path(), "lint", &[]);
    let nix = FakeNix::new(store.path(), vec![]);
    let options = plain_options(state.path());
    let run = |src: &Path| {
        *nix.specs.borrow_mut() = vec![spec("unit", &suite, src), spec("lint", &lint, src)];
        assert!(check(&nix, &options).unwrap().all_passed());
    };
    // Two runs of each, then a run in which passes stand in for both; `slow` takes longer
    // the second time.
    let (one, two) = (tree("one"), tree("two"));
    run(&one);
    fs::write(
        format!("{suite}.steps"),
        "event test name=quick outcome=passed seconds:=0.5\nevent test name=slow outcome=passed seconds:=6\n\
         event test name=middling outcome=passed seconds:=1.5",
    )
    .unwrap();
    run(&two);
    run(&two);

    let found = costs(state.path(), 50);
    assert_eq!(found.runs, 3);
    let unit = found.checks.iter().find(|c| c.check == "unit").unwrap();
    assert_eq!((unit.ran, unit.reused), (2, 1));
    let tests = unit.tests.as_ref().unwrap();
    // Six seconds of tests one run and eight the other; `slow` is five on the mean.
    assert_eq!(
        (
            tests.count,
            tests.seconds,
            tests.longest.as_str(),
            tests.longest_seconds
        ),
        (3.0, 7.0, "slow", 5.0)
    );
    let lint = found.checks.iter().find(|c| c.check == "lint").unwrap();
    assert_eq!((lint.ran, lint.reused), (2, 1));
    assert!(lint.tests.is_none());
    // The slowest first, each with the runs that ran it, its mean and its most.
    let listed: Vec<(&str, usize, f64, f64)> = found
        .tests
        .iter()
        .map(|t| (t.test.as_str(), t.ran, t.mean_seconds, t.max_seconds))
        .collect();
    assert_eq!(
        listed,
        [("slow", 2, 5.0, 6.0), ("middling", 2, 1.5, 1.5), ("quick", 2, 0.5, 0.5)]
    );
    assert!(found.tests.iter().all(|t| t.check == "unit"));
    // Only the newest runs asked for are read: the last ran nothing.
    let newest = costs(state.path(), 1);
    assert!(newest.runs == 1 && newest.checks.is_empty() && newest.tests.is_empty());
    let lines = said(&found, state.path());
    assert!(
        lines.iter().any(|l| l.contains("slow") && l.contains("ran 2")),
        "{lines:#?}"
    );
    assert!(
        said(&newest, state.path())
            .iter()
            .any(|l| l.contains("no check ran its command")),
    );
    // The document a program reads names the same.
    let json = serde_json::to_value(&found).unwrap();
    assert_eq!(json["schema"], "provable.costs.v1");
    assert_eq!(json["tests"][0]["test"], "slow");

    // Of one check, each run that ran it, the newest first, from its measurements, which
    // stand when its events are gone.
    for run in fs::read_dir(state.path().join("runs")).unwrap().flatten() {
        fs::remove_dir_all(run.path().join("events")).unwrap();
    }
    let unit = provable_observation::costs::of_check(state.path(), 50, "unit");
    let read = |run: usize, projection: &str, value: &str| {
        let made = &unit.ran[run].measurements;
        let made = made.iter().find(|made| made.projection.name == projection).unwrap();
        assert_eq!(made.conditions.processor, provable_supervise::processor());
        let value = made.values.iter().find(|one| one.name == value).unwrap();
        value.readings.clone()
    };
    assert_eq!((unit.runs, unit.ran.len()), (3, 2));
    assert_eq!(
        (read(0, "tests", "seconds"), read(1, "tests", "seconds")),
        (vec![8.0], vec![6.0])
    );
    assert_eq!(read(0, "tests", "seconds/slow"), [6.0]);
    assert_eq!(read(0, "used", "processor_seconds").len(), 1);
    let lines = provable_observation::costs::check_said(&unit, state.path());
    // The conditions are the same for both, and said once.
    assert!(lines[1].starts_with("  each on "), "{lines:#?}");
    assert!(lines[2].ends_with("3 tests of 8.0s in all"), "{lines:#?}");
    assert!(lines[3].contains("ran: "), "why it ran: {lines:#?}");
    let none = provable_observation::costs::of_check(state.path(), 50, "units");
    assert_eq!(
        (none.ran.len(), none.others),
        (0, vec!["lint".to_owned(), "unit".to_owned()])
    );
}

/// `provable show keys` says how right each check's key has been, from records alone: how often
/// its command ran and how often a pass stood in for it, and, of the passes run again, how
/// many ended otherwise. A pass that fails when it is run again is one whose key did not
/// hold what its command read, and is counted against that check and no other.
#[test]
fn keys_say_how_often_a_pass_run_again_ended_otherwise() {
    use provable_observation::keys::{keys, said};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "a").unwrap();
    let steady = acts(store.path(), "steady", &[]);
    let fickle = acts(store.path(), "fickle", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![spec("steady", &steady, &src), spec("fickle", &fickle, &src)],
    );
    let options = |recheck: bool| Options {
        recheck,
        ..plain_options(state.path())
    };
    // Each runs once, a pass stands in for each once, and each pass is run again and holds.
    assert!(check(&nix, &options(false)).unwrap().all_passed());
    assert!(check(&nix, &options(false)).unwrap().all_passed());
    assert!(check(&nix, &options(true)).unwrap().all_passed());
    let found = keys(state.path(), 50);
    assert_eq!(found.runs, 3);
    let of = |found: &provable_observation::keys::Keys, name: &str| {
        let seen = &found.checks.iter().find(|c| c.check == name).unwrap().seen;
        (seen.ran, seen.reused, seen.again, seen.ended_otherwise)
    };
    assert_eq!(of(&found, "steady"), (2, 1, 1, 0));
    assert_eq!(of(&found, "fickle"), (2, 1, 1, 0));
    assert_eq!((found.all.again, found.all.ended_otherwise), (2, 0));

    // The same key, and one command now ends otherwise: its pass, run again, does not hold.
    fs::write(format!("{fickle}.steps"), "exit 1").unwrap();
    assert!(!check(&nix, &options(true)).unwrap().all_passed());
    let found = keys(state.path(), 50);
    assert_eq!(of(&found, "steady"), (3, 1, 2, 0));
    assert_eq!(of(&found, "fickle"), (3, 1, 2, 1));
    assert_eq!((found.all.again, found.all.ended_otherwise), (4, 1));
    let lines = said(&found, state.path());
    assert!(
        lines
            .iter()
            .any(|l| l.contains("4 passes run again, 1 ended otherwise")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|l| l.contains("no run was watched by an observer")));
    // Only the newest runs asked for are read for what ran; every pass run again is kept.
    let newest = keys(state.path(), 1);
    assert_eq!(of(&newest, "fickle"), (1, 0, 2, 1));
    // The document a program reads names the same.
    let json = serde_json::to_value(&found).unwrap();
    assert_eq!(json["schema"], "provable.keys.v1");
    assert_eq!(json["all"]["ended_otherwise"], 1);
    assert_eq!(json["checks"][0]["check"], "fickle");
    // A state folder with no records says so.
    let empty = tempfile::tempdir().unwrap();
    assert!(
        said(&keys(empty.path(), 50), empty.path())
            .iter()
            .any(|l| l.contains("the records say nothing of any check")),
    );
}

/// A check whose key moved only by files the run of its last pass never read is predicted,
/// before it runs, to end as that pass did, and how it ends is counted: that is how far
/// its key is from the narrowest that would do. A file the pass read, a file added, or
/// reads kept of another pass predict nothing; a predicted step that fails is counted as
/// ending otherwise. Where the file system keeps no access times, the step says its reads
/// were not observed and nothing is predicted.
#[test]
fn a_key_moved_by_files_the_last_pass_never_read_predicts_the_same_end() {
    use provable_judgement::{FileChanges, Reuse};
    use provable_observation::reads::{Predicted, Seen, keep, kept, of_step, predicted, tally};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();

    // The prediction, from what is kept and why the key moved.
    let moved = |compared_with: &str, changed: &[&str], added: &[&str]| Reuse::Miss {
        compared_with: compared_with.into(),
        changed: vec!["inputs".to_owned()],
        files: Some(FileChanges {
            added: added.iter().map(|f| (*f).to_owned()).collect(),
            removed: vec![],
            changed: changed.iter().map(|f| (*f).to_owned()).collect(),
            omitted: 0,
        }),
        env: vec![],
        consumed: vec![],
        item: None,
        earlier_source: None,
    };
    let only = tempfile::tempdir().unwrap();
    assert_eq!(
        predicted(only.path(), "unit", &moved("passes/p.json", &["b.txt"], &[])),
        None
    );
    let seen = Seen {
        files: 3,
        read: vec!["a.txt".into()],
    };
    keep(
        only.path(),
        "unit",
        "passes/p.json",
        "r1",
        &seen,
        "reads_without_a_cache",
    )
    .unwrap();
    assert_eq!(
        predicted(
            only.path(),
            "unit",
            &moved("passes/p.json", &["b.txt", "sub/c.txt"], &[])
        ),
        Some(Predicted {
            ends: "same".into(),
            basis: "reads_without_a_cache".into(),
            pass: "passes/p.json".into(),
            run: "r1".into(),
            unread: vec!["b.txt".into(), "sub/c.txt".into()],
        })
    );
    // One of them was read; a file was added; the reads are of another pass; another check.
    assert_eq!(
        predicted(only.path(), "unit", &moved("passes/p.json", &["a.txt", "b.txt"], &[])),
        None
    );
    assert_eq!(
        predicted(only.path(), "unit", &moved("passes/p.json", &["b.txt"], &["d.txt"])),
        None
    );
    assert_eq!(
        predicted(only.path(), "unit", &moved("passes/q.json", &["b.txt"], &[])),
        None
    );
    assert_eq!(
        predicted(only.path(), "lint", &moved("passes/p.json", &["b.txt"], &[])),
        None
    );
    assert_eq!(predicted(only.path(), "unit", &Reuse::FirstRun), None);

    // A real run: the command reads `a.txt`, asks only whether `sub/c.txt` exists, and
    // never touches `b.txt`.
    let tree = |name: &str, a: &str, b: &str, more: Option<&str>| {
        let src = store.path().join(name);
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), a).unwrap();
        // As a file of the Nix store is: last changed one second after 1970. A file system
        // moves an access time only when it is older than that, so a mark must be.
        fs::File::options()
            .write(true)
            .open(src.join("a.txt"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        fs::write(src.join("b.txt"), b).unwrap();
        fs::write(src.join("sub/c.txt"), "c").unwrap();
        if let Some(more) = more {
            fs::write(src.join(more), "more").unwrap();
        }
        src
    };
    let reader = acts(store.path(), "reader", &["take A a.txt", "file sub/c.txt exists"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let options = plain_options(state.path());
    let run = |src: &Path| {
        *nix.specs.borrow_mut() = vec![spec("unit", &reader, src)];
        let report = check(&nix, &options).unwrap();
        serde_json::to_value(&report.outcomes[0].record).unwrap()
    };
    // A check that keeps a cache between runs is not watched, whatever the file system: a
    // command that finds its work done there reads less than it depends on (a build that
    // is up to date opens none of its sources), so its reads would predict what is false.
    let kept_cache = tempfile::tempdir().unwrap();
    let caching = Options {
        cache: cache_in(kept_cache.path()),
        ..plain_options(state.path())
    };
    *nix.specs.borrow_mut() = vec![Spec {
        cache: vec!["BUILD_CACHE".into()],
        ..spec("built", &reader, &tree("zero", "a", "b", None))
    }];
    let built = serde_json::to_value(&check(&nix, &caching).unwrap().outcomes[0].record).unwrap();
    assert_eq!(built["state"], "Succeeded", "{built}");
    let why = built["output"]["inputs_read"]["unobserved"].as_str().unwrap();
    assert!(why.contains("keeps a cache between runs"), "{why}");
    assert_eq!(kept(state.path(), "built"), None);

    let first = run(&tree("one", "a", "b", None));
    assert_eq!(first["state"], "Succeeded");
    // What this machine's file system does, asked as the run asks it.
    let keeps_access_times = {
        let probe = state.path().join("probe");
        fs::write(&probe, "x").unwrap();
        let past = std::time::UNIX_EPOCH;
        fs::File::open(&probe)
            .unwrap()
            .set_times(fs::FileTimes::new().set_accessed(past))
            .unwrap();
        fs::read(&probe).unwrap();
        fs::metadata(&probe).unwrap().accessed().unwrap() != past
    };
    if !keeps_access_times {
        let why = first["output"]["inputs_read"]["unobserved"].as_str().unwrap();
        assert!(why.contains("does not move a file's access time"), "{why}");
        assert_eq!(kept(state.path(), "unit"), None);
        let second = run(&tree("two", "a", "B", None));
        assert_eq!(second["state"], "Succeeded");
        assert!(second["output"]["predicted"].is_null(), "{second}");
        return;
    }
    assert_eq!(
        first["output"]["inputs_read"],
        serde_json::json!({ "files": 3, "read": 1 })
    );
    let reads = kept(state.path(), "unit").unwrap();
    assert_eq!(reads.read, ["a.txt"]);
    assert!(first["output"]["predicted"].is_null());

    // A file it never read changes: the key moves, the step says what is predicted, runs,
    // and ends as predicted.
    let second = run(&tree("two", "a", "B", None));
    assert_eq!(second["state"], "Succeeded");
    assert_eq!(second["output"]["predicted"]["ends"], "same");
    assert_eq!(second["output"]["predicted"]["unread"], serde_json::json!(["b.txt"]));
    assert_eq!(second["output"]["predicted"]["pass"], reads.pass);
    let counted = of_step(&serde_json::from_value(second).unwrap()).unwrap();
    assert_eq!((counted.predicted, counted.ended_otherwise), (1, 0));

    // The file it read changes, and then a file is added: nothing is predicted.
    let third = run(&tree("three", "A", "B", None));
    assert!(third["output"]["predicted"].is_null(), "{third}");
    let fourth = run(&tree("four", "A", "B", Some("d.txt")));
    assert!(fourth["output"]["predicted"].is_null(), "{fourth}");

    // The unread file changes again and the command fails, for something reading does not
    // show: predicted the same, and counted as ending otherwise.
    fs::write(format!("{reader}.steps"), "take A a.txt\nfail 1 it depends on more").unwrap();
    let fifth = run(&tree("five", "A", "b again", Some("d.txt")));
    assert_eq!(fifth["state"], "Failed");
    assert_eq!(fifth["output"]["predicted"]["ends"], "same");
    let all = tally(state.path());
    assert_eq!((all.predicted, all.ended_otherwise), (2, 1));
}

/// A step predicted to write nothing to its standard error, a check that declares `silent`
/// or a deployment's verify command, that passes and writes there is said by `provable
/// status` as a notice, which is never part of the level. The same words from run after run
/// are one notice with a count; other words begin it again; a run that writes none ends it;
/// a reuse, which ran nothing, neither counts nor ends it. A check that does not declare it
/// is not watched, and a step that failed has its standard error as what it has to say.
#[test]
fn a_pass_that_wrote_to_standard_error_is_a_notice_until_a_run_writes_none() {
    use crate::deploy::{Deployment, Proof, RunOptions, STATE, Verified, want};
    use crate::status::{Level, status, status_with};
    let store = tempfile::tempdir().unwrap();
    let all = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let run = |specs: Vec<Spec>| {
        let only = specs.iter().map(|spec| spec.name.clone()).collect();
        let nix = FakeNix::new(store.path(), specs);
        check(
            &nix,
            &Options {
                only,
                ..plain_options(&repository.join(".provable"))
            },
        )
        .unwrap()
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let loop_a = "warn Directory loop detected: a";
    let loud = acts(
        store.path(),
        "loud",
        &["say compared", loop_a, "warn Directory loop detected: b"],
    );
    let plain = acts(store.path(), "plain", &["warn building"]);
    let kept = acts(store.path(), "kept", &["warn deprecated flag"]);
    let specs = || {
        vec![
            Spec {
                silent: true,
                always: true,
                ..spec("loud", &loud, &src)
            },
            Spec {
                always: true,
                ..spec("plain", &plain, &src)
            },
            Spec {
                silent: true,
                ..spec("kept", &kept, &src)
            },
        ]
    };
    let seen = || status(std::slice::from_ref(&repository), None, now());
    let noise = |seen: &crate::status::Status, name: &str| {
        seen.repositories[0]
            .checks
            .iter()
            .find(|c| c.check == name)
            .unwrap_or_else(|| panic!("{name} ran"))
            .noise
            .clone()
    };

    // Each passes and writes to its standard error: the two that declared they would not
    // are noticed, nothing wants anybody, and the log holds what was written with the rest.
    let first = run(specs());
    assert!(first.all_passed());
    let stood = seen();
    assert_eq!(stood.level, Level::Ok);
    assert!(stood.reasons.is_empty(), "{:?}", stood.reasons);
    assert_eq!(stood.notices.len(), 2, "{:?}", stood.notices);
    let heard = noise(&stood, "loud").expect("loud wrote to its standard error");
    assert_eq!((heard.lines, heard.runs), (2, 1));
    assert_eq!(
        heard.first,
        ["Directory loop detected: a", "Directory loop detected: b"]
    );
    let log = fs::read_to_string(&heard.log).unwrap();
    assert!(
        log.contains("compared") && log.contains("Directory loop detected: b"),
        "{log}"
    );
    assert!(noise(&stood, "plain").is_none());
    let notice = stood.notices.iter().find(|n| n.text.starts_with("app: loud ")).unwrap();
    assert!(
        notice.text.contains("passed and wrote 2 lines to standard error")
            && notice.text.contains("Directory loop detected: a"),
        "{notice:?}"
    );
    assert_eq!(notice.log, heard.log);
    assert!(
        crate::status::said(&stood)
            .iter()
            .any(|line| line.starts_with("notice: app: loud ")),
        "{:?}",
        crate::status::said(&stood)
    );

    // Again, the same words: one notice still, now of two runs. The pass that is reused ran
    // nothing: what its run wrote is still said, once.
    let second = run(specs());
    assert_eq!(
        second
            .outcomes
            .iter()
            .find(|o| o.record.step == "kept")
            .unwrap()
            .record
            .state,
        State::Reused
    );
    let stood = seen();
    assert_eq!(stood.notices.len(), 2, "{:?}", stood.notices);
    let heard = noise(&stood, "loud").unwrap();
    assert_eq!(heard.runs, 2);
    assert!(
        stood
            .notices
            .iter()
            .any(|n| n.text.contains("the same in its last 2 runs"))
    );
    let reused = noise(&stood, "kept").expect("the pass reused wrote to its standard error");
    assert_eq!((reused.lines, reused.runs), (1, 1));

    // Other words: the notice begins again. A long line is whole in the record and cut in
    // the one line said of it.
    let long = format!("Directory loop detected: {}", "c".repeat(150));
    fs::write(format!("{loud}.steps"), format!("warn {long}")).unwrap();
    run(specs());
    let stood = seen();
    let heard = noise(&stood, "loud").unwrap();
    assert_eq!((heard.lines, heard.runs), (1, 1));
    assert_eq!(heard.first, std::slice::from_ref(&long));
    let notice = stood.notices.iter().find(|n| n.text.starts_with("app: loud ")).unwrap();
    assert!(
        notice.text.contains(&format!("{}…", &long[..100])) && !notice.text.contains(&long),
        "{notice:?}"
    );

    // It fails: what it wrote there is why, and no notice.
    fs::write(format!("{loud}.steps"), "fail 1 it broke").unwrap();
    run(specs());
    let stood = seen();
    assert_eq!(stood.level, Level::Failing);
    assert!(noise(&stood, "loud").is_none());

    // It passes and writes nothing there: the notice is gone, and the other's stays.
    fs::write(format!("{loud}.steps"), "say compared").unwrap();
    run(specs());
    let stood = seen();
    assert_eq!(stood.level, Level::Ok);
    assert!(noise(&stood, "loud").is_none());
    assert_eq!(stood.notices.len(), 1, "{:?}", stood.notices);
    assert!(stood.notices[0].text.starts_with("app: kept "), "{:?}", stood.notices);

    // A deployment's verify command is watched without declaring anything.
    let root = all.path().join("state/provable-deploy");
    let install = acts(store.path(), "install", &["warn installing"]);
    let verify = acts(store.path(), "verify", &["say looking", loop_a]);
    want(
        &root,
        &Deployment {
            name: "phone".into(),
            repository: None,
            target: "main".into(),
            commit: "c0ffee".into(),
            path: "/nix/store/one".into(),
            command: install,
            log: None,
            timeout: None,
            verify: Some(verify.clone()),
            retry_interval: None,
            verified_authority: None,
            routes: None,
            verified_remote: None,
            approved_by: vec![],
            approve_authority: None,
            service: None,
            from: None,
            from_authority: None,
            nar_hash: None,
            verify_detached: false,
            state: STATE,
        },
    )
    .unwrap();
    crate::deploy::run(
        &root,
        "phone",
        &RunOptions {
            agent: false,
            force: false,
            observer: None,
        },
    )
    .unwrap();
    let verified = || {
        let Verified::Attempted { outcome, .. } = crate::deploy::verify(&root, "phone", true, None).unwrap() else {
            panic!("the verify command ran")
        };
        outcome
    };
    let machine = || status_with(&[], None, Some(&root), now());
    assert_eq!(verified(), Proof::Verified);
    assert_eq!(verified(), Proof::Verified);
    let stood = machine();
    assert_eq!(stood.level, Level::Ok);
    let [heard] = &stood.machine.noise[..] else {
        panic!("one deployment's verify wrote: {:?}", stood.machine.noise)
    };
    assert_eq!(
        (heard.deployment.as_deref(), heard.lines, heard.runs),
        (Some("phone"), 1, 2)
    );
    assert!(
        stood.notices[0]
            .text
            .starts_with("phone: verify passed and wrote 1 line to standard error"),
        "{:?}",
        stood.notices
    );
    // The deploy command's standard error is its output, and is not watched.
    assert_eq!(stood.notices.len(), 1);
    // It cannot tell now, saying why there: that is its answer, and no notice.
    fs::write(format!("{verify}.steps"), "fail 75 the phone is out of reach").unwrap();
    assert_eq!(verified(), Proof::NotYet);
    assert!(machine().notices.is_empty());
    // It is verified and writes nothing there: nothing to notice.
    fs::write(format!("{verify}.steps"), loop_a).unwrap();
    assert_eq!(verified(), Proof::Verified);
    assert_eq!(machine().machine.noise.len(), 1);
    fs::write(format!("{verify}.steps"), "say looking").unwrap();
    assert_eq!(verified(), Proof::Verified);
    let stood = machine();
    assert!(stood.machine.noise.is_empty() && stood.notices.is_empty());
}

/// A run that is told nothing is watched where the machine has a collector, and one told not
/// to be is not. One that asks for the collector asks it though none is there, a program
/// named is the one asked, and two answers to who watches are refused.
#[test]
fn a_run_is_watched_by_the_collector_here_unless_told_otherwise() {
    use crate::asked::who_watches;
    let collector = || Some(Asked::Collector(provable_observe::SOCKET.into()));
    let program = || Some(Asked::Program("/nowhere/watch".into()));
    for here in [None, collector()] {
        let watches = |asked, declined, program| who_watches(asked, declined, program, here.clone());
        assert_eq!(watches(false, false, None), Ok(here.clone()));
        assert_eq!(watches(false, true, None), Ok(None));
        assert_eq!(watches(true, false, None), Ok(collector()));
        assert_eq!(watches(false, false, program()), Ok(program()));
        for (asked, declined, program) in [
            (true, true, None),
            (true, false, program()),
            (false, true, program()),
            (true, true, program()),
        ] {
            assert!(watches(asked, declined, program).is_err());
        }
    }
    // As it is typed, on this machine, whatever it has.
    let typed = |line: &str| match crate::asked::read(line.split(' ').map(str::to_owned).collect()) {
        Ok((crate::asked::Request::Check(options, ..), _)) => Ok(options.observer),
        Ok(_) => panic!("not a run"),
        Err(why) => Err(why),
    };
    assert_eq!(typed("prove --flake /nowhere"), Ok(Asked::collector_here()));
    assert_eq!(typed("prove --flake /nowhere --no-observe"), Ok(None));
    assert!(typed("prove --flake /nowhere --no-observe --observer /nowhere/watch").is_err());
}

/// Who watches a turn of a gate watches each command of it: one that is not to be watched
/// has none that is, and one told nothing has each watched where the machine has a collector.
#[test]
fn each_command_of_a_gates_turn_is_watched_when_the_turn_is() {
    use crate::asked::{Request, read};
    let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let program = "/nowhere/watch";
    let asked = Some(Asked::Program(program.into()));
    // A turn's own words, and those of each command it starts, read back as they are typed.
    let turn = |observing: &str| {
        let line = format!("gate --flake /nowhere{observing} --input dep --project dep --wait 7");
        match read(words(&line)).unwrap().0 {
            Request::Gate(turn) => turn,
            _ => panic!("not a turn"),
        }
    };
    for (observing, expected) in [
        (String::new(), Asked::collector_here()),
        (" --no-observe".to_owned(), None),
        (format!(" --observer {program}"), asked.clone()),
    ] {
        let watched: Vec<(&str, Option<Asked>)> = turn(&observing)
            .commands()
            .into_iter()
            .map(|command| match read(command).unwrap().0 {
                Request::Take(_, options) => ("take", options.observer),
                Request::Due(options) => ("due", options.observer),
                Request::Landed(_, options) => ("landed", options.observer),
                _ => panic!("not a command of a turn"),
            })
            .collect();
        let each = ["take", "due", "landed"].map(|name| (name, expected.clone()));
        assert_eq!(watched, each);
    }
}

/// A deployment's deploy command and its verify command are watched when that is asked, and
/// the step of each says what its processes opened, and that the store and the deployment's
/// own folder are not listed. One whose observer cannot watch goes on all the same.
#[test]
fn a_deployments_commands_are_watched_when_asked() {
    use crate::deploy::{Ran, RunOptions, Verified, run, status, verify, want};
    let all = tempfile::tempdir().unwrap();
    let root = all.path().join("state");
    deploys(&root, "app", None, "main", "c0ffee", "exit 0");
    let dir = root.join("app").canonicalize().unwrap();
    // A command that waits until its observer has written what it saw of it, and the observer.
    let probe = provable_observation::observer::probe_name();
    let watched = |step: &str, opened: &str| {
        let (started, seen) = (all.path().join(format!("{step}-started")), all.path().join(step));
        let command = acts(
            all.path(),
            &format!("{step}-command"),
            &[
                &format!("write {} yes", started.display()),
                &format!("await {}", seen.display()),
            ],
        );
        let open = |pid: &str, path: &str| {
            format!(r#"append $4 {{"kind":"open","at_ms":$NOW_MS,"pid":{pid},"path":"{path}","mode":"r"}}"#)
        };
        let observer = acts(
            all.path(),
            &format!("{step}-observer"),
            &[
                r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true}"#,
                "parent logs $4",
                &open("$2", &format!("$logs/{probe}")),
                &format!("await {}", started.display()),
                r#"append $4 {"kind":"fork","at_ms":$NOW_MS,"pid":4242,"ppid":$2}"#,
                &open("4242", opened),
                &open("4242", "/nix/store/app/bin/app"),
                &open("4242", &format!("{}/wanted.json", dir.display())),
                &format!("write {} yes", seen.display()),
                "sleep 0.3",
                r#"append $4 {"kind":"mark","at_ms":$NOW_MS}"#,
                "await-input",
                r#"append $4 {"kind":"observed","from_ms":0,"to_ms":$NOW_MS,"events":5}"#,
            ],
        );
        (command, Asked::Program(observer.into()))
    };
    let (install, installs) = watched("deploy", "/etc/one");
    let (look, looks) = watched("verify", "/etc/two");
    let mut wanted = status(&root, "app").unwrap().wanted.unwrap();
    wanted.commit = "beef".into();
    wanted.path = "/nix/store/app-beef".into();
    wanted.command = install;
    wanted.verify = Some(look);
    want(&root, &wanted).unwrap();
    let observed = |step: &str| {
        let runs = provable_steps::runs::newest(&dir).unwrap();
        let ended = runs.iter().find_map(|run| run.step(step).unwrap()).unwrap();
        ended.read().unwrap().output["observed"].clone()
    };
    let options = RunOptions {
        agent: false,
        force: true,
        observer: Some(installs),
    };
    assert!(matches!(run(&root, "app", &options).unwrap(), Ran::Attempted { .. }));
    assert!(matches!(
        verify(&root, "app", false, Some(&looks)).unwrap(),
        Verified::Attempted { .. }
    ));
    for (step, opened) in [("deploy", "/etc/one"), ("verify", "/etc/two")] {
        let seen = observed(step);
        assert_eq!((&seen["observer"], &seen["processes"]), (&"scripted".into(), &1.into()));
        let listed = seen.to_string();
        assert!(listed.contains(opened), "{listed}");
        assert!(
            !listed.contains("wanted.json") && !listed.contains("app/bin"),
            "{listed}"
        );
    }

    let nobody = Asked::Program("/nowhere/watch".into());
    verify(&root, "app", false, Some(&nobody)).unwrap();
    let why = observed("verify")["not_observed"].clone();
    assert!(why.as_str().unwrap().starts_with("/nowhere/watch: "), "{why}");
}
