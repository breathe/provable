//! How a check is keyed, run, supervised and reported (`crate::check`).

use super::*;

#[test]
fn a_pass_is_reused_a_failure_runs_again_and_a_changed_input_is_named() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src-1");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The passing check reads its inputs and its environment, and runs in a writable copy of
    // the inputs inside its HOME; the failing one says why.
    let pass = acts(
        store.path(),
        "pass",
        &[
            "file a.txt exists",
            "empty $PROVABLE_INPUTS$PROVABLE_CHECK",
            "same $HOME ..",
            "ends $HOME /unit",
            // What it would otherwise ask the machine is the same on every machine.
            "is $TZ UTC",
            "is $LC_ALL C.UTF-8",
            "is $OPENSSL_CONF /dev/null",
            "append a.txt 1",
            "empty $CARGO_MANIFEST_DIR",
            "say ok",
        ],
    );
    let fail = acts(store.path(), "fail", &["warn broken", "exit 3"]);
    let nix = FakeNix::new(store.path(), vec![spec("lint", &fail, &src), spec("unit", &pass, &src)]);
    let options = plain_options(state.path());
    // The parent's environment is not passed to a check: the test runner sets this one here,
    // and the passing check requires it to be absent.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
    let commit = "1".repeat(40);
    *nix.head.borrow_mut() = Some(commit.clone());

    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("lint".into(), State::Failed), ("unit".into(), State::Succeeded)]
    );
    assert!(!first.all_passed());
    let lint = &first.outcomes[0].record;
    let cause = lint.cause.as_ref().unwrap();
    assert_eq!(cause.code, "check_failed");
    assert_eq!(cause.details["exit_code"], 3);
    // A failed check's scratch is kept and named, outside the state directory; a pass's is gone.
    let kept = PathBuf::from(cause.details["scratch"].as_str().unwrap());
    assert!(kept.is_dir() && !kept.starts_with(state.path()), "{kept:?}");
    let passed_work = PathBuf::from(&first.outcomes[1].record.processes[0].directory);
    assert!(passed_work.ends_with("unit/inputs"), "{passed_work:?}");
    assert!(!passed_work.exists(), "{passed_work:?}");
    assert_eq!(cause.details["log_tail"].as_array().unwrap().last().unwrap(), "broken");
    // The step says its start and its end as events, recorded beside its log and not in
    // it: the start before any output, the end after all of it, with the state its record
    // has. The log holds the header and what the command printed, and nothing else.
    let lint_log = fs::read_to_string(first.run_dir.join("logs/lint.log")).unwrap();
    let events = provable_observation::sample::events(&crate::events::file(&first.run_dir, "lint")).unwrap();
    let said: Vec<(&str, Option<&str>)> = events
        .iter()
        .map(|e| {
            let value = e.value.as_ref().unwrap();
            (value["phase"].as_str().unwrap(), value["state"].as_str())
        })
        .collect();
    assert_eq!(said, [("started", None), ("ended", Some("Failed"))], "{events:?}");
    assert!(events.iter().all(|event| event.by == "provable"));
    let header = lint_log.lines().next().unwrap().len() as u64 + 1;
    assert_eq!(
        (events[0].log_bytes, events[1].log_bytes),
        (header, lint_log.len() as u64)
    );
    assert_eq!(lint_log.trim_end().lines().last().unwrap(), "broken");
    assert_eq!(first.outcomes[1].record.output["reuse_summary"], "ran: no earlier pass");
    assert_eq!(first.outcomes[1].record.processes[0].exit_code, Some(0));
    assert_eq!(nix.realised.borrow().len(), 2, "both checks' programs were realised");

    // The records are in the store under the run.
    let records = DirectoryStore::new(state.path());
    let names = records
        .list(&provable_records::Name::new(format!("runs/{}/steps", first.run)).unwrap())
        .unwrap();
    assert_eq!(names.len(), 2);
    let stored: provable_steps::StepRecord = provable_records::read(&records, &names[1]).unwrap().unwrap();
    assert_eq!(stored, first.outcomes[1].record);
    // The step names the commit it ran from. Its pass names that commit, the provable that
    // ran it and the manifest of its inputs, which is stored.
    assert_eq!(
        stored.output["source"],
        serde_json::json!({ "revision": commit, "dirty": false })
    );
    let stored_pass: serde_json::Value = serde_json::from_slice(
        &fs::read(
            state
                .path()
                .join(format!("passes/{}.json", stored.key.as_ref().unwrap())),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(stored_pass["schema"], "provable.pass.v13");
    assert_eq!(
        stored_pass["key_inputs"]["runner"],
        provable_judgement::keying::runner("test-system", false)
    );
    assert_eq!(stored_pass["source"], stored.output["source"]);
    assert!(
        Path::new(stored_pass["provable"].as_str().unwrap()).is_file(),
        "{stored_pass}"
    );
    let manifest =
        provable_judgement::read_manifest(&records, stored_pass["inputs_manifest"].as_str().unwrap()).unwrap();
    assert_eq!(manifest.entries.keys().collect::<Vec<_>>(), [".", "a.txt"]);

    // Again: the pass is reused without running or realising; the failure runs again.
    nix.realised.borrow_mut().clear();
    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        [("lint".into(), State::Failed), ("unit".into(), State::Reused)]
    );
    let unit = &second.outcomes[1].record;
    assert!(unit.processes.is_empty());
    assert_eq!(
        unit.reused_from.as_deref(),
        Some(format!("passes/{}.json", unit.key.as_ref().unwrap()).as_str())
    );
    assert_eq!(nix.realised.borrow().len(), 1, "only the failing check was realised");

    // New inputs: the pass misses, and the record names the inputs and the file.
    let src2 = store.path().join("src-2");
    fs::create_dir(&src2).unwrap();
    fs::write(src2.join("a.txt"), "two").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src2)];
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), [("unit".into(), State::Succeeded)]);
    assert_eq!(
        third.outcomes[0].record.output["reuse_summary"],
        "ran: inputs changed since 111111111111 (1 file: ~a.txt)"
    );
    assert_eq!(
        phase_names(&third.outcomes[0].record),
        [
            "key", "realise", "manifest", "explain", "copy", "watch", "command", "marks"
        ]
    );
}

#[test]
fn a_check_outside_the_store_fails_unkeyed_and_an_unknown_name_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                name: "bare".into(),
                command: vec!["sh".into(), "-c".into(), "true".into()],
                inputs: store.path().join("src").to_str().unwrap().into(),
                realise: vec![],
                shell: None,
                env: Default::default(),
                cache: vec![],
                timeout: None,
                cache_slot: None,
                outputs: None,
                consumes: Default::default(),
                each: Default::default(),
                members: Default::default(),
                copies: vec![],
                needs: vec![],
                always: false,
                generates: None,
                host: false,
                network: false,
                gpu: false,
                exclusive: vec![],
                borrows: Default::default(),
                on: Default::default(),
                alone: false,
                detached: false,
                silent: false,
                not_now: None,
                summary: None,
                test_files: vec![],
                select_tests: None,
                selected: vec![],
            },
            Spec {
                name: "unit".into(),
                command: vec!["/bin/sh".into(), "-c".into(), "true".into()],
                inputs: store.path().join("src").to_str().unwrap().into(),
                realise: vec![],
                shell: None,
                env: Default::default(),
                cache: vec![],
                timeout: None,
                cache_slot: None,
                outputs: None,
                consumes: Default::default(),
                each: Default::default(),
                members: Default::default(),
                copies: vec![],
                needs: vec![],
                always: false,
                generates: None,
                host: false,
                network: false,
                gpu: false,
                exclusive: vec![],
                borrows: Default::default(),
                on: Default::default(),
                alone: false,
                detached: false,
                silent: false,
                not_now: None,
                summary: None,
                test_files: vec![],
                select_tests: None,
                selected: vec![],
            },
        ],
    );
    let mut options = plain_options(state.path());
    // A store path is required of the program, and a bare name needs a shell to be found on.
    let report = check(&nix, &options).unwrap();
    for outcome in &report.outcomes {
        assert_eq!(outcome.record.state, State::Failed);
        assert_eq!(outcome.record.cause.as_ref().unwrap().code, "unkeyable_check");
    }
    assert!(
        report.outcomes[0]
            .record
            .cause
            .as_ref()
            .unwrap()
            .summary
            .contains("no shell")
    );

    // A run says it is beginning before it says what it runs, at a time no later.
    let said = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(report.run_dir.join(file)).unwrap()).unwrap()
    };
    let (began, means) = (said("began.json"), said("run.json"));
    assert_eq!(began["schema"], "provable.attempt.v2");
    assert_eq!(
        (&began["kind"], &began["name"]),
        (&"run".into(), &report.run.as_str().into())
    );
    assert_eq!(began["pid"], std::process::id());
    assert!(began["began"].as_str().unwrap() <= means["started"].as_str().unwrap());
    assert_eq!(said("ended.json")["came"], "reported");

    // And one that ends with no report says why where a reader finds it, having never said
    // what it runs.
    options.only = vec!["nope".into()];
    let why = check(&nix, &options).unwrap_err();
    assert!(why.contains("no check named"));
    let mut runs: Vec<PathBuf> = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    runs.sort();
    let last = runs.last().unwrap();
    assert!(last.join("began.json").is_file() && !last.join("run.json").exists());
    let ended: serde_json::Value = serde_json::from_slice(&fs::read(last.join("ended.json")).unwrap()).unwrap();
    assert_eq!(
        (&ended["came"], &ended["said"]),
        (&"stopped".into(), &why.as_str().into())
    );
}

/// The whole path through the real `nix` command: a flake with no inputs declares a check
/// whose program and inputs are copied to the store at evaluation.
#[test]
fn real_nix_evaluates_runs_and_reuses_a_flake_check() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        ..plain_options(state.path())
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(states(&first), [("answer".into(), State::Succeeded)], "{first:#?}");
    let command = &first.outcomes[0].record.processes[0].program;
    assert!(command.starts_with("/nix/store/"), "{command}");

    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second), [("answer".into(), State::Reused)]);
}

/// A run takes its source once, at its start, and nothing the checkout does afterwards
/// reaches it (docs/design.md, A run's subject). Through real Git and the real `nix`
/// command: a proof of the working tree is held open while a tracked input, the flake, the
/// index and a document change and a commit is made, and it runs, reports and records
/// exactly the tree it took; the next proof sees the new one. A proof of the index is of the
/// index alone, a partly staged file as staged. A commit whose tree a snapshot was of reuses
/// its pass; a changed input does not.
#[test]
fn real_nix_a_run_is_of_its_source_as_it_was_taken_whatever_the_checkout_does_meanwhile() {
    use crate::subject::Of;
    use provable_steps::runs::{Asked, Kind};
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| git_in(repo.path(), args);
    let system = NixCli.system().unwrap();
    test_tool_as(repo.path(), "tool");
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::create_dir(repo.path().join("docs")).unwrap();
    fs::write(repo.path().join("src/value.txt"), "1\n").unwrap();
    fs::write(repo.path().join("docs/notes.md"), "one\n").unwrap();
    // `answer` says the value its inputs hold; `held` also says it started, and waits to be
    // let go; `extra` exists only once the flake is changed.
    let flake = |extra: bool| {
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      answer = {{ command = [ ./tool "--steps" "take value value.txt" "say value=$value" ]; inputs = ./src; }};
      held = {{
        command = [ ./tool "--steps" "say started" "sleep 4" "take value value.txt" "say value=$value" ];
        inputs = ./src;
      }};{extra}
    }};
  }};
}}
"#,
            extra = if extra {
                " extra = { command = [ ./tool ]; inputs = ./docs; };".to_owned()
            } else {
                String::new()
            },
        )
    };
    fs::write(repo.path().join("flake.nix"), flake(false)).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let first = git(&["rev-parse", "HEAD"]);
    let options = |of: Of, only: &[&str]| Options {
        flake: repo.path().into(),
        only: only.iter().map(|name| (*name).to_owned()).collect(),
        of,
        ..plain_options(state.path())
    };
    let said = |report: &crate::report::Report, check: &str| {
        fs::read_to_string(report.run_dir.join("logs").join(format!("{check}.log"))).unwrap()
    };
    let state_of = |report: &crate::report::Report, check: &str| {
        report.outcomes.iter().find(|o| o.name == check).unwrap().record.state
    };

    // The working tree, changed and not committed, is proven, and held open while the
    // checkout moves on in every way it can.
    fs::write(repo.path().join("src/value.txt"), "2\n").unwrap();
    let held = std::thread::scope(|scope| {
        let run = scope.spawn(|| check(&NixCli, &options(Of::WorkingTree, &["held"])).unwrap());
        // A confined check writes only its own folders: it says it started in its log.
        let started = || {
            fs::read_dir(state.path().join("runs"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|run| {
                    fs::read_to_string(run.path().join("logs/held.log")).is_ok_and(|log| log.contains("started"))
                })
        };
        let began = std::time::Instant::now();
        while !started() {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(60),
                "the held check never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        fs::write(repo.path().join("src/value.txt"), "3\n").unwrap();
        fs::write(repo.path().join("flake.nix"), flake(true)).unwrap();
        fs::write(repo.path().join("docs/notes.md"), "two\n").unwrap();
        git(&["add", "docs/notes.md"]);
        git(&["commit", "-q", "-m", "two"]);
        // All of that while the check ran: it sleeps before it reads its input, and a
        // confined check reaches nothing of the test's to be told when to go on.
        let moved = provable_steps::timestamp(std::time::SystemTime::now());
        (run.join().unwrap(), moved)
    });
    let (held, moved) = held;
    let ended = held.outcomes[0].record.ended.clone().unwrap();
    assert!(
        moved < ended,
        "the checkout moved at {moved}, after the check ended at {ended}"
    );
    // It ran on what it took, and says and records that, not what the checkout became.
    assert_eq!(state_of(&held, "held"), State::Succeeded, "{held:#?}");
    assert!(said(&held, "held").contains("value=2"), "{}", said(&held, "held"));
    let subject = held.subject.clone().unwrap();
    assert_eq!(
        (subject.asked, subject.kind, subject.parent.as_deref()),
        (Asked::WorkingTree, Kind::Snapshot, Some(first.as_str()))
    );
    let record = &held.outcomes[0].record;
    assert_eq!(
        record.output["source"],
        serde_json::json!({ "revision": first, "dirty": true })
    );

    // The next proof is of the checkout as it is now: the new value, and the new check.
    let next = check(&NixCli, &options(Of::WorkingTree, &[])).unwrap();
    assert!(said(&next, "answer").contains("value=3"));
    assert!(next.outcomes.iter().any(|o| o.name == "extra"), "{next:#?}");

    // The index, with a file staged and changed again since: proven as staged.
    fs::write(repo.path().join("src/value.txt"), "4\n").unwrap();
    git(&["add", "src/value.txt"]);
    fs::write(repo.path().join("src/value.txt"), "5\n").unwrap();
    let staged = check(&NixCli, &options(Of::Staged, &["answer"])).unwrap();
    assert_eq!(staged.subject.as_ref().unwrap().asked, Asked::Index);
    assert!(
        said(&staged, "answer").contains("value=4"),
        "{}",
        said(&staged, "answer")
    );

    // Committed as it was staged, the commit finds the snapshot's pass under its key: no
    // check runs again for it.
    git(&["commit", "-q", "-m", "three"]);
    let committed = check(&NixCli, &options(Of::Rev("HEAD".into()), &["answer"])).unwrap();
    assert_eq!(committed.subject.as_ref().unwrap().kind, Kind::Commit);
    assert_eq!(state_of(&committed, "answer"), State::Reused);
    // The working tree holds what was proven in no run: it runs.
    let changed = check(&NixCli, &options(Of::WorkingTree, &["answer"])).unwrap();
    assert_eq!(state_of(&changed, "answer"), State::Succeeded);
    assert!(said(&changed, "answer").contains("value=5"));
    // And the same snapshot again is the same commit: nothing runs.
    let again = check(&NixCli, &options(Of::WorkingTree, &["answer"])).unwrap();
    assert_eq!(
        again.subject.as_ref().unwrap().commit,
        changed.subject.as_ref().unwrap().commit
    );
    assert_eq!(state_of(&again, "answer"), State::Reused);
}

/// Real Nix: a run says what it was asked to be of and what that came to, and a gate says
/// that a commit's tree was proven before only of a run in which all it requires passed
/// under the commit's own keys. A run of some of the checks is not called a proof, nor is
/// one whose check read the revision, nor passes made for another tree. A snapshot is not
/// admitted, by its commit's id either, and one Git let go is an error, not another source.
#[test]
fn real_nix_a_gate_says_which_run_proved_a_commits_tree_and_calls_no_part_of_one_a_proof() {
    use crate::admit::{AdmitOptions, Step};
    use crate::subject::Of;
    use provable_steps::runs::{Asked, Kind};
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| git_in(repo.path(), args);
    let system = NixCli.system().unwrap();
    test_tool_as(repo.path(), "tool");
    fs::create_dir(repo.path().join("src")).unwrap();
    let write = |file: &str, text: &str| fs::write(repo.path().join(file), text).unwrap();
    write("src/value.txt", "1\n");
    write("notes.md", "one\n");
    write(
        "flake.nix",
        &format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      answer = {{ command = [ ./tool "--steps" "say answer" ]; inputs = ./src; }};
      other = {{ command = [ ./tool "--steps" "say other" ]; inputs = ./src; }};
      stamped = {{ command = [ ./tool "--steps" "say ${{self.rev or "none"}}" ]; inputs = ./src; }};
    }};
    provable.targets.main.systems = [ {system:?} ]; provable.targets.main.except.{system:?}.stamped = "it reads the revision";
    provable.targets.stamped.systems = [ {system:?} ];
  }};
}}
"#
        ),
    );
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let prove = |of: Of, only: &[&str]| {
        check(
            &NixCli,
            &Options {
                flake: repo.path().into(),
                only: only.iter().map(|name| (*name).to_owned()).collect(),
                of,
                ..plain_options(state.path())
            },
        )
    };
    let gate = |target: &str, of: Of| {
        let mut said = None;
        let options = AdmitOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            target: target.into(),
            cache: no_cache(),
            binary_cache: Default::default(),
            wait: Default::default(),
            hints: vec![],
            interrupted: Default::default(),
            jobs: 1,
            observer: None,
            of,
        };
        let ended = admit(&NixCli, &options, &mut |step| {
            if let Step::Gated(report) = step {
                said = Some(report.earlier.clone());
            }
        });
        ended.map(|ended| (ended, said.expect("the gate reported")))
    };
    let begun = |run: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(state.path().join("runs").join(run).join("run.json")).unwrap()).unwrap()
    };

    // The index is `HEAD`'s: asked for as the index, and a commit all the same.
    let same = prove(Of::Staged, &["answer"]).unwrap();
    let head = git(&["rev-parse", "HEAD"]);
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    assert_eq!(
        begun(&same.run)["subject"],
        serde_json::json!({ "asked": "index", "kind": "commit", "commit": head, "tree": tree })
    );
    assert_eq!(
        same.subject.unwrap().said(),
        format!("the index, which is commit {}", &head[..12])
    );

    // A staged tree, proven whole, then committed as it was.
    write("src/value.txt", "2\n");
    git(&["add", "src/value.txt"]);
    let staged = prove(Of::Staged, &[]).unwrap();
    assert!(staged.all_passed());
    let snapshot = staged.subject.clone().unwrap();
    assert_eq!((snapshot.asked, snapshot.kind), (Asked::Index, Kind::Snapshot));
    assert_eq!(
        begun(&staged.run)["subject"],
        serde_json::json!({
            "asked": "index", "kind": "snapshot", "commit": snapshot.commit, "tree": snapshot.tree, "parent": head,
        })
    );
    // Named by its id it is a snapshot still, and no gate takes it.
    let named = prove(Of::Rev(snapshot.commit.clone()), &["answer"]).unwrap();
    let again = named.subject.unwrap();
    assert_eq!((again.asked, again.kind), (Asked::Commit, Kind::Snapshot));
    assert_eq!(again.parent.as_deref(), Some(head.as_str()));
    let refused = gate("main", Of::Rev(snapshot.commit.clone())).unwrap_err();
    assert!(refused.contains("this is snapshot"), "{refused}");

    git(&["commit", "-q", "-m", "two"]);
    let (ended, earlier) = gate("main", Of::Rev("HEAD".into())).unwrap();
    let earlier = earlier.unwrap();
    assert_eq!(ended, Came::Admitted);
    assert_eq!((&earlier.run, earlier.whole()), (&staged.run, true), "{earlier:?}");
    assert_eq!(earlier.subject.tree, git(&["rev-parse", "HEAD^{tree}"]));
    let said = earlier.said("main");
    assert!(
        said.contains("was proven before") && said.contains("the index, as snapshot") && said.contains("each of the 2"),
        "{said}"
    );
    // For a target that also requires what reads the revision, the same run is no proof:
    // that check has another key in the commit, and ran again for it.
    let (ended, earlier) = gate("stamped", Of::Rev("HEAD".into())).unwrap();
    let earlier = earlier.unwrap();
    assert_eq!(ended, Came::Admitted);
    assert_eq!((earlier.passed, earlier.required), (2, 3), "{earlier:?}");
    assert_eq!(earlier.other_key, ["stamped"]);
    let said = earlier.said("stamped");
    assert!(
        said.contains("not proven") && said.contains("2 of the 3") && said.contains("(stamped)"),
        "{said}"
    );

    // Some of what is required, proven of the staged tree: said as that, not as a proof.
    write("src/value.txt", "3\n");
    git(&["add", "src/value.txt"]);
    let part = prove(Of::Staged, &["answer"]).unwrap();
    let lost = part.subject.clone().unwrap().commit;
    git(&["commit", "-q", "-m", "three"]);
    let (ended, earlier) = gate("main", Of::Rev("HEAD".into())).unwrap();
    let earlier = earlier.unwrap();
    assert_eq!(ended, Came::Admitted);
    assert_eq!((&earlier.run, earlier.passed, earlier.required), (&part.run, 1, 2));
    assert!(
        !earlier.whole() && earlier.said("main").contains("not proven"),
        "{earlier:?}"
    );

    // Another tree whose every pass is reused: nothing says that this tree was proven.
    write("notes.md", "two\n");
    git(&["commit", "-q", "-a", "-m", "four"]);
    let (ended, earlier) = gate("main", Of::Rev("HEAD".into())).unwrap();
    assert_eq!((ended, earlier), (Came::Admitted, None));

    // The gate alone, told a branch: it judges, and records, the commit the branch names.
    let judged = crate::gate::gate(
        &NixCli,
        &crate::gate::GateOptions {
            commit: Some("main".into()),
            ..plain_gate_options(repo.path(), state.path())
        },
    )
    .unwrap();
    assert!(judged.admission.admitted, "{:#?}", judged.admission);
    assert_eq!(judged.admission.commit, git(&["rev-parse", "main"]));

    // A snapshot Git has let go: said, and neither `HEAD` nor the checkout is taken for it.
    git(&["prune", "--expire=now"]);
    let runs = || fs::read_dir(state.path().join("runs")).unwrap().count();
    let before = runs();
    let gone = prove(Of::Rev(lost.clone()), &["answer"]).unwrap_err();
    assert!(gone.contains(&lost) && gone.contains("names no commit"), "{gone}");
    let stopped = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .flatten()
        .filter(|run| {
            let run = provable_steps::runs::Run::of(state.path(), run.file_name().to_str().unwrap());
            run.is_over() && run.record().unwrap().is_none()
        })
        .count();
    assert_eq!((runs(), stopped), (before + 1, 1));
}

/// Real Nix: what a run's checks read cannot be deleted from the store while it runs, by
/// anyone, and can once it has ended. What a killed run held goes with the next run, and
/// what a run still going holds does not.
#[test]
fn real_nix_a_run_holds_what_it_reads_until_it_ends() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let system = NixCli.system().unwrap();
    let go = state.path().join("go");
    test_tool_as(flake.path(), "tool");
    fs::create_dir(flake.path().join("src")).unwrap();
    // Of this test alone, so nothing else in the store holds it.
    fs::write(flake.path().join("src/value.txt"), state.path().display().to_string()).unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.slow = {{
      # A host check, so that it can be told when to go on.
      command = [ ./tool "--steps" "say started" "await {go}" "take value value.txt" "say value=$value" ];
      host = true;
      inputs = builtins.path {{ path = ./src; name = "read"; }};
    }};
  }};
}}
"#,
            go = go.display()
        ),
    )
    .unwrap();
    let inputs = NixCli.checks(flake.path(), &system).unwrap()[0].inputs.clone();
    let roots = cache.path().join("roots");
    let held = || -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&roots)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("run-"))
            .collect();
        names.sort();
        names
    };
    // One a killed run left, whose lock nobody holds, and one of a run that is going on.
    fs::create_dir_all(roots.join("run-killed")).unwrap();
    fs::write(roots.join("run-killed/lock"), "").unwrap();
    let going = crate::roots::hold_run(&NixCli, cache.path(), "going", &[]).unwrap();
    fs::create_dir_all(roots.join("run-killed")).unwrap();
    fs::write(roots.join("run-killed/lock"), "").unwrap();

    let options = Options {
        flake: flake.path().into(),
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        ..plain_options(state.path())
    };
    let report = std::thread::scope(|scope| {
        let run = scope.spawn(|| check(&NixCli, &options).unwrap());
        let started = || {
            fs::read_dir(state.path().join("runs"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|run| {
                    fs::read_to_string(run.path().join("logs/slow.log")).is_ok_and(|log| log.contains("started"))
                })
        };
        let began = std::time::Instant::now();
        while !started() {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(60),
                "the check never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(held().len(), 2, "{:?}", held());
        assert!(!held().contains(&"run-killed".to_owned()), "{:?}", held());
        let deleted = NixCli.delete(&inputs);
        fs::write(&go, "").unwrap();
        assert_eq!(deleted, Ok(false), "deleted while a run read it");
        run.join().unwrap()
    });
    assert!(report.all_passed(), "{report:#?}");
    assert_eq!(held(), ["run-going"]);
    assert_eq!(NixCli.delete(&inputs), Ok(true), "still held once the run ended");
    drop(going);
    assert_eq!(held(), Vec::<String>::new());
}

/// provable refuses a check it cannot read as it was meant: one with an attribute no check
/// has, and one whose attribute has a form provable gives no meaning. The flake declares them
/// as plain attribute sets, without `provable.lib.check`, and a misspelt `exclusive` that was
/// read past would leave the check sharing what it was to have alone. Real Nix.
#[test]
fn real_nix_a_check_provable_cannot_read_whole_is_refused() {
    let flake = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    let system = NixCli.system().unwrap();
    let read = |attributes: &str| {
        fs::write(
            flake.path().join("flake.nix"),
            format!(
                r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      sound = {{ command = [ "true" ]; inputs = ./src; }};
      measured = {{ {attributes} }};
    }};
  }};
}}
"#
            ),
        )
        .unwrap();
        NixCli.checks(flake.path(), &system)
    };
    let given = r#"command = [ "true" ]; inputs = ./src;"#;
    assert_eq!(read(given).unwrap().len(), 2);
    for (attributes, says) in [
        (format!("{given} exlcusive = true;"), "unknown attribute exlcusive"),
        (r#"command = [ "true" ];"#.to_owned(), "a check needs inputs"),
        (
            r#"command = [ "true" ]; inputs = ./src/value.txt;"#.to_owned(),
            "`inputs` is a folder",
        ),
        (format!("{given} exclusive = \"screen\";"), "`exclusive` is true"),
        (format!("{given} on = {{ every = 60; named = true; }};"), "`on` is"),
        (format!("{given} notNow = 256;"), "`notNow` is an exit code"),
        (format!("{given} testFiles = \"tests\";"), "`testFiles` is a list"),
        (format!("{given} members.one.timeout = 5;"), "`members` is"),
    ] {
        let refused = read(&attributes).unwrap_err();
        assert!(
            refused.contains(&format!("the check measured: {says}")),
            "{attributes}: {refused}"
        );
    }
}

/// `exclusive` says what a check has to itself: `true` the whole machine, a list the
/// machine-wide locks it names. `quiet = true`, the older name for the whole machine, is
/// read as the same. Through the real `nix` command.
#[test]
fn real_nix_an_exclusive_check_has_the_machine_or_the_locks_it_names() {
    let flake = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      machine = {{ command = [ "true" ]; inputs = ./src; exclusive = true; }};
      older = {{ command = [ "true" ]; inputs = ./src; quiet = true; }};
      screen = {{ command = [ "true" ]; inputs = ./src; exclusive = [ "screen" ]; }};
      plain = {{ command = [ "true" ]; inputs = ./src; }};
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let mut read: Vec<(String, bool, Vec<String>)> = NixCli
        .checks(flake.path(), &system)
        .unwrap()
        .into_iter()
        .map(|spec| (spec.name, spec.alone, spec.exclusive))
        .collect();
    read.sort();
    assert_eq!(
        read,
        [
            ("machine".into(), true, vec![]),
            ("older".into(), true, vec![]),
            ("plain".into(), false, vec![]),
            ("screen".into(), false, vec!["screen".to_owned()]),
        ]
    );
}

/// A flake that says so has every run of its checks start a recheck behind itself, with
/// no flag; one that does not, does not. Through the command, with real Nix.
#[test]
fn real_nix_a_flake_asks_for_a_recheck_behind_every_run() {
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    let declare = |setting: &str| {
        fs::write(
            flake.path().join("flake.nix"),
            format!(
                r#"{{
  outputs = {{ self }}: {{
    {setting}
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
  }};
}}
"#
            ),
        )
        .unwrap();
    };
    let provable = built_binary("provable");
    let checked = || {
        let output = std::process::Command::new(&provable)
            .args(["prove", "--flake"])
            .arg(flake.path())
            .arg("--cache")
            .arg(cache.path())
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{said}");
        said
    };
    declare("");
    let said = checked();
    assert!(!said.contains("recheck: started"), "{said}");
    declare("provable.recheckAfter = true;");
    let said = checked();
    assert!(said.contains("recheck: started behind this run"), "{said}");
    // It ran the pass again and said so in its log, which the run did not wait for.
    let log = flake.path().join(".provable/recheck.log");
    let began = std::time::Instant::now();
    while !fs::read_to_string(&log).is_ok_and(|log| log.contains("passes ran again")) {
        assert!(
            began.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            fs::read_to_string(&log)
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A relative state directory still gives a check absolute HOME and TMPDIR, which hold after
/// the check changes directory. (Found by running provable's own tests as a check.)
#[test]
fn a_check_gets_absolute_paths_from_a_relative_state_directory() {
    let store = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    // nextest runs each test in its own process, so changing directory touches no other test.
    std::env::set_current_dir(cwd.path()).unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let program = acts(
        store.path(),
        "moves",
        &[
            "chdir /",
            "file $HOME exists",
            "file $TMPDIR exists",
            "starts $TMPDIR / || exit 9",
        ],
    );
    let nix = FakeNix::new(store.path(), vec![spec("moves", &program, &src)]);
    let options = plain_options(&PathBuf::from("state"));
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("moves".into(), State::Succeeded)], "{report:#?}");
    assert!(report.run_dir.is_absolute());
}

/// A check past its timeout, and one that is interrupted, have their process groups
/// stopped, background jobs included; after an interrupt, later checks are recorded as not
/// started; a check that exits leaving a background job passes, with the stray named.
#[test]
fn checks_are_supervised_timeout_interrupt_and_strays() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    // Each leaves a background sleep and says its pid on its own output (its log, the one
    // place besides its folders a check may write), then waits or exits.
    let hang = acts(store.path(), "hang", &["leave 100", "sleep 100"]);
    let leave = acts(store.path(), "leave", &["leave 100"]);
    let timed = |name: &str, program: &str, timeout: Option<u64>| Spec {
        timeout,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![timed("a_slow", &hang, Some(1)), timed("b_strays", &leave, None)],
    );
    let options = plain_options(state.path());
    let gone = |report: &crate::report::Report, name: &str| {
        // In a process namespace of its own (Linux), the job's id as the command says it
        // names a process only there: nothing here can be asked about it by that number.
        // What says it is gone is the step's own record, which the caller reads, and the
        // namespace, whose processes all end with the one that made it.
        let record = &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
        if cfg!(target_os = "linux") && record.output["confined"] == "provable" {
            return record.output["supervision"]["gone"] == true;
        }
        let log = fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap();
        let said = log
            .lines()
            .find_map(|line| line.strip_prefix("pid "))
            .expect("the command says its job's pid");
        let pid: i32 = said.trim().parse().unwrap();
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(2) {
            // Asked of the system, with no signal sent: no such process.
            let process = rustix::process::Pid::from_raw(pid).unwrap();
            if rustix::process::test_kill_process(process) == Err(rustix::io::Errno::SRCH) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("a_slow".into(), State::Failed), ("b_strays".into(), State::Succeeded)],
        "{first:#?}"
    );
    let slow = &first.outcomes[0].record;
    assert_eq!(slow.cause.as_ref().unwrap().code, "timed_out");
    assert_eq!(slow.output["supervision"]["reason"], "timed_out");
    assert_eq!(slow.output["supervision"]["gone"], true);
    // How the run was held is in its record: followed with kqueue on macOS, below a holder
    // on Linux.
    let containment = if cfg!(target_os = "macos") { "followed" } else { "held" };
    assert_eq!(slow.output["supervision"]["containment"], containment);
    assert!(
        gone(&first, "a_slow"),
        "the timed-out check's background job is stopped"
    );
    let strays = &first.outcomes[1].record;
    // A stray is found and stopped by the supervisor. In a process namespace of its own
    // (Linux, under provable's confinement) there may be none left to find: the namespace's
    // processes all end when the command that began it does, before anyone looks.
    if !(cfg!(target_os = "linux") && strays.output["confined"] == "provable") {
        assert_eq!(strays.output["supervision"]["strays"], true);
    }
    assert!(gone(&first, "b_strays"), "a passing check's stray is stopped");
    assert!(!first.interrupted);

    // An interrupt while the first check runs: it fails, the next is not started.
    *nix.specs.borrow_mut() = vec![timed("a_slow", &hang, None), timed("b_strays", &leave, None)];
    let raise = std::sync::Arc::clone(&options.interrupted);
    // It runs once its log, in a run that is not the first, holds what it says first: however
    // long a busy machine takes to get there.
    let (runs, earlier) = (state.path().join("runs"), first.run_dir.clone());
    std::thread::spawn(move || {
        let runs_now = || {
            fs::read_dir(&runs).into_iter().flatten().flatten().any(|run| {
                run.file_name() != earlier.file_name().unwrap()
                    && fs::read_to_string(run.path().join("logs/a_slow.log")).is_ok_and(|log| log.contains("\npid "))
            })
        };
        let began = std::time::Instant::now();
        while !runs_now() && began.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        raise.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let second = check(&nix, &options).unwrap();
    assert!(second.interrupted);
    let codes: Vec<_> = second
        .outcomes
        .iter()
        .map(|o| (o.record.state, o.record.cause.as_ref().unwrap().code.as_str()))
        .collect();
    assert_eq!(
        codes,
        [(State::Failed, "interrupted"), (State::NotStarted, "interrupted")]
    );
    assert!(gone(&second, "a_slow"));
}

/// Committed content that a command generates, such as a pin of the machine's tools: the
/// check passes only when what it generates is what is committed, says which lines differ
/// when it is not, and `provable update` writes the generated files into the working tree.
/// With `always` it runs every time, so a machine that changed is noticed; a check that
/// `needs` it does not start when it failed; and the gate still reads its pass.
#[test]
fn generated_content_must_be_what_is_committed_and_update_writes_it() {
    use crate::gate::gate;
    use crate::run::update;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    // A fact of the machine, outside every key. It is in the store's folder, and no input,
    // because a check reads nothing of the home folder, and where a check runs these tests
    // every temporary folder is inside its home.
    let fact = store.path().join("tool_version");
    fs::write(&fact, "1\n").unwrap();
    let source = |name: &str, pin: Option<&str>| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), "one").unwrap();
        if let Some(pin) = pin {
            fs::write(src.join("pin.txt"), pin).unwrap();
        }
        src
    };
    let observe = acts(
        store.path(),
        "observe",
        &[
            &format!("take version {}", fact.display()),
            "write $GENERATED/pin.txt tool $version",
        ],
    );
    let build = acts(store.path(), "build", &[]);
    let specs = |src: &Path| {
        vec![
            Spec {
                needs: vec!["z_pin".into()],
                ..spec("a_build", &build, src)
            },
            Spec {
                generates: Some("GENERATED".into()),
                always: true,
                ..spec("z_pin", &observe, src)
            },
        ]
    };
    let one = source("src1", Some("tool 1\n"));
    let nix = FakeNix::new(store.path(), specs(&one));
    let options = Options {
        flake: tree.path().into(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let both = |pin: State, build: State| vec![("z_pin".to_owned(), pin), ("a_build".to_owned(), build)];

    // What it generates is what is committed: it passes, and the check that needs it runs.
    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), both(State::Succeeded, State::Succeeded), "{first:#?}");
    let pin = &first.outcomes[0].record;
    assert_eq!(pin.output["generated"], serde_json::json!({ "files": ["pin.txt"] }));
    let key = pin.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v13");
    assert_eq!(pass["key_inputs"]["generates"], "GENERATED");

    // It runs every time, pass or no pass, and says so; the other check is reused.
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), both(State::Succeeded, State::Reused));
    assert_eq!(
        second.outcomes[0].record.output["reuse_summary"],
        "ran: it runs every time (always)"
    );

    // Naming a check alone brings the checks it needs with it.
    let alone = Options {
        only: vec!["a_build".into()],
        flake: options.flake.clone(),
        cache: options.cache.clone(),
        ..plain_options(&options.state)
    };
    assert_eq!(
        states(&check(&nix, &alone).unwrap()),
        both(State::Succeeded, State::Reused)
    );

    // The machine changes: the check fails, names the lines and the command that fixes it,
    // and the check that needs it does not start, though it has a pass.
    fs::write(&fact, "2\n").unwrap();
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), both(State::Failed, State::NotStarted), "{third:#?}");
    let cause = third.outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "generated_differs");
    assert_eq!(
        cause.summary,
        "z_pin: what is committed is not what it generates (pin.txt: -tool 1 +tool 2); run `provable update z_pin`"
    );
    assert_eq!(
        cause.details["files"],
        serde_json::json!([{ "path": "pin.txt", "committed": true, "lines": ["-tool 1", "+tool 2"] }])
    );
    let waiting = third.outcomes[1].record.cause.clone().unwrap();
    assert_eq!(waiting.code, "needed_not_passed");
    assert_eq!(waiting.details["needs"], "z_pin");

    // The gate runs nothing and reads the commit: the pin it holds did pass.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["z_pin".to_owned(), "a_build".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = plain_gate_options(Path::new("."), state.path());
    assert!(gate(&nix, &gate_options).unwrap().admission.admitted);

    // `provable update` writes what is generated into the working tree, and nothing when it
    // is already there.
    let run_options = RunOptions {
        flake: tree.path().into(),
        check: String::new(),
        command: vec![],
        state: state.path().into(),
        cache: options.cache.clone(),
    };
    fs::write(tree.path().join("pin.txt"), "tool 1\n").unwrap();
    let updated = update(&nix, &run_options, &[]).unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(
        (updated[0].check.as_str(), &updated[0].files),
        ("z_pin", &vec![("pin.txt".to_owned(), true)])
    );
    assert_eq!(fs::read_to_string(tree.path().join("pin.txt")).unwrap(), "tool 2\n");
    let again = update(&nix, &run_options, &["z_pin".into()]).unwrap();
    assert_eq!(again[0].files, [("pin.txt".to_owned(), false)]);
    let error = update(&nix, &run_options, &["a_build".into()]).unwrap_err();
    assert!(error.contains("not a check that declares `generates`"), "{error}");

    // Committed as updated: everything passes, the build under a key that holds the new pin.
    *nix.specs.borrow_mut() = specs(&source("src2", Some("tool 2\n")));
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(states(&fourth), both(State::Succeeded, State::Succeeded), "{fourth:#?}");
    assert_eq!(
        fourth.outcomes[1].record.output["reuse"]["changed"],
        serde_json::json!(["inputs"])
    );

    // A generated file that is not in the inputs, and a command that generates nothing.
    *nix.specs.borrow_mut() = specs(&source("src3", None));
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert!(
        cause.summary.contains("pin.txt is not in its inputs"),
        "{}",
        cause.summary
    );
    let mut silent = specs(&one);
    silent[1].command = vec![build.clone()];
    *nix.specs.borrow_mut() = silent;
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "generated_nothing");

    // A check that needs one the flake does not declare is refused before anything runs.
    *nix.specs.borrow_mut() = vec![specs(&one).remove(0)];
    let error = check(&nix, &options).unwrap_err();
    assert!(error.contains("needs \"z_pin\", which is not declared"), "{error}");
}

/// A host check takes its tools from the machine: its program may be outside the store, and
/// it is given the caller's home folder and the system's `PATH`, which the step records.
/// Without `host`, a program outside the store cannot be keyed; with a shell, it is refused.
#[test]
fn a_host_check_runs_a_program_of_the_machine_with_the_callers_home() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let machine = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let home = std::env::var("HOME").unwrap();
    // HOME is the caller's, not the scratch folder, and PATH the system's.
    let tool = acts(
        machine.path(),
        "tool",
        &[
            "is $HOME $1",
            &format!("is $PATH {}", crate::prepared::HOST_PATH),
            // The machine's own time zone, locale and OpenSSL settings: nothing is pinned.
            "empty $TZ$LC_ALL$OPENSSL_CONF",
            "take line a.txt",
            "say $line",
        ],
    );
    let on_host = |host: bool| Spec {
        host,
        command: vec![tool.clone(), home.clone()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![on_host(true)]);
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    assert_eq!(record.kind, provable_steps::Kind::Observation);
    assert_eq!(
        record.output["host"],
        serde_json::json!({ "home": home, "path": crate::prepared::HOST_PATH })
    );
    let key = record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["key_inputs"]["host"], true);
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);

    *nix.specs.borrow_mut() = vec![on_host(false)];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "unkeyable_check");
    assert!(cause.summary.contains("not a host check"), "{}", cause.summary);

    let shell = ShellRef {
        path: format!("{}/shell", store.path().display()),
        drv: "shell.drv".into(),
    };
    *nix.specs.borrow_mut() = vec![Spec {
        shell: Some(shell),
        ..on_host(true)
    }];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "host_refused");
}

/// The end of a long output is what is read of it, so the last line names what fell short:
/// the checks that did not pass, or the requirements the gate found not met.
#[test]
fn what_fell_short_is_named_in_one_line() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let fail = acts(store.path(), "fail", &["exit 1"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("lint", &fail, &src),
            spec("unit", &pass, &src),
            spec("zeta", &fail, &src),
        ],
    );
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    assert_eq!(
        report.short_of().as_deref(),
        Some("2 of 3: lint (Failed), zeta (Failed)")
    );
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src)];
    assert_eq!(check(&nix, &options).unwrap().short_of(), None);
}

/// Why much of a run ran is said in its one line, when most of it ran for the same thing:
/// one generated file in every key made a whole run of a repository, and what was said of it
/// was only that nothing was reused.
#[test]
fn a_run_says_what_most_of_what_ran_ran_for() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let source = |name: &str, files: &[(&str, &str)]| {
        let folder = store.path().join(name);
        fs::create_dir(&folder).unwrap();
        for (file, text) in files {
            fs::write(folder.join(file), text).unwrap();
        }
        folder
    };
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![]);
    let options = plain_options(state.path());
    let run = |sources: [&PathBuf; 3]| {
        *nix.specs.borrow_mut() = ["one", "three", "two"]
            .iter()
            .zip(sources)
            .map(|(name, src)| spec(name, &pass, src))
            .collect();
        check(&nix, &options).unwrap().ran_for()
    };
    let one = source("one", &[("a.rs", "1"), ("all.json", "1")]);
    let two = source("two", &[("b.rs", "1"), ("all.json", "1")]);
    let three = source("three", &[("c.rs", "1"), ("all.json", "1")]);
    assert_eq!(
        run([&one, &three, &two]).as_deref(),
        Some("3 of the 3 that ran: no earlier pass")
    );
    assert_eq!(run([&one, &three, &two]), None, "nothing ran");
    // The generated file moves for each of them, and one's own source moves too.
    let one = source("one-2", &[("a.rs", "2"), ("all.json", "2")]);
    let two = source("two-2", &[("b.rs", "1"), ("all.json", "2")]);
    assert_eq!(
        run([&one, &three, &two]).as_deref(),
        Some("2 of the 2 that ran: all.json changed")
    );
    // Each for a file of its own: no one reason is most of it, and none is said.
    let one = source("one-3", &[("a.rs", "3"), ("all.json", "2")]);
    let two = source("two-3", &[("b.rs", "3"), ("all.json", "2")]);
    let three = source("three-3", &[("c.rs", "3"), ("all.json", "1")]);
    assert_eq!(run([&one, &three, &two]), None);
}

/// A run of the working tree is of what its files hold, however soon after the index was
/// written they were edited. Git tells an edit of the same size in the same second only by
/// the index's own time, which a copy of the index has to keep: without it such an edit was
/// left out, and what was proven was not what the tree held.
#[test]
fn a_run_of_the_working_tree_is_of_an_edit_made_as_the_index_was_written() {
    use crate::subject::{Of, take};
    let folder = tempfile::tempdir().unwrap();
    let repo = folder.path();
    commits(repo, &["one"]);
    // The time an inode changed cannot be set, and would tell the two apart in a slow run.
    run_in(repo, "git", &["config", "core.trustctime", "false"]);
    let file = repo.join("value.txt");
    fs::write(&file, "1\n").unwrap();
    run_in(repo, "git", &["add", "value.txt"]);
    let written = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, "2\n").unwrap();
    for path in [&file, &repo.join(".git/index")] {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(written)
            .unwrap();
    }
    // Long enough after that a copy made now is of a later second.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let taken = take(repo, &Of::WorkingTree).unwrap().unwrap();
    let held = run_in(repo, "git", &["show", &format!("{}:value.txt", taken.commit)]);
    assert_eq!(held, "2\n");
}

/// A run of the working tree is of its tracked files, and says which files it leaves out
/// for not being tracked (docs/design.md, A run's subject): a new file not yet added made a
/// run that was not of what its author saw, and nothing said so.
#[test]
fn a_run_of_the_working_tree_says_what_it_leaves_out() {
    use crate::subject::{Of, left_out, take};
    let folder = tempfile::tempdir().unwrap();
    let repo = folder.path();
    commits(repo, &["one"]);
    let out = |flake: &Path, of: Of| left_out(flake, &take(flake, &of).unwrap().unwrap());
    fs::write(repo.join(".gitignore"), "made\n").unwrap();
    run_in(repo, "git", &["add", ".gitignore"]);
    assert!(out(repo, Of::WorkingTree).is_empty());
    fs::write(repo.join("made"), "").unwrap();
    fs::create_dir(repo.join("a folder")).unwrap();
    fs::write(repo.join("a folder/new.rs"), "").unwrap();
    // Asked from a folder inside, it is the whole tree's: the run evaluates all of it.
    fs::create_dir(repo.join("inside")).unwrap();
    for flake in [repo.to_path_buf(), repo.join("inside")] {
        assert_eq!(out(&flake, Of::WorkingTree), ["a folder/new.rs"]);
    }
    // The index and a commit are what they are, whatever lies beside them.
    assert!(out(repo, Of::Staged).is_empty());
    assert!(out(repo, Of::Rev("HEAD".into())).is_empty());
    run_in(repo, "git", &["add", "a folder/new.rs"]);
    assert!(out(repo, Of::WorkingTree).is_empty());
}

/// A detached host check's command is started by the machine's service manager, apart from
/// provable's processes: on macOS a job of launchd's, run by the system's shell, whose exit
/// status and output are the step's, and which is removed when its time is up. On another
/// system it cannot be, and the step says why.
#[test]
fn a_detached_host_check_is_started_by_the_service_manager() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let detached = |name: &str, script: &str, timeout: Option<u64>| Spec {
        host: true,
        detached: true,
        always: true,
        timeout,
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        realise: vec![],
        ..spec(name, "/bin/sh", &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            detached("seen", "cat a.txt; echo; echo parent=$PPID; exit 3", None),
            detached("slow", "sleep 30", Some(1)),
        ],
    );
    let options = plain_options(state.path());
    let began = std::time::Instant::now();
    let report = check(&nix, &options).unwrap();
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    // Run as a check of provable's own (given an event channel, `PROVABLE_EVENTS`), these
    // tests are confined, and launchd takes no job from a confined process: the step fails,
    // saying so. That is the confinement holding, and what is held here then; run
    // unconfined, the job runs.
    let confined = std::env::var(provable_events::VARIABLE).is_ok();
    if cfg!(target_os = "macos") && confined {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed, "{seen:#?}");
        let said = serde_json::to_string(&seen.cause).unwrap();
        assert!(said.contains("launchd would not take the job"), "{said}");
    } else if cfg!(target_os = "macos") {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed, "{seen:#?}");
        assert_eq!(seen.processes[0].exit_code, Some(3), "{:#?}", seen.cause);
        let log = fs::read_to_string(report.run_dir.join("logs/seen.log")).unwrap();
        // Its folder is the check's, and the shell that ran it was launchd's, not provable's.
        assert!(log.contains("one") && log.contains("parent=1"), "{log}");
        assert!(log.starts_with("# provable prove seen"), "{log}");
        assert_eq!(seen.output["supervision"]["containment"], "service_manager");
        // Its time up, the job is removed, and with it what it ran.
        let slow = record("slow");
        assert_eq!(slow.state, State::Failed, "{slow:#?}");
        assert_eq!(slow.output["supervision"]["reason"], "timed_out");
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
        let jobs = std::process::Command::new("/bin/launchctl")
            .arg("list")
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&jobs.stdout);
        assert!(!listed.contains(&format!("provable.check.{}", report.run)), "{listed}");
    } else {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed);
        assert!(
            serde_json::to_string(seen).unwrap().contains("only macOS has"),
            "{seen:#?}"
        );
    }
}
