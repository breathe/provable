//! What machines ask of each other, and how each answers (`crate::ask`, `crate::reach`).

use super::*;
use provable_judgement::Reason;

/// Real Nix and Git: the job that answers what a gate elsewhere waits on. It proves the
/// commit a signed request names, from a checkout of its own, once; takes each request that
/// stands, one at a look; does not try again one that failed; proves nothing that a key it
/// was not given asked for; and tells each request that has to wait that it does, once, so
/// that a machine that is busy is not taken for one that is away.
#[test]
fn real_nix_a_machine_answers_each_signed_request() {
    use crate::answer::{Came, Proves, answer};
    use provable_effect::refs::Publication;
    use provable_effect::request::ask;
    use std::collections::BTreeSet;
    let publisher = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let stub = tempfile::tempdir().unwrap();
    let turns = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().canonicalize().unwrap().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, _) = ssh_key(keys.path(), "other");
    let ids = commits(publisher.path(), &["one", "two", "three", "four", "five"]);
    let git = |args: &[&str]| run_in(publisher.path(), "git", args).trim().to_owned();
    let pinned = [public.clone()];
    let ask = |commit: &str| {
        let to = Publication {
            project: Some("app"),
            remote: Some(remote.to_str().unwrap()),
            key: Some(&key),
            keys: &pinned,
            ..Default::default()
        };
        ask(publisher.path(), "main", commit, &[], &[], &to).unwrap()
    };
    let withdrawn = |commit: &str| {
        let own = format!("refs/provable/requests/main/{commit}");
        run_in(&remote, "git", &["update-ref", "-d", &own]);
        git(&["update-ref", "-d", &own]);
    };

    // What stands for provable: it says which commit it was asked about and how, and ends
    // as it is told to for that kind of command.
    let calls = stub.path().join("calls");
    let stand_in = |name: &str| {
        format!(
            "#!/bin/sh\nall=\"$*\"\nkind=$1\nif [ \"$2\" = --builds ]; then kind=builds; fi\n\
             while [ \"$1\" != --flake ]; do shift; done\n\
             echo \"{name} $(git -C \"$2\" rev-parse HEAD): $all\" >> {calls}\n\
             if [ $kind = prove ] && [ -e {folder}/meanwhile ]; then . {folder}/meanwhile; fi\n\
             exit \"$(cat {folder}/$kind 2>/dev/null || echo 0)\"\n",
            calls = calls.display(),
            folder = stub.path().display()
        )
    };
    let executable = |path: &Path, text: &str| {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    let provable = stub.path().join("provable");
    executable(&provable, &stand_in("machine's"));
    let ends = |kind: &str, status: u32| fs::write(stub.path().join(kind), status.to_string()).unwrap();
    let state = home.path().join("state");
    let turn = |name: &str| crate::turn::Asked {
        root: turns.path().into(),
        name: name.into(),
        asked: true,
        holds: vec![],
        capacity: 2,
        interval: 30,
        now: 1000,
    };
    let proves = Proves {
        name: "app".into(),
        url: remote.display().to_string(),
        project: "app".into(),
        target: "main".into(),
        signed_by: vec![format!("{public} someone")],
        state: state.clone(),
        provable,
        observer: Some(provable_observation::observer::Asked::Program("/bin/watch".into())),
        turn: turn("prove-app"),
    };
    let look = || answer(&proves, |_| {}).unwrap();
    let read = |file: &str| {
        let text = fs::read_to_string(state.join(file)).unwrap_or_default();
        text.lines().map(str::to_owned).collect::<BTreeSet<String>>()
    };
    // What was called since this was last asked, without the folders.
    let called = || {
        let text = fs::read_to_string(&calls).unwrap_or_default();
        let _ = fs::remove_file(&calls);
        let folder = format!("{}/", state.display());
        text.replace(&folder, "").lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let took = |commit: &str| {
        format!(
            "machine's {commit}: admit --only-judge --flake app.checkout --state app.records --rev {commit} --taking main"
        )
    };
    let builds = |commit: &str| format!("machine's {commit}: prove --builds --flake app.checkout --state app.records");
    let checks = |by: &str, commit: &str| {
        format!("{by} {commit}: prove --target main --observer /bin/watch --flake app.checkout --state app.records")
    };
    let judges = |by: &str, commit: &str| {
        format!(
            "{by} {commit}: admit --only-judge --flake app.checkout --state app.records --rev {commit} --no-channel main"
        )
    };
    let waits = |commit: &str, on: &str| {
        format!(
            "machine's {commit}: admit --only-judge --flake app.waits --state app.records --rev {commit} --waits {on} main"
        )
    };
    let whole = |commit: &str| {
        vec![
            took(commit),
            builds(commit),
            checks("machine's", commit),
            judges("machine's", commit),
        ]
    };

    // Nothing asked for: nothing done.
    assert_eq!(look(), Came::Nothing);
    assert_eq!(called(), Vec::<String>::new());

    // First it says that it took the request, for the gate that waits on it. Then the
    // builds, the checks the target requires of this system, and the judgement that shares
    // their passes and moves no channel, each at the commit asked for.
    let second = ask(&ids[1]);
    assert_eq!(look(), Came::Proved(ids[1].clone()));
    assert_eq!(called(), whole(&ids[1]));
    assert_eq!(read("app.answered"), [second].into());
    assert!(!state.join("app.checkout").exists());
    assert_eq!(look(), Came::Nothing, "it is answered");
    assert_eq!(called(), Vec::<String>::new());

    // A build that fails is said, with where its records are, and not tried again until it
    // is asked for again. The commit is not checked, and is judged all the same: that
    // answers the gate that asked, which stops waiting.
    ends("builds", 1);
    withdrawn(&ids[1]);
    let third = ask(&ids[2]);
    let Came::Refused(why) = look() else { panic!() };
    assert!(
        why.contains("its builds ended with 1") && why.contains("app.records"),
        "{why}"
    );
    assert_eq!(read("app.refused"), [why].into());
    assert_eq!(called(), [took(&ids[2]), builds(&ids[2]), judges("machine's", &ids[2])]);
    assert_eq!(
        read("app.answered"),
        [third.clone()].into(),
        "what stands no more is let go of"
    );
    assert_eq!(look(), Came::Nothing);
    fs::remove_file(stub.path().join("builds")).unwrap();

    // Whoever can write the ref can put a request there, and one that no key it was given
    // signed is not proved.
    let signer = format!("user.signingkey={}", other.display());
    let tree = git(&["rev-parse", &format!("{third}^{{tree}}")]);
    let forged = git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "gpg.format=ssh",
        "-c",
        "gpg.ssh.program=ssh-keygen",
        "-c",
        &signer,
        "commit-tree",
        &tree,
        "-S",
        "-m",
        "forged",
        "-p",
        &ids[3],
    ]);
    let own = format!("refs/provable/requests/main/{}", ids[3]);
    git(&["push", "--quiet", remote.to_str().unwrap(), &format!("{forged}:{own}")]);
    let Came::Refused(why) = look() else { panic!() };
    assert!(why.contains("is not a request this machine answers"), "{why}");
    assert_eq!(called(), Vec::<String>::new());
    // The same commit asked for by the channel's key is. That it is not admitted here (1) is
    // no failure: the gate that asked has passes this machine was not given yet.
    withdrawn(&ids[3]);
    ends("admit", 1);
    let fourth = ask(&ids[3]);
    assert_eq!(look(), Came::Proved(ids[3].clone()));
    assert_eq!(called(), whole(&ids[3]));
    assert_eq!(read("app.answered"), [third, fourth].into());
    assert!(!state.join("app.refused").exists());

    // A check that fails is said after what did pass was judged and shared.
    ends("prove", 1);
    withdrawn(&ids[2]);
    withdrawn(&ids[3]);
    ask(&ids[4]);
    let Came::Refused(why) = look() else { panic!() };
    assert!(why.contains("requires of this system ended with 1"), "{why}");
    assert_eq!(called(), whole(&ids[4]));
    fs::remove_file(stub.path().join("prove")).unwrap();
    withdrawn(&ids[4]);

    // The machine is busy: the request is told so, once, by how many jobs and not which.
    let busy = ["prove-one", "prove-two"].map(|name| crate::turn::turn(&turn(name)).unwrap().unwrap());
    ask(&ids[0]);
    fs::remove_file(stub.path().join("admit")).unwrap();
    assert_eq!(look(), Came::Waits { told: 1 });
    assert_eq!(called(), [waits(&ids[0], "2 jobs run there and it is next")]);
    assert_eq!(look(), Came::Waits { told: 0 }, "told once");
    assert_eq!(called(), Vec::<String>::new());
    assert!(!state.join("app.waits").exists());
    // Another gate asks too: neither request replaces the other. In its turn the machine
    // takes one, and tells the other, unless it was told already.
    ask(&ids[1]);
    busy.into_iter().for_each(crate::turn::Turn::end);
    let (Came::Proved(first), told) = (look(), called()) else {
        panic!()
    };
    let mut expected = whole(&first);
    // It took less than a minute each time before.
    let another = format!(
        "{}: for 1 min at most, if none takes longer than it has of late",
        crate::turn::ANOTHER
    );
    if first == ids[0] {
        expected.insert(0, waits(&ids[1], &another));
    }
    assert_eq!(told, expected);
    let Came::Proved(then) = look() else { panic!() };
    assert_eq!(BTreeSet::from([first, then]), ids[..2].iter().cloned().collect());
    assert_eq!(look(), Came::Nothing, "both are answered");
    called();

    // One asked for a check by name, for later use, and a gate waits for all of a commit.
    // The gate's goes first. The other is then answered for that check and no build, each
    // word of it said of the request and not of the commit.
    let part = |commit: &str| {
        let to = Publication {
            project: Some("app"),
            remote: Some(remote.to_str().unwrap()),
            key: Some(&key),
            keys: &pinned,
            ..Default::default()
        };
        provable_effect::request::ask(publisher.path(), "main", commit, &["slow".into()], &[], &to).unwrap()
    };
    let slow = part(&ids[2]);
    ask(&ids[4]);
    let of_it = |line: String| {
        line.replace(
            &format!("--rev {}", ids[2]),
            &format!("--rev {} --request {slow}", ids[2]),
        )
    };
    assert_eq!(look(), Came::Proved(ids[4].clone()));
    let mut expected = whole(&ids[4]);
    expected.insert(0, of_it(waits(&ids[2], &another)));
    assert_eq!(called(), expected);
    assert_eq!(look(), Came::Proved(ids[2].clone()));
    assert_eq!(
        called(),
        [
            of_it(took(&ids[2])),
            checks("machine's", &ids[2]).replace("--target main", "--target main slow"),
            of_it(judges("machine's", &ids[2])),
        ]
    );
    // One that names a check and stands where a request for all does would have the gate
    // that waits there read the one as the other: it is refused.
    let misplaced = part(&ids[3]);
    let own = format!("refs/provable/requests/main/{}", ids[3]);
    let its = git(&["for-each-ref", "--format=%(refname)", &format!("{own}.*")]);
    git(&[
        "push",
        "--quiet",
        remote.to_str().unwrap(),
        &format!("{misplaced}:{own}"),
        &format!(":{its}"),
    ]);
    let Came::Refused(why) = look() else { panic!() };
    assert!(why.contains("is not where such a request stands"), "{why}");
    assert_eq!(called(), Vec::<String>::new());

    // A gate that asks while the machine is at a commit is told so then, not once it is
    // done: here the checks do not end until that is said.
    let during = commits_more(publisher.path(), "during");
    ask(&during);
    let meanwhile = commits_more(publisher.path(), "meanwhile");
    let asked = ask(&meanwhile);
    let own = format!("refs/provable/requests/main/{meanwhile}");
    run_in(&remote, "git", &["update-ref", "-d", &own]);
    let script = format!(
        "git -C {} push --quiet {} {asked}:{own}\n\
         tries=0\n\
         while ! grep -q -- '--waits' {}; do\n\
         tries=$((tries + 1)); [ $tries -lt 300 ] || exit 1; sleep 0.1\ndone\n",
        publisher.path().display(),
        remote.display(),
        calls.display()
    );
    fs::write(stub.path().join("meanwhile"), script).unwrap();
    let looks_often = Proves {
        turn: crate::turn::Asked {
            interval: 1,
            ..turn("prove-app")
        },
        ..proves.clone()
    };
    assert_eq!(answer(&looks_often, |_| {}).unwrap(), Came::Proved(during.clone()));
    fs::remove_file(stub.path().join("meanwhile")).unwrap();
    let told = called();
    let word = told.iter().find(|call| call.contains("--waits")).expect("it is told");
    assert!(
        word.contains(&meanwhile) && word.contains(crate::turn::ANOTHER),
        "{word}"
    );
    assert_eq!(look(), Came::Proved(meanwhile.clone()));
    assert_eq!(called(), whole(&meanwhile));

    // A repository checked by a provable it builds itself: that one runs the checks and
    // judges, once it is built.
    fs::create_dir_all(publisher.path().join("own/bin")).unwrap();
    executable(&publisher.path().join("own/bin/provable"), &stand_in("own"));
    let system = NixCli.system().unwrap();
    fs::write(
        publisher.path().join("flake.nix"),
        format!(r#"{{ outputs = _: {{ provable = {{ checkedBy = "own"; builds.{system}.own = ./own; }}; }}; }}"#),
    )
    .unwrap();
    git(&["add", "flake.nix", "own"]);
    let sixth = commits(publisher.path(), &["six"]).remove(0);
    ask(&sixth);
    assert_eq!(look(), Came::Proved(sixth.clone()));
    assert_eq!(
        called(),
        [
            took(&sixth),
            builds(&sixth),
            checks("own", &sixth),
            judges("own", &sixth)
        ]
    );
}

/// A hint is a connection and nothing more: a machine that listens is reached by one. One
/// that cannot be delivered is said, and is nobody's failure. A gate that moves a channel
/// tells the machines it was given. (How many looks a burst of hints is, is the listening
/// machine's: `the_hints_waiting_on_a_handed_over_socket_are_taken_at_once`.)
#[test]
fn a_hint_reaches_a_machine_that_listens_and_a_gate_sends_them() {
    use crate::hint::send;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let hints = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = hints.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let settled = |at_least: usize| {
        let began = std::time::Instant::now();
        while hints.load(Ordering::SeqCst) < at_least {
            assert!(began.elapsed() < std::time::Duration::from_secs(10), "no hint");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    settled(1);
    // A machine that is not there: said, with why.
    let gone = send(&["127.0.0.1:9".to_owned()]);
    assert!(gone[0].1.is_err(), "{gone:?}");

    // A gate that moves a channel tells the machines it was given, and says what became
    // of each hint.
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let target = provable_judgement::declared::Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [(
                "tool".to_owned(),
                provable_judgement::declared::Offered::Build { build: "tool".into() },
            )]
            .into(),
        )]
        .into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        crate::gate::gate(
            &nix,
            &crate::gate::GateOptions {
                commit: Some(ids[0].clone()),
                cache_root: cache.path().into(),
                hints: vec![address.clone(), "127.0.0.1:9".to_owned()],
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let report = gated();
    assert!(report.admission.admitted);
    assert_eq!(report.hinted.len(), 2);
    assert!(
        report.hinted[0].1.is_ok() && report.hinted[1].1.is_err(),
        "{:?}",
        report.hinted
    );
    settled(2);
    // A channel that did not move tells no one.
    assert!(gated().hinted.is_empty());
}

/// Where a service manager owns the socket, the follower takes the hints that are waiting
/// when it starts, however many, and a socket with none waiting gives none: nothing of
/// provable's stays running to listen.
#[test]
fn the_hints_waiting_on_a_handed_over_socket_are_taken_at_once() {
    use crate::hint::{drain, send};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    assert_eq!(drain(&listener), 0);
    for _ in 0..3 {
        assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    }
    assert_eq!(drain(&listener), 3);
    assert_eq!(drain(&listener), 0);
    // It still listens: the next hint waits for the next start.
    assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    assert_eq!(drain(&listener), 1);
}

/// An admission asks other machines at its start, so that they work while this one does: the
/// request stands before the first check here ends. One that ends before its gate withdraws
/// the request it made, and leaves one that stood already. Nothing is asked where nothing is
/// lacking, or where the gate would not wait.
#[test]
fn an_admission_asks_other_machines_at_its_start() {
    use crate::admit::AdmitOptions;
    use crate::binary_cache::CacheOverride;
    use provable_judgement::declared::Target;
    let keys = tempfile::tempdir().unwrap();
    let (channel_key, channel_public) = ssh_key(keys.path(), "channel");
    let written = keys.path().join("routes.json");
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "authorities": { "channel": { "domain": "home", "form": "file", "source": channel_key } },
        })
        .to_string(),
    )
    .unwrap();
    let routes = provable_trust::Routes::read(&written).unwrap();
    for jobs in [1, 2] {
        let store = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        run_in(store.path(), "git", &["init", "-q", "--bare", "remote.git"]);
        let remote = store.path().join("remote.git");
        let commit = commits(repo.path(), &["one"]).remove(0);
        let request = remote.join("refs/provable/requests/main").join(&commit);

        // The check here waits until the request stands. Then, while the flag is there, it
        // ends with a status of its own.
        let src = store.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), "one\n").unwrap();
        let flag = store.path().join("flag");
        fs::write(&flag, "").unwrap();
        let tool = acts(store.path(), "tool", &["await $1", "file $2 absent || exit 7"]);
        let here = Spec {
            command: vec![tool.clone(), request.display().to_string(), flag.display().to_string()],
            realise: vec![],
            ..spec("here", &tool, &src)
        };
        let passes = acts(store.path(), "passes", &[]);
        let there = Spec {
            realise: vec![],
            ..spec("there", &passes, &src)
        };
        let nix = FakeNix::new(store.path(), vec![here, there]);
        *nix.head.borrow_mut() = Some(commit.clone());
        let target = Target {
            checks: [
                ("test-system".to_owned(), vec!["here".to_owned()]),
                ("other-system".to_owned(), vec!["there".to_owned()]),
            ]
            .into(),
            project: Some("app".into()),
            channel_keys: vec![channel_public.clone()],
            channel_authority: Some("channel".into()),
            channel_remote: Some(remote.display().to_string()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        let options = AdmitOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            cache: no_cache(),
            binary_cache: CacheOverride {
                routes: routes.clone(),
                ..Default::default()
            },
            wait: Some(std::time::Duration::from_millis(1)),
            hints: vec![],
            interrupted: Default::default(),
            jobs,
            observer: None,
            of: Default::default(),
        };
        let mut statuses = vec![];
        let mut run = |options: &AdmitOptions| {
            admit(&nix, options, &mut |step| {
                if let crate::admit::Step::Checked(report) = step {
                    statuses.extend(
                        report
                            .outcomes
                            .iter()
                            .flat_map(|ran| ran.record.processes.iter().map(|ended| ended.exit_code)),
                    );
                }
            })
            .unwrap()
        };

        // It fails having seen the request, which is gone with the admission that made it.
        assert_eq!(run(&options), Came::ChecksFailed);
        assert!(!request.exists(), "nobody waits for it any more");

        // One asked for before is not this admission's to withdraw.
        let gate_options = crate::gate::GateOptions {
            cache: options.binary_cache.clone(),
            ..plain_gate_options(repo.path(), state.path())
        };
        let asked = crate::ask::ask(&nix, &gate_options, &[]).unwrap();
        assert_eq!(run(&options), Came::ChecksFailed);
        assert_eq!(fs::read_to_string(&request).unwrap().trim(), asked.at);

        // The checks here pass, and the gate waits in vain: the request stands for the answer
        // that is still to come.
        fs::remove_file(&flag).unwrap();
        assert!(crate::ask::withdraw(&nix, &gate_options, &[]).unwrap().1);
        assert_eq!(run(&options), Came::Refused);
        assert!(request.exists());

        // A gate that would not wait asks nobody, and neither does one that lacks nothing.
        assert!(crate::ask::withdraw(&nix, &gate_options, &[]).unwrap().1);
        let unwaiting = AdmitOptions {
            wait: None,
            ..options.clone()
        };
        assert_eq!(run(&unwaiting), Came::Refused);
        assert!(!request.exists());
        assert_eq!(statuses, [Some(7), Some(7), Some(0)]);
        *nix.system.borrow_mut() = "other-system".into();
        let only = Options {
            flake: repo.path().into(),
            only: vec!["there".into()],
            ..plain_options(state.path())
        };
        assert!(check(&nix, &only).unwrap().all_passed());
        *nix.system.borrow_mut() = "test-system".into();
        let waiting = crate::gate::GateOptions {
            wait: options.wait,
            ..gate_options
        };
        assert_eq!(crate::gate::ask_ahead(&nix, &waiting), Ok(false));
        assert!(!request.exists());
    }
}

/// What failed on another machine may have been the machine. The gate reads a refusal once,
/// and run again asks anew, whether a check or only a build was refused; asked while no new
/// answer has come, it is the same request; the next answer is kept beside the refusal, and
/// the admission that stands on it lists the refusal. Nothing asks again of itself.
#[test]
fn a_refusal_read_once_is_asked_again_and_stays_on_record() {
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    for by_a_build in [false, true] {
        let store = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let shared = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
        let remote = elsewhere.path().join("remote.git").display().to_string();
        let commit = commits(repo.path(), &["one"]).remove(0);
        let (channel_key, channel_public) = ssh_key(keys.path(), "channel");
        let helper = post_quantum_helper(keys.path());
        let (handle, passes_public) = provable_trust::hardware::Helper {
            program: helper.clone(),
        }
        .make_key_of("mldsa65")
        .unwrap();
        let kept = keys.path().join("passes.handle");
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let written = keys.path().join("routes.json");
        fs::write(
            &written,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": {
                    "channel": { "domain": "home", "form": "file", "source": channel_key },
                    "passes": { "domain": "home", "form": "hardware", "source": kept },
                },
            })
            .to_string(),
        )
        .unwrap();
        let routes = provable_trust::Routes::read(&written).unwrap();

        // A check that fails while the flag is there, which its key does not hold: the
        // machine's fault and not the commit's.
        let src = store.path().join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), "one\n").unwrap();
        let flag = store.path().join("flag");
        fs::write(&flag, "").unwrap();
        let tool = acts(store.path(), "tool", &["file $1 absent"]);
        let nix = FakeNix::new(
            store.path(),
            vec![Spec {
                command: vec![tool.clone(), flag.display().to_string()],
                realise: vec![],
                ..spec("unit", &tool, &src)
            }],
        );
        *nix.head.borrow_mut() = Some(commit.clone());
        let out = store.path().join("built-out").display().to_string();
        fs::create_dir(&out).unwrap();
        *nix.builds.borrow_mut() = Some(builds(
            Some(&commit),
            vec![provable_judgement::declared::Entry {
                outputs: [("out".to_owned(), out.clone())].into(),
                ..entry("built", false)
            }],
        ));
        let required = |name: &str| [("other-system".to_owned(), vec![name.to_owned()])].into();
        let target = Target {
            checks: if by_a_build {
                Default::default()
            } else {
                required("unit")
            },
            builds: if by_a_build {
                required("built")
            } else {
                Default::default()
            },
            project: Some("app".into()),
            channel_keys: vec![channel_public.clone()],
            channel_authority: Some("channel".into()),
            channel_remote: Some(remote.clone()),
            pass_keys: vec![passes_public.clone()],
            pass_authority: Some("passes".into()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);

        let here = tempfile::tempdir().unwrap();
        let there = tempfile::tempdir().unwrap();
        let options = |state: &Path, wait: u64, publish: bool| GateOptions {
            commit: Some(commit.clone()),
            cache: CacheOverride {
                url: Some(format!("file://{}", shared.path().display())),
                public_keys: vec!["test-1:key".into()],
                routes: routes.clone(),
            },
            cache_root: cache.path().into(),
            wait: Some(std::time::Duration::from_millis(wait)),
            wait_poll: std::time::Duration::from_millis(10),
            publish,
            ..plain_gate_options(repo.path(), state)
        };
        // The gate here, with a wait that a refusal ends long before its time.
        let gated = |wait: u64| {
            let began = std::time::Instant::now();
            let report = gate(&nix, &options(here.path(), wait, true)).unwrap();
            assert!(began.elapsed() < std::time::Duration::from_secs(20));
            report
        };
        // The machine asked: it says it took the request, does its part, and answers.
        let its_turn = || {
            *nix.system.borrow_mut() = "other-system".into();
            assert_eq!(
                crate::answer::taking(&nix, &options(there.path(), 0, false), None),
                Ok(true),
                "each asking is taken"
            );
            if !by_a_build {
                check(
                    &nix,
                    &Options {
                        flake: repo.path().into(),
                        ..plain_options(there.path())
                    },
                )
                .unwrap();
            }
            let judged = gate(&nix, &options(there.path(), 0, false)).unwrap();
            assert_eq!(judged.answered, Some(Ok(true)), "{:#?}", judged.admission);
            *nix.system.borrow_mut() = "test-system".into();
        };
        let asked = || {
            let own = format!("refs/provable/requests/main/{commit}");
            let listed = run_in(repo.path(), "git", &["ls-remote", &remote, &own]);
            listed.split_whitespace().next().map(str::to_owned)
        };
        let answers = || {
            let folder = shared.path().join(format!("provable/answers/main/{commit}"));
            let mut names: Vec<String> = fs::read_dir(folder)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };

        // Asked, and refused there after the wait: the next run reads that and asks nothing.
        assert!(!gated(50).admission.admitted);
        let first = asked().expect("it was asked");
        its_turn();
        let report = gated(60_000);
        assert!(!report.admission.admitted);
        let refused = report.waited[0].said.clone().expect("the refusal ended the wait");
        assert_eq!(
            asked(),
            Some(first.clone()),
            "a refusal not read yet is read, not asked over"
        );
        assert_eq!(report.admission.refusals.len(), 1);
        assert_eq!(report.admission.refusals[0].said, refused);

        // Run again, now that it was read: another request, which the refusal does not end.
        let report = gated(50);
        assert!(
            !report.admission.admitted && report.waited[0].said.is_none(),
            "{:?}",
            report.waited
        );
        let second = asked().unwrap();
        assert_ne!(second, first);
        // And again before any answer: the same request stands.
        assert!(!gated(50).admission.admitted);
        assert_eq!(asked().unwrap(), second);

        // It refuses again, in the same words: that is another refusal, read before it is
        // asked over.
        its_turn();
        let report = gated(60_000);
        assert!(
            !report.admission.admitted && report.waited[0].said.is_some(),
            "{:?}",
            report.waited
        );
        assert_eq!(asked().unwrap(), second);
        assert_eq!(report.admission.refusals.len(), 2);
        gated(50);
        let third = asked().unwrap();
        assert_ne!(third, second);

        // What was wrong there is mended, and it answers that all is met. Admitted, with
        // both refusals on the record and every answer kept.
        fs::remove_file(&flag).unwrap();
        nix.cached.borrow_mut().insert(out);
        its_turn();
        let report = gated(60_000);
        assert!(report.admission.admitted, "{:#?}", report.admission);
        assert_eq!(asked(), None, "nobody waits any more, so it is withdrawn");
        let recorded: serde_json::Value =
            serde_json::from_slice(&fs::read(here.path().join(report.record.as_str())).unwrap()).unwrap();
        assert_eq!(recorded["refusals"].as_array().unwrap().len(), 2, "{recorded:#}");
        assert_eq!(recorded["refusals"][0]["said"], refused.as_str());
        assert_eq!(
            answers(),
            ["other-system.2.json", "other-system.3.json", "other-system.json"]
        );
    }
}

/// Evidence may be asked for and not waited for, a check at a time, and what is outstanding
/// is told apart: of the checks a target requires of another system, one named in a request
/// goes from not asked, to asked, to waiting, to taken, to refused, and asked for again to
/// passed, while the other stays not asked for. What a machine says of the one is not taken
/// for all of the commit. A later commit that needs it anew says how long ago it passed.
#[test]
fn a_check_asked_for_is_told_apart_from_one_put_off() {
    use crate::answer::{taking, waiting};
    use crate::ask::{ask, withdraw};
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, judge};
    use crate::outstanding::{State, outstanding, said};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let first = commits(repo.path(), &["one"]).remove(0);
    let (channel_key, channel_public) = ssh_key(keys.path(), "channel");
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    let (handle, passes_public) = made.make_key_of("mldsa65").unwrap();
    let kept = keys.path().join("passes.handle");
    fs::write(&kept, handle).unwrap();
    fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let written = keys.path().join("routes.json");
    let routes = serde_json::json!({
        "schema": "provable.routes.v1",
        "helper": helper,
        "authorities": {
            "channel": { "domain": "home", "form": "file", "source": channel_key },
            "passes": { "domain": "home", "form": "hardware", "source": kept },
        },
    });
    fs::write(&written, routes.to_string()).unwrap();
    let routes = provable_trust::Routes::read(&written).unwrap();

    // The slow check fails while the flag is there, which its key does not hold.
    let source = |name: &str| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), name).unwrap();
        src
    };
    let flag = store.path().join("flag");
    fs::write(&flag, "").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let tool = acts(store.path(), "tool", &["file $1 absent"]);
    let specs = |src: &Path| {
        let slow = Spec {
            command: vec![tool.clone(), flag.display().to_string()],
            realise: vec![],
            ..spec("slow", &tool, src)
        };
        vec![spec("own", &pass, src), spec("quick", &pass, src), slow]
    };
    let nix = FakeNix::new(store.path(), specs(&source("src")));
    *nix.head.borrow_mut() = Some(first.clone());
    let target = Target {
        checks: [
            ("test-system".to_owned(), vec!["own".to_owned()]),
            ("other-system".to_owned(), vec!["quick".to_owned(), "slow".to_owned()]),
        ]
        .into(),
        project: Some("app".into()),
        channel_keys: vec![channel_public],
        channel_authority: Some("channel".into()),
        channel_remote: Some(elsewhere.path().join("remote.git").display().to_string()),
        pass_keys: vec![passes_public],
        pass_authority: Some("passes".into()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let options = |state: &Path| GateOptions {
        cache: CacheOverride {
            url: Some(format!("file://{}", shared.path().display())),
            public_keys: vec!["test-1:key".into()],
            routes: routes.clone(),
        },
        cache_root: cache.path().into(),
        wait: None,
        publish: false,
        ..plain_gate_options(repo.path(), state)
    };
    let (mine, its) = (options(here.path()), options(there.path()));
    let asks = |checks: &[&str]| {
        let checks: Vec<String> = checks.iter().map(|check| check.to_string()).collect();
        ask(&nix, &mine, &checks)
    };
    // Where the quick and the slow check stand.
    let due = || {
        let due = outstanding(&nix, &mine).unwrap();
        assert_eq!(due.unread, Vec::<String>::new());
        let of = |name: &str| due.steps.iter().find(|step| step.name == name).unwrap().clone();
        assert_eq!(of("own").state, State::NotAsked);
        (of("quick"), of("slow"))
    };
    // The other machine does `what`.
    let there_is = |what: &dyn Fn()| {
        *nix.system.borrow_mut() = "other-system".into();
        what();
        *nix.system.borrow_mut() = "test-system".into();
    };
    // It takes the request at `at`, runs the slow check, and answers.
    let answers = |at: &str| {
        there_is(&|| {
            let run = Options {
                flake: repo.path().into(),
                only: vec!["slow".into()],
                ..plain_options(there.path())
            };
            check(&nix, &run).unwrap();
            let judged = judge(&nix, &its, Some(at), Default::default()).unwrap();
            assert_eq!(judged.answered, Some(Ok(true)), "{:#?}", judged.admission);
        });
    };

    let (quick, slow) = due();
    assert_eq!((&quick.state, &slow.state), (&State::NotAsked, &State::NotAsked));
    assert_eq!(slow.last, None);
    // What cannot be asked for says why, and asks nothing.
    assert!(asks(&["other"]).unwrap_err().contains("requires no check named"));
    assert!(asks(&["own"]).unwrap_err().contains("provable prove own"));

    let asked = asks(&["slow"]).unwrap();
    assert_eq!(asked.commit, first);
    assert_eq!(asked.of, [("other-system".to_owned(), vec!["slow".to_owned()])].into());
    let (quick, slow) = due();
    assert_eq!(quick.state, State::NotAsked);
    assert!(matches!(slow.state, State::Asked { .. }), "{slow:?}");
    assert_eq!(asks(&["slow"]).unwrap().at, asked.at, "it is asked for already");

    let at = asked.at.as_str();
    there_is(&|| assert_eq!(waiting(&nix, &its, Some(at), "two jobs run there"), Ok(true)));
    let slow = due().1;
    assert!(
        matches!(&slow.state, State::Waits { on, .. } if on == "two jobs run there"),
        "{slow:?}"
    );
    // The machine that said so reads the same, and that the check can run there as well.
    there_is(&|| {
        let seen = outstanding(&nix, &its).unwrap();
        let same = seen.steps.iter().find(|step| step.name == "slow").unwrap();
        assert_eq!(same.state, slow.state);
        let lines = said("main", &seen);
        let told = |start: &str| lines.iter().any(|line| line.starts_with(start));
        assert!(
            told("waits: slow (other-system, which runs here too) since ") && told("due here: quick (other-system);"),
            "{lines:#?}"
        );
    });
    // A note that cannot be read makes its check unknown, and no other.
    let note = shared
        .path()
        .join("provable/waiting/main")
        .join(at)
        .join("other-system.json");
    let kept = fs::read(&note).unwrap();
    fs::write(&note, "{}").unwrap();
    let lines = said("main", &outstanding(&nix, &mine).unwrap());
    fs::write(&note, kept).unwrap();
    let told = |start: &str| lines.iter().any(|line| line.starts_with(start));
    assert!(
        told("not known: slow (") && told("not asked: quick (") && told("could not look: what other-system says"),
        "{lines:#?}"
    );
    there_is(&|| assert_eq!(taking(&nix, &its, Some(at)), Ok(true)));
    let slow = due().1;
    assert!(matches!(slow.state, State::Taken { .. }), "{slow:?}");

    // Refused there: that is of the slow check alone, and is said of nothing else.
    answers(at);
    let (quick, slow) = due();
    assert_eq!(quick.state, State::NotAsked);
    assert!(matches!(slow.state, State::Refused { .. }), "{slow:?}");
    let word_of = |about: &str| shared.path().join("provable/answers/main").join(about);
    let answer = fs::read_to_string(word_of(at).join("other-system.json")).unwrap();
    assert!(answer.contains("slow") && !answer.contains("quick"), "{answer}");
    assert!(!word_of(&first).exists(), "a gate would take it for the whole commit's");

    // Asked for again it is another request, and what was wrong there is mended.
    let again = asks(&["slow"]).unwrap();
    assert_ne!(again.at, asked.at);
    assert!(matches!(due().1.state, State::Asked { .. }));
    fs::remove_file(&flag).unwrap();
    answers(&again.at);
    let (quick, slow) = due();
    assert_eq!((quick.state, slow.state), (State::NotAsked, State::Passed));

    // The next commit changes what they read. The slow check passed one commit ago, and the
    // quick one never did.
    *nix.specs.borrow_mut() = specs(&source("src2"));
    let second = commits_more(repo.path(), "two");
    *nix.head.borrow_mut() = Some(second.clone());
    let (quick, slow) = due();
    assert_eq!((quick.state, quick.last), (State::NotAsked, None));
    assert_eq!((slow.state, slow.last), (State::NotAsked, Some((first.clone(), 1))));
    let lines = said("main", &outstanding(&nix, &mine).unwrap());
    assert_eq!(
        lines,
        [
            format!("main at {second}: 0 of the 3 checks it requires have passed"),
            "not asked: quick (other-system); no earlier pass is known".to_owned(),
            format!(
                "not asked: slow (other-system); passed one commit ago, at {}",
                &first[..12]
            ),
            "due here: own (test-system); no earlier pass is known".to_owned(),
        ]
    );

    // A request for all of it stands beside one for a part, and each is withdrawn alone.
    asks(&["slow"]).unwrap();
    asks(&[]).unwrap();
    let states = || {
        let (quick, slow) = due();
        [quick, slow].map(|step| matches!(step.state, State::Asked { .. }))
    };
    assert_eq!(states(), [true, true]);
    assert_eq!(withdraw(&nix, &mine, &[]), Ok((second.clone(), true)));
    assert_eq!(states(), [false, true]);
    assert_eq!(withdraw(&nix, &mine, &["slow".into()]), Ok((second.clone(), true)));
    assert_eq!(states(), [false, false]);
    assert_eq!(withdraw(&nix, &mine, &["slow".into()]), Ok((second, false)));

    // What is asked for cannot be read: that nobody has asked is then not said.
    let gone = elsewhere.path().join("gone.git").display().to_string();
    nix.targets.borrow_mut().get_mut("main").unwrap().channel_remote = Some(gone);
    let lines = said("main", &outstanding(&nix, &mine).unwrap());
    assert!(!lines.iter().any(|line| line.starts_with("not asked")), "{lines:#?}");
    assert_eq!(
        lines.iter().filter(|line| line.starts_with("not known: ")).count(),
        2,
        "{lines:#?}"
    );
    assert!(
        lines.last().unwrap().starts_with("could not look: what is asked for: "),
        "{lines:#?}"
    );
}

/// A target may require a check of a system the gating machine is not. Such a check passes
/// on a machine of that system, which shares its pass signed; the gate asks, as for a
/// build, and waits for the pass under the key its own evaluation names. Without a wait it
/// refuses at once and says where a pass would come from.
#[test]
fn the_gate_waits_for_another_systems_passes() {
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let here = tempfile::tempdir().unwrap();
    let there = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    let machine = |name: &str| {
        let (handle, public) = made.make_key_of("mldsa65").unwrap();
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "passes": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (provable_trust::Routes::read(&routes).unwrap(), public)
    };
    let (gating_routes, gating_key) = machine("gating");
    let (other_routes, other_key) = machine("other");
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    // The one check is required of the other system only.
    let target = Target {
        checks: [("other-system".to_owned(), vec!["unit".to_owned()])].into(),
        pass_keys: vec![gating_key.clone(), other_key.clone()],
        pass_authority: Some("passes".into()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = |state: &Path, shared: &Path, routes: &provable_trust::Routes, wait: u64| {
        gate(
            &nix,
            &GateOptions {
                flake: PathBuf::from("."),
                state: state.into(),
                target: "main".into(),
                commit: None,
                cache: CacheOverride {
                    url: Some(format!("file://{}", shared.display())),
                    public_keys: vec!["test-1:key".into()],
                    routes: routes.clone(),
                },
                cache_root: cache.path().into(),
                // None said is as long as the target declares.
                wait: (wait > 0).then(|| std::time::Duration::from_millis(wait)),
                wait_poll: std::time::Duration::from_millis(10),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };

    // The machine of the other system checks and gates, into a cache of its own for now:
    // admitted there on its own pass, which it shares.
    let its_state = tempfile::tempdir().unwrap();
    *nix.system.borrow_mut() = "other-system".into();
    let ran = check(&nix, &plain_options(its_state.path())).unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let its = gated(its_state.path(), there.path(), &other_routes, 0);
    assert!(its.admission.admitted && its.waited.is_empty(), "{:#?}", its.admission);
    assert_eq!(its.shared.unwrap().unwrap().written, 1);

    // The gating machine, with no wait: refused at once, saying where a pass comes from.
    *nix.system.borrow_mut() = "test-system".into();
    let state = tempfile::tempdir().unwrap();
    let report = gated(state.path(), here.path(), &gating_routes, 0);
    assert!(!report.admission.admitted && report.waited.is_empty());
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("none shared") && why.contains("a machine of that system"),
        "{why}"
    );

    // With a wait, and the pass arriving during it: admitted on the pass the other machine
    // signed, and the record says what was waited for. No request could be signed here (the
    // target names no channel), which the wait says and survives.
    nix.shares.set(Some((3, there.path().into(), here.path().into())));
    let report = gated(state.path(), here.path(), &gating_routes, 30_000);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 1);
    let evidence = report.admission.requirements[0].evidence.clone().unwrap();
    assert!(evidence.contains("made on another machine"), "{evidence}");
    assert_eq!(report.waited.len(), 1);
    let waited = &report.waited[0];
    assert!(
        waited.passes && waited.held && waited.system == "other-system",
        "{waited:?}"
    );
    // The admission's record keeps the wait: for which system, for what, how long, and
    // that it was met. How long an answer took is read from the record afterwards.
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(report.record.as_str())).unwrap()).unwrap();
    assert_eq!(recorded["schema"], "provable.admission.v9");
    let kept = &recorded["waited"][0];
    assert_eq!(
        (&kept["system"], &kept["what"], &kept["met"]),
        (
            &serde_json::json!("other-system"),
            &serde_json::json!("passes"),
            &serde_json::json!(true)
        ),
        "{recorded:#}"
    );
    assert_eq!(kept["seconds"], waited.seconds);

    // A pass that is shared and cannot be read is not one still coming: a gate told to wait
    // a minute looks a few times, finds the same thing, and stops, saying what it could not
    // read, where it used to wait its whole time (time to explain, case 28).
    let spoiled = tempfile::tempdir().unwrap();
    copy_tree(there.path(), spoiled.path());
    let passes = spoiled.path().join("provable/passes");
    let shared = fs::read_dir(&passes).unwrap().next().unwrap().unwrap().path();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&shared).unwrap()).unwrap();
    // The signature of another message: whole, and not of this pass.
    let signature: String = record["signature"].as_str().unwrap().chars().rev().collect();
    record["signature"] = signature.into();
    fs::write(&shared, record.to_string()).unwrap();
    let unread = tempfile::tempdir().unwrap();
    let began = std::time::Instant::now();
    let report = gated(unread.path(), spoiled.path(), &gating_routes, 60_000);
    assert!(
        began.elapsed() < std::time::Duration::from_secs(20),
        "it waited {:?} on a pass it could not read",
        began.elapsed()
    );
    assert!(!report.admission.admitted, "{:#?}", report.admission);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(why.starts_with("its pass cannot be read: "), "{why}");
    assert_eq!(reason(&report), Some(Reason::Unreadable));
    let waited = &report.waited[0];
    assert!(waited.passes && !waited.held, "{waited:?}");
    assert!(
        waited
            .said
            .as_deref()
            .unwrap()
            .starts_with("a pass it shared cannot be read here"),
        "{waited:?}"
    );

    // A pass signed by a key the target no longer pins is still coming: the machine at work
    // signs it with its new key when it is done. So a gate that finds the old one looks on
    // for as long as it was told, and is admitted once the new one is there (time to
    // explain, case 67).
    let pin = |keys: [&String; 2]| {
        nix.targets.borrow_mut().get_mut("main").unwrap().pass_keys = keys.map(String::clone).into();
    };
    let (retired_routes, retired_key) = machine("retired");
    let replaced = tempfile::tempdir().unwrap();
    pin([&gating_key, &retired_key]);
    *nix.system.borrow_mut() = "other-system".into();
    let its = gated(its_state.path(), replaced.path(), &retired_routes, 0);
    assert_eq!(its.shared.unwrap().unwrap().written, 1);
    *nix.system.borrow_mut() = "test-system".into();
    pin([&gating_key, &other_key]);
    // While nothing newer comes, the refusal says whose signature is there, and that no
    // machine was heard from.
    let state = tempfile::tempdir().unwrap();
    let report = gated(state.path(), replaced.path(), &gating_routes, 300);
    assert!(!report.admission.admitted, "{:#?}", report.admission);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("not among the target's passKeys") && why.contains("no machine of other-system"),
        "{why}"
    );
    assert_eq!(report.waited[0].said, None);
    // It comes after more looks than end the wait for a pass that is spoiled.
    nix.shares.set(Some((8, there.path().into(), replaced.path().into())));
    let state = tempfile::tempdir().unwrap();
    let report = gated(state.path(), replaced.path(), &gating_routes, 30_000);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(report.waited[0].held, "{:?}", report.waited);

    // Nor is one a later provable wrote: refused, since what it says that this one does not
    // know cannot be weighed, and said to be that, with what to read it with. The machine
    // that made it was not silent, and is not said to have been. Whoever is told only that
    // the commit was refused is told this too.
    let later = tempfile::tempdir().unwrap();
    copy_tree(its_state.path(), later.path());
    let stored = fs::read_dir(later.path().join("passes"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(stored.path()).unwrap()).unwrap();
    record["schema"] = "provable.pass.v999".into();
    fs::remove_file(stored.path()).unwrap();
    fs::write(stored.path(), record.to_string()).unwrap();
    let nowhere = tempfile::tempdir().unwrap();
    let report = gated(later.path(), nowhere.path(), &gating_routes, 60_000);
    assert!(!report.admission.admitted, "{:#?}", report.admission);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("a provable.pass.v999, which a later provable wrote") && !why.contains("no machine of"),
        "{why}"
    );
    assert_eq!(
        report.unmet().unwrap(),
        format!("check other-system/{}: {why}", report.admission.requirements[0].name)
    );

    // A target may say how long its gates wait, for a gate told nothing: a fresh machine,
    // told no wait, still waits and is admitted on the pass that is shared.
    nix.targets.borrow_mut().get_mut("main").unwrap().wait = Some(30);
    let fresh = tempfile::tempdir().unwrap();
    let nowhere = tempfile::tempdir().unwrap();
    nix.shares.set(Some((2, there.path().into(), nowhere.path().into())));
    let report = gated(fresh.path(), nowhere.path(), &gating_routes, 0);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(report.waited[0].passes && report.waited[0].held, "{:?}", report.waited);
    // A gate that publishes nothing never waits, whatever the target says. It makes its own
    // system's part for a gate elsewhere, which is the one that waits: two that each waited
    // for the other's passes before sharing its own would both give up first.
    let lone = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let began = std::time::Instant::now();
    let report = gate(
        &nix,
        &GateOptions {
            cache: CacheOverride {
                url: Some(format!("file://{}", empty.path().display())),
                public_keys: vec!["test-1:key".into()],
                routes: gating_routes.clone(),
            },
            cache_root: cache.path().into(),
            wait_poll: std::time::Duration::from_millis(10),
            publish: false,
            ..plain_gate_options(Path::new("."), lone.path())
        },
    )
    .unwrap();
    assert!(
        !report.admission.admitted && report.waited.is_empty(),
        "{:?}",
        report.waited
    );
    assert!(began.elapsed() < std::time::Duration::from_secs(10));
    nix.targets.borrow_mut().get_mut("main").unwrap().wait = None;
    // An answer ends the wait whatever it says. The machine asked made the check's pass and
    // answers that nothing is unmet there, and its pass is under a key this gate does not
    // compute, as when the two run releases of provable that run a check differently: no
    // pass is still coming, and the gate says when it was answered and what differs.
    let apart = tempfile::tempdir().unwrap();
    let differs = store.path().join("differs");
    fs::create_dir(&differs).unwrap();
    fs::write(differs.join("a.txt"), "as the other computes it\n").unwrap();
    let mine = std::mem::replace(&mut *nix.specs.borrow_mut(), vec![spec("unit", &pass, &differs)]);
    *nix.system.borrow_mut() = "other-system".into();
    let its = tempfile::tempdir().unwrap();
    let answering = GateOptions {
        cache: CacheOverride {
            url: Some(format!("file://{}", apart.path().display())),
            public_keys: vec!["test-1:key".into()],
            routes: other_routes.clone(),
        },
        cache_root: cache.path().into(),
        publish: false,
        ..plain_gate_options(Path::new("."), its.path())
    };
    assert_eq!(crate::answer::taking(&nix, &answering, None), Ok(true));
    let ran = check(&nix, &plain_options(its.path()));
    assert!(ran.unwrap().all_passed());
    let answered = gate(&nix, &answering).unwrap();
    assert_eq!(answered.answered, Some(Ok(true)));
    *nix.system.borrow_mut() = "test-system".into();
    *nix.specs.borrow_mut() = mine;
    let asking = tempfile::tempdir().unwrap();
    let report = gated(asking.path(), apart.path(), &gating_routes, 20_000);
    assert!(!report.admission.admitted, "{:#?}", report.admission);
    let waited = &report.waited[0];
    assert!(!waited.held && waited.seconds < 20, "{waited:?}");
    let why = report.admission.requirements[0].why.clone().unwrap();
    let says = format!("answered at {} that nothing is unmet there", answered.admission.at);
    assert!(why.contains(&says) && !why.contains("had not answered"), "{why}");
    assert_eq!(reason(&report), Some(Reason::NotShared));
    assert!(waited.said.as_deref().unwrap().contains(&says), "{waited:?}");
    // Told to stop while it waits, a gate stops: it judges nothing, so records no admission
    // that a reader would take for a refusal, and what it asked for stands.
    let nobody = tempfile::tempdir().unwrap();
    let stopped = tempfile::tempdir().unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let raise = stop.clone();
    let teller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        raise.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let waiting = GateOptions {
        cache: CacheOverride {
            url: Some(format!("file://{}", nobody.path().display())),
            public_keys: vec!["test-1:key".into()],
            routes: gating_routes.clone(),
        },
        cache_root: cache.path().into(),
        wait: Some(std::time::Duration::from_secs(60)),
        wait_poll: std::time::Duration::from_secs(60),
        ..plain_gate_options(Path::new("."), stopped.path())
    };
    let began = std::time::Instant::now();
    let caller = crate::gate::Caller {
        stop: Some(&stop),
        ..Default::default()
    };
    let why = crate::gate::gate_for(&nix, &waiting, caller).unwrap_err();
    teller.join().unwrap();
    assert!(
        began.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
    assert!(
        why.contains("stopped while it waited for a machine of other-system"),
        "{why}"
    );
    assert!(!stopped.path().join("admissions").exists());
    // A pass that never arrives: the wait ends, and the commit is refused as without one.
    let other = store.path().join("src2");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a.txt"), "two\n").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &other)];
    let report = gated(state.path(), here.path(), &gating_routes, 50);
    assert!(!report.admission.admitted);
    assert!(report.waited[0].passes && !report.waited[0].held, "{:?}", report.waited);
    // No machine said it took the request, and the refusal says that: it is no machine's
    // work, which is not the same as a machine that is slow.
    assert_eq!(report.waited[0].taken, None);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("no machine of other-system said it has the request"),
        "{why}"
    );
    assert_eq!(reason(&report), Some(Reason::NotRun));
    // The machine that builds for it says so when it takes the request, signed where its
    // passes are shared, once. The gate that waits then says a machine is working on it,
    // and since when: silence from a machine at work, and no longer anyone's guess.
    let taking = GateOptions {
        cache: CacheOverride {
            url: Some(format!("file://{}", here.path().display())),
            public_keys: vec!["test-1:key".into()],
            routes: other_routes.clone(),
        },
        cache_root: cache.path().into(),
        publish: false,
        ..plain_gate_options(Path::new("."), its_state.path())
    };
    // Before that, when it has the request and it is not its turn, it says so, once: a busy
    // machine is not taken for one that is away.
    let on = "2 jobs run there and it is next";
    *nix.system.borrow_mut() = "other-system".into();
    assert_eq!(crate::answer::waiting(&nix, &taking, None, on), Ok(true));
    assert_eq!(crate::answer::waiting(&nix, &taking, None, "another reason"), Ok(false));
    *nix.system.borrow_mut() = "test-system".into();
    let report = gated(state.path(), here.path(), &gating_routes, 50);
    assert_eq!(report.waited[0].taken, None);
    assert_eq!(report.waited[0].waits.clone().expect("it said it waits").1, on);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("a machine of other-system has the request and had not started on it")
            && why.contains(on)
            && why.contains(&report.waited[0].silence()),
        "{why}"
    );
    assert_eq!(reason(&report), Some(Reason::NoAnswer));
    *nix.system.borrow_mut() = "other-system".into();
    assert_eq!(crate::answer::taking(&nix, &taking, None), Ok(true));
    assert_eq!(crate::answer::taking(&nix, &taking, None), Ok(false), "said once");
    *nix.system.borrow_mut() = "test-system".into();
    let report = gated(state.path(), here.path(), &gating_routes, 50);
    assert!(!report.admission.admitted && !report.waited[0].held);
    let taken = report.waited[0].taken.clone().expect("a machine took it");
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains(&format!(
            "a machine of other-system took the request at {taken} and had not answered when the wait ended"
        )),
        "{why}"
    );

    // The machine that was asked says what became of its part when it judges, signed, where
    // its passes are shared. A check that failed there ends the wait of the gate that asked:
    // it stops at once and says what that machine said, where it would have waited its whole
    // time and known only that no pass came.
    // Its command says each test's result as it ends, as a test runner's relay does.
    let failing = acts(
        store.path(),
        "failing",
        &[
            "event test name=app::adds outcome=passed",
            "event test name=app::divides outcome=failed seconds:=1.5",
            // One that is no test event, though it says it is; and one of another kind.
            "event test name=app::odd outcome=exploded",
            "event progress done:=1",
            "warn FAIL a line that only looks like a failed test",
            "exit 3",
        ],
    );
    let third = store.path().join("src3");
    fs::create_dir(&third).unwrap();
    fs::write(third.join("a.txt"), "three\n").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &failing, &third)];
    *nix.system.borrow_mut() = "other-system".into();
    let ran = check(&nix, &plain_options(its_state.path())).unwrap();
    assert!(!ran.all_passed());
    // Its own cause says so already: a test event that cannot be read is counted where the
    // failure is told, on this machine too.
    let summary = &ran.outcomes[0].record.cause.as_ref().unwrap().summary;
    assert!(
        summary.contains("1 tests failed: app::divides; 1 of its test events could not be read as one"),
        "{summary}"
    );
    // A recheck started behind that run has a step of the check too, which ran nothing:
    // it is not the run that says how the check ended at this commit. (It was once read as
    // that, and the gate that asked was told only that there was no pass.)
    let behind = its_state.path().join("runs/20990101T000000000Z-1");
    fs::create_dir_all(behind.join("steps")).unwrap();
    fs::write(
        behind.join("run.json"),
        r#"{"schema":"provable.run.v1","run":"20990101T000000000Z-1","pid":1,"started":"2099-01-01T00:00:00.000Z","command":"recheck","checks":["unit"]}"#,
    )
    .unwrap();
    let not_started = step_record(serde_json::json!({ "state": "NotStarted" }));
    fs::write(behind.join("steps/01_unit.json"), not_started).unwrap();
    let judged = gate(
        &nix,
        &GateOptions {
            cache: CacheOverride {
                url: Some(format!("file://{}", here.path().display())),
                public_keys: vec!["test-1:key".into()],
                routes: other_routes.clone(),
            },
            cache_root: cache.path().into(),
            publish: false,
            ..plain_gate_options(Path::new("."), its_state.path())
        },
    )
    .unwrap();
    assert_eq!(judged.answered, Some(Ok(true)), "{:?}", judged.answered);
    *nix.system.borrow_mut() = "test-system".into();
    let began = std::time::Instant::now();
    let report = gated(state.path(), here.path(), &gating_routes, 60_000);
    assert!(!report.admission.admitted);
    assert!(
        began.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
    let said = report.waited[0].said.clone().unwrap();
    assert!(said.starts_with("check unit: "), "{said}");
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.starts_with("the machine of other-system that was asked says it is not met there: "),
        "{why}"
    );
    assert_eq!(reason(&report), Some(Reason::Failed));
    // Which tests failed there is read from what the step said of each, into the type it
    // was sent as: the one that failed by name, and nothing a log line merely looks like.
    // What said it was a test event and does not read as one is counted, not passed over.
    assert!(
        why.contains("1 tests failed: app::divides") && !why.contains("app::adds") && !why.contains("only looks like"),
        "{why}"
    );
    assert!(
        why.contains("1 of its test events could not be read as one") && !why.contains("app::odd"),
        "{why}"
    );
}

/// What a machine knows of itself is read from one file: where its binary cache is, how it
/// has its authorities, which machines it tells to look. A machine with no such file knows
/// nothing from it, and a file that is not one says why.
#[test]
fn a_machine_says_what_it_knows_of_itself_in_one_file() {
    use crate::machine::{Machine, read};
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("machine.json");
    assert_eq!(read(&file).unwrap(), Machine::default());
    fs::write(
        &file,
        r#"{"schema":"provable.machine.v1","binary_cache":"file:///cache","authorities":"/etc/routes.json","hints":["builder:7377","other:7377"]}"#,
    )
    .unwrap();
    assert_eq!(
        read(&file).unwrap(),
        Machine {
            binary_cache: Some("file:///cache".into()),
            authorities: Some("/etc/routes.json".into()),
            hints: vec!["builder:7377".into(), "other:7377".into()],
            takers: vec![],
        }
    );
    fs::write(&file, r#"{"schema":"provable.routes.v1"}"#).unwrap();
    let why = read(&file).unwrap_err();
    assert!(
        why.contains("machine.json") && why.contains("provable.machine.v1"),
        "{why}"
    );
}

/// Why the first thing `report`'s gate required is not met, in its one word.
fn reason(report: &crate::gate::GateReport) -> Option<Reason> {
    report.admission.requirements[0].reason
}
