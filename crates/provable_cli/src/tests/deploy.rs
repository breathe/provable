//! Deployments: wanted, held, run, verified, cut short (`crate::deploy`).

use super::*;

/// A deployment with a key publishes what its verify command proved: a signed ref of its
/// own that holds the channel's record for that commit and the proof, moves only forward,
/// and is pushed where it is told to. Nothing is published for what the channel never
/// offered, or without a key.
#[test]
fn what_a_deployment_verified_is_published_signed() {
    use crate::deploy::{Deployment, Proof, RunOptions, STATE, Verified, run, verify, want};
    use provable_effect::verified::VerifiedRef;
    use provable_observation::channel::{Channel, Offer, System};
    use provable_observation::signed::signed_by;
    use provable_observation::verified::Verified as Proven;
    let home = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let remote = elsewhere.path().join("remote.git");
    let (key, public) = ssh_key(home.path(), "ring");
    let root = home.path().join("state/provable-deploy");
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    // The channel offers a path of its own at each commit.
    let offer = |commit: &str, name: &str| {
        let path = store.path().join(name);
        fs::create_dir(&path).unwrap();
        let path = path.display().to_string();
        let offer = Offer::Check {
            check: "release".into(),
            path: path.clone(),
            nar_hash: "sha256-x".into(),
            pass: "passes/0.json".into(),
        };
        let channel = Channel {
            project: None,
            target: "main".into(),
            commit: commit.into(),
            source: None,
            systems: [(
                "test-system".to_owned(),
                System {
                    offers: [("app".to_owned(), offer)].into(),
                },
            )]
            .into(),
        };
        publish(
            &nix,
            repo.path(),
            cache.path(),
            &channel,
            "admitted",
            &Default::default(),
        )
        .unwrap();
        path
    };
    let first = offer(&ids[0], "app-1");
    let pass = home.path().join("pass");
    fs::write(&pass, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&pass, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let wanting = |commit: &str, path: &str, key: Option<&Path>, remote: Option<&Path>| Deployment {
        name: "phones".into(),
        repository: Some(repo.path().display().to_string()),
        target: "main".into(),
        commit: commit.into(),
        path: path.into(),
        command: pass.display().to_string(),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: Some(pass.display().to_string()),
        // The key is had by name: the machine has it as a key file.
        verified_authority: key.map(|_| "ring".to_owned()),
        routes: key.map(|key| {
            let written = key.with_extension("routes.json");
            fs::write(
                &written,
                serde_json::json!({
                    "schema": "provable.routes.v1",
                    "authorities": { "ring": { "form": "file", "source": key } },
                })
                .to_string(),
            )
            .unwrap();
            written.display().to_string()
        }),
        verified_remote: remote.map(|remote| remote.display().to_string()),
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let proven = |wanted: Deployment| {
        want(&root, &wanted).unwrap();
        run(&root, "phones", &by_hand).unwrap();
        match verify(&root, "phones", false).unwrap() {
            Verified::Attempted {
                outcome: Proof::Verified,
                published,
                ..
            } => published,
            other => panic!("{other:?}"),
        }
    };
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    let reference = "refs/provable/verified/main/phones";

    // Without a key the proof stays the deployment's own.
    assert_eq!(proven(wanting(&ids[0], &first, None, None)), None);
    assert_eq!(
        git(&["for-each-ref", "--format=%(refname)", "refs/provable/verified"]),
        ""
    );

    // With one: a signed commit after the channel's, holding its record and the proof.
    let Some(Ok(VerifiedRef::Moved { at, pushed, .. })) = proven(wanting(&ids[0], &first, Some(&key), None)) else {
        panic!("not published")
    };
    assert_eq!(pushed, None);
    assert_eq!(git(&["rev-parse", reference]), at);
    assert!(signed_by(repo.path(), &at, std::slice::from_ref(&public)).unwrap());
    let offered = git(&["rev-parse", "refs/provable/channel/main"]);
    assert_eq!(git(&["rev-parse", &format!("{at}^1")]), offered);
    assert_eq!(
        git(&["ls-tree", "--name-only", &at]),
        "channel.json\nflake.nix\nverification.json"
    );
    assert_eq!(
        git(&["show", &format!("{at}:channel.json")]),
        git(&["show", &format!("{offered}:channel.json")])
    );
    let record: Proven =
        provable_records::decode(git(&["show", &format!("{at}:verification.json")]).as_bytes()).unwrap();
    assert_eq!(
        (record.commit.as_str(), record.path.as_str(), record.deployment.as_str()),
        (ids[0].as_str(), first.as_str(), "phones")
    );
    assert_eq!(record.channel, offered);
    assert!(root.join("phones/verifications").join(&record.record).exists());
    // Proven again: the ref stays.
    assert!(matches!(
        proven(wanting(&ids[0], &first, Some(&key), None)),
        Some(Ok(VerifiedRef::Unchanged { .. }))
    ));
    assert_eq!(git(&["rev-parse", reference]), at);

    // The channel moves and the new path is proven: the ref moves after its last, and is
    // pushed where the deployment says.
    let second = offer(&ids[1], "app-2");
    let Some(Ok(VerifiedRef::Moved { at: next, pushed, .. })) =
        proven(wanting(&ids[1], &second, Some(&key), Some(&remote)))
    else {
        panic!("not published")
    };
    assert_eq!(pushed.as_deref(), remote.to_str());
    assert_eq!(git(&["rev-parse", &format!("{next}^1")]), at);
    assert_eq!(run_in(&remote, "git", &["rev-parse", reference]).trim(), next);
    // Going back to the earlier commit proves it here, and leaves the ref where it is.
    assert!(matches!(
        proven(wanting(&ids[0], &first, Some(&key), None)),
        Some(Ok(VerifiedRef::NotAfter { .. }))
    ));
    assert_eq!(git(&["rev-parse", reference]), next);
    // A path the channel never offered at that commit is not published.
    let stray = store.path().join("stray");
    fs::create_dir(&stray).unwrap();
    let Some(Err(why)) = proven(wanting(&ids[1], stray.to_str().unwrap(), Some(&key), None)) else {
        panic!("a stray path was published")
    };
    assert!(why.contains("cannot be published as verified"), "{why}");

    // On a machine without the channel's repository the deployment still deploys and
    // proves; it cannot publish the proof, and `wait --commit` knows only the commit itself.
    let mut away = wanting(&ids[1], &second, Some(&key), None);
    away.repository = None;
    let Some(Err(why)) = proven(away) else {
        panic!("published without a repository")
    };
    assert!(why.contains("not on this machine"), "{why}");
    let reached = |commit: &str| {
        crate::deploy::wait(
            &root,
            "phones",
            &crate::deploy::WaitOptions {
                commit: Some(commit.into()),
                verified: false,
                timeout: std::time::Duration::from_millis(300),
                poll: std::time::Duration::from_millis(50),
            },
        )
        .unwrap()
        .is_ok()
    };
    assert!(reached(&ids[1]) && !reached(&ids[0]));
}

/// Real commands: the agent's pause between attempts is its own. It waits `retry_interval` from
/// the end of a failed attempt at what is still wanted, and not at all for a first attempt,
/// for a deployment that is not pending, or once a switch wants another path or command,
/// which ends a wait already begun.
#[test]
fn the_agent_waits_between_attempts_but_not_for_a_new_want() {
    use crate::deploy::{Deployment, RunOptions, STATE, await_retry, run, want};
    use std::time::Duration;
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let command = home.path().join("install");
    fs::write(&command, "#!/bin/sh\nexit 75\n").unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let wanting = |path: &str, command: &Path, retry: u64| Deployment {
        name: "app".into(),
        repository: Some(home.path().display().to_string()),
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        retry_interval: Some(retry),
        verify: None,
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
    };
    let agent = RunOptions {
        agent: true,
        force: false,
    };
    let poll = Duration::from_millis(20);
    let at_once = Duration::from_millis(500);

    // Nothing wanted, then a first attempt: due at once.
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);
    want(&root, &wanting("/nix/store/one", &command, 1)).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);

    // Not yet: the next attempt at the same path is due a second after this one ended.
    run(&root, "app", &agent).unwrap();
    let ended = std::time::Instant::now();
    await_retry(&root, "app", poll).unwrap();
    assert!(ended.elapsed() >= Duration::from_millis(900), "{:?}", ended.elapsed());

    // An attempt an older provable recorded, without its command, is not waited after: it is
    // not known to have been for what is wanted now.
    want(&root, &wanting("/nix/store/one", &command, 600)).unwrap();
    run(&root, "app", &agent).unwrap();
    let recorded = root.join("app/attempts.json");
    let mut older: serde_json::Value = serde_json::from_slice(&fs::read(&recorded).unwrap()).unwrap();
    older.as_object_mut().unwrap().remove("command");
    fs::write(&recorded, serde_json::to_vec(&older).unwrap()).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);

    // A long pause is ended by a switch that wants another path, and by one that wants
    // another command for the same path.
    for (path, other) in [("/nix/store/two", false), ("/nix/store/two", true)] {
        want(&root, &wanting(path, &command, 600)).unwrap();
        run(&root, "app", &agent).unwrap();
        let again = home.path().join("install-again");
        fs::copy(&command, &again).unwrap();
        let next = if other {
            wanting(path, &again, 600)
        } else {
            wanting("/nix/store/three", &command, 600)
        };
        let waiter = std::thread::spawn({
            let root = root.clone();
            move || await_retry(&root, "app", poll).unwrap()
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!waiter.is_finished(), "it did not wait for the retry");
        want(&root, &next).unwrap();
        let waited = waiter.join().unwrap();
        assert!(waited < Duration::from_secs(5), "a new want waited {waited:?}");
        want(&root, &wanting("/nix/store/one", &command, 600)).unwrap();
    }

    // Deployed and not pending (the agent only verifies): no pause.
    fs::write(&command, "#!/bin/sh\nexit 0\n").unwrap();
    want(&root, &wanting("/nix/store/four", &command, 600)).unwrap();
    run(&root, "app", &agent).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);
}

/// Real commands: a deployed path is proven by the deployment's verify command. Its exit says
/// verified (0), cannot tell now (75) or failed; it runs each time it is asked and writes a
/// record only when its answer changes; nothing is verified before the path is deployed;
/// `wait --verified` returns only once it is verified and ends early when it is not; a state
/// folder a newer provable wrote is refused.
#[test]
fn a_deployed_path_is_verified_by_its_verify_command() {
    use crate::deploy::{
        Deployment, NotDeployed, Proof, RunOptions, STATE, Verified, VerifyRecord, WaitOptions, run, status, wait, want,
    };
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, text: &str| {
        let path = bin.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path.display().to_string()
    };
    let install = script("install", "#!/bin/sh\nexit 0\n");
    // The verify command: counts its calls, exits with what `answer` says, reports its places.
    let verify = script(
        "verify",
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$1\" >> \"$d/verified\"\necho \"looking for $1\"\n\
         echo '{\"phone\": \"runs it\"}' > \"$PROVABLE_DEPLOY_REPORT\"\nexit \"$(cat \"$d/answer\")\"\n",
    );
    let answer = |code: &str| fs::write(bin.join("answer"), code).unwrap();
    let verified = || {
        fs::read_to_string(bin.join("verified"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let records = || fs::read_dir(root.join("app/verifications")).map_or(0, |d| d.count());
    let wanting = |path: &str, verify: Option<&str>| Deployment {
        name: "app".into(),
        repository: Some(home.path().display().to_string()),
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: install.clone(),
        log: None,
        timeout: None,
        verify: verify.map(str::to_owned),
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
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let waiting = WaitOptions {
        commit: None,
        verified: true,
        timeout: std::time::Duration::from_millis(300),
        poll: std::time::Duration::from_millis(20),
    };
    let nothing = |why: &str| {
        let Verified::Nothing(said) = crate::deploy::verify(&root, "app", false).unwrap() else {
            panic!("the verify command ran")
        };
        assert!(said.contains(why), "{said}");
    };

    // Nothing wanted, then no verify command, then not deployed yet: the command is not called.
    nothing("nothing is wanted");
    want(&root, &wanting("/nix/store/one", None)).unwrap();
    nothing("declares no verify command");
    run(&root, "app", &by_hand).unwrap();
    // Deployed, but nothing can verify it: `wait --verified` says so at once.
    let Err(NotDeployed::NotVerified(why)) = wait(&root, "app", &waiting).unwrap() else {
        panic!()
    };
    assert!(why.contains("declares no verify command"), "{why}");
    // Declaring the verify command changes neither path nor command, so nothing is deployed again.
    assert!(!want(&root, &wanting("/nix/store/one", Some(&verify))).unwrap());
    want(&root, &wanting("/nix/store/two", Some(&verify))).unwrap();
    nothing("not deployed yet");
    assert_eq!(verified(), 0);

    // Deployed; the verify command cannot tell yet: recorded once, however often it is asked.
    run(&root, "app", &by_hand).unwrap();
    answer("75");
    let Verified::Attempted {
        outcome,
        record: Some(_),
        ..
    } = crate::deploy::verify(&root, "app", false).unwrap()
    else {
        panic!()
    };
    assert_eq!(outcome, Proof::NotYet);
    let Verified::Attempted { record: None, .. } = crate::deploy::verify(&root, "app", true).unwrap() else {
        panic!()
    };
    assert_eq!((verified(), records()), (2, 1));
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.verified);
    assert_eq!(now.verification.unwrap().attempts, 2);
    // Not yet is no answer: `wait --verified` goes on waiting.
    assert!(matches!(
        wait(&root, "app", &waiting).unwrap(),
        Err(NotDeployed::TimedOut(_))
    ));

    // It is verified: a second record, naming the deploy record, with what each place runs.
    answer("0");
    let Verified::Attempted {
        outcome,
        record: Some(file),
        output,
        ..
    } = crate::deploy::verify(&root, "app", false).unwrap()
    else {
        panic!()
    };
    assert_eq!(outcome, Proof::Verified);
    assert!(output.contains("looking for /nix/store/two"), "{output}");
    let record: VerifyRecord =
        provable_records::decode(&fs::read(root.join("app/verifications").join(&file)).unwrap()).unwrap();
    assert_eq!(
        (record.path.as_str(), record.attempts, record.by.as_str()),
        ("/nix/store/two", 3, "hand")
    );
    assert_eq!(record.places, Some(serde_json::json!({"phone": "runs it"})));
    assert!(root.join("app/records").join(&record.deployed_by).exists());
    let now = wait(&root, "app", &waiting).unwrap().unwrap();
    assert!(now.verified);
    // Asked again with the same answer: the command runs, since a place can change, and no
    // record is added.
    crate::deploy::verify(&root, "app", true).unwrap();
    assert_eq!((verified(), records()), (4, 2));

    // A place stops running it: a third record, and `wait --verified` ends early saying so.
    answer("1");
    crate::deploy::verify(&root, "app", true).unwrap();
    assert_eq!(records(), 3);
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.verified);
    let Err(NotDeployed::NotVerified(why)) = wait(&root, "app", &waiting).unwrap() else {
        panic!()
    };
    assert!(why.contains("the verify command failed (exit 1)"), "{why}");

    // Another path wanted: what was proven of the earlier one says nothing of it.
    answer("0");
    want(&root, &wanting("/nix/store/three", Some(&verify))).unwrap();
    assert!(!status(&root, "app").unwrap().verified);
    run(&root, "app", &by_hand).unwrap();
    assert!(!status(&root, "app").unwrap().verified);
    crate::deploy::verify(&root, "app", false).unwrap();
    assert!(status(&root, "app").unwrap().verified);

    // A folder a newer provable wrote is refused, by every command.
    let mut newer = wanting("/nix/store/three", Some(&verify));
    newer.state = STATE + 1;
    fs::write(root.join("app/deployment.json"), serde_json::to_vec(&newer).unwrap()).unwrap();
    for refused in [
        status(&root, "app").map(drop),
        run(&root, "app", &by_hand).map(drop),
        crate::deploy::verify(&root, "app", false).map(drop),
        want(&root, &wanting("/nix/store/four", None)).map(drop),
    ] {
        assert!(refused.is_err_and(|e| e.contains("written by a newer provable")));
    }
}

/// A run of a deployment that was killed half way is found open: what is in place is not
/// known, whatever is recorded as deployed, until the next run has called the command again.
/// A run that is under way is not taken for one.
#[test]
fn a_deployment_cut_short_is_not_done_until_the_next_run_has_settled_it() {
    use crate::deploy::{Outcome, Ran, RunOptions, WaitOptions, run, status, wait};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("provable-deploy");
    let calls = home.path().join("calls");
    deploys(
        &root,
        "app",
        None,
        "main",
        "one",
        &format!("echo called >> '{}'", calls.display()),
    );
    let called = || fs::read_to_string(&calls).unwrap().lines().count();
    let agent = RunOptions {
        agent: true,
        force: false,
    };
    assert!(status(&root, "app").unwrap().done);
    assert_eq!(run(&root, "app", &agent).unwrap(), Ran::AlreadyDeployed);
    assert_eq!(called(), 1);

    // Called again though it is in place, and killed then: its beginning is on disk and its
    // end is not.
    let forced = RunOptions {
        agent: false,
        force: true,
    };
    run(&root, "app", &forced).unwrap();
    let mut runs: Vec<_> = fs::read_dir(root.join("app/runs"))
        .unwrap()
        .map(|run| run.unwrap().path())
        .collect();
    runs.sort();
    let killed = runs.last().unwrap();
    for end in ["steps/01_deploy.json", "ended.json"] {
        fs::remove_file(killed.join(end)).unwrap();
    }
    let id = killed.file_name().unwrap().to_str().unwrap();

    let left = status(&root, "app").unwrap();
    assert!(!left.done && !left.pending);
    assert_eq!(left.cut_short.unwrap().by, format!("run {id}"));
    let Err(why) = wait(
        &root,
        "app",
        &WaitOptions {
            commit: None,
            verified: false,
            timeout: Default::default(),
            poll: Default::default(),
        },
    )
    .unwrap() else {
        panic!("it is not known to be in place")
    };
    assert!(why.to_string().contains("was cut short"), "{why}");
    // While a run has the deployment in hand, what has no end is under way.
    let lock = fs::File::open(root.join("app/lock")).unwrap();
    lock.lock().unwrap();
    let under_way = status(&root, "app").unwrap();
    assert!(!under_way.done && under_way.cut_short.is_none());
    drop(lock);

    // The agent's next run calls the command, and after it there is nothing to settle.
    let ran = run(&root, "app", &agent).unwrap();
    assert!(
        matches!(
            ran,
            Ran::Attempted {
                outcome: Outcome::Deployed,
                ..
            }
        ),
        "{ran:?}"
    );
    assert_eq!(called(), 3);
    let now = status(&root, "app").unwrap();
    assert!(now.done && now.cut_short.is_none());
    assert_eq!(run(&root, "app", &agent).unwrap(), Ran::AlreadyDeployed);
    assert_eq!(called(), 3);
}

/// A provable from before a run said that it began was killed in the middle of deploying again
/// what was in place: its run has no end, so what is in place is not known, and the command
/// is called again. Once that has ended there is nothing left of it.
#[test]
fn a_deployment_an_earlier_provable_left_half_done_is_done_again() {
    use crate::deploy::{Outcome, Ran, RunOptions, run, status};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("provable-deploy");
    deploys(&root, "app", None, "main", "one", "exit 0");
    let runs = root.join("app/runs");
    let left = fs::read_dir(&runs).unwrap().next().unwrap().unwrap().path();
    for later in ["began.json", "ended.json", "lock"] {
        fs::remove_file(left.join(later)).unwrap();
    }
    let agent = RunOptions {
        agent: true,
        force: false,
    };
    // It ended, by its step: nothing is due.
    assert!(status(&root, "app").unwrap().done);
    assert_eq!(run(&root, "app", &agent).unwrap(), Ran::AlreadyDeployed);

    fs::remove_file(left.join("steps/01_deploy.json")).unwrap();
    let now = status(&root, "app").unwrap();
    assert!(!now.done && now.cut_short.is_some(), "{now:?}");
    let ran = run(&root, "app", &agent).unwrap();
    let deployed = matches!(&ran, Ran::Attempted { outcome, .. } if *outcome == Outcome::Deployed);
    assert!(deployed, "{ran:?}");
    let now = status(&root, "app").unwrap();
    assert!(now.done && now.cut_short.is_none(), "{now:?}");
    assert_eq!(run(&root, "app", &agent).unwrap(), Ran::AlreadyDeployed);
}

/// A deployment's run ends by saying what became of what was in place: it is as wanted, or
/// that is not known. One that was killed is given that end by the next, which names itself.
#[test]
fn a_deployments_run_says_what_became_of_what_was_in_place() {
    use crate::deploy::{RunOptions, run};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("provable-deploy");
    let fails = home.path().join("fails");
    let command = format!("[ ! -e '{}' ]", fails.display());
    deploys(&root, "app", None, "main", "one", &command);
    let again = || {
        let forced = RunOptions {
            agent: false,
            force: true,
        };
        run(&root, "app", &forced).unwrap();
        provable_steps::runs::newest(&root.join("app")).unwrap().remove(0)
    };
    let ended = |run: &provable_steps::runs::Run| -> serde_json::Value {
        serde_json::from_slice(&fs::read(run.folder.join("ended.json")).unwrap()).unwrap()
    };
    let killed = again();
    assert_eq!(ended(&killed)["effect"], "kept");
    fs::remove_file(killed.folder.join("ended.json")).unwrap();

    fs::write(&fails, "").unwrap();
    let failed = again();
    assert_eq!(ended(&failed)["effect"], "uncertain");
    let settled = ended(&killed);
    assert_eq!(
        (&settled["effect"], &settled["settled_by"]),
        (&"uncertain".into(), &format!("run {}", failed.id).into())
    );
    assert_eq!(
        failed.step("deploy").unwrap().unwrap().read().unwrap().state,
        State::Failed
    );
}

/// Real commands and Git: a deployment converges by calling its command with the wanted path.
/// The command's exit says deployed (0), not yet (75) or failed; a record is written only when
/// the outcome changes; a newer commit offering the same path deploys nothing; `status` and
/// `wait` judge what is deployed, `wait --commit` only from that commit on, ending early when
/// the command failed.
#[test]
fn a_deployment_converges_records_changes_and_waits_for_a_commit() {
    use crate::deploy::{
        Deployment, NotDeployed, Outcome, Ran, RunOptions, WaitOptions, bound_log, run, status, wait, want,
    };
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["a", "b", "c"]);
    // The command: counts its calls, exits with what `outcome` says, reports its places.
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let command = bin.join("install");
    fs::write(
        &command,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$1\" >> \"$d/calls\"\necho \"installing $1\"\n\
         o=$(cat \"$d/outcome\")\n\
         if [ \"$o\" = hang ]; then sleep 60; fi\n\
         if [ \"$o\" = big ]; then printf '\"%040000d\"' 0 > \"$PROVABLE_DEPLOY_REPORT\"; exit 0; fi\n\
         echo '{\"phone\": \"has it\"}' > \"$PROVABLE_DEPLOY_REPORT\"\nexit \"$o\"\n",
    )
    .unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let outcome = |code: &str| fs::write(bin.join("outcome"), code).unwrap();
    let calls = || {
        fs::read_to_string(bin.join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let records = || fs::read_dir(root.join("app/records")).map_or(0, |d| d.count());
    let wanting = |path: &str, commit: &str| Deployment {
        name: "app".into(),
        repository: Some(repo.path().display().to_string()),
        target: "main".into(),
        commit: commit.into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        verify: None,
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
        state: crate::deploy::STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let waiting = |commit: Option<&str>| WaitOptions {
        commit: commit.map(str::to_owned),
        verified: false,
        timeout: std::time::Duration::from_millis(300),
        poll: std::time::Duration::from_millis(20),
    };

    // Nothing wanted: not done, nothing to run, and `wait` says so when it gives up.
    assert!(!status(&root, "app").unwrap().done);
    assert_eq!(run(&root, "app", &by_hand).unwrap(), Ran::NothingWanted);
    let Err(NotDeployed::TimedOut(why)) = wait(&root, "app", &waiting(None)).unwrap() else {
        panic!()
    };
    assert!(why.contains("nothing is wanted"), "{why}");
    // The name is the folder: one that could leave the root is refused.
    let mut bad = wanting("/nix/store/x", &ids[0]);
    bad.name = "../x".into();
    assert!(want(&root, &bad).is_err_and(|e| e.contains("not a deployment name")));

    // A switch wants a path from commit a; a later commit (b) offering the same path deploys nothing new.
    assert!(want(&root, &wanting("/nix/store/one", &ids[0])).unwrap());
    assert!(!want(&root, &wanting("/nix/store/one", &ids[1])).unwrap());
    assert!(status(&root, "app").unwrap().pending);

    // Not yet: pending, one record for two attempts.
    outcome("75");
    let Ran::Attempted {
        outcome: o,
        record: Some(_),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert_eq!(o, Outcome::NotYet);
    let Ran::Attempted { record: None, .. } = run(
        &root,
        "app",
        &RunOptions {
            agent: true,
            force: false,
        },
    )
    .unwrap() else {
        panic!("a repeated outcome writes no record")
    };
    assert_eq!((calls(), records()), (2, 1));
    assert_eq!(status(&root, "app").unwrap().attempts.unwrap().attempts, 2);

    // Waiting for commit c, which the configuration doesn't want yet: it times out saying
    // what it waited for.
    let Err(NotDeployed::TimedOut(why)) = wait(&root, "app", &waiting(Some(&ids[2]))).unwrap() else {
        panic!()
    };
    assert!(why.contains(&ids[2]), "{why}");

    // Failed: a new record, and `wait` ends at once.
    outcome("3");
    let Ran::Attempted {
        outcome: Outcome::Failed,
        record: Some(_),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    let Err(NotDeployed::Failed(why)) = wait(&root, "app", &waiting(None)).unwrap() else {
        panic!()
    };
    assert!(why.contains("exit 3") && why.contains("3 attempt"), "{why}");

    // Deployed: recorded with what the command reported; done; `wait --commit a` is met by b.
    outcome("0");
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(record),
        output,
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("installing /nix/store/one"), "{output}");
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert_eq!(kept.commit, ids[1]);
    assert_eq!(kept.attempts, 4);
    assert_eq!(kept.places, Some(serde_json::json!({"phone": "has it"})));
    assert_eq!(kept.by, "hand");
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.pending, "{now:?}");
    assert!(wait(&root, "app", &waiting(Some(&ids[0]))).unwrap().is_ok());
    assert_eq!(records(), 3);

    // Deployed: nothing to call again, unless forced (which records).
    assert_eq!(run(&root, "app", &by_hand).unwrap(), Ran::AlreadyDeployed);
    assert_eq!(calls(), 4);
    let Ran::Attempted { record: Some(_), .. } = run(
        &root,
        "app",
        &RunOptions {
            agent: false,
            force: true,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!((calls(), records()), (5, 4));

    // Commit c offers the same path: wanted, deployed, and `wait --commit c` met at once.
    assert!(!want(&root, &wanting("/nix/store/one", &ids[2])).unwrap());
    assert!(wait(&root, "app", &waiting(Some(&ids[2]))).unwrap().is_ok());
    // A new path is pending again.
    assert!(want(&root, &wanting("/nix/store/two", &ids[2])).unwrap());
    assert!(!status(&root, "app").unwrap().done);

    // A command that hangs is stopped at its timeout, with its processes, and the attempt failed.
    let mut hurried = wanting("/nix/store/three", &ids[2]);
    hurried.timeout = Some(1);
    assert!(want(&root, &hurried).unwrap());
    outcome("hang");
    let began = std::time::Instant::now();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        record: Some(record),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(began.elapsed() < std::time::Duration::from_secs(30));
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert_eq!(kept.stopped.as_deref(), Some("timed_out"));
    // A report over its limit is not kept, and the record says so.
    outcome("big");
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(record),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert!(kept.places.is_none() && kept.places_cut, "{kept:?}");
    // Output drawn with carriage returns is lines too, each and all bounded.
    let progress: String = (0..5000)
        .map(|i| format!("\r{i:>6}% {}", "#".repeat(i % 300)))
        .collect();
    let (lines, cut) = crate::deploy::tail(&format!("start\n{progress}\n{}\ndone\n", "y".repeat(5000)));
    assert!(
        cut && lines.len() <= 40 && lines.last().unwrap() == "done",
        "{:?}",
        lines.last()
    );
    assert!(lines.iter().all(|l| l.len() <= 404) && lines.iter().map(String::len).sum::<usize>() <= 8 * 1024);

    // A log over its limit keeps its newest half, from a line start.
    let log = home.path().join("deploy.log");
    let lines: String = (0..200).map(|i| format!("line {i:04}\n")).collect();
    fs::write(&log, &lines).unwrap();
    bound_log(&log, 1000).unwrap();
    let kept = fs::read_to_string(&log).unwrap();
    assert!(
        kept.len() <= 500 && kept.starts_with("line ") && kept.ends_with("line 0199\n"),
        "{kept}"
    );
}

/// Real commands and real signatures: a deploy command that will not act on its own exits 77
/// and names what it would do, and the deployment is held. The agent does not call it again
/// until something authorizes that id: an approval a pinned key signed, or a blessing of the
/// scope the command judged it within together with a confirmation. The command is then
/// given the id, and what it does is recorded with what authorized it. An approval of another
/// id, by another key, changed after it was signed, expired or revoked authorizes nothing,
/// and `status` says why.
#[test]
fn a_held_deployment_waits_for_an_approval_a_pinned_key_signed() {
    use crate::deploy::{
        Deployment, NotDeployed, Outcome, Ran, RunOptions, WaitOptions, approve, bless, confirm, revoke, run, status,
        wait, want,
    };
    use crate::hold::{Kind, Signing};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // A person's key, as their machine's routes have it; and one the deployment does not pin.
    // The owner's asks for them at each signature.
    let person = |name: &str, presence: bool| {
        let (handle, public) = match presence {
            true => made.make_key_asking("mldsa65").unwrap(),
            false => made.make_key_of("mldsa65").unwrap(),
        };
        assert_eq!(handle.starts_with("mldsa65-presence:"), presence);
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "approver": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (routes.display().to_string(), public)
    };
    let (routes, pinned) = person("owner", true);
    let (other_routes, other) = person("other", false);
    assert!(provable_trust::hardware::asks_presence(
        &keys.path().join("owner.handle")
    ));
    assert!(!provable_trust::hardware::asks_presence(
        &keys.path().join("other.handle")
    ));

    // The command: holds for the id in `plan` until it is given that id as approved, then
    // has nothing left to do. It notes what it was given each time it is called.
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let command = bin.join("apply");
    fs::write(
        &command,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"${PROVABLE_DEPLOY_APPROVED:-none}\" >> \"$d/calls\"\n\
         id=$(cat \"$d/plan\")\n\
         if [ \"$id\" = none ]; then exit 0; fi\n\
         if [ \"${PROVABLE_DEPLOY_APPROVED:-}\" = \"$id\" ] && [ ! -e \"$d/stubborn\" ]; then\n\
           echo \"applied $id\"; echo none > \"$d/plan\"; exit 0\n\
         fi\n\
         cat \"$d/report\" > \"$PROVABLE_DEPLOY_REPORT\"\nexit 77\n",
    )
    .unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let plans = |id: &str, within: bool| {
        fs::write(bin.join("plan"), id).unwrap();
        fs::write(
            bin.join("report"),
            serde_json::json!({ "held": {
                "id": id, "summary": format!("{id}: 2 to add"), "scope": "bounds-1", "within_scope": within,
            }})
            .to_string(),
        )
        .unwrap();
    };
    let calls = || -> Vec<String> {
        fs::read_to_string(bin.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let wanting = |path: &str, key: &str, routes: &str| Deployment {
        name: "stack".into(),
        repository: None,
        target: "main".into(),
        commit: "c1".into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        verify: None,
        retry_interval: None,
        verified_authority: None,
        routes: Some(routes.into()),
        verified_remote: None,
        approved_by: vec![key.into()],
        approve_authority: Some("approver".into()),
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: crate::deploy::STATE,
    };
    let wanted = wanting("/nix/store/one", &pinned, &routes);
    let (by_hand, forced, agent) = (
        RunOptions {
            agent: false,
            force: false,
        },
        RunOptions {
            agent: false,
            force: true,
        },
        RunOptions {
            agent: true,
            force: false,
        },
    );
    let signing = Signing {
        authority: None,
        routes: None,
    };
    let dir = root.join("stack");
    let now = std::time::SystemTime::now;

    // Held: recorded with what is held, not pending, not done.
    plans("plan-1", true);
    assert!(want(&root, &wanted).unwrap());
    let Ran::Attempted {
        outcome: Outcome::Held,
        record: Some(first),
        held: Some(hold),
        authorized: None,
        ..
    } = run(&root, "stack", &by_hand).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (hold.id.as_str(), hold.scope.as_deref(), hold.within_scope),
        ("plan-1", Some("bounds-1"), true)
    );
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("records").join(&first)).unwrap()).unwrap();
    assert_eq!(
        (
            &record["schema"],
            &record["due"]["because"],
            &record["outcome"],
            &record["held"]["id"]
        ),
        (
            &serde_json::json!("provable.deploy.v3"),
            &serde_json::json!("not_in_place"),
            &serde_json::json!("held"),
            &serde_json::json!("plan-1")
        )
    );
    let said = status(&root, "stack").unwrap();
    let held = said.held.clone().unwrap();
    assert!(!said.done && !said.pending, "{said:?}");
    assert_eq!(
        (held.held.record.as_str(), &held.authorization.by),
        (first.as_str(), &None)
    );

    // The agent leaves it be, and a wait ends at once saying what to approve.
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(not.is_empty(), "{not:?}");
    assert_eq!(calls(), ["none"]);
    let waiting = WaitOptions {
        commit: None,
        verified: false,
        timeout: std::time::Duration::from_secs(30),
        poll: std::time::Duration::from_millis(20),
    };
    let Err(NotDeployed::Held(why)) = wait(&root, "stack", &waiting).unwrap() else {
        panic!()
    };
    assert!(
        why.contains("plan-1: 2 to add") && why.contains("provable deploy approve stack --id plan-1"),
        "{why}"
    );

    // Only the id held now is approved, and only by a key the deployment pins.
    let refused = approve(&root, "stack", "plan-0", None, &signing).unwrap_err();
    assert!(refused.contains("is held for plan-1"), "{refused}");
    let refused = approve(
        &root,
        "stack",
        "plan-1",
        None,
        &Signing {
            authority: None,
            routes: Some(&other_routes),
        },
    )
    .unwrap_err();
    assert!(refused.contains("not among the deployment's approvedBy"), "{refused}");
    let refused = approve(&root, "stack", "plan-1", Some(2 * 86_400), &signing).unwrap_err();
    assert!(refused.contains("at most 86400 seconds"), "{refused}");
    // An approval the other key did sign (for a deployment that pinned it) authorizes nothing here.
    crate::hold::approve(
        &dir,
        &wanting("/nix/store/one", &other, &other_routes),
        "plan-1",
        None,
        &signing,
    )
    .unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.len() == 1 && not[0].contains("which the deployment's approvedBy does not pin"),
        "{not:?}"
    );

    // Approved: pending again, so the agent runs. The owner's key asked them, saying what
    // they approve; the other's, which does not ask, said nothing.
    let (approval, _, _) = approve(&root, "stack", "plan-1", Some(3600), &signing).unwrap();
    assert!(status(&root, "stack").unwrap().pending);
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line.starts_with("approve plan-1 for deployment stack (")),
        "{said}"
    );
    // The same approval with a later end, which nobody signed, and one read after it ended.
    let mut changed: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("approvals").join(&approval)).unwrap()).unwrap();
    changed["expires"] = serde_json::json!(changed["expires"].as_u64().unwrap() + 60);
    fs::write(dir.join("approvals/zz-changed.json"), changed.to_string()).unwrap();
    let held = crate::hold::current(&dir, &wanted).unwrap().unwrap();
    let found = crate::hold::authorization(&dir, &wanted, &held, now(), &provable_trust::algorithms::verifies);
    assert_eq!(
        found.by.as_ref().map(|by| (by.kind, by.token.as_str())),
        Some((Kind::Approval, approval.as_str()))
    );
    assert!(
        found
            .not
            .iter()
            .any(|why| why.contains("zz-changed.json") && why.contains("does not verify")),
        "{:?}",
        found.not
    );
    let later = now() + std::time::Duration::from_secs(2 * 86_400);
    assert_eq!(
        crate::hold::authorization(&dir, &wanted, &held, later, &provable_trust::algorithms::verifies).by,
        None
    );
    fs::remove_file(dir.join("approvals/zz-changed.json")).unwrap();

    // A revocation that cannot be read, as one in a later form, may void the approval, so
    // it authorizes nothing, and why is said.
    let unread = dir.join("revocations/unread.json");
    fs::create_dir_all(unread.parent().unwrap()).unwrap();
    fs::write(&unread, "{\"schema\":\"provable.deploy_revocation.v2\"}").unwrap();
    let found = crate::hold::authorization(&dir, &wanted, &held, now(), &provable_trust::algorithms::verifies);
    assert!(found.by.is_none(), "{:?}", found.by);
    assert!(
        found.not.len() == 1
            && found.not[0].contains("a revocation cannot be read")
            && found.not[0].contains("revocations/unread.json"),
        "{:?}",
        found.not
    );
    fs::remove_file(&unread).unwrap();

    // The command is given the id, acts, and the record names the approval.
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(applied),
        authorized: Some(by),
        output,
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("applied plan-1"), "{output}");
    assert_eq!((by.kind, by.token.as_str()), (Kind::Approval, approval.as_str()));
    assert_eq!(calls(), ["none", "plan-1"]);
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("records").join(&applied)).unwrap()).unwrap();
    assert_eq!(record["authorized"]["token"], serde_json::json!(approval));
    let said = status(&root, "stack").unwrap();
    assert!(said.done && said.held.is_none(), "{said:?}");

    // What was approved is not what the command would do by the time it runs: it is given
    // the approved id, does nothing, and holds for the new one, which that approval is not of.
    plans("plan-2", true);
    assert!(matches!(
        run(&root, "stack", &forced).unwrap(),
        Ran::Attempted {
            outcome: Outcome::Held,
            ..
        }
    ));
    assert!(!status(&root, "stack").unwrap().done);
    approve(&root, "stack", "plan-2", None, &signing).unwrap();
    plans("plan-3", true);
    let Ran::Attempted {
        outcome: Outcome::Held,
        held: Some(hold),
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert_eq!(hold.id, "plan-3");
    assert_eq!(calls().last().unwrap(), "plan-2");
    assert_eq!(fs::read_to_string(bin.join("plan")).unwrap(), "plan-3");

    // A blessing of the scope covers it once someone confirms it.
    bless(&root, "stack", "bounds-1", None, &signing).unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.iter()
            .any(|why| why.contains("provable deploy confirm stack --id plan-3"))
            && not
                .iter()
                .any(|why| why.contains("is of plan-2, and what is held now is plan-3")),
        "{not:?}"
    );
    assert!(confirm(&root, "stack", "plan-2", "a reviewer").is_err());
    confirm(&root, "stack", "plan-3", "a reviewer").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        authorized: Some(by),
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (by.kind, by.confirmed_by.as_deref()),
        (Kind::Blessing, Some("a reviewer"))
    );
    assert_eq!(calls().last().unwrap(), "plan-3");

    // What the command says is outside the scope is not covered, confirmed or not.
    plans("plan-4", false);
    run(&root, "stack", &forced).unwrap();
    confirm(&root, "stack", "plan-4", "a reviewer").unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.iter().any(|why| why.contains("the command says this is not")),
        "{not:?}"
    );

    // Revoked: the blessing covers nothing, though the command now says it is within it.
    // (Four were unexpired: three approvals and the blessing.)
    assert_eq!(revoke(&root, "stack", "the owner").unwrap(), 4);
    plans("plan-4", true);
    run(&root, "stack", &by_hand).unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(not.is_empty(), "{not:?}");
    let before = calls().len();

    // A command that holds for the very id it was given as approved has failed.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    approve(&root, "stack", "plan-4", None, &signing).unwrap();
    fs::write(bin.join("stubborn"), "").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        output,
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("the id it was given as approved"), "{output}");
    assert_eq!(calls().len(), before + 1);
    // As has one that says it is held and names nothing.
    fs::write(bin.join("plan"), "plan-5").unwrap();
    fs::write(bin.join("report"), "{}").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        output,
        ..
    } = run(&root, "stack", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("its report names nothing held"), "{output}");

    // Another wanted path ends the hold: it was for the path wanted then.
    assert!(status(&root, "stack").unwrap().held.is_some());
    assert!(want(&root, &wanting("/nix/store/two", &pinned, &routes)).unwrap());
    assert!(status(&root, "stack").unwrap().held.is_none());
}

/// What `proofs/hold.lean` proves of the decision, asked of the code's: it is a function of
/// the records it is given, and no signature, file or clock is read to make it. A token
/// that would release a hold does not when its key is not pinned, when it is of another
/// id or path, when it was issued by the second of a revocation, when it is signed for
/// longer than its kind may be, or, a blessing, until the command says the plan is within
/// its scope and someone confirmed it.
#[test]
fn the_holds_decision_is_a_function_of_the_records() {
    use crate::deploy::Deployment;
    use crate::hold::{APPROVAL_LIMIT, BLESSING_LIMIT, Held, Hold, Judged, Kind, Standing, Token, judged};
    let wanted = Deployment {
        name: "stack".into(),
        repository: None,
        target: "main".into(),
        commit: "c0ffee".into(),
        path: "/nix/store/one".into(),
        command: "/nix/store/apply".into(),
        log: None,
        timeout: None,
        verify: None,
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
        state: crate::deploy::STATE,
    };
    let held = Held {
        path: wanted.path.clone(),
        command: wanted.command.clone(),
        commit: wanted.commit.clone(),
        hold: Hold {
            id: "plan-1".into(),
            summary: "one change".into(),
            scope: Some("routine".into()),
            within_scope: true,
        },
        since: String::new(),
        record: String::new(),
    };
    let now = 1_000_000;
    let approval = Token {
        kind: Kind::Approval,
        deployment: "stack".into(),
        target: "main".into(),
        path: Some(wanted.path.clone()),
        covers: "plan-1".into(),
        issued: now - 10,
        expires: now + 600,
        algorithm: "mldsa65".into(),
        public: "KEY".into(),
        signature: String::new(),
    };
    let blessing = Token {
        kind: Kind::Blessing,
        path: None,
        covers: "routine".into(),
        ..approval.clone()
    };
    let standing = Standing {
        revoked: None,
        confirmed: false,
    };
    let confirmed = Standing {
        confirmed: true,
        ..standing
    };
    let ask = |keys: &[&str], held: &Held, standing: &Standing, token: &Token| {
        judged(keys, &wanted, held, standing, now, token)
    };
    let refused = |judged: Judged| matches!(judged, Judged::Not(_));
    assert_eq!(ask(&["KEY"], &held, &standing, &approval), Judged::IfSigned);
    // No pinned key, or another: no release.
    assert!(refused(ask(&[], &held, &standing, &approval)));
    assert!(refused(ask(&["OTHER"], &held, &standing, &approval)));
    // An approval is of one plan, for one path.
    let mut replanned = held.clone();
    replanned.hold.id = "plan-2".into();
    assert!(refused(ask(&["KEY"], &replanned, &standing, &approval)));
    let mut moved = held.clone();
    moved.path = "/nix/store/two".into();
    assert!(refused(ask(&["KEY"], &moved, &standing, &approval)));
    // A revocation voids what was issued up to its second, and nothing after it.
    let revoked = |at| Standing {
        revoked: Some(at),
        ..standing
    };
    assert_eq!(ask(&["KEY"], &held, &revoked(approval.issued), &approval), Judged::Void);
    assert_eq!(
        ask(&["KEY"], &held, &revoked(approval.issued - 1), &approval),
        Judged::IfSigned
    );
    // Expired, or signed for longer than its kind may be.
    let ended = Token {
        expires: now,
        ..approval.clone()
    };
    assert_eq!(ask(&["KEY"], &held, &standing, &ended), Judged::Void);
    let long = Token {
        expires: approval.issued + APPROVAL_LIMIT + 1,
        ..approval.clone()
    };
    assert!(refused(ask(&["KEY"], &held, &standing, &long)));
    let long_blessing = Token {
        expires: blessing.issued + BLESSING_LIMIT,
        ..blessing.clone()
    };
    assert_eq!(ask(&["KEY"], &held, &confirmed, &long_blessing), Judged::IfSigned);
    // A blessing: the command's word that the plan is within its scope, and a confirmation.
    assert!(refused(ask(&["KEY"], &held, &standing, &blessing)));
    assert_eq!(ask(&["KEY"], &held, &confirmed, &blessing), Judged::IfSigned);
    let mut outside = held.clone();
    outside.hold.within_scope = false;
    assert!(refused(ask(&["KEY"], &outside, &confirmed, &blessing)));
    let mut elsewhere = held.clone();
    elsewhere.hold.scope = Some("other".into());
    assert!(refused(ask(&["KEY"], &elsewhere, &confirmed, &blessing)));
}

/// A deployment may say where its path is fetched from. The path is then brought into this
/// machine's store and held, before the command is called, by the deployment and not by
/// the configuration that wants it: so that configuration can be evaluated on a machine
/// that has no such path. A path that cannot be fetched is not yet, with nothing called.
#[test]
fn a_deployment_fetches_its_path_from_where_it_is_said_to_be() {
    use crate::deploy::{Deployment, Outcome, Ran, RunOptions, STATE, run_fetching, want};
    use std::cell::RefCell;
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let install = acts(
        work.path(),
        "install",
        &[&format!("append {} install $1", log.display())],
    );
    // What the channel's record names for what the path holds, and what the fetch brings.
    let named: RefCell<Option<String>> = Default::default();
    let brings = RefCell::new("sha256-what-came".to_owned());
    let wanting = |path: &str, from: Option<&str>| Deployment {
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
        service: None,
        from: from.map(str::to_owned),
        from_authority: None,
        nar_hash: named.borrow().clone(),
        verify_detached: false,
        state: STATE,
    };
    // What fetching was asked, in order with what the command did; and whether it works.
    let reachable = std::cell::Cell::new(false);
    let asked: RefCell<Vec<String>> = Default::default();
    let fetch = |from: &str, path: &str, folder: &Path| {
        asked.borrow_mut().push(format!("fetch {path} from {from}"));
        assert!(folder.ends_with("app"), "{folder:?}");
        match reachable.get() {
            true => {
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, b"fetched\n"))
                    .unwrap();
                Ok(brings.borrow().clone())
            }
            false => Err(format!(
                "{path} is not in this machine's store and could not be fetched from {from}: no answer"
            )),
        }
    };
    let deploy = |path: &str, from: Option<&str>| {
        want(&root, &wanting(path, from)).unwrap();
        let by_hand = RunOptions {
            agent: false,
            force: false,
        };
        match run_fetching(&root, "app", &by_hand, &fetch).unwrap() {
            Ran::Attempted { outcome, output, .. } => (outcome, output),
            other => panic!("{other:?}"),
        }
    };
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.lines().map(str::to_owned).collect::<Vec<_>>()
    };

    // The store it comes from does not answer: not yet, said why, and the command is not
    // called with a path that is not there.
    let (outcome, output) = deploy("/nix/store/one-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::NotYet, "{output}");
    assert!(
        output.starts_with("provable: /nix/store/one-app is not in this machine's store")
            && output.contains("http://cache.example"),
        "{output}"
    );
    assert!(said().is_empty());
    // It answers: fetched and held first, then installed.
    reachable.set(true);
    let (outcome, output) = deploy("/nix/store/two-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["fetched", "install /nix/store/two-app"]);
    // A deployment that names no such store is brought by its configuration, as before:
    // nothing is fetched.
    let before = asked.borrow().len();
    let (outcome, _) = deploy("/nix/store/three-app", None);
    assert_eq!(outcome, Outcome::Deployed);
    assert_eq!(said(), ["install /nix/store/three-app"]);
    assert_eq!(asked.borrow().len(), before);
    assert_eq!(
        *asked.borrow(),
        [
            "fetch /nix/store/one-app from http://cache.example",
            "fetch /nix/store/two-app from http://cache.example"
        ]
    );
    // The channel's record names what the path holds, and what came holds something else:
    // whoever made the cache say it was the path is not deployed, the command is not called,
    // and the attempt failed, since fetching again brings the same.
    *named.borrow_mut() = Some("sha256-named".into());
    let (outcome, output) = deploy("/nix/store/four-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert!(
        output.contains(
            "/nix/store/four-app holds sha256-what-came, not sha256-named, the hash the channel's record names"
        ),
        "{output}"
    );
    assert_eq!(said(), ["fetched"]);
    // What came is what it names: deployed.
    *brings.borrow_mut() = "sha256-named".into();
    let (outcome, output) = deploy("/nix/store/five-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["fetched", "install /nix/store/five-app"]);

    // With real Nix: a path that is in the store already is fetched from nowhere and held,
    // by a root in the deployment's folder that names the whole store path, whatever is
    // inside it that is wanted; and what is no store path is refused.
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let folder = home.path().join("held-here");
    fs::create_dir(&folder).unwrap();
    crate::deploy::held_here(
        "http://cache.example",
        &format!("{nixpkgs}/lib/default.nix"),
        &folder,
        None,
        None,
    )
    .unwrap();
    assert_eq!(fs::read_link(folder.join("fetched")).unwrap(), PathBuf::from(&nixpkgs));
    let refused =
        crate::deploy::held_here("http://cache.example", "/tmp/not-in-the-store", &folder, None, None).unwrap_err();
    assert!(refused.contains("is not a path in the Nix store"), "{refused}");
    // A cache that asks for credentials is read as the authority the deployment names: the
    // copy is then Nix as this program gives that authority to one command.
    let copy = [
        "nix",
        "--extra-experimental-features",
        "nix-command",
        "copy",
        "--from",
        "s3://cache",
        "/nix/store/x",
    ];
    assert_eq!(
        crate::deploy::fetch_command("/bin/provable", "s3://cache", "/nix/store/x", None, Some("/routes")),
        copy
    );
    assert_eq!(
        crate::deploy::fetch_command(
            "/bin/provable",
            "s3://cache",
            "/nix/store/x",
            Some("cache-read"),
            Some("/routes")
        ),
        [
            &[
                "/bin/provable",
                "authority",
                "with",
                "cache-read",
                "--routes",
                "/routes",
                "--"
            ][..],
            &copy[..]
        ]
        .concat()
    );
    // The root is the garbage collector's: let it go with the test.
    fs::remove_file(folder.join("fetched")).unwrap();
}

/// A deployment's log holds every run of it, whoever ran it. The agent's standard output is
/// the log; a run by hand, or by a configuration's activation, says what it did on its own
/// standard output and in the log as well.
/// A deployment's attempt is a run of one step, read as a check's is: provable's own events
/// and the command's, the command's output as the log, a wait that returns on an event
/// while the command still runs, and the attempts kept held to their number.
#[test]
fn a_deployments_attempt_is_sampled_as_a_checks_step_is() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let install = acts(
        work.path(),
        "install",
        &[
            "say installing $1",
            "event progress done:=1 of:=2",
            "sleep 1.5",
            "event progress done:=2 of:=2",
        ],
    );
    let provable = built_binary("provable");
    let command = |arguments: &[&str]| {
        let mut command = std::process::Command::new(&provable);
        command.args(arguments).env("HOME", home.path());
        command
    };
    let run = |arguments: &[&str]| {
        let output = command(arguments).output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let want = |path: &str| {
        let (wanted, _, said) = run(&[
            "deploy",
            "want",
            "app",
            "--target",
            "main",
            "--commit",
            "c0ffee",
            "--path",
            path,
            "--command",
            &install,
        ]);
        assert!(wanted, "{said}");
    };

    // Before any attempt there is nothing to read, and the sample says where it looked.
    let (found, _, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(!found && said.contains("has recorded no attempt"), "{said}");
    // And a deployment has only its two steps.
    let (found, _, said) = run(&["sample", "--deployment", "app", "tests"]);
    assert!(!found && said.contains("deploy and verify"), "{said}");

    // A wait started before any attempt, with none coming, ends when its time is up and
    // says how long it waited and what was there instead.
    let (found, _, said) = run(&["sample", "--deployment", "app", "--wait", "1", "deploy"]);
    assert!(
        !found && said.contains("waited 1.") && said.contains("no run began that has deploy"),
        "{said}"
    );

    // While the command runs: a wait returns on its first event, with the step running. The
    // reader is started beside the attempt and waits for it to begin: nothing here waits
    // for the attempt's folder first.
    want("/nix/store/one");
    let runs = home.path().join(".local/state/provable-deploy/app/runs");
    let mut deploying = command(&["deploy", "run", "app"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let (found, sampled, said) = run(&[
        "sample",
        "--deployment",
        "app",
        "--kind",
        "progress",
        "--wait",
        "20",
        "deploy",
    ]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["woke"], "event", "{sampled}");
    assert_eq!(sampled["step"], "running", "{sampled}");
    assert_eq!(sampled["events"][0]["by"], "command", "{sampled}");
    assert_eq!(sampled["events"][0]["event"]["done"], 1, "{sampled}");
    assert!(said.contains("provable sample: deploy in run"), "{said}");
    assert!(deploying.wait().unwrap().success());

    // After it: the step ended, the log is what the command printed and nothing else, and
    // the events are provable's own with the command's between them, in order.
    let (found, sampled, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["state"], "Succeeded", "{sampled}");
    assert_eq!(
        sampled["tail"],
        serde_json::json!(["installing /nix/store/one"]),
        "{sampled}"
    );
    let kinds: Vec<String> = sampled["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            format!(
                "{} {}{}",
                event["by"].as_str().unwrap(),
                event["event"]["kind"].as_str().unwrap(),
                event["event"]["phase"]
                    .as_str()
                    .map(|phase| format!(" {phase}"))
                    .unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "provable due",
            "provable step started",
            "command progress",
            "command progress",
            "provable command ended",
            "provable step ended",
        ],
        "{sampled}"
    );
    let ended = &sampled["events"][5]["event"];
    assert_eq!(
        (&ended["outcome"], &ended["exit"]),
        (&"deployed".into(), &0.into()),
        "{sampled}"
    );
    // The step's record is there in the fields a wait's history reads, and nothing is left
    // of the channel or of the old output file.
    let run_dir = fs::read_dir(&runs).unwrap().next().unwrap().unwrap().path();
    let step: serde_json::Value =
        serde_json::from_slice(&fs::read(run_dir.join("steps/01_deploy.json")).unwrap()).unwrap();
    assert_eq!(
        (&step["schema"], &step["output"]["outcome"]),
        (&"provable.step.v2".into(), &"deployed".into()),
        "{step}"
    );
    assert_eq!(step["processes"][0]["exit_code"], 0, "{step}");
    assert!(step["output"]["quiet_seconds"].as_f64().unwrap() >= 1.0, "{step}");
    assert!(!run_dir.join(".provable").exists() && !runs.with_file_name("output.log").exists());
    // The samples taken are recorded beside the runs, and the report reads them.
    let (found, report, said) = run(&["sample", "--report", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["check"], "deploy", "{report}");

    // An attempt that fails for want of its command is one too, and says so.
    fs::remove_file(&install).unwrap();
    want("/nix/store/two");
    let (deployed, _, _) = run(&["deploy", "run", "app"]);
    assert!(!deployed);
    let (found, sampled, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["state"], "Failed", "{sampled}");

    // Attempts that did not succeed are kept to their number, however many there are; the
    // one that succeeded stays, to say what is normal.
    for _ in 0..12 {
        let _ = run(&["deploy", "run", "app", "--force"]);
    }
    let kept: Vec<String> = fs::read_dir(&runs)
        .unwrap()
        .map(|entry| {
            let step = entry.unwrap().path().join("steps/01_deploy.json");
            let step: serde_json::Value = serde_json::from_slice(&fs::read(step).unwrap()).unwrap();
            step["state"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(kept.len(), 11, "{kept:?}");
    assert_eq!(kept.iter().filter(|state| *state == "Succeeded").count(), 1, "{kept:?}");
}

#[test]
fn a_deployment_run_by_hand_is_in_the_deployments_log_too() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("deploy.log");
    let install = acts(work.path(), "install", &["say installing $1"]);
    let provable = built_binary("provable");
    let run = |arguments: &[&str]| {
        let output = std::process::Command::new(&provable)
            .args(arguments)
            .env("HOME", home.path())
            .output()
            .unwrap();
        (
            output.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    let (wanted, said) = run(&[
        "deploy",
        "want",
        "app",
        "--target",
        "main",
        "--commit",
        "c0ffee",
        "--path",
        "/nix/store/one",
        "--command",
        &install,
        "--log",
        log.to_str().unwrap(),
    ]);
    assert!(wanted, "{said}");
    let (deployed, said) = run(&["deploy", "run", "app"]);
    assert!(
        deployed && said.contains("provable deploy app: Deployed (exit 0)"),
        "{said}"
    );
    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("installing /nix/store/one") && logged.contains("provable deploy app: Deployed (exit 0)"),
        "{logged}"
    );
    // The agent's run says nothing twice: its standard output is the log, and it writes
    // there only by that.
    fs::remove_file(&log).unwrap();
    let (wanted, said) = run(&[
        "deploy",
        "want",
        "app",
        "--target",
        "main",
        "--commit",
        "c0ffee",
        "--path",
        "/nix/store/two",
        "--command",
        &install,
        "--log",
        log.to_str().unwrap(),
    ]);
    assert!(wanted, "{said}");
    let (ran, said) = run(&["deploy", "run", "app", "--agent"]);
    assert!(ran && said.contains("provable deploy app: Deployed (exit 0)"), "{said}");
    assert!(
        !log.exists(),
        "the agent wrote the log itself, beside its standard output"
    );
}

/// A deployment's command, and its verify command, are told the commit that wants the path
/// they are given (`PROVABLE_DEPLOY_COMMIT`): a command that switches to a configuration
/// says it to that configuration's own deployments, so the configuration holds no commit.
#[test]
fn a_deployments_commands_are_told_the_commit_that_wants_the_path() {
    use crate::deploy::{Deployment, Ran, RunOptions, STATE, run, verify, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let told = |name: &str| {
        acts(
            work.path(),
            name,
            &[&format!("append {} {name} $1 $PROVABLE_DEPLOY_COMMIT", log.display())],
        )
    };
    let wanted = Deployment {
        name: "configuration".into(),
        repository: None,
        target: "box".into(),
        commit: "c0ffee".into(),
        path: "/nix/store/x-system".into(),
        command: told("switch"),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: Some(told("verify")),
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
    };
    want(&root, &wanted).unwrap();
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    assert!(matches!(
        run(&root, "configuration", &by_hand).unwrap(),
        Ran::Attempted {
            outcome: crate::deploy::Outcome::Deployed,
            ..
        }
    ));
    verify(&root, "configuration", false).unwrap();
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "switch /nix/store/x-system c0ffee\nverify /nix/store/x-system c0ffee\n"
    );
}

/// A deployment's verify declared detached is started by the machine's service manager, as
/// a detached check's command is: on macOS a job of launchd's, given the path, whose exit
/// says whether the deployment is verified and whose output is the step's log; the job is gone
/// when it ends. On another system it cannot be, and the deployment is not verified, saying
/// why.
#[test]
fn a_detached_verify_is_started_by_the_service_manager() {
    use crate::deploy::{Deployment, Proof, RunOptions, STATE, Verified, run, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, text: &str| {
        let path = bin.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path.display().to_string()
    };
    let install = script("install", "#!/bin/sh\nexit 0\n");
    let verify = script(
        "verify",
        "#!/bin/sh\necho \"verifying $1 for $PROVABLE_DEPLOY_COMMIT\"\n\
         echo parent=$PPID; echo in=$(pwd); echo caller=${NEXTEST_RUN_ID:-none}\nexit 3\n",
    );
    want(
        &root,
        &Deployment {
            name: "app".into(),
            repository: None,
            target: "main".into(),
            commit: "c0ffee".into(),
            path: "/nix/store/one".into(),
            command: install,
            log: None,
            timeout: Some(20),
            verify: Some(verify),
            verify_detached: true,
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
            state: STATE,
        },
    )
    .unwrap();
    run(
        &root,
        "app",
        &RunOptions {
            agent: false,
            force: false,
        },
    )
    .unwrap();
    let Verified::Attempted {
        outcome, exit, output, ..
    } = crate::deploy::verify(&root, "app", false).unwrap()
    else {
        panic!("the verify command was not called")
    };
    // Either way it is not verified: the command says no, or it could not be started.
    assert_eq!(outcome, Proof::Failed);
    // Run as a check of provable's own, these tests are confined, and launchd takes no job
    // from a confined process (as for a detached check).
    let confined = std::env::var(provable_events::VARIABLE).is_ok();
    if cfg!(target_os = "macos") && confined {
        assert!(output.contains("launchd would not take the job"), "{output}");
    } else if cfg!(target_os = "macos") {
        assert_eq!(exit, Some(3), "{output}");
        // Given the path and the commit, as a verify is, and started by launchd, not provable.
        assert!(output.contains("verifying /nix/store/one for c0ffee"), "{output}");
        assert!(output.contains("parent=1"), "{output}");
        // In the deployment's folder, with none of the caller's environment.
        assert!(
            output.contains("in=/") && output.contains("/state/provable-deploy/app\n"),
            "{output}"
        );
        assert!(output.contains("caller=none"), "{output}");
        let jobs = std::process::Command::new("/bin/launchctl")
            .arg("list")
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&jobs.stdout).contains("provable.deploy.app."));
    } else {
        assert!(output.contains("only macOS has"), "{output}");
    }
}
