//! What a commit says of itself, judged from passes on either side of it (`crate::claims`).

use super::*;

/// A `Change:` that is not read as a claim is found wherever it was written, and only one
/// that says a kind: a claim that is read, and prose, are not taken for one.
#[test]
fn a_change_line_that_is_not_read_is_found() {
    use crate::claims::{KINDS, claims, unread};
    for kind in KINDS {
        let line = format!("Change: {kind}");
        for message in [
            // A blank line before the last trailer.
            format!("S\n\nWhy.\n\n{line}\nTest: t\n\nCo-Authored-By: A <a@b.invalid>"),
            // A line of the last paragraph that is no trailer.
            format!("S\n\nWhy it is so,\nin words.\n{line}\nTest: t"),
            format!("S\n\n{line}\nRule: one that goes on\n  over the line"),
            // No blank line after the subject.
            format!("S\n{line}"),
        ] {
            assert!(claims(&message).is_empty(), "{message}");
            assert_eq!(unread(&message), Some(line.as_str()), "{message}");
        }
        for message in [
            format!("S\n\n{line}\nCo-Authored-By: A <a@b.invalid>"),
            format!("S\n\nWhy.\n\n{line}\n"),
            // The subject, and prose.
            format!("{line}\n\nWhy."),
            format!("S\n\nChange: {kind} the lock, then go on.\n\nSigned-off-by: A"),
            "S\n\nWhy.".to_owned(),
        ] {
            assert_eq!(unread(&message), None, "{message}");
        }
    }
    assert_eq!(
        unread("S\n\nchange: Fix, feature\n\nSigned-off-by: A"),
        Some("change: Fix, feature")
    );
}

/// What a commit claims is judged from the passes its admission and its parent's stand
/// on: the runs that made them say each test's end. Git is real; the records are as the
/// gate and a check write them, scripted, since what is judged is only their reading.
#[test]
fn an_admitted_commits_claims_are_judged_from_its_and_its_parents_passes() {
    use crate::claims::{Bearing, judge};
    let repo = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let pin = |rev: char| {
        format!(
            "[dependencies]\ntool = {{ git = \"x\", rev = \"{}\" }}\n",
            rev.to_string().repeat(40)
        )
    };
    // A commit with these files and this message, admitted with passes whose runs saw
    // these tests end so (`None`: not admitted here).
    let mut n = 0;
    let mut commit = |files: &[(&str, &str)], message: &str, tests: Option<&[(&str, &str)]>| {
        for (file, content) in files {
            fs::write(repo.path().join(file), content).unwrap();
        }
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        let id = git(&["rev-parse", "HEAD"]);
        if let Some(tests) = tests {
            n += 1;
            let run = format!("run{n}");
            let lines: Vec<String> = tests
                .iter()
                .map(|(name, outcome)| {
                    format!(r#"{{"event":{{"kind":"test","name":"app::tests::{name}","outcome":"{outcome}"}}}}"#)
                })
                .collect();
            let lines = lines.join("\n");
            let inputs = format!("/nix/store/{n}-src");
            let key_inputs = crate::check::key_inputs(
                &spec("tests", "/nix/store/x-run/bin/run", Path::new(&inputs)),
                "s",
                Default::default(),
                None,
            );
            let key = key_inputs.key("/nix/store").unwrap();
            let mut pass = provable_judgement::Pass {
                key: key.clone(),
                key_inputs,
                run: run.clone(),
                step_record: format!("runs/{run}/steps/01_tests.json"),
                at: "2026-01-01T00:00:00.000Z".into(),
                inputs_manifest: format!("manifests/{}.json", "0".repeat(64)),
                outputs: None,
                source: None,
                provable: "/nix/store/x-provable/bin/provable".into(),
                confined: None,
                network: None,
                marks: None,
                tests: None,
                system_version: None,
            };
            // Every other pass says its tests, and the run that made it is gone or was
            // another machine's; the rest are from before a pass did, and their runs are here.
            let encoded =
                |pass: &provable_judgement::Pass| String::from_utf8(provable_records::encode(pass).unwrap()).unwrap();
            let written = if n % 2 == 0 {
                pass.tests = Some(crate::events::outcomes(&lines));
                encoded(&pass)
            } else {
                let events = state.join("runs").join(&run).join("events");
                fs::create_dir_all(&events).unwrap();
                fs::write(events.join("tests.jsonl"), &lines).unwrap();
                encoded(&pass).replace("provable.pass.v13", "provable.pass.v11")
            };
            fs::create_dir_all(state.join("passes")).unwrap();
            fs::write(state.join("passes").join(format!("{key}.json")), written).unwrap();
            let admitted = state.join("admissions/main").join(&id);
            fs::create_dir_all(&admitted).unwrap();
            fs::write(
                admitted.join(format!("{run}.json")),
                format!(
                    r#"{{"admitted":true,"requirements":[{{"kind":"check","met":true,"system":"s","name":"tests","pass":"{key}"}}]}}"#
                ),
            )
            .unwrap();
        }
        id
    };
    let said = |commit: &str| -> Vec<(String, Bearing, String)> {
        judge(&state, repo.path(), "main", commit)
            .unwrap()
            .judged
            .into_iter()
            .map(|v| (v.kind, v.bearing, v.said))
            .collect()
    };
    let old = [("old", "passed")];
    let both = [("old", "passed"), ("added", "passed")];
    commit(
        &[("Cargo.toml", &pin('a')), ("flake.lock", "1"), ("app.rs", "1")],
        "Start",
        Some(&old),
    );

    // A feature whose test is new and passes.
    let feature = commit(&[("app.rs", "2")], "Add\n\nChange: feature\nTest: added", Some(&both));
    assert_eq!(
        said(&feature),
        [("feature".into(), Bearing::BorneOut, "added new and passing".into())]
    );
    // A refactor after which every test of the parent's ended the same.
    let refactor = commit(&[("app.rs", "3")], "Tidy\n\nChange: refactor", Some(&both));
    let judged = said(&refactor);
    assert_eq!(
        (judged[0].1, judged[0].2.as_str()),
        (
            Bearing::BorneOut,
            "the 1 checks and 2 tests of the parent ended the same here"
        )
    );
    // One that lost a test is not.
    let lost = commit(&[("app.rs", "4")], "Tidy more\n\nChange: refactor", Some(&old));
    let judged = said(&lost);
    assert_eq!(judged[0].1, Bearing::NotBorneOut, "{judged:?}");
    assert!(judged[0].2.ends_with("the first app::tests::added"), "{judged:?}");

    // A fix whose test is new: green is seen, red is not, since that needs the test run
    // against the parent's code.
    let fixed = [("old", "passed"), ("guards", "passed")];
    let fix = commit(
        &[("app.rs", "5")],
        "Guard\n\nChange: fix\nRule: r\nTest: guards",
        Some(&fixed),
    );
    let judged = said(&fix);
    assert_eq!(judged[0].1, Bearing::Unobserved, "{judged:?}");
    assert!(
        judged[0]
            .2
            .starts_with("green: guards passed; red: not observed, the test is new"),
        "{judged:?}"
    );
    // A fix whose named test did not run at the commit is not borne out.
    let unrun = commit(
        &[("app.rs", "6")],
        "Guard again\n\nChange: fix\nTest: missing",
        Some(&fixed),
    );
    assert_eq!(said(&unrun)[0].1, Bearing::NotBorneOut);
    // A fix whose parent the parent's passes saw fail: red, then green.
    let failing = [("old", "failed")];
    commit(&[("app.rs", "7")], "Break", Some(&failing));
    let mended = commit(&[("app.rs", "8")], "Mend\n\nChange: fix\nTest: old", Some(&old));
    assert_eq!(said(&mended)[0].1, Bearing::BorneOut);

    // A dependency that moves the lock and the commit a manifest pins, and one that also
    // changes the tree's own code.
    let take = commit(
        &[("Cargo.toml", &pin('b')), ("flake.lock", "2")],
        "Take\n\nChange: dependency",
        Some(&old),
    );
    assert_eq!(
        said(&take),
        [(
            "dependency".into(),
            Bearing::BorneOut,
            "only flake.lock changed, and the commits Cargo.toml pins".into()
        )]
    );
    let sneaked = commit(
        &[("flake.lock", "3"), ("app.rs", "9")],
        "Take\n\nChange: dependency",
        Some(&old),
    );
    assert_eq!(said(&sneaked)[0].2, "files other than locks changed: app.rs");

    // A parent not admitted here: what needs it is unobserved; a commit not admitted is not judged.
    commit(&[("app.rs", "10")], "Unadmitted", None);
    let orphan = commit(&[("app.rs", "11")], "Tidy\n\nChange: refactor", Some(&old));
    assert_eq!(said(&orphan)[0].1, Bearing::Unobserved);
    let unadmitted = commit(&[("app.rs", "12")], "Tidy\n\nChange: refactor", None);
    assert!(judge(&state, repo.path(), "main", &unadmitted).is_err());
}

/// A claim that a metric moves is judged by the readings a measuring check sends: its runs
/// on the parent's inputs against its runs on the commit's, three at least on each side, the
/// commit's all beyond the parent's. The gate judges before the measuring check has run at
/// the commit (it runs of itself, later), so each run of the check at the commit judges the
/// claim again, and records it when it is another, until it is no longer unobserved.
#[test]
fn a_metrics_claim_is_judged_again_as_its_check_reads_the_commit() {
    use crate::claims::{Bearing, judge, judge_again, record};
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Start"]);
    let parent = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake less\n\nChange: performance\nMetric: wakeups down",
    ]);
    let commit = git(&["rev-parse", "HEAD"]);
    // Admitted, with nothing measured yet: what the gate records.
    let admitted = state.path().join("admissions/main").join(&commit);
    fs::create_dir_all(&admitted).unwrap();
    fs::write(admitted.join("run0.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
    let gated = judge(state.path(), repo.path(), "main", &commit).unwrap();
    assert_eq!(gated.judged[0].bearing, Bearing::Unobserved);
    assert_eq!(
        gated.judged[0].said,
        "no check here read wakeups on the parent's or the commit's inputs"
    );
    record(state.path(), &gated).unwrap();
    // As a provable before `v4` wrote it, which is read as what it was.
    let recorded = fs::read_dir(state.path().join("claims").join(&commit))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let written = fs::read_to_string(&recorded).unwrap();
    let before = written
        .replace(crate::claims::JUDGEMENT_SCHEMA, "provable.claims.v3")
        .replace("\"judged\"", "\"verdicts\"")
        .replace("\"metrics\"", "\"measures\"");
    assert!(
        before.contains("\"verdicts\"") && before.contains("\"measures\""),
        "{before}"
    );
    fs::write(&recorded, &before).unwrap();
    assert_eq!(crate::claims::newest(state.path(), &commit).unwrap(), gated);
    assert_eq!(
        provable_records::decode::<crate::claims::Judgement>(before.as_bytes()).unwrap(),
        gated
    );

    // The measuring check, as the parent has it and as the commit does.
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measuring = |name: &str, wakeups: &str| Spec {
        always: true,
        ..spec(
            "idle",
            &acts(
                store.path(),
                name,
                &[
                    &format!("event metric name=wakeups value:={wakeups} unit=/s"),
                    "event metric name=cpu value:=1.5 unit=%",
                ],
            ),
            &src,
        )
    };
    // The parent's still sends the event by its name before 2026-12-22.
    let old = Spec {
        always: true,
        ..spec(
            "idle",
            &acts(
                store.path(),
                "before",
                &["event measure name=wakeups value:=12 unit=/s"],
            ),
            &src,
        )
    };
    let nix = FakeNix::new(store.path(), vec![old]);
    let options = Options {
        flake: repo.path().into(),
        only: vec!["idle".into()],
        ..plain_options(state.path())
    };
    *nix.head.borrow_mut() = Some(parent.clone());
    for _ in 0..3 {
        let ran = check(&nix, &options).unwrap();
        assert_eq!(states(&ran), [("idle".into(), State::Succeeded)]);
        assert!(ran.claims.is_none(), "the parent claims nothing");
    }
    *nix.specs.borrow_mut() = vec![measuring("after", "6.5")];
    *nix.head.borrow_mut() = Some(commit.clone());
    let judged = |ran: crate::check::Report| ran.claims.expect("judged again").unwrap().judged[0].clone();
    let first = judged(check(&nix, &options).unwrap());
    assert_eq!(first.bearing, Bearing::Unobserved);
    assert_eq!(
        first.said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (1) here: too few readings, 3 on each side are compared"
    );
    judged(check(&nix, &options).unwrap());
    let third = judged(check(&nix, &options).unwrap());
    assert_eq!(third.bearing, Bearing::BorneOut);
    assert_eq!(
        third.said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (3) here: down by about 46%"
    );
    assert_eq!(third.metrics[0].moved.as_deref(), Some("down"));
    // Borne out: nothing more is judged, and each change was recorded once.
    assert!(check(&nix, &options).unwrap().claims.is_none());
    assert!(judge_again(state.path(), repo.path(), &commit).is_none());
    assert_eq!(
        fs::read_dir(state.path().join("claims").join(&commit)).unwrap().count(),
        4
    );
    let newest = crate::claims::newest(state.path(), &commit).unwrap();
    assert_eq!(newest.judged[0].bearing, Bearing::BorneOut);
}

/// A metric's claim short of readings on the parent's side, where no run reads the
/// parent's code of itself any more: each `provable prove --due` look runs the measuring check once
/// on the parent's code, checked out apart and recorded apart from the branch's runs, and
/// judges the claim again, until it has its readings. A check that cannot read there is
/// run no more than `PARENT_RUNS` times on one parent.
#[test]
fn a_metrics_claim_short_of_readings_on_the_parent_is_given_them_by_due() {
    use crate::claims::{Bearing, judge, record};
    use crate::due::{PARENT_RUNS, parent_readings, parent_state};
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "Start"]);
    let parent = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake less\n\nChange: performance\nMetric: wakeups down",
    ]);
    let commit = git(&["rev-parse", "HEAD"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measuring = |name: &str, steps: &[&str]| Spec {
        always: true,
        ..spec("idle", &acts(store.path(), name, steps), &src)
    };
    let reads = |wakeups: &str| format!("event metric name=wakeups value:={wakeups} unit=/s");
    let nix = FakeNix::new(store.path(), vec![]);
    *nix.by_commit.borrow_mut() = Some(
        [
            (parent.clone(), vec![measuring("before", &[&reads("12")])]),
            (commit.clone(), vec![measuring("after", &[&reads("6.5")])]),
        ]
        .into(),
    );
    let options_for = |only: &[&str]| Options {
        flake: repo.path().into(),
        only: only.iter().map(|name| name.to_string()).collect(),
        ..plain_options(&state)
    };
    let options = options_for(&[]);
    // The check run at HEAD, as its own schedule runs it.
    let at_head = || {
        for _ in 0..3 {
            check(&nix, &options_for(&["idle"])).unwrap();
        }
    };
    let admitted = |commit: &str| {
        let folder = state.join("admissions/main").join(commit);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("run0.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
        record(&state, &judge(&state, repo.path(), "main", commit).unwrap()).unwrap();
    };
    admitted(&commit);
    // The commit's side reads, as its check runs at the commit; the parent's side, never.
    at_head();
    let newest = || crate::claims::newest(&state, &commit).unwrap().judged[0].clone();
    assert_eq!(newest().bearing, Bearing::Unobserved);
    assert_eq!(newest().metrics[0].at_parent.n, 0, "{:?}", newest());

    // Each look runs the check once on the parent's code, until the parent has three.
    for n in 1..=3 {
        let ran = parent_readings(&nix, &options);
        assert_eq!(ran.len(), 1);
        assert_eq!(
            (ran[0].check.as_str(), ran[0].parent.as_str()),
            ("idle", parent.as_str())
        );
        let report = ran[0].ran.as_ref().unwrap();
        assert_eq!(states(report), [("idle".into(), State::Succeeded)]);
        assert_eq!(newest().metrics[0].at_parent.n, n);
    }
    assert_eq!(newest().bearing, Bearing::BorneOut);
    assert_eq!(
        newest().said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (3) here: down by about 46%"
    );
    assert!(parent_readings(&nix, &options).is_empty(), "nothing is short");
    // Kept apart from the branch's runs, whose steps were all at the commit; the checkout
    // made for them is gone.
    let revisions = |runs: &Path| -> Vec<String> {
        fs::read_dir(runs)
            .unwrap()
            .flatten()
            .flat_map(|run| fs::read_dir(run.path().join("steps")).unwrap().flatten())
            .map(|file| {
                let record: serde_json::Value = serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
                record["output"]["source"]["revision"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    assert!(revisions(&state.join("runs")).iter().all(|at| *at == commit));
    assert_eq!(revisions(&parent_state(&state).join("runs")), [parent.as_str(); 3]);
    assert!(!state.join("parent/checkout").exists());

    // A check that cannot read on the parent's code (here one never measured) is run there
    // no more than its bound.
    git(&["commit", "-q", "--allow-empty", "-m", "Unmeasured"]);
    let unmeasured = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake more\n\nChange: performance\nMetric: wakeups up",
    ]);
    let next = git(&["rev-parse", "HEAD"]);
    nix.by_commit.borrow_mut().as_mut().unwrap().extend([
        (unmeasured.clone(), vec![measuring("broken", &["exit 1"])]),
        (next.clone(), vec![measuring("more", &[&reads("20")])]),
    ]);
    admitted(&next);
    at_head();
    let mut runs = 0;
    while !parent_readings(&nix, &options).is_empty() {
        runs += 1;
        assert!(runs <= PARENT_RUNS, "ran past its bound");
    }
    assert_eq!(runs, PARENT_RUNS);
    let claim = crate::claims::newest(&state, &next).unwrap().judged[0].clone();
    assert_eq!(claim.bearing, Bearing::Unobserved, "{claim:?}");
}

/// What a check measured stands without the events it was made from: a claim is judged the
/// same once they are gone. And readings are compared only where their conditions agree:
/// those the check took alone on the machine say nothing beside those it took sharing it.
#[test]
fn a_measurement_outlives_its_recording_and_is_compared_under_its_own_conditions() {
    use crate::claims::{Bearing, judge};
    use provable_steps::measurement::Measurement;
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Start"]);
    let parent = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake less\n\nChange: performance\nMetric: wakeups down",
    ]);
    let commit = git(&["rev-parse", "HEAD"]);
    let admitted = state.path().join("admissions/main").join(&commit);
    fs::create_dir_all(&admitted).unwrap();
    fs::write(admitted.join("run0.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measuring = |name: &str, wakeups: &str, alone: bool| Spec {
        always: true,
        alone,
        ..spec(
            "idle",
            &acts(
                store.path(),
                name,
                &[&format!("event metric name=wakeups value:={wakeups} unit=/s")],
            ),
            &src,
        )
    };
    let nix = FakeNix::new(store.path(), vec![]);
    let cache = tempfile::tempdir().unwrap();
    let options = Options {
        flake: repo.path().into(),
        only: vec!["idle".into()],
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        ..plain_options(state.path())
    };
    let mut runs = vec![];
    let mut read = |at: &str, name: &str, wakeups: &str, alone: bool| {
        *nix.specs.borrow_mut() = vec![measuring(name, wakeups, alone)];
        *nix.head.borrow_mut() = Some(at.to_owned());
        for _ in 0..3 {
            let ran = check(&nix, &options).unwrap();
            assert_eq!(states(&ran), [("idle".into(), State::Succeeded)]);
            runs.push(ran.run_dir);
        }
    };
    let said = || {
        let claim = judge(state.path(), repo.path(), "main", &commit).unwrap().judged[0].clone();
        (claim.bearing, claim.said)
    };

    // Alone at the parent and sharing the machine at the commit: lower, and not compared.
    read(&parent, "before", "12", true);
    read(&commit, "after", "6", false);
    let (bearing, why) = said();
    assert_eq!(bearing, Bearing::Unobserved, "{why}");
    assert!(
        why.contains(
            "idle.wakeups (alone on the machine) 12/s (3) at the parent, no reading here: on the other side it was read otherwise"
        ),
        "{why}"
    );
    // Alone at both, that is what the claim is judged by.
    read(&commit, "after_alone", "9", true);
    let borne = (
        Bearing::BorneOut,
        "idle.wakeups (alone on the machine) 12/s (3) at the parent, 9/s (3) here: down by about 25%".to_owned(),
    );
    assert_eq!(said(), borne);

    let kept: Measurement =
        provable_records::decode(&fs::read(runs[0].join("measurements/idle.sent.json")).unwrap()).unwrap();
    assert_eq!(kept.conditions.alone, Some(true));
    assert_eq!(kept.values[0].readings, [12.0]);
    assert!(kept.span.is_some() && kept.of.key.is_some());
    assert!(state.path().join(kept.recording.unwrap()).is_file());
    for run in &runs {
        fs::remove_dir_all(run.join("events")).unwrap();
    }
    assert_eq!(said(), borne);
    // The parent's made by another version of the computation, and nothing left to make them
    // again from: another number, not compared.
    for run in &runs[..3] {
        let file = run.join("measurements/idle.sent.json");
        let mut older: Measurement = provable_records::decode(&fs::read(&file).unwrap()).unwrap();
        older.projection.version = 0;
        fs::write(&file, provable_records::encode(&older).unwrap()).unwrap();
    }
    let (bearing, why) = said();
    assert_eq!(bearing, Bearing::Unobserved, "{why}");
    assert!(why.contains("by version 0 of sent) 12/s (3) at the parent"), "{why}");
    // One that is there and cannot be read is not taken for a check that read nothing.
    fs::write(runs[0].join("measurements/idle.sent.json"), "{").unwrap();
    assert!(
        said()
            .1
            .contains("1 of the measurements could not be read, the first: runs/"),
        "{}",
        said().1
    );
}

/// How the readings decide a metric's claim: the way it moved against the way claimed, a
/// spread they overlap in, inputs the commit did not change, a check that sends no reading,
/// and a fix proven by a metric rather than a test. A step at no commit, or with changes
/// not committed, reads a commit's inputs when its key is one a clean step at that commit
/// had. The records are scripted, as a check writes them.
#[test]
fn a_metrics_claim_is_judged_by_the_readings_on_either_side() {
    use crate::claims::{Bearing, judge};
    let repo = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    // A commit with this message, admitted.
    let commit = |message: &str| {
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        let id = git(&["rev-parse", "HEAD"]);
        let admitted = state.join("admissions/main").join(&id);
        fs::create_dir_all(&admitted).unwrap();
        fs::write(admitted.join("run.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
        id
    };
    // Steps of `check` under `key`, at `at` (none: no commit) and dirty or not, each reading
    // these values of `wakeups`, in `unit`.
    let unit = std::cell::Cell::new(None::<&str>);
    let mut n = 0;
    let mut steps = |check: &str, key: &str, at: Option<&str>, dirty: bool, values: &[f64]| {
        for value in values {
            n += 1;
            let run = state.join("runs").join(format!("run{n:03}"));
            fs::create_dir_all(run.join("steps")).unwrap();
            fs::create_dir_all(run.join("events")).unwrap();
            let source = at.map(|at| serde_json::json!({ "revision": at, "dirty": dirty }));
            fs::write(
                run.join("steps").join(format!("01_{check}.json")),
                step_record(serde_json::json!({
                    "run": format!("run{n:03}"), "step": check, "key": key, "state": "Failed",
                    "output": { "source": source },
                })),
            )
            .unwrap();
            let reading = match check {
                "silent" => String::new(),
                _ => format!(
                    "{}\n",
                    serde_json::json!({
                        "at": "2026-01-01T00:00:00.000Z", "log_bytes": 0, "by": "command",
                        "event": { "kind": "metric", "name": "wakeups", "value": value, "unit": unit.get() },
                    })
                ),
            };
            fs::write(run.join("events").join(format!("{check}.jsonl")), reading).unwrap();
        }
    };
    let said = |commit: &str| {
        let claim = judge(&state, repo.path(), "main", commit).unwrap().judged[0].clone();
        (claim.bearing, claim.said)
    };

    let start = commit("Start");
    steps("idle", "k1", Some(&start), false, &[10.0, 11.0]);
    // A reading at no commit and one with changes, under the parent's key: they count.
    steps("idle", "k1", None, false, &[12.0]);
    steps("idle", "k1", Some(&start), true, &[10.5]);
    // Claimed down, and it went up.
    let worse = commit("Slower\n\nChange: performance\nMetric: idle.wakeups down");
    steps("idle", "k2", Some(&worse), false, &[14.0, 15.0, 16.0]);
    // A dirty step under a key no clean step at the commit had: not the commit's.
    steps("idle", "k9", Some(&worse), true, &[1.0]);
    assert_eq!(
        said(&worse),
        (
            Bearing::NotBorneOut,
            // Medians 10.75 and 15; nearest 12 to 14, farthest 10 to 16.
            "idle.wakeups 10–12 (4) at the parent, 14–16 (3) here: up by about 40% (17–60%), not down".into()
        )
    );
    // Overlapping the parent's spread.
    let same = commit("Tune\n\nChange: performance\nMetric: wakeups lower");
    steps("idle", "k3", Some(&same), false, &[13.0, 14.5, 15.0]);
    assert_eq!(said(&same).0, Bearing::NotBorneOut);
    assert!(
        said(&same).1.ends_with("within the parent's spread"),
        "{:?}",
        said(&same)
    );
    // Inputs the commit did not change: the check's key is the parent's.
    let unchanged = commit("Docs\n\nChange: performance\nMetric: idle");
    steps("idle", "k3", Some(&unchanged), false, &[13.0, 14.0, 15.0]);
    assert_eq!(said(&unchanged).0, Bearing::NotBorneOut);
    assert!(
        said(&unchanged)
            .1
            .ends_with("so the commit changed nothing it measures")
    );
    // A fix proven by a metric, no way claimed: it moved, so it is borne out.
    let fix = commit("Mend\n\nChange: fix\nMetric: wakeups");
    steps("idle", "k4", Some(&fix), false, &[6.0, 6.5, 7.0]);
    assert_eq!(
        said(&fix),
        (
            Bearing::BorneOut,
            // Medians 14 and 6.5; nearest 13 to 7, farthest 15 to 6.
            "idle.wakeups 13–15 (6) at the parent, 6–7 (3) here: down by about 54% (46–60%)".into()
        )
    );
    // Read in other units, the numbers are not compared: 100 ms and then 0.2 s is no gain,
    // and nothing says what a number without a unit is.
    for (before, after, said_before, said_after) in [
        (Some("ms"), Some("s"), "(in ms)", "(in s)"),
        (Some("ms"), None, "(in ms)", "(in a unit it does not say)"),
    ] {
        let slow = commit("Wait");
        unit.set(before);
        steps(
            "wait",
            &format!("before{}", after.is_some()),
            Some(&slow),
            false,
            &[100.0, 100.0, 100.0],
        );
        let quick = commit("Wait less\n\nChange: performance\nMetric: wait.wakeups down");
        unit.set(after);
        steps(
            "wait",
            &format!("after{}", after.is_some()),
            Some(&quick),
            false,
            &[0.2, 0.2, 0.2],
        );
        let (bearing, why) = said(&quick);
        assert_eq!(bearing, Bearing::Unobserved, "{why}");
        assert!(why.contains(said_before) && why.contains(said_after), "{why}");
        assert!(why.contains("only readings made alike are compared"), "{why}");
    }
    unit.set(None);
    // A check that ran and sent no reading: unobserved, saying how it would be read.
    commit("Quiet");
    let unread = commit("Quieter\n\nChange: performance\nMetric: silent");
    steps("silent", "k5", Some(&unread), false, &[0.0]);
    let (bearing, why) = said(&unread);
    assert_eq!(bearing, Bearing::Unobserved);
    assert!(
        why.starts_with("silent sent no reading: a check sends each number"),
        "{why}"
    );
    // A performance claim that names no metric.
    let vague = commit("Faster\n\nChange: performance");
    assert_eq!(
        said(&vague),
        (Bearing::Unobserved, "it names no metric (Metric:)".into())
    );
}

/// Real Nix and real pytest: a project whose fixes say which test states them is admitted,
/// and each fix's test, as the fix has it, is run against the parent's code (red). The
/// project declares its suite with `provable.lib.pytest` and which files are tests
/// (`testFiles`), and writes nothing for provable in it: provable's pytest plugin sends each
/// test's end and runs only the tests it is told to, so red runs only the named test. A fix whose test fails on the
/// parent's code is borne out; one whose test passes there too is not; one whose test needs
/// what the fix added is unobserved, and says how the test could show red.
#[test]
fn real_nix_a_pytest_fixs_test_is_run_against_the_parents_code() {
    use crate::admit::{AdmitOptions, Step};
    use crate::claims::{Bearing, Judgement};
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let system = NixCli.system().unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; }};
    in {{
      provable.checks.{system:?} = plib.pytest {{
        inherit pkgs;
        python = pkgs.python3.withPackages (p: [ p.pytest ]);
        src = ./project;
        testFiles = [ "project/tests/**" ];
        args = [ "-q" ];
      }};
      provable.targets.main.checks.{system:?} = [ "tests" ];
    }};
}}
"#,
            helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("../../nix")
                .canonicalize()
                .unwrap()
                .display()
        ),
    )
    .unwrap();
    let code = project.path().join("project");
    fs::create_dir_all(code.join("tests")).unwrap();
    let write = |file: &str, text: &str| fs::write(code.join(file), text).unwrap();
    // A bug: the absolute value of a negative number is itself.
    write("calc.py", "def absolute(x):\n    return x\n");
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n",
    );
    let git = |args: &[&str]| git_in(project.path(), args);
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    run_in(
        project.path(),
        "nix",
        &[
            "flake",
            "lock",
            "--override-input",
            "nixpkgs",
            &format!("path:{nixpkgs}"),
        ],
    );
    let options = AdmitOptions {
        flake: project.path().into(),
        state: state.path().into(),
        target: "main".into(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        binary_cache: Default::default(),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        of: Default::default(),
    };
    // Commit what is written with `message`, admit it, and return what its claims came to.
    let admitted = |message: &str| -> Option<Judgement> {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", message]);
        let mut judged = None;
        let ended = admit(&NixCli, &options, &mut |step| {
            if let Step::Gated(report) = step {
                judged = report.claims.clone().map(|claims| claims.unwrap());
            }
        })
        .unwrap();
        assert_eq!(ended, Came::Admitted, "{message}");
        judged
    };
    let fix = |judged: Option<Judgement>| {
        let claim = judged.unwrap().judged.into_iter().find(|v| v.kind == "fix").unwrap();
        (claim.bearing, claim.said)
    };
    assert!(admitted("Start").is_none());

    // The fix, with a test that fails on the code before it: red, then green, and only the
    // named test ran against the parent's code.
    write("calc.py", "def absolute(x):\n    return -x if x < 0 else x\n");
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n\n\ndef test_negative():\n    assert absolute(-3) == 3\n",
    );
    let (bearing, said) = fix(admitted(
        "Mend negatives\n\nChange: fix\nRule: an absolute value is never negative\nTest: test_negative",
    ));
    assert_eq!(bearing, Bearing::BorneOut, "{said}");
    assert!(
        said.contains("test_negative failed against the parent's code"),
        "{said}"
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).unwrap();
    assert_eq!(red.taken, ["project/tests/test_calc.py"]);
    let run = state
        .path()
        .join("red")
        .join(&head)
        .join("state/runs")
        .join(red.run.unwrap());
    let step: serde_json::Value = serde_json::from_slice(&fs::read(run.join("steps/01_tests.json")).unwrap()).unwrap();
    assert_eq!(
        step["output"]["selected"],
        serde_json::json!(["tests/test_calc.py::test_negative"])
    );

    // A fix whose test passes on the code before it too does not show what was broken.
    write(
        "calc.py",
        "def absolute(x):\n    return -x if x < 0 else x\n\n\ndef double(x):\n    return 2 * x\n",
    );
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n\n\ndef test_negative():\n    assert absolute(-3) == 3\n\n\ndef test_zero():\n    assert absolute(0) == 0\n",
    );
    let (bearing, said) = fix(admitted("Zero\n\nChange: fix\nTest: test_zero"));
    assert_eq!(bearing, Bearing::NotBorneOut, "{said}");
    assert!(said.contains("passes against the parent's code too"), "{said}");

    // A fix whose test calls what the fix adds cannot run against the code before it:
    // unobserved, saying how a test could show red.
    write(
        "calc.py",
        "def absolute(x):\n    return -x if x < 0 else x\n\n\ndef double(x):\n    return 2 * x\n\n\ndef halve(x):\n    return x / 2\n",
    );
    write(
        "tests/test_halve.py",
        "from calc import halve\n\n\ndef test_halves():\n    assert halve(4) == 2\n",
    );
    let (bearing, said) = fix(admitted("Halve\n\nChange: fix\nTest: test_halves"));
    assert_eq!(bearing, Bearing::Unobserved, "{said}");
    assert!(said.contains("needs what the fix added"), "{said}");
}

/// A Rust file's test modules are told from its code, whatever the code holds that looks
/// like a brace or an attribute: in a comment, a string (raw or not), a character, a byte,
/// a lifetime, a nested module, a module that is `pub` or not under test.
#[test]
fn a_rust_files_test_modules_are_told_from_its_code() {
    use crate::inline_tests::{splice, test_modules};
    let code = r##"//! A crate. #[cfg(test)] mod no { }
use std::fmt;

/* a } brace /* nested { */ in a comment */
pub fn brace() -> &'static str {
    let _ = '{';
    let _ = b'}';
    let _ = b'\'';
    let _ = '\'';
    let _ = '\u{7D}';
    let _: &[u8] = b"}";
    let _ = r#"} "and" a quote"#;
    "{"
}

pub(crate) mod inner {
    #[cfg(test)]
    mod nested_tests {
        #[test]
        fn not_top_level() {}
    }
    pub fn f<'a>(x: &'a str) -> &'a str { x }
}

#[cfg(not(test))]
mod production {}

mod plain { fn g() {} }
"##;
    let tests = "#[cfg(test)]\n#[allow(unused)]\nmod tests {\n    use super::*;\n    #[test]\n    fn brace_is_open() {\n        assert_eq!(brace(), \"{\");\n        let _ = '}';\n    }\n}\n";
    let more = "#[allow(dead_code)]\n#[cfg(test)]\npub(crate) mod more_tests {\n    #[test]\n    fn one() { let _ = r\"}\"; }\n}";
    let file = format!("{code}\n{tests}\n{more}\n");
    let found = test_modules(&file);
    assert_eq!(
        found.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["tests", "more_tests"],
        "{found:?}"
    );
    assert_eq!(&file[found[0].span.clone()], tests.trim_end());
    assert_eq!(&file[found[1].span.clone()], more);

    // The parent's code with the commit's tests: the code the fix changed is the parent's,
    // a test module it changed is its own, one it added is put at the end, one it removed
    // goes.
    let fixed = code.replace("\"{\"\n}", "\"{\" // mended\n}");
    let changed_tests = tests.replace("brace_is_open", "brace_still_open");
    let added = "#[cfg(test)]\nmod added {\n    #[test]\n    fn new() {}\n}";
    let parent = format!("{code}\n{tests}\n{more}\n");
    let commit = format!("{fixed}\n{changed_tests}\n{added}\n");
    let spliced = splice(&parent, &commit).unwrap();
    assert_eq!(spliced, format!("{code}\n{changed_tests}\n\n\n{added}\n"));
    assert!(!spliced.contains("mended") && !spliced.contains("more_tests"));
    // Tests unchanged, or none on either side: nothing to take.
    assert_eq!(splice(&parent, &format!("{fixed}\n{tests}\n{more}\n")), None);
    assert_eq!(splice(code, &fixed), None);
}

/// Whatever the code and the tests, the parent's file with the commit's test modules is the
/// parent's code and the commit's tests.
#[test]
fn a_splice_is_the_parents_code_and_the_commits_tests() {
    use proptest::prelude::*;
    let pieces = [
        "fn a() {}",
        "pub fn b<'a>(x: &'a str) -> &'a str { x }",
        "const C: char = '}';",
        "const D: &str = \"{ #[cfg(test)] mod e {\";",
        "const R: &str = r#\"}\"#;",
        "// } a comment {",
        "/* #[cfg(test)] mod f { */",
        "mod g { #[cfg(test)] mod h { fn i() {} } }",
        "#[cfg(not(test))]\nmod j {}",
        "impl std::fmt::Debug for K { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, \"{{}}\") } }",
    ];
    let module = |name: &str, body: &str| format!("#[cfg(test)]\nmod {name} {{\n    {body}\n}}");
    let bodies = [
        "#[test] fn t() {}",
        "fn u() { let _ = '{'; }",
        "use super::*; #[test] fn v() { assert!(true) }",
    ];
    let code = prop::collection::vec(0..pieces.len(), 0..6)
        .prop_map(move |chosen| chosen.iter().map(|i| pieces[*i]).collect::<Vec<_>>().join("\n"));
    let tests = (0..bodies.len()).prop_map(move |i| module("tests", bodies[i]));
    let inputs = (code.clone(), code, tests.clone(), tests);
    crate::properties::holds(&inputs, |(parent_code, commit_code, parent_tests, commit_tests)| {
        let parent = format!("{parent_code}\n{parent_tests}\n");
        let commit = format!("{commit_code}\n{commit_tests}\n");
        let expected = (parent_tests != commit_tests).then(|| format!("{parent_code}\n{commit_tests}\n"));
        prop_assert_eq!(crate::inline_tests::splice(&parent, &commit), expected);
        Ok(())
    });
}

/// Real Nix: a Rust crate declared with `lib.cargo` whose tests are written beside their
/// code (`#[cfg(test)] mod tests` in `src/lib.rs`), and which declares no `testFiles`. A
/// fix's test is run against the parent's code all the same: the parent's file with the
/// commit's test module in it. Red, then green.
#[test]
fn real_nix_a_fixs_test_written_beside_its_code_is_run_against_the_parents_code() {
    use crate::admit::{AdmitOptions, Step};
    use crate::claims::{Bearing, Judgement};
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let krate = project.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{ inherit pkgs shell; src = ./crate; }};
      provable.targets.main = {{
        checks.{system:?} = [ "tests" ];
        claims = "uncontradicted";
      }};
    }};
}}
"#,
            helpers = helpers.display(),
            crates = crates.display()
        ),
    )
    .unwrap();
    // A bug: half of a number is a third of it. Its test module beside it.
    let lib = |code: &str, tests: &str| {
        fs::write(
            krate.join("src/lib.rs"),
            format!(
                "pub fn halve(x: u32) -> u32 {{\n    {code}\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{tests}}}\n"
            ),
        )
        .unwrap()
    };
    let zero = "\n    #[test]\n    fn zero() {\n        assert_eq!(halve(0), 0);\n    }\n";
    let four = "\n    #[test]\n    fn four() {\n        assert_eq!(halve(4), 2);\n    }\n";
    lib("x / 3", zero);
    let git = |args: &[&str]| git_in(project.path(), args);
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    run_in(project.path(), "nix", &["flake", "lock"]);
    let options = AdmitOptions {
        flake: project.path().into(),
        state: state.path().into(),
        target: "main".into(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        binary_cache: Default::default(),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        of: Default::default(),
    };
    let admitted = |message: &str| -> Option<Judgement> {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", message]);
        let mut judged = None;
        let ended = admit(&NixCli, &options, &mut |step| {
            if let Step::Gated(report) = step {
                judged = report.claims.clone().map(|claims| claims.unwrap());
            }
        })
        .unwrap();
        assert_eq!(ended, Came::Admitted, "{message}");
        judged
    };
    assert!(admitted("Start").is_none());

    // The fix changes the code and adds a test in the same file: only the test is taken
    // into the parent's file, and it fails there.
    lib("x / 2", &format!("{zero}{four}"));
    let judged = admitted("Halve\n\nChange: fix\nRule: half of a number is half of it\nTest: four").unwrap();
    let claim = judged.judged.into_iter().find(|v| v.kind == "fix").unwrap();
    assert_eq!(claim.bearing, Bearing::BorneOut, "{}", claim.said);
    assert!(
        claim.said.contains("four failed against the parent's code"),
        "{}",
        claim.said
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).unwrap();
    assert_eq!(
        (red.taken.clone(), red.spliced.clone()),
        (vec![], vec!["crate/src/lib.rs".to_owned()])
    );
    // What ran is the parent's code with the commit's tests.
    let ran = git(&["show", &format!("{}:crate/src/lib.rs", red.tree.unwrap())]);
    assert!(ran.contains("x / 3") && ran.contains("fn four()"), "{ran}");

    // The target requires claims no observation contradicts, and red is part of that: a
    // fix whose test passes on the code before it too is refused before it is published.
    let six = "\n    #[test]\n    fn six() {\n        assert_eq!(halve(6), 3);\n    }\n";
    lib("x >> 1", &format!("{zero}{four}{six}"));
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-q",
        "-m",
        "Shift\n\nChange: fix\nRule: halving is a shift\nTest: six",
    ]);
    let mut judged = None;
    let ended = admit(&NixCli, &options, &mut |step| {
        if let Step::Gated(report) = step {
            judged = Some(report.admission.requirements.clone());
        }
    })
    .unwrap();
    assert_eq!(ended, Came::Refused);
    let requirements = judged.unwrap();
    let claims = requirements.iter().find(|r| r.kind == "claims").unwrap();
    assert!(!claims.met, "{claims:?}");
    assert!(
        claims.why.as_deref().unwrap_or_default()
            == "fix: green: six passed; red: it passes against the parent's code too, so it does not show what was broken",
        "{claims:?}"
    );

    // The target now requires the check on another system too, whose part no machine has
    // made: the gate that looks before red does not wait for it, so it does not admit.
    // Red runs all the same, from this system's part, which is met: the commit's test ran
    // here, and against the parent's code.
    let other = match system.as_str() {
        "x86_64-linux" => "aarch64-darwin",
        _ => "x86_64-linux",
    };
    let flake_file = project.path().join("flake.nix");
    let declared = fs::read_to_string(&flake_file).unwrap();
    let both = declared
        .replace(
            "      provable.targets.main = {",
            &format!(
                "      provable.checks.{other:?} = plib.cargo {{\n        pkgs = nixpkgs.legacyPackages.{other:?};\n        shell = nixpkgs.legacyPackages.{other:?}.mkShell {{ }};\n        src = ./crate;\n      }};\n      provable.targets.main = {{"
            ),
        )
        .replace(
            "        claims = \"uncontradicted\";",
            &format!("        checks.{other:?} = [ \"tests\" ];\n        claims = \"uncontradicted\";"),
        );
    assert_ne!(both, declared);
    fs::write(&flake_file, both).unwrap();
    let eight = "\n    #[test]\n    fn eight() {\n        assert_eq!(halve(8), 4);\n    }\n";
    lib("x / 2", &format!("{zero}{four}{six}{eight}"));
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-q",
        "-m",
        "Divide\n\nChange: fix\nRule: halving is a division\nTest: eight",
    ]);
    let mut unmet = vec![];
    let ended = admit(&NixCli, &options, &mut |step| {
        if let Step::Gated(report) = step {
            unmet = report
                .admission
                .requirements
                .iter()
                .filter(|r| !r.met)
                .map(|r| (r.kind, r.system.clone()))
                .collect();
        }
    })
    .unwrap();
    // Refused for the other system's part alone.
    assert_eq!(ended, Came::Refused);
    assert!(
        !unmet.is_empty() && unmet.iter().all(|(kind, on)| *kind == "check" && on == other),
        "{unmet:?}"
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).expect("red ran though the first gate did not admit");
    assert_eq!(red.spliced, ["crate/src/lib.rs"]);
    let [ran] = &red.tests[..] else {
        panic!("{:?}", red.tests)
    };
    assert_eq!(
        (ran.test.as_str(), ran.outcome.as_deref()),
        ("eight", Some("passed")),
        "{}",
        red.said
    );
}
