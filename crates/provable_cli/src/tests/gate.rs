//! What a target requires of a commit, and the answer (`crate::gate`).

use super::*;

/// A target may require something of the commit's claims (`claims`): `uncontradicted`, that
/// no claim is judged `not_borne_out`, or `borne_out`, that each is. The gate that
/// publishes judges them before it decides, and they are a requirement of the admission
/// like a check's: unmet, the commit is refused, saying which claim and why. A gate that
/// only answers for its system leaves them to the gate that publishes.
#[test]
fn a_target_that_requires_its_claims_refuses_a_commit_they_do_not_hold_for() {
    use crate::gate::{GateOptions, gate};
    use provable_judgement::ClaimsRequired;
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tests = acts(store.path(), "tests", &["event test name=old outcome=passed"]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tests, &src)]);
    let require = |claims: Option<ClaimsRequired>| {
        nix.targets.borrow_mut().insert(
            "main".into(),
            provable_judgement::declared::Target {
                checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
                claims,
                ..Default::default()
            },
        );
    };
    let options = |publish: bool| GateOptions {
        publish,
        ..plain_gate_options(repo.path(), &state)
    };
    // Commit, run the check there, and gate.
    let gated = |message: &str, publish: bool| {
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        *nix.head.borrow_mut() = Some(git(&["rev-parse", "HEAD"]));
        check(
            &nix,
            &Options {
                flake: repo.path().into(),
                ..plain_options(&state)
            },
        )
        .unwrap();
        gate(&nix, &options(publish)).unwrap()
    };
    let claims_requirement = |report: &crate::gate::GateReport| {
        report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "claims")
            .map(|r| (r.name.clone(), r.met, r.why.clone().unwrap_or_default()))
    };
    require(Some(ClaimsRequired::Uncontradicted));
    // Claiming nothing contradicts nothing.
    let start = gated("Start", true);
    assert!(start.admission.admitted);
    assert_eq!(
        claims_requirement(&start),
        Some(("uncontradicted".into(), true, String::new()))
    );

    // A fix whose named test did not run here: contradicted, and refused for it.
    let unrun = gated("Guard\n\nChange: fix\nRule: r\nTest: guards", true);
    assert!(!unrun.admission.admitted, "{:?}", unrun.admission.requirements);
    let (_, met, why) = claims_requirement(&unrun).unwrap();
    assert!(!met && why == "fix: guards did not run at this commit", "{why}");
    let judged = unrun.claims.clone().unwrap().unwrap();
    assert_eq!(judged.judged[0].bearing, crate::claims::Bearing::NotBorneOut);
    // A gate that only answers for its system does not judge them: its system's part is met.
    let answering = gate(&nix, &options(false)).unwrap();
    assert!(answering.admission.admitted && claims_requirement(&answering).is_none());

    // A feature naming no test is not contradicted, and not borne out either.
    let feature = gated("Add\n\nChange: feature", true);
    assert!(feature.admission.admitted);
    require(Some(ClaimsRequired::BorneOut));
    let strict = gate(&nix, &options(true)).unwrap();
    assert!(!strict.admission.admitted);
    assert_eq!(
        claims_requirement(&strict),
        Some(("borne_out".into(), false, "feature: it names no test (Test:)".into()))
    );
    // Not required: admitted, and the claims judged and said as before.
    require(None);
    let free = gate(&nix, &options(true)).unwrap();
    assert!(free.admission.admitted && claims_requirement(&free).is_none());
    assert_eq!(free.claims.unwrap().unwrap().judged[0].kind, "feature");
    assert_eq!(free.unread_claim, Ok(None));

    // A blank line before the last trailer: nothing is claimed, and that is said.
    let unread = gated(
        "Add\n\nChange: feature\nTest: old\n\nCo-Authored-By: A <a@b.invalid>",
        true,
    );
    assert!(unread.admission.admitted && unread.claims.is_none());
    let said = unread.unread_claim.unwrap().unwrap();
    assert!(said.starts_with("\"Change: feature\" is not read as a claim"), "{said}");
}

/// The gate evaluates at the commit, runs nothing, and admits only on evidence: a pass under
/// each required check's key and each required build held in the binary cache. A refusal
/// says why, and every answer is recorded; the lock comes from the same evaluation.
#[test]
fn the_gate_admits_a_commit_on_evidence_alone() {
    use crate::build::LockOutcome;
    use crate::gate::gate;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let mut options = plain_gate_options(Path::new("."), state.path());
    let why = |report: &crate::gate::GateReport, name: &str| {
        let r = report.admission.requirements.iter().find(|r| r.name == name).unwrap();
        (r.met, r.why.clone().unwrap_or_default())
    };

    // Nothing has run and nothing is cached: refused, saying why, and recorded.
    let first = gate(&nix, &options).unwrap();
    assert!(!first.admission.admitted);
    assert!(
        nix.evaluated_at
            .borrow()
            .iter()
            .all(|r| r == "git+file:///flake?rev=c0ffee")
    );
    let (met, reason) = why(&first, "unit");
    assert!(!met && reason.contains("no pass"), "{reason}");
    assert!(reason.contains("it has never passed"), "{reason}");
    // The same check required of a system this machine is not: its passes are made on a
    // machine of that system, and the gate says so, not that it never passed.
    let elsewhere = {
        let mut targets = nix.targets.borrow_mut();
        let kept = targets["main"].clone();
        let mut other = kept.clone();
        other.checks = [("other-system".to_owned(), vec!["unit".to_owned()])].into();
        other.builds = Default::default();
        targets.insert("main".into(), other);
        drop(targets);
        let report = gate(&nix, &options).unwrap();
        nix.targets.borrow_mut().insert("main".into(), kept);
        report
    };
    let (met, reason) = why(&elsewhere, "unit");
    assert!(
        !met && reason.contains("no pass here") && reason.contains("a machine of that system"),
        "{reason}"
    );
    let (met, reason) = why(&first, "app");
    assert!(!met && reason.contains("provable prove --builds"), "{reason}");
    assert_eq!(first.locks, [("test-system".to_owned(), LockOutcome::Incomplete)]);
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(first.record.as_str())).unwrap()).unwrap();
    assert_eq!(recorded["schema"], "provable.admission.v9");
    // A gate that waited for nothing says nothing of waiting.
    assert!(recorded.get("waited").is_none());
    assert_eq!(recorded["admitted"], false);
    assert!(
        nix.realised.borrow().is_empty() && nix.built.borrow().is_empty(),
        "the gate runs nothing"
    );

    // The check passes and the build is in the cache: admitted, and the lock written.
    let checked = check(&nix, &plain_options(state.path())).unwrap();
    assert!(checked.all_passed());
    nix.cached.borrow_mut().insert("/nix/store/app".into());
    let second = gate(&nix, &options).unwrap();
    assert!(second.admission.admitted, "{:#?}", second.admission);
    assert!(
        matches!(second.locks[0].1, LockOutcome::Written(_)),
        "{:?}",
        second.locks
    );
    // The lock is a requirement like the others, and the decision is of the record's own
    // requirements: read back, they give the answer the record states.
    let lock = second.admission.requirements.iter().find(|r| r.kind == "lock").unwrap();
    assert!(
        lock.met && lock.evidence.as_deref().unwrap().starts_with("locks/c0ffee/"),
        "{lock:?}"
    );
    let decided = |report: &crate::gate::GateReport| {
        let recorded: serde_json::Value =
            serde_json::from_slice(&fs::read(state.path().join(report.record.as_str())).unwrap()).unwrap();
        let met = recorded["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["met"] == true);
        assert_eq!(recorded["admitted"], met, "{recorded:#}");
        assert_eq!(provable_judgement::admits(&report.admission.requirements), met);
        met
    };
    assert!(decided(&second) && !decided(&first));
    // A pass says how the run that made it was confined, and a target may take only passes
    // made under provable's own confinement: one made inside a sandbox around provable, or
    // where nothing confines, is then no evidence for it, and the gate says where it was
    // made and what to do.
    let pass_of = second.admission.requirements[0].evidence.clone().unwrap();
    let pass_file = state.path().join(pass_of.split_whitespace().next().unwrap());
    let made: serde_json::Value = serde_json::from_slice(&fs::read(pass_file).unwrap()).unwrap();
    let confined = made["confined"].as_str().unwrap().to_owned();
    assert!(
        ["provable", "inherited", "none"].contains(&confined.as_str()),
        "{confined}"
    );
    assert!(["cut", "open"].contains(&made["network"].as_str().unwrap()));
    nix.targets.borrow_mut().get_mut("main").unwrap().require_confined = true;
    let held = gate(&nix, &options).unwrap();
    assert_eq!(held.admission.admitted, confined == "provable", "{:#?}", held.admission);
    if confined != "provable" {
        let (met, reason) = why(&held, "unit");
        assert!(!met && reason.contains("requireConfined"), "{reason}");
    }
    nix.targets.borrow_mut().get_mut("main").unwrap().require_confined = false;
    // The same commit evaluating to other paths contradicts its lock: every check and build
    // is met, and the commit is refused by the one requirement that says why.
    let mut other = entry("app", false);
    other.drv = "/nix/store/app-again.drv".into();
    other.drv_without_revision = other.drv.clone();
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![other]));
    let contradicted = gate(&nix, &options).unwrap();
    let unmet: Vec<_> = contradicted.admission.requirements.iter().filter(|r| !r.met).collect();
    assert_eq!(unmet.len(), 1, "{unmet:#?}");
    assert!(
        unmet[0].kind == "lock" && unmet[0].why.as_deref().unwrap().contains("already holds another lock"),
        "{unmet:#?}"
    );
    assert!(!contradicted.admission.admitted && !decided(&contradicted));
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));

    // Another commit whose inputs changed: refused, naming the changed file.
    let src2 = store.path().join("src2");
    fs::create_dir(&src2).unwrap();
    fs::write(src2.join("a.txt"), "two").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src2)];
    options.commit = Some("beef".into());
    let third = gate(&nix, &options).unwrap();
    assert!(!third.admission.admitted);
    assert_eq!(nix.evaluated_at.borrow().last().unwrap(), "git+file:///flake?rev=beef");
    let (met, reason) = why(&third, "unit");
    assert!(!met && reason.contains("a.txt"), "{reason}");

    // An unknown target, and a flake with no commit, are refused before anything is read.
    options.target = "nope".into();
    assert!(gate(&nix, &options).unwrap_err().contains("no target named"));
    options.target = "main".into();
    options.commit = None;
    *nix.head.borrow_mut() = None;
    assert!(gate(&nix, &options).unwrap_err().contains("Git"));
}

/// `provable admit` takes a commit to its target in one step: the target's checks run, its
/// entries are built and pushed, and the gate judges HEAD. The first step that does not
/// succeed ends it, and a working tree that is not a commit is refused before any.
#[test]
fn admit_checks_builds_and_gates_in_one_step() {
    use crate::admit::{AdmitOptions, Step};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let fail = acts(store.path(), "fail", &["exit 1"]);
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    // `other` is not required by the target, and is not run.
    let nix = FakeNix::new(
        store.path(),
        vec![spec("other", &fail, &src), spec("unit", &fail, &src)],
    );
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let options = AdmitOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        cache: no_cache(),
        binary_cache: signing(&key),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        observer: None,
        of: Default::default(),
    };
    let run = || {
        let mut steps = vec![];
        let ended = admit(&nix, &options, &mut |step| {
            steps.push(match step {
                Step::Checked(report) => format!("checked {}", report.outcomes.len()),
                Step::Built(built) => format!("built {}", built.report.outcomes.len()),
                Step::Gated(report) => format!("gated {}", report.admission.admitted),
                Step::OffLine { .. } => "off its line".to_owned(),
            })
        });
        (ended, steps)
    };

    // The required check fails: nothing is built or judged.
    assert_eq!(run(), (Ok(Came::ChecksFailed), vec!["checked 1".to_owned()]));
    assert!(nix.built.borrow().is_empty());

    // It passes: built, pushed, admitted.
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &pass, &src)];
    let (ended, steps) = run();
    assert_eq!(ended, Ok(Came::Admitted));
    assert_eq!(steps, ["checked 1", "built 1", "gated true"]);
    assert_eq!(*nix.pushed.borrow(), ["/nix/store/app"]);
    // Again: the same answer, from what is there.
    assert_eq!(run().0, Ok(Came::Admitted));
    assert_eq!(nix.pushed.borrow().len(), 1);

    // Changes that are not committed are no part of it: `HEAD` is what is admitted, from the
    // same evidence, with nothing built or pushed again (docs/design.md, A run's subject).
    nix.dirty.set(true);
    let (ended, steps) = run();
    assert_eq!(ended, Ok(Came::Admitted));
    assert_eq!(steps, ["checked 1", "built 1", "gated true"]);
    assert_eq!(nix.pushed.borrow().len(), 1);
    nix.dirty.set(false);
    let unknown = AdmitOptions {
        target: "nope".into(),
        ..options
    };
    assert!(
        admit(&nix, &unknown, &mut |_| {})
            .unwrap_err()
            .contains("no target named")
    );

    // With more than one job the checks and the builds run at once, the gate after both. A
    // check that fails still ends it unjudged; the build begun beside it ran to its end.
    let beside = AdmitOptions {
        jobs: 2,
        observer: None,
        of: Default::default(),
        target: "main".into(),
        ..unknown
    };
    *nix.head.borrow_mut() = Some("beef00".into());
    *nix.builds.borrow_mut() = Some(builds(Some("beef00"), vec![entry("app", false)]));
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &fail, &src)];
    let mut steps = vec![];
    let ended = admit(&nix, &beside, &mut |step| {
        steps.push(match step {
            Step::Checked(_) => "checked",
            Step::Built(_) => "built",
            Step::Gated(_) => "gated",
            Step::OffLine { .. } => "off its line",
        })
    });
    assert_eq!(ended, Ok(Came::ChecksFailed));
    steps.sort();
    assert_eq!(steps, ["built", "checked"]);
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &pass, &src)];
    let mut steps = vec![];
    let ended = admit(&nix, &beside, &mut |step| {
        steps.push(match step {
            Step::Checked(_) => "checked",
            Step::Built(_) => "built",
            Step::Gated(_) => "gated",
            Step::OffLine { .. } => "off its line",
        })
    });
    assert_eq!(ended, Ok(Came::Admitted));
    assert_eq!(steps.last(), Some(&"gated"));
    assert_eq!(steps.len(), 3);
}

/// Real Nix, the property the gate exists for: a check and a build made from uncommitted
/// work count for the commit that holds exactly that work, with nothing run again; a commit
/// that changes what the check reads is refused, naming the file.
#[test]
fn real_nix_gate_admits_a_commit_from_work_done_before_it() {
    use crate::build::{BuildOptions, LockOutcome, build};
    use crate::gate::{GateOptions, gate};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let secret = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "test-1"]);
    let key = state.path().join("signing.key");
    fs::write(&key, &secret).unwrap();
    let public = {
        let mut child = std::process::Command::new("nix")
            .args(["key", "convert-secret-to-public"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), secret.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let system = NixCli.system().unwrap();
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(repo.path(), "tool");
    fs::write(
        repo.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
    provable.binaryCache = {{ url = "file://{cache}"; publicKeys = [ "{public}" ]; signAuthority = "signer"; }};
    provable.builds.{system:?}.greeting = derivation {{
      name = "greeting";
      system = {system:?};
      builder = "builtin:buildenv";
      derivations = [ ];
      manifest = builtins.toFile "manifest" "hello";
    }};
    provable.targets.main = {{
      systems = [ {system:?} ];
      builds.{system:?} = [ "greeting" ];
    }};
    # A package named provable, as provable's own flake has: <flake>#provable finds it
    # first, so the targets must be read from the attribute itself.
    packages.{system:?}.provable = builtins.toFile "not-the-attribute" "";
  }};
}}
"#,
            cache = cache.path().display()
        ),
    )
    .unwrap();
    let git = |args: &[&str]| run_in(repo.path(), "git", args);
    let commit = |message: &str| {
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            message,
        ]);
        git(&["rev-parse", "HEAD"]).trim().to_owned()
    };
    git(&["init", "-q"]);
    commit("the flake");

    // Uncommitted work: checked and built before it is committed.
    fs::write(repo.path().join("src/notes.txt"), "draft\n").unwrap();
    git(&["add", "-A"]);
    let checked = check(
        &NixCli,
        &Options {
            flake: repo.path().into(),
            ..plain_options(state.path())
        },
    )
    .unwrap();
    assert_eq!(states(&checked), [("answer".into(), State::Succeeded)], "{checked:#?}");
    let built = build(
        &NixCli,
        &BuildOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            only: vec![],
            cache: signing(&key),
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(built.report.all_passed(), "{built:#?}");
    assert!(matches!(built.lock, LockOutcome::NotACommit { .. }));

    // Committed exactly as it was checked: admitted on that evidence, and locked.
    let head = commit("the notes");
    let options = plain_gate_options(repo.path(), state.path());
    let admitted = gate(&NixCli, &options).unwrap();
    assert_eq!(admitted.admission.commit, head);
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    assert!(
        matches!(admitted.locks[0].1, LockOutcome::Written(_)),
        "{:?}",
        admitted.locks
    );

    // A commit that changes what the check reads, never checked: refused, naming the file.
    fs::write(repo.path().join("src/notes.txt"), "final\n").unwrap();
    commit("the final notes");
    let refused = gate(&NixCli, &options).unwrap();
    assert!(!refused.admission.admitted);
    let answer = &refused.admission.requirements[0];
    assert!(
        !answer.met && answer.why.as_deref().unwrap_or("").contains("notes.txt"),
        "{answer:#?}"
    );

    // The earlier commit is still admitted when named.
    let again = gate(
        &NixCli,
        &GateOptions {
            commit: Some(head),
            ..options
        },
    )
    .unwrap();
    assert!(again.admission.admitted, "{:#?}", again.admission);

    // The project's name is the flake's to say, once, and each of its targets has it. A
    // flake that says none has none, and a name that could not be signed or typed is
    // refused, by name.
    let flake = fs::read_to_string(repo.path().join("flake.nix")).unwrap();
    let project = |declared: &str| {
        let named = flake.replace(
            "provable.targets.main = {",
            &format!("{declared}\n    provable.targets.main = {{"),
        );
        fs::write(repo.path().join("flake.nix"), named).unwrap();
        let reference = NixCli.resolve(repo.path()).unwrap().reference;
        NixCli
            .targets(&reference)
            .map(|mut targets| targets.remove("main").unwrap().project)
    };
    assert_eq!(project("").unwrap(), None);
    assert_eq!(project("provable.project = \"app\";").unwrap().as_deref(), Some("app"));
    let refused = project("provable.project = \"an app\";").unwrap_err();
    assert!(refused.contains("provable.project is \"an app\""), "{refused}");
}

/// What could not be published is said before anything runs (docs/design.md, The gate): a
/// commit off the line of its channel or of the branch it lands on ends the run at its start,
/// naming what to merge, and nothing is checked, built or judged. That was found only after
/// every check had run and another machine had been waited for. A commit that lands nowhere
/// is warned of and judged; an older one, and a remote that cannot be asked, are not refused.
#[test]
fn a_commit_that_could_not_land_is_refused_before_anything_runs() {
    use crate::admit::{AdmitOptions, Step};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(
        elsewhere.path(),
        "git",
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    let one = commits(repo.path(), &["one"]).remove(0);
    git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&["push", "-q", "origin", "main"]);
    let landed = commits_more(repo.path(), "landed");
    git(&["reset", "-q", "--hard", &one]);
    let aside = commits_more(repo.path(), "aside");
    git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "both",
        &landed,
    ]);
    let merged = git(&["rev-parse", "HEAD"]);
    let pushed = commits_more(repo.path(), "pushed");
    git(&["reset", "-q", "--hard", &merged]);
    let beside = commits_more(repo.path(), "beside");

    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    let land = |remote: &str, branch: Option<&str>| {
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: offers_tool(&[]),
            remote: Some(remote.into()),
            land: branch.map(str::to_owned),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
    };
    // How it ended, the steps it said, and what it said to merge.
    let run = |commit: &str| {
        *nix.head.borrow_mut() = Some(commit.into());
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        let (mut steps, mut merge) = (vec![], vec![]);
        let ended = admit(
            &nix,
            &AdmitOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                cache: CacheConfig {
                    root: cache.path().into(),
                    ..no_cache()
                },
                binary_cache: signing(&key),
                wait: Default::default(),
                hints: vec![],
                interrupted: Default::default(),
                jobs: 1,
                observer: None,
                of: Default::default(),
            },
            &mut |step| match step {
                Step::OffLine { off, ends } => {
                    steps.push(if ends { "ends" } else { "warned" });
                    merge = off.merge.clone();
                    for commit in &off.merge {
                        assert!(off.said().contains(&format!("merge {commit} first")), "{}", off.said());
                    }
                }
                Step::Checked(_) => steps.push("checked"),
                Step::Built(_) => steps.push("built"),
                Step::Gated(_) => steps.push("gated"),
            },
        )
        .unwrap();
        (ended, steps, merge)
    };
    let judged = vec!["built", "gated"];

    land("origin", Some("main"));
    assert_eq!(run(&landed), (Came::Admitted, judged.clone(), vec![]));
    // Off both lines, which name one commit: that one is to be merged, and nothing ran.
    assert_eq!(run(&aside), (Came::OffLine, vec!["ends"], vec![landed.clone()]));
    // Landing nowhere, the same commit is judged, with a warning.
    land("origin", None);
    let (ended, steps, merge) = run(&aside);
    assert_eq!(steps, ["warned", "built", "gated"]);
    assert_eq!((ended, merge), (Came::Admitted, vec![landed.clone()]));
    // Merged, as was said: it lands.
    land("origin", Some("main"));
    assert_eq!(run(&merged), (Came::Admitted, judged.clone(), vec![]));
    // The branch goes on without its channel: off the branch's line alone.
    git(&["push", "-q", "origin", &format!("{pushed}:refs/heads/main")]);
    assert_eq!(run(&beside), (Came::OffLine, vec!["ends"], vec![pushed.clone()]));
    // An older commit is on the line, and is judged.
    assert_eq!(run(&landed).1, judged);
    // A branch that cannot be asked about refuses nothing at the start: the landing says it.
    land("nowhere", Some("main"));
    let (ended, steps, _) = run(&beside);
    assert_eq!((ended, steps), (Came::NotPublished, judged));
}

/// A required build for a system this machine is not is made elsewhere. Told how long to
/// wait, the gate asks for it where the channel is published (a signed request that names
/// the commit and carries its source), waits for the output paths its evaluation names,
/// and then judges: admitted when they arrive, refused when they do not, and either way
/// its record says it waited and for what. Without a wait it judges at once, as before.
#[test]
fn the_gate_asks_for_and_waits_for_another_systems_builds() {
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    use provable_observation::request::Request;
    use provable_observation::signed::signed_by;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let ids = commits(repo.path(), &["one", "two", "three"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let tool = entry("tool", false);
    let out = tool.outputs["out"].clone();
    let gated = |commit: &str, pinned: &[&String], wait: u64| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        let target = Target {
            // The machine is test-system: this build is another system's.
            builds: [("other-system".to_owned(), vec!["tool".to_owned()])].into(),
            remote: Some(remote.display().to_string()),
            channel: Some(provable_judgement::declared::Channel {
                keys: pinned.iter().map(|key| key.to_string()).collect(),
                ..Default::default()
            }),
            project: Some("app".into()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                commit: Some(commit.into()),
                cache: crate::binary_cache::CacheOverride {
                    routes: provable_trust::Routes::parse(&format!("this-machine={}", key.display())).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: Some(std::time::Duration::from_millis(wait)),
                wait_poll: std::time::Duration::from_millis(10),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let wanted = || {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args([
                "for-each-ref",
                "--format=%(objectname) %(refname:lstrip=4)",
                "refs/provable/requests/main",
            ])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    // The request that stands alone: its commit, by the name of the commit it asks for.
    let standing = |asked: &str, commit: &str| assert_eq!(wanted(), format!("{asked} {commit}"));
    let build = |report: &crate::gate::GateReport| {
        report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "build")
            .unwrap()
            .clone()
    };

    // No wait: refused at once, and no one is asked.
    let report = gated(&ids[0], &[&public], 0);
    assert!(!report.admission.admitted && report.waited.is_empty());
    assert_eq!(wanted(), "");

    // A wait, and the build arrives during it: the request is where the channel is
    // published, signed by the channel's key, naming the commit and carrying it; the
    // commit is admitted, and the record says what was waited for.
    nix.arrives.set(Some((3, out.clone())));
    let report = gated(&ids[0], &[&public], 30_000);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let [waited] = &report.waited[..] else {
        panic!("{:#?}", report.waited)
    };
    assert!(waited.held && waited.system == "other-system", "{waited:?}");
    let asked = waited.asked.clone().unwrap();
    // Admitted, it is waited for no more, and the request is withdrawn on both sides.
    assert_eq!(wanted(), "");
    assert_eq!(
        run_in(repo.path(), "git", &["for-each-ref", "refs/provable/requests"]),
        ""
    );
    assert!(signed_by(&remote, &asked, std::slice::from_ref(&public)).unwrap());
    let parent = run_in(&remote, "git", &["rev-parse", &format!("{asked}^")]);
    assert_eq!(parent.trim(), ids[0]);
    let record = run_in(&remote, "git", &["show", &format!("{asked}:request.json")]);
    let record: Request = provable_records::decode(record.as_bytes()).unwrap();
    // It names no check: all the target requires is asked for.
    assert_eq!(
        (record.target.as_str(), record.commit.as_str(), record.checks.len()),
        ("main", ids[0].as_str(), 0)
    );
    let evidence = build(&report).evidence.unwrap();
    assert!(
        evidence.contains("after waiting") && evidence.contains("other-system"),
        "{evidence}"
    );
    // Held now: the same gate again waits for nothing.
    assert!(gated(&ids[0], &[&public], 30_000).waited.is_empty());

    // The next commit's build never arrives: the wait ends, the commit is refused, and its
    // request still stands.
    nix.cached.borrow_mut().clear();
    let report = gated(&ids[1], &[&public], 60);
    assert!(!report.admission.admitted);
    assert!(!report.waited[0].held);
    let why = build(&report).why.unwrap();
    assert!(why.contains("lacks") && why.contains("after waiting"), "{why}");
    let second = report.waited[0].asked.clone().unwrap();
    assert_ne!(second, asked);
    standing(&second, &ids[1]);
    // The same gate looks again, the build still not there: the request it made stands,
    // and it makes no other.
    let report = gated(&ids[1], &[&public], 60);
    assert!(!report.admission.admitted);
    assert_eq!(report.waited[0].asked.clone().unwrap(), second);
    standing(&second, &ids[1]);
    // Another gate asks for another commit meanwhile: neither request replaces the other.
    let third = gated(&ids[2], &[&public], 60).waited[0].asked.clone().unwrap();
    let both = wanted();
    assert!(
        both.lines().count() == 2 && both.contains(&second) && both.contains(&third),
        "{both}"
    );

    // A target that pins no key asks no one: nothing would tell a builder who asked. It
    // still waits, for a machine told another way, and says no request was made.
    let before = wanted();
    let report = gated(&ids[1], &[], 60);
    let refused = report.waited[0].asked.clone().unwrap_err();
    assert!(refused.contains("is not asked unsigned"), "{refused}");
    assert_eq!(wanted(), before);
    assert!(build(&report).why.unwrap().contains("none was asked"));

    // The newest commit is admitted: nobody waits for it or for the one before it.
    nix.arrives.set(Some((3, out)));
    assert!(gated(&ids[2], &[&public], 30_000).admission.admitted);
    assert_eq!(wanted(), "");
}

/// `provable admit --due`: a target that says a branch is admitted, with nobody asking, at
/// each commit that lands there, in a checkout of the look's own. A target whose admission
/// may yet end otherwise with no new commit (another system's part was not made yet) is
/// asked again at the next look, and one that is settled is not; when all are, a look does
/// nothing, not even an evaluation, until the branch moves. Git is real here; admitting
/// is `admit`'s part and is scripted.
#[test]
fn a_target_that_judges_a_branch_is_admitted_at_each_commit_that_lands_there() {
    use crate::landed::{Judged, Looked, Options, look};
    use provable_steps::admission::Came;
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let git = git_in;
    // Where the branch is, and a checkout of it that a person works in.
    let upstream = all_path.join("upstream");
    fs::create_dir(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "main"]);
    let lands = |text: &str| {
        git(&upstream, &["commit", "-q", "--allow-empty", "-m", text]);
        git(&upstream, &["rev-parse", "HEAD"])
    };
    let first = lands("one");
    let work = all_path.join("work");
    git(&all_path, &["clone", "-q", upstream.to_str().unwrap(), "work"]);
    let state = all_path.join("state");

    // Two configurations' targets judge main, one judges another branch, one judges none.
    let nix = FakeNix::new(&all_path.join("store"), vec![]);
    let on = |branch: &str| provable_judgement::declared::Target {
        on: Some(provable_judgement::declared::OnBranch { branch: branch.into() }),
        ..Default::default()
    };
    *nix.targets.borrow_mut() = [
        ("box".to_owned(), on("main")),
        ("mac".to_owned(), on("main")),
        ("release".to_owned(), on("release")),
        ("main".to_owned(), Default::default()),
    ]
    .into();
    // The time of each look is the test's to say.
    let clock = std::cell::Cell::new(1_000i64);
    let options = |branch: &str| Options {
        flake: work.clone(),
        state: state.clone(),
        remote: "origin".into(),
        branch: branch.into(),
        now: clock.get(),
    };
    // What each admission is scripted to come to, and each one asked for: the target, and
    // the commit the checkout it was given is at.
    let comes = RefCell::new(std::collections::BTreeMap::<&str, Judged>::new());
    let asked = RefCell::new(vec![]);
    let mut admit = |checkout: &Path, target: &str, _: crate::landed::Asks| {
        asked
            .borrow_mut()
            .push((target.to_owned(), git(checkout, &["rev-parse", "HEAD"])));
        comes.borrow().get(target).cloned().ok_or("not scripted".to_owned())
    };
    let judged = |came, again| Judged { came, again };
    let took = |asked: &RefCell<Vec<(String, String)>>| std::mem::take(&mut *asked.borrow_mut());

    // The first look: both are asked, at the commit the branch names. The Mac's part was
    // not made yet, which a machine of that system may still do.
    comes.borrow_mut().insert("box", judged(Came::Admitted, false));
    comes.borrow_mut().insert("mac", judged(Came::Refused, true));
    let Looked::Admitted { commit, targets, .. } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(commit, first);
    assert_eq!(
        targets,
        [
            ("box".to_owned(), Ok(judged(Came::Admitted, false))),
            ("mac".to_owned(), Ok(judged(Came::Refused, true)))
        ]
    );
    assert_eq!(
        took(&asked),
        [("box".to_owned(), first.clone()), ("mac".to_owned(), first.clone())]
    );
    // The look's checkout is gone, and the one a person works in was not touched.
    assert!(!state.join("landed/checkout").exists());
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // A look half a minute later: what was asked is left a minute, so nothing is asked and
    // nothing evaluated; a look a second short of the minute waits that second.
    comes.borrow_mut().insert("mac", judged(Came::Refused, true));
    let evaluated = nix.evaluated_at.borrow().len();
    for (at, left) in [(1_030, 30), (1_059, 1)] {
        clock.set(at);
        assert_eq!(
            look(&nix, &options("main"), &mut admit).unwrap(),
            Looked::Waiting {
                commit: first.clone(),
                seconds: left
            }
        );
    }
    assert!(took(&asked).is_empty());
    assert_eq!(nix.evaluated_at.borrow().len(), evaluated);
    // At the minute it is asked again, and still lacks its part: the next pause is twice as
    // long, and each after it, up to a quarter of an hour.
    clock.set(1_060);
    look(&nix, &options("main"), &mut admit).unwrap();
    assert_eq!(took(&asked), [("mac".to_owned(), first.clone())]);
    clock.set(1_060 + 119);
    assert!(matches!(
        look(&nix, &options("main"), &mut admit).unwrap(),
        Looked::Waiting { seconds: 1, .. }
    ));
    assert_eq!(
        [1, 2, 3, 4, 5, 6, 60].map(crate::landed::pause),
        [60, 120, 240, 480, 900, 900, 900]
    );

    // The next look once that pause is over, the branch where it was: only what may end
    // otherwise is asked again.
    clock.set(1_060 + 120);
    comes.borrow_mut().insert("mac", judged(Came::Admitted, false));
    let Looked::Admitted { targets, .. } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(targets, [("mac".to_owned(), Ok(judged(Came::Admitted, false)))]);
    assert_eq!(took(&asked), [("mac".to_owned(), first.clone())]);

    // Every target settled: a look asks nothing and evaluates nothing.
    let evaluated = nix.evaluated_at.borrow().len();
    assert_eq!(
        look(&nix, &options("main"), &mut admit).unwrap(),
        Looked::Settled { commit: first.clone() }
    );
    assert!(took(&asked).is_empty());
    assert_eq!(nix.evaluated_at.borrow().len(), evaluated);

    // A commit lands: both are asked at it. One refused for what only another commit
    // changes is settled as it is, and not asked again; one that could not be judged is.
    let second = lands("two");
    comes.borrow_mut().insert("box", judged(Came::Refused, false));
    comes.borrow_mut().remove("mac");
    let Looked::Admitted { commit, targets, .. } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(commit, second);
    assert_eq!(targets[1], ("mac".to_owned(), Err("not scripted".to_owned())));
    assert_eq!(
        took(&asked),
        [("box".to_owned(), second.clone()), ("mac".to_owned(), second.clone())]
    );
    comes.borrow_mut().insert("mac", judged(Came::Admitted, false));
    clock.set(clock.get() + 60);
    look(&nix, &options("main"), &mut admit).unwrap();
    assert_eq!(took(&asked), [("mac".to_owned(), second.clone())]);
    // The checkout a person works in is still where they left it.
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), first);

    // A branch no target says: nothing is asked.
    git(&upstream, &["branch", "quiet"]);
    assert_eq!(
        look(&nix, &options("quiet"), &mut admit).unwrap(),
        Looked::NoTarget { commit: second }
    );
    assert!(took(&asked).is_empty());
}

/// What a gate asked another machine for is admitted when it comes, though the branch moved
/// on since (docs/design.md, The gate). The sequence is one that was seen: each commit's part
/// was made a little after the gate had given it up, and by then the branch named another,
/// so that none was ever admitted.
#[test]
fn what_was_asked_for_is_admitted_when_it_comes_though_the_branch_moved_on() {
    use crate::landed::{Asks, Judged, Looked, Options, look};
    use provable_steps::admission::Came;
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let git = git_in;
    let upstream = all_path.join("upstream");
    fs::create_dir(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "main"]);
    let lands = |text: &str| {
        git(&upstream, &["commit", "-q", "--allow-empty", "-m", text]);
        git(&upstream, &["rev-parse", "HEAD"])
    };
    let one = lands("one");
    let work = all_path.join("work");
    git(&all_path, &["clone", "-q", upstream.to_str().unwrap(), "work"]);
    let nix = FakeNix::new(&all_path.join("store"), vec![]);
    let target = provable_judgement::declared::Target {
        on: Some(provable_judgement::declared::OnBranch { branch: "main".into() }),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("mac".into(), target);

    // The commits the other machine has made its part of, and each admission asked for.
    let made = RefCell::new(std::collections::BTreeSet::<String>::new());
    let asked = RefCell::new(vec![]);
    let mut admit = |checkout: &Path, target: &str, asks: Asks| {
        assert_eq!(target, "mac");
        let commit = git(checkout, &["rev-parse", "HEAD"]);
        asked.borrow_mut().push((commit.clone(), asks));
        Ok(match made.borrow().contains(&commit) {
            true => Judged {
                came: Came::Admitted,
                again: false,
            },
            false => Judged {
                came: Came::Refused,
                again: true,
            },
        })
    };
    let clock = std::cell::Cell::new(0i64);
    // A look so many seconds after the one before: what was asked for, in order.
    let mut looks = |later: i64| {
        clock.set(clock.get() + later);
        let options = Options {
            flake: work.clone(),
            state: all_path.join("state"),
            remote: "origin".into(),
            branch: "main".into(),
            now: clock.get(),
        };
        let looked = look(&nix, &options, &mut admit).unwrap();
        (looked, std::mem::take(&mut *asked.borrow_mut()))
    };
    let (others, nobody) = (
        |commit: &String| (commit.clone(), Asks::Others),
        |commit: &String| (commit.clone(), Asks::Nobody),
    );

    // Asked for and not there in time. It is made, and the branch has moved: it is admitted
    // all the same, and then the newer one is asked for.
    assert_eq!(looks(0).1, [others(&one)]);
    made.borrow_mut().insert(one.clone());
    let two = lands("two");
    let (looked, did) = looks(60);
    assert_eq!(did, [nobody(&one), others(&two)]);
    assert!(matches!(looked, Looked::Admitted { commit, .. } if commit == two));

    // It is slower than several moves. The one it has in its hands is the oldest, and the
    // next it takes is the newest: those are looked for, and no machine is asked for them.
    let three = lands("three");
    assert_eq!(looks(60).1, [nobody(&two), others(&three)]);
    let four = lands("four");
    assert_eq!(looks(60).1, [nobody(&three), nobody(&two), others(&four)]);
    let five = lands("five");
    made.borrow_mut().insert(two.clone());
    assert_eq!(looks(120).1, [nobody(&four), nobody(&two), others(&five)]);

    // The branch rests. The newer is made: the older ones are of no use then, and once all is
    // admitted a look does nothing.
    made.borrow_mut().insert(five.clone());
    assert_eq!(looks(900).1, [nobody(&four), others(&five)]);
    assert!(matches!(looks(900), (Looked::Settled { commit }, did) if commit == five && did.is_empty()));

    // One that never comes is let go after a while, and the branch's own commit is not.
    let six = lands("six");
    assert_eq!(looks(60).1, [others(&six)]);
    let seven = lands("seven");
    let later: Vec<_> = (0..12).flat_map(|_| looks(900).1).collect();
    assert_eq!(later.iter().filter(|did| **did == nobody(&six)).count(), 8);
    assert_eq!(later.iter().filter(|did| **did == others(&seven)).count(), 12);

    // The branch is put on another line: what waited on the old one is not looked for.
    git(&upstream, &["reset", "-q", "--hard", &five]);
    let other = lands("another line");
    assert_eq!(looks(900).1, [others(&other)]);
}

/// provable's Git runs no program the repository names (docs/design.md, The gate). Every hook
/// the calls could reach, and a file system monitor, would leave a mark: none does when a
/// commit is landed, a snapshot is taken of a changed tree, and the tree is looked at.
#[test]
fn provables_git_runs_no_hook_and_no_monitor_of_the_repository() {
    use std::os::unix::fs::PermissionsExt;
    let all = tempfile::tempdir().unwrap();
    let (origin, work) = (all.path().join("origin.git"), all.path().join("work"));
    let git = git_in;
    git(
        all.path(),
        &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()],
    );
    git(all.path(), &["init", "-q", "-b", "main", work.to_str().unwrap()]);
    git(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
    fs::write(work.join("a.txt"), "one\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "one"]);

    let marks = all.path().join("marks");
    let program = |file: &Path| {
        fs::write(
            file,
            format!("#!/bin/sh\nbasename \"$0\" >> '{}'\ncat > /dev/null\n", marks.display()),
        )
        .unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let hooks = work.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    for hook in [
        "pre-push",
        "pre-commit",
        "post-commit",
        "reference-transaction",
        "post-index-change",
    ] {
        program(&hooks.join(hook));
    }
    let monitor = all.path().join("monitor");
    program(&monitor);
    git(&work, &["config", "core.fsmonitor", monitor.to_str().unwrap()]);
    // They are what Git calls: a person's own push does.
    git(&work, &["push", "-q", "origin", "HEAD:refs/heads/theirs"]);
    git(&work, &["status"]);
    let called = fs::read_to_string(&marks).unwrap();
    assert!(called.contains("pre-push") && called.contains("monitor"), "{called}");
    fs::remove_file(&marks).unwrap();

    let to = provable_judgement::declared::Land {
        remote: "origin".into(),
        branch: "main".into(),
    };
    let may = provable_judgement::judge_landing("HEAD", &[]).unwrap();
    provable_effect::channel::land(&work, may, &to, None).unwrap();
    assert_eq!(
        git(&origin, &["rev-parse", "main"]),
        provable_supervise::git::commit_of(&work, "HEAD").unwrap()
    );
    fs::write(work.join("a.txt"), "two\n").unwrap();
    crate::subject::take(&work, &crate::subject::Of::WorkingTree).unwrap();
    assert!(crate::tree::key(&work).is_some());
    let called = fs::read_to_string(&marks).unwrap_or_default();
    assert_eq!(called, "", "programs of the repository's that ran");
}

/// No test of its own: what this binary does when a test started it to be killed while it
/// pushes, in a folder with the checkout (`work`) and the turn's lock. Anywhere else it
/// does nothing.
#[test]
fn a_push_made_in_a_turn() {
    let Ok(held) = File::options().write(true).open("turn.lock") else {
        return;
    };
    held.lock().unwrap();
    let to = provable_judgement::declared::Land {
        remote: "origin".into(),
        branch: "main".into(),
    };
    let turn = provable_effect::refs::Turn(std::sync::Arc::new(held));
    let may = provable_judgement::judge_landing("HEAD", &[]).unwrap();
    provable_effect::channel::land(Path::new("work"), may, &to, Some(&turn)).unwrap();
}

/// An attempt killed while it pushes leaves a push that goes on. Its turn is not free until
/// that has ended, so whoever settles it looks at the branch once nothing can move it any more,
/// and finds the commit there.
#[test]
fn a_turn_lasts_until_its_push_has_ended() {
    use std::os::unix::fs::PermissionsExt;
    let all = tempfile::tempdir().unwrap();
    let (origin, work) = (all.path().join("origin.git"), all.path().join("work"));
    let git = git_in;
    let place = origin.to_str().unwrap();
    git(all.path(), &["init", "-q", "--bare", "-b", "main", place]);
    git(all.path(), &["init", "-q", "-b", "main", work.to_str().unwrap()]);
    git(&work, &["remote", "add", "origin", place]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "taken"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    // The remote is slow: it has the push, and takes it once `go` is there.
    let (began, go) = (all.path().join("began"), all.path().join("go"));
    let hook = origin.join("hooks/pre-receive");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\n: > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\n",
            began.display(),
            go.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let until = |what: &str, there: &dyn Fn() -> bool| {
        let since = std::time::Instant::now();
        while !there() {
            assert!(
                since.elapsed() < std::time::Duration::from_secs(30),
                "not in time: {what}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };

    File::create(all.path().join("turn.lock")).unwrap();
    let mut take = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::gate::a_push_made_in_a_turn", "--nocapture"])
        .current_dir(all.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    until("the push reached the remote", &|| began.exists());
    take.kill().unwrap();
    take.wait().unwrap();

    let turn = File::options().write(true).open(all.path().join("turn.lock")).unwrap();
    let free = matches!(turn.try_lock(), Ok(()));
    fs::write(&go, "").unwrap();
    assert!(!free, "the turn was free while the push went on");
    until("the turn is free", &|| turn.try_lock().is_ok());
    assert_eq!(git(&origin, &["rev-parse", "main"]), commit);
}

/// A target requires every check declared for a system it covers (docs/design.md, The gate):
/// a check added to the flake is required of the next commit with nobody listing it, one that
/// runs only when named or at an interval is not, and one left out is left out by name and
/// with a reason. When a commit requires less than the last one admitted, the gate says which.
#[test]
fn real_nix_a_target_requires_every_check_it_does_not_leave_out() {
    use crate::gate::gate;
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let system = NixCli.system().unwrap();
    test_tool_as(repo.path(), "tool");
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/value.txt"), "1\n").unwrap();
    let flake = |checks: &str, target: &str| {
        let text = format!(
            r#"{{
  outputs = {{ self }}: let run = {{ command = [ ./tool "--steps" "say ran" ]; inputs = ./src; }}; in {{
    provable.checks.{system:?} = {{
      answer = run;
      asked = run // {{ on.named = true; }};
      nightly = run // {{ on.every = 86400; }};
      {checks}
    }};
    provable.targets.main = {{ {target} }};
  }};
}}
"#
        );
        fs::write(repo.path().join("flake.nix"), text).unwrap();
        git_in(repo.path(), &["add", "."]);
    };
    let commit = || {
        git_in(repo.path(), &["commit", "-q", "-m", "change"]);
        git_in(repo.path(), &["rev-parse", "HEAD"]).trim().to_owned()
    };
    let judged = || {
        let options = Options {
            flake: repo.path().into(),
            ..plain_options(state.path())
        };
        assert!(check(&NixCli, &options).unwrap().all_passed());
        let report = gate(&NixCli, &plain_gate_options(repo.path(), state.path())).unwrap();
        assert!(report.admission.admitted, "{:#?}", report.admission);
        let required = report.admission.requirements.iter().filter(|r| r.kind == "check");
        let required: Vec<String> = required.map(|r| r.name.clone()).collect();
        (required, report.no_longer)
    };
    git_in(repo.path(), &["init", "-q", "-b", "main"]);
    let covers = format!("systems = [ {system:?} ];");
    flake("", &covers);
    commit();
    assert_eq!(judged(), (vec!["answer".to_owned()], None));
    flake("added = run;", &covers);
    let both = commit();
    assert_eq!(judged(), (vec!["added".to_owned(), "answer".to_owned()], None));

    // Left out by name, with the reason: said, against the commit that required it.
    let except = |of: &str| format!("{covers} except.{system:?}.{of}");
    flake("added = run;", &except("added = \"it is being rewritten\";"));
    commit();
    let less = Some((both, vec![format!("{system}/added")]));
    assert_eq!(judged(), (vec!["answer".to_owned()], less));
    // The next commit requires what this one did.
    fs::write(repo.path().join("notes"), "").unwrap();
    git_in(repo.path(), &["add", "."]);
    commit();
    assert_eq!(judged().1, None);

    // A declaration that does not say what it seems to is refused, by name.
    let refused = |target: &str| {
        flake("", target);
        let reference = NixCli.resolve(repo.path()).unwrap().reference;
        NixCli.targets(&reference).unwrap_err()
    };
    for (target, why) in [
        (except("gone = \"r\";"), "names gone: it would not be required anyway"),
        (except("asked = \"r\";"), "names asked: it would not be required anyway"),
        (except("answer = \"\";"), "gives no reason for answer"),
        (
            "systems = [ \"none\" ];".into(),
            "names none, which the flake declares no checks for",
        ),
        (
            format!("{covers} except.none.answer = \"r\";"),
            "names none, which its systems do not",
        ),
    ] {
        let said = refused(&target);
        assert!(said.contains(why), "{target}: {said}");
    }
}

/// A gate admits nothing on a target it does not wholly understand: one that lists its
/// checks, where one that is forgotten is never missed, or that asks for something this
/// provable does not know, is refused by name and not admitted without it.
#[test]
fn real_nix_a_target_that_says_what_provable_does_not_know_is_refused() {
    let repo = tempfile::tempdir().unwrap();
    git_in(repo.path(), &["init", "-q", "-b", "main"]);
    let read = |target: &str| {
        let flake = format!("{{ outputs = {{ self }}: {{ provable.targets.main = {{ {target} }}; }}; }}\n");
        fs::write(repo.path().join("flake.nix"), flake).unwrap();
        git_in(repo.path(), &["add", "."]);
        let reference = NixCli.resolve(repo.path()).unwrap().reference;
        NixCli.targets(&reference)
    };
    for (target, why) in [
        ("checks.here = [ \"answer\" ];", "provable.targets.main lists checks"),
        ("systems = [ ]; checks = { };", "provable.targets.main lists checks"),
        ("sytems = [ \"here\" ];", "unknown field `sytems`"),
        ("channelRemote = \"origin\";", "unknown field `channelRemote`"),
        (
            "channel.x86_64-linux.app = \"release\";",
            "channel declares x86_64-linux, which provable does not know",
        ),
        ("channel.x86_64-linux.app = \"release\";", "offers.<system>.<name>"),
        ("channel.keys = [ ];", "channel offers nothing"),
        ("channel.offers.here = { };", "channel offers nothing"),
        (
            "remote = \"origin\"; land = { remote = \"origin\"; branch = \"main\"; };",
            "land is the branch",
        ),
        ("land = \"main\";", "land is the branch"),
        ("on = { branch = \"main\"; tag = \"v*\"; };", "unknown field `tag`"),
    ] {
        let said = read(target).map(|_| ()).unwrap_err();
        assert!(said.contains(why), "{target}: {said}");
    }
    // Keys alone are a channel that publishes nothing: they sign what the gate asks for.
    let keys = read("channel.keys = [ \"ssh-ed25519 AAAA\" ];").unwrap();
    assert_eq!(keys["main"].keys(), ["ssh-ed25519 AAAA"]);
}

/// While a gate waits for another machine, the branch and the channel may move on. A commit
/// that is then off their line, or that the channel is past, could be published whatever the
/// answer is: the wait ends at once and says what to merge, if anything is. One that the
/// channel was past when it was asked for is judged: whoever asked knew.
#[test]
fn a_wait_ends_when_its_commit_can_no_longer_be_published() {
    use crate::admit::{AdmitOptions, Step, admit};
    use provable_judgement::declared::Target;
    let [store, state, cache, repo, elsewhere] = std::array::from_fn(|_| tempfile::tempdir().unwrap());
    let remote = elsewhere.path().join("remote.git");
    let init = ["init", "-q", "--bare", "-b", "main", "remote.git"];
    run_in(elsewhere.path(), "git", &init);
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    let one = commits(repo.path(), &["one"]).remove(0);
    git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    let next = commits_more(repo.path(), "next");
    let later = commits_more(repo.path(), "later");
    git(&["reset", "-q", "--hard", &one]);
    let aside = commits_more(repo.path(), "aside");

    let nix = FakeNix::new(store.path(), vec![]);
    let build = |name: &str| provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), store.path().join(name).display().to_string())].into(),
        ..entry(name, false)
    };
    let (here, there) = (build("here"), build("there"));
    nix.cached.borrow_mut().insert(here.outputs["out"].clone());
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let target = Target {
        // The machine is test-system: the other build never comes.
        builds: [
            ("test-system".to_owned(), vec!["here".to_owned()]),
            ("other-system".to_owned(), vec!["there".to_owned()]),
        ]
        .into(),
        remote: Some("origin".into()),
        land: Some("main".into()),
        channel: Some(provable_judgement::declared::Channel {
            source: Some(Default::default()),
            ..Default::default()
        }),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let to_main = |commit: &str| {
        git(&["push", "-q", "--force", "origin", &format!("{commit}:refs/heads/main")]);
    };
    // Another gate moves the channel to a commit.
    let channel_to = |commit: &str| {
        let folder = elsewhere.path().join("record");
        fs::create_dir_all(&folder).unwrap();
        let record = take::gives(commit, "/nix/store/a").encode().unwrap();
        fs::write(folder.join("channel.json"), record).unwrap();
        let blob = git(&["hash-object", "-w", folder.join("channel.json").to_str().unwrap()]);
        let index = folder.join("index");
        let tree = |args: &[&str]| {
            let index = format!("GIT_INDEX_FILE={}", index.display());
            let words = [&["-C", repo.path().to_str().unwrap()], args].concat();
            run_in(repo.path(), "env", &[&[index.as_str(), "git"], &words[..]].concat())
        };
        tree(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},channel.json"),
        ]);
        let tree = tree(&["write-tree"]);
        let moved = git_in(
            repo.path(),
            &["commit-tree", tree.trim(), "-m", &format!("main at {commit}")],
        );
        let to = format!("{moved}:refs/provable/channel/main");
        git(&["push", "-q", "--force", "origin", &to]);
    };
    // How it ended, what it said on the way, and how long it took, when `meanwhile` happens
    // once this machine's own part is done.
    let run = |commit: &str, wait: u64, meanwhile: &dyn Fn()| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![here.clone(), there.clone()]));
        let options = AdmitOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            cache: CacheConfig {
                root: cache.path().into(),
                ..no_cache()
            },
            binary_cache: signing(&key),
            wait: Some(std::time::Duration::from_millis(wait)),
            hints: vec![],
            interrupted: Default::default(),
            jobs: 1,
            observer: None,
            of: crate::subject::Of::Rev(commit.into()),
        };
        let mut merge = None;
        let mut said = |step: Step| match step {
            Step::OffLine { off, ends } => merge = Some((ends, off.merge.clone())),
            Step::Built(_) => {
                // The scripted Nix builds every entry, the other system's too.
                nix.cached.borrow_mut().remove(&there.outputs["out"]);
                meanwhile();
            }
            _ => {}
        };
        let came = admit(&nix, &options, None, &mut |_, _, _| Ok(None), &mut said).unwrap();
        (came, merge)
    };
    to_main(&one);
    let long = 120_000;
    let began = std::time::Instant::now();
    // The branch goes to another line than the commit's.
    let ended = run(&next, long, &|| to_main(&aside));
    assert_eq!(ended, (Came::OffLine, Some((true, vec![aside.clone()]))));
    // The channel goes to a later commit, which has this one.
    to_main(&one);
    let ended = run(&next, long, &|| channel_to(&later));
    assert_eq!(ended, (Came::OffLine, Some((true, vec![]))));
    assert!(began.elapsed().as_secs() < 100, "it waited all the same");
    // Asked for with the channel there already, it is judged.
    assert_eq!(run(&next, 1, &|| ()), (Came::Refused, None));
}
