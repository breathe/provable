//! Build entries, the binary cache they are pushed to, and a commit's lock (`crate::build`).

use super::*;

/// Entries absent from the cache are built, pushed and read back; present ones are reused
/// with nothing built; a lock is written at a commit and confirmed by the same build again.
#[test]
fn a_build_pushes_what_the_cache_lacks_and_locks_a_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("tool", false)]));
    nix.cached.borrow_mut().insert("/nix/store/tool".into());
    let options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    let first = build(&nix, &options).unwrap();
    assert_eq!(
        states(&first.report),
        [("app".into(), State::Succeeded), ("tool".into(), State::Reused)]
    );
    assert_eq!(*nix.built.borrow(), ["/nix/store/app.drv^*"]);
    assert_eq!(*nix.pushed.borrow(), ["/nix/store/app"]);
    // Pushed to the cache as it is named: compressed as that cache compresses.
    assert_eq!(*nix.pushed_to.borrow(), ["file:///cache"]);
    let app = &first.report.outcomes[0].record;
    assert_eq!(app.kind, provable_steps::Kind::Computation);
    assert_eq!(app.output["read_back"], "verified");
    assert_eq!(app.output["pushed"], true);
    let LockOutcome::Written(name) = &first.lock else {
        panic!("{:?}", first.lock)
    };
    assert_eq!(name.as_str(), "locks/c0ffee/test-system.json");
    let lock: serde_json::Value = serde_json::from_slice(&fs::read(state.path().join(name.as_str())).unwrap()).unwrap();
    assert_eq!(lock["schema"], "provable.lock.v1");
    assert_eq!(lock["entries"]["app"]["outputs"]["out"], "/nix/store/app");

    // An entry's step is read as a check's is: the run says what it is, what Nix printed
    // is the log, and what was done is among the events, in order.
    let sampled = |entry: &str| {
        provable_observation::sample::sample(&provable_observation::sample::Asked {
            state: state.path().into(),
            check: entry.into(),
            run: None,
            selector: provable_observation::sample::Selector {
                kind: None,
                after: 0,
                lines: 20,
                wait: None,
            },
        })
        .unwrap()
    };
    let said = |sampled: &serde_json::Value| -> Vec<String> {
        sampled["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                let event = &event["event"];
                format!(
                    "{} {}",
                    event["kind"].as_str().unwrap(),
                    event["phase"].as_str().unwrap_or_default()
                )
            })
            .collect()
    };
    let app = sampled("app");
    assert_eq!(
        (&app["run"], &app["state"]),
        (&first.report.run.clone().into(), &"Succeeded".into()),
        "{app}"
    );
    assert_eq!(
        said(&app),
        [
            "step started",
            "build cache_asked",
            "build building",
            "build built",
            "build pushed",
            "step ended"
        ],
        "{app}"
    );
    assert_eq!(app["events"][2]["event"]["drv"], "/nix/store/app.drv", "{app}");
    assert_eq!(
        app["tail"],
        serde_json::json!(["building /nix/store/app.drv^*"]),
        "{app}"
    );
    let record = &first.report.outcomes[0].record;
    assert!(
        record.output["quiet_seconds"].is_number() && record.processes.len() == 1,
        "{record:?}"
    );
    // Where its time went, by its parts in order, and the run's evaluation before any: so
    // `provable show signal` accounts for a build as it does for a check.
    let phases = |record: &provable_steps::StepRecord| -> Vec<String> {
        assert!(record.output["evaluation_seconds"].is_number(), "{record:?}");
        let phases = record.output["phases"].as_array().unwrap();
        phases
            .iter()
            .map(|phase| phase["phase"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(phases(record), ["ask_cache", "fetch", "command", "push", "read_back"]);
    assert_eq!(phases(&first.report.outcomes[1].record), ["ask_cache", "read_back"]);
    let (signals, _) = provable_observation::signal::runs(state.path(), 1).unwrap();
    assert_eq!(
        (signals[0].run.as_str(), signals[0].command.as_str()),
        (first.report.run.as_str(), "build")
    );
    assert!(signals[0].split.evaluation > 0.0, "{:?}", signals[0].split);

    // What the cache held says at once that nothing is built here.
    let tool = sampled("tool");
    assert_eq!(tool["step"], "reused", "{tool}");
    assert_eq!(
        said(&tool),
        ["step started", "build cache_asked", "reused ", "step ended"],
        "{tool}"
    );

    // Everything is in the cache now: nothing is built, and the same lock is confirmed.
    let second = build(&nix, &options).unwrap();
    assert!(states(&second.report).iter().all(|(_, s)| *s == State::Reused));
    assert_eq!(nix.built.borrow().len(), 1);
    assert!(matches!(second.lock, LockOutcome::Confirmed(_)), "{:?}", second.lock);

    // A run that names the cache otherwise has the same lock, which is of paths: a person's
    // shell and the machine's settings may each say how to reach one cache.
    let mut otherwise = signing(&key);
    otherwise.url = Some("file:///cache?compression=zstd".into());
    let again = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: otherwise,
        roots: None,
        of: Default::default(),
    };
    let again = build(&nix, &again).unwrap();
    assert!(matches!(again.lock, LockOutcome::Confirmed(_)), "{:?}", again.lock);

    // The same commit evaluating to other paths is refused, not overwritten.
    let refused = |commit: &str, entries: Vec<crate::nix::Entry>| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), entries));
        match build(&nix, &options).unwrap().lock {
            LockOutcome::Conflict(why) => why,
            other => panic!("{other:?}"),
        }
    };
    nix.cached
        .borrow_mut()
        .extend(["/nix/store/app2".into(), "/nix/store/app3".into()]);
    let why = refused("c0ffee", vec![entry("app2", false)]);
    assert!(
        why.contains("the derivation of app is /nix/store/app.drv there and absent now"),
        "{why}"
    );
    // So is one whose derivation is the same and whose output is not.
    let mut moved = entry("app", false);
    moved.outputs = [("out".to_owned(), "/nix/store/app3".to_owned())].into();
    let why = refused("c0ffee", vec![moved, entry("tool", false)]);
    assert!(
        why.contains("the output out of app is /nix/store/app there and /nix/store/app3 now"),
        "{why}"
    );
    // A lock under another commit's name is not that commit's, though its paths are the same.
    let locks = state.path().join("locks");
    fs::create_dir(locks.join("beef")).unwrap();
    fs::copy(
        locks.join("c0ffee/test-system.json"),
        locks.join("beef/test-system.json"),
    )
    .unwrap();
    let why = refused("beef", vec![entry("app", false), entry("tool", false)]);
    assert!(why.contains("the commit is c0ffee there and beef now"), "{why}");
}

/// A flake may say which of its build entries do not compress (a model's weights, an
/// archive already compressed). Such an entry is pushed to the cache as it is, by Nix's own
/// setting for the store it writes to; the others are pushed as the cache compresses.
#[test]
fn an_entry_that_does_not_compress_is_pushed_as_it_is() {
    use crate::build::{BuildOptions, build};
    use crate::nix::uncompressed;
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut declared = builds(Some("c0ffee"), vec![entry("app", false), entry("weights", false)]);
    declared.binary_cache.as_mut().unwrap().uncompressed = vec!["weights".into()];
    *nix.builds.borrow_mut() = Some(declared);
    let built = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: signing(&key),
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(
        states(&built.report),
        [("app".into(), State::Succeeded), ("weights".into(), State::Succeeded)]
    );
    assert_eq!(
        *nix.pushed_to.borrow(),
        ["file:///cache", "file:///cache?compression=none"]
    );
    // Read back from the cache as it is named: how it was written is the push's alone.
    assert_eq!(built.report.outcomes[1].record.output["read_back"], "verified");

    // A cache whose address has settings of its own takes one more. One that says how it
    // compresses says so for everything else: what the flake says does not compress is
    // still pushed as it is, and the address's other settings stay.
    assert_eq!(
        uncompressed("s3://bucket?region=here"),
        "s3://bucket?region=here&compression=none"
    );
    assert_eq!(
        uncompressed("file:///cache?compression=zstd"),
        "file:///cache?compression=none"
    );
    assert_eq!(
        uncompressed("s3://bucket?compression=zstd&region=here&profile=me"),
        "s3://bucket?region=here&profile=me&compression=none"
    );
}

/// An object store refuses a file over 5 GiB sent as one request, so what is pushed to one
/// is pushed in parts; and what Nix says of a push that fails is in the step's log, where a
/// step's failure is read.
#[test]
fn a_push_to_an_object_store_is_in_parts_and_a_failed_one_is_in_the_log() {
    use crate::build::{BuildOptions, build};
    use crate::nix::in_parts;
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut declared = builds(Some("c0ffee"), vec![entry("weights", false)]);
    let cache = declared.binary_cache.as_mut().unwrap();
    cache.url = Some("s3://bucket?region=here".into());
    cache.uncompressed = vec!["weights".into()];
    *nix.builds.borrow_mut() = Some(declared);
    *nix.push_fails.borrow_mut() = Some("EntityTooLarge: the upload exceeds the maximum".into());
    let cache = signing(&key);
    let built = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache,
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(states(&built.report), [("weights".into(), State::Failed)]);
    assert_eq!(
        *nix.pushed_to.borrow(),
        ["s3://bucket?region=here&compression=none&multipart-upload=true&multipart-chunk-size=67108864"]
    );
    let log = fs::read_to_string(crate::events::log(&built.report.run_dir, "weights")).unwrap();
    assert!(log.contains("push to s3://bucket?region=here: EntityTooLarge"), "{log}");

    // A store that is a folder has no such setting, and an address that already says how
    // it sends large files is left to say it.
    assert_eq!(in_parts("file:///cache"), "file:///cache");
    assert_eq!(
        in_parts("s3://bucket"),
        "s3://bucket?multipart-upload=true&multipart-chunk-size=67108864"
    );
    assert_eq!(
        in_parts("s3://bucket?multipart-upload=false"),
        "s3://bucket?multipart-upload=false"
    );
}

/// An entry that reads the revision is refused and not built; a snapshot with uncommitted
/// changes builds but locks nothing; without a signing key only what the cache holds passes;
/// a cache whose signatures do not verify has its paths pushed again and, if they still do
/// not verify, fails the read-back.
#[test]
fn a_build_refuses_revision_readers_and_locks_only_a_whole_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    *nix.builds.borrow_mut() = Some(builds(
        Some("c0ffee"),
        vec![entry("app", false), entry("stamped", true)],
    ));
    let report = build(&nix, &options).unwrap();
    assert_eq!(
        states(&report.report),
        [("app".into(), State::Succeeded), ("stamped".into(), State::Failed)]
    );
    let stamped = report.report.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(stamped.code, "reads_revision");
    assert!(!nix.built.borrow().iter().any(|i| i.contains("stamped")));
    assert_eq!(report.lock, LockOutcome::Incomplete);

    // Asking for some entries only locks nothing either.
    options.only = vec!["app".into()];
    assert_eq!(build(&nix, &options).unwrap().lock, LockOutcome::Incomplete);
    options.only = vec!["nope".into()];
    assert!(build(&nix, &options).is_err());
    options.only = vec![];

    // Uncommitted changes: built and pushed, no lock.
    *nix.builds.borrow_mut() = Some(builds(None, vec![entry("app", false), entry("lib", false)]));
    let dirty = build(&nix, &options).unwrap();
    assert!(dirty.report.all_passed());
    assert_eq!(
        dirty.lock,
        LockOutcome::NotACommit {
            dirty_revision: Some("abc-dirty".into())
        }
    );

    // A machine that has no key for the flake's signing authority: what the cache holds is
    // reused, what it lacks fails, saying the authority it lacks.
    options.cache = Default::default();
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("new", false)]));
    let keyless = build(&nix, &options).unwrap();
    assert_eq!(
        states(&keyless.report),
        [("app".into(), State::Reused), ("new".into(), State::Failed)]
    );
    assert_eq!(
        keyless.report.outcomes[1].record.cause.as_ref().unwrap().code,
        "no_authority"
    );

    // Signatures that do not verify: pushed again, then the read-back fails.
    options.cache = signing(&key);
    nix.signatures_verify.set(false);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let pushes = nix.pushed.borrow().len();
    let unverified = build(&nix, &options).unwrap();
    let app = &unverified.report.outcomes[0].record;
    assert_eq!(app.cause.as_ref().unwrap().code, "read_back_failed", "{app:#?}");
    assert!(app.output.contains_key("read_back_before_push"));
    assert_eq!(nix.pushed.borrow().len(), pushes + 1);
    // It was signed where the cache holds it and read back again before failing.
    assert_eq!(*nix.signed.borrow(), ["/nix/store/app"]);
    assert!(app.cause.as_ref().unwrap().details["before_signing"].is_string());

    // A path another writer left in the cache without this key's signature: the push
    // skips it, signing it where it lies cures it, and the record says so.
    nix.signing_cures.set(true);
    let cured = build(&nix, &options).unwrap();
    let app = &cured.report.outcomes[0].record;
    assert_eq!(app.state, State::Succeeded, "{app:#?}");
    assert_eq!(app.output["signed_in_place"], true);
    assert!(app.output.contains_key("read_back_after_push"));

    // A flake that declares no binary cache is refused before anything runs.
    let mut no_cache = builds(Some("c0ffee"), vec![entry("app", false)]);
    no_cache.binary_cache = None;
    *nix.builds.borrow_mut() = Some(no_cache);
    assert!(build(&nix, &options).unwrap_err().contains("binaryCache"));
}

/// Real Nix: a fixture flake in a Git repository declares build entries and a local binary
/// cache. An entry reading the revision is refused; at a clean commit the rest is built,
/// pushed with a generated key, read back and locked; again, it is all reused and the lock
/// confirmed; uncommitted changes lock nothing; and a public key that did not sign the
/// cache's paths fails the read-back.
#[test]
fn real_nix_builds_pushes_reads_back_and_locks_a_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    let secret = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "test-1"]);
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
    let flake = |stamped: bool, public: &str| {
        let stamped = if stamped {
            r#"stamped = entry "stamped" (self.shortRev or self.dirtyShortRev or "none");"#
        } else {
            ""
        };
        // Nix's built-in builder needs no nixpkgs and runs in any build sandbox; its output
        // refers to the manifest, so the read-back covers a closure of two paths.
        format!(
            r#"{{
  outputs = {{ self }}:
    let
      entry = name: text: derivation {{
        inherit name;
        system = {system:?};
        builder = "builtin:buildenv";
        derivations = [ ];
        manifest = builtins.toFile "manifest" text;
      }};
    in {{
      provable.binaryCache = {{ url = "file://{cache}"; publicKeys = [ "{public}" ]; signAuthority = "signer"; }};
      provable.builds.{system:?} = {{
        greeting = entry "greeting" "hello from a build entry {nonce}";
        {stamped}
      }};
    }};
}}
"#,
            cache = cache.path().display(),
            nonce = cache.path().file_name().unwrap().to_str().unwrap()
        )
    };
    let git = |args: &[&str]| run_in(repo.path(), "git", args);
    git(&["init", "-q"]);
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
    fs::write(repo.path().join("flake.nix"), flake(true, &public)).unwrap();
    git(&["add", "flake.nix"]);
    run_in(repo.path(), "nix", &["flake", "lock"]);
    commit("with a stamped entry");
    let options = BuildOptions {
        flake: repo.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    let first = build(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first.report),
        [("greeting".into(), State::Succeeded), ("stamped".into(), State::Failed)],
        "{first:#?}"
    );
    assert_eq!(
        first.report.outcomes[1].record.cause.as_ref().unwrap().code,
        "reads_revision"
    );
    assert_eq!(first.lock, LockOutcome::Incomplete);
    let greeting = first.report.outcomes[0].record.output["outputs"]["out"]
        .as_str()
        .unwrap()
        .to_owned();
    // Nix's log says what it built and where: here, the entry, on this machine.
    let built = &first.report.outcomes[0].record.output["built"];
    let drv = first.report.outcomes[0].record.output["drv"].as_str().unwrap();
    assert!(
        built
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["drv"] == drv && b["machine"].is_null()),
        "{built}"
    );
    let hash = greeting.trim_start_matches("/nix/store/").split('-').next().unwrap();
    let narinfo = fs::read_to_string(cache.path().join(format!("{hash}.narinfo"))).unwrap();
    assert!(narinfo.contains("Sig: test-1:"), "{narinfo}");

    // Without the stamped entry, at a clean commit: reused from the cache, and locked.
    fs::write(repo.path().join("flake.nix"), flake(false, &public)).unwrap();
    let head = commit("without it");
    let second = build(&NixCli, &options).unwrap();
    assert_eq!(
        states(&second.report),
        [("greeting".into(), State::Reused)],
        "{second:#?}"
    );
    let LockOutcome::Written(name) = &second.lock else {
        panic!("{:?}", second.lock)
    };
    assert_eq!(name.as_str(), format!("locks/{head}/{system}.json"));
    let lock: serde_json::Value = serde_json::from_slice(&fs::read(state.path().join(name.as_str())).unwrap()).unwrap();
    assert_eq!(lock["entries"]["greeting"]["outputs"]["out"], greeting.as_str());
    let third = build(&NixCli, &options).unwrap();
    assert!(matches!(third.lock, LockOutcome::Confirmed(_)), "{:?}", third.lock);

    // Uncommitted changes: built (here, reused) but not locked.
    fs::write(repo.path().join("notes.txt"), "draft\n").unwrap();
    git(&["add", "notes.txt"]);
    let dirty = build(&NixCli, &options).unwrap();
    assert!(dirty.report.all_passed(), "{dirty:#?}");
    assert!(matches!(dirty.lock, LockOutcome::NotACommit { .. }), "{:?}", dirty.lock);

    // A public key that signed nothing there: the read-back fails, even after pushing again.
    let other = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "other-1"]);
    let other_key = state.path().join("other.key");
    fs::write(&other_key, &other).unwrap();
    let other_public = {
        let mut child = std::process::Command::new("nix")
            .args(["key", "convert-secret-to-public"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), other.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    fs::write(repo.path().join("flake.nix"), flake(false, &other_public)).unwrap();
    commit("trusts another key");
    let untrusted = build(&NixCli, &options).unwrap();
    let record = &untrusted.report.outcomes[0].record;
    assert_eq!(record.cause.as_ref().unwrap().code, "read_back_failed", "{record:#?}");

    // A cache URL that carries a secret key, as a Nix store URL may, is refused: a key that
    // signs is had by name, and the refusal says how.
    let carried = BuildOptions {
        cache: crate::nix::CacheOverride {
            url: Some(format!(
                "file://{}?secret-key={}",
                cache.path().display(),
                key.display()
            )),
            public_keys: vec![],
            routes: Default::default(),
        },
        ..options
    };
    let refused = build(&NixCli, &carried).unwrap_err();
    assert!(
        refused.contains("names a secret key") && refused.contains("signAuthority"),
        "{refused}"
    );
}

/// What an object store says for a path it lacks, as Nix 2.35 reported it against an
/// S3-compatible store: the whole question fails. It reads as "lacking", not as a cache
/// that could not be asked; any other failure stays one.
#[test]
fn a_store_that_fails_the_question_for_a_lacking_path_is_read_as_lacking_it() {
    use crate::nix::says_absent;
    let reported = "env -u AWS_PROFILE \"nix\" \"path-info\" \"--store\" \"s3://cache?endpoint=http://host:9000\" \"/nix/store/aaa-app\" exited with exit status: 1: don't know how to build these paths:\n  /nix/store/aaa-app\nerror: path '/nix/store/aaa-app' is not valid";
    assert!(says_absent(reported));
    assert!(!says_absent(
        "error: unable to download 'http://host:9000/cache/nix-cache-info': Could not connect to server"
    ));
    assert!(!says_absent(
        "error: AWS error fetching 'nix-cache-info': Access Denied"
    ));
    assert!(!says_absent(
        "don't know how to build these paths:\n  /nix/store/aaa-app"
    ));
}

/// Nix's machine-readable build log gives what was built and on which machine, what was
/// fetched and from where, and the error messages; other lines are kept as messages.
#[test]
fn nix_build_logs_name_the_machine_that_built() {
    let stderr = concat!(
        r#"@nix {"action":"start","id":1,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/a-x.drv","",1,1]}"#,
        "\n",
        r#"@nix {"action":"start","id":2,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/b-y.drv","ssh-ng://builder",1,1]}"#,
        "\n",
        r#"@nix {"action":"start","id":3,"level":4,"parent":0,"text":"copying","type":108,"fields":["/nix/store/c-z","https://cache.example"]}"#,
        "\n",
        r#"@nix {"action":"msg","level":0,"msg":"error: builder failed"}"#,
        "\n",
        r#"@nix {"action":"msg","level":3,"msg":"chatter"}"#,
        "\nwarning: plain text\n"
    );
    let (mut log, mut messages) = (crate::nix::BuildLog::default(), vec![]);
    for line in stderr.lines() {
        log.take_in(line, &mut messages);
    }
    assert_eq!(
        log.built,
        [
            crate::nix::Built {
                drv: "/nix/store/a-x.drv".into(),
                machine: None
            },
            crate::nix::Built {
                drv: "/nix/store/b-y.drv".into(),
                machine: Some("ssh-ng://builder".into())
            },
        ]
    );
    assert_eq!(
        log.substituted,
        [crate::nix::Substituted {
            path: "/nix/store/c-z".into(),
            from: "https://cache.example".into()
        }]
    );
    assert_eq!(messages, ["error: builder failed", "warning: plain text"]);
}

/// The newest lock's outputs are held from garbage collection, one root folder per flake and
/// system: a later commit's lock replaces the earlier one's links; no lock, no hold.
#[test]
fn the_newest_locks_outputs_are_held() {
    use crate::build::{BuildOptions, build};
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: Some(cache_root.path().into()),
        of: Default::default(),
    };
    let dir = crate::roots::lock_root(
        cache_root.path(),
        &PathBuf::from(".").canonicalize().unwrap(),
        "test-system",
    );
    let links = || {
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("lock-"))
            .collect();
        names.sort();
        names
    };

    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("lib", false)]));
    let first = build(&nix, &options).unwrap();
    assert_eq!(first.held.as_ref().unwrap().as_ref().unwrap(), &dir);
    assert_eq!(links(), ["lock-c0ffee", "lock-c0ffee-1"]);
    assert_eq!(
        fs::read_link(dir.join("lock-c0ffee")).unwrap(),
        PathBuf::from("/nix/store/app")
    );

    *nix.builds.borrow_mut() = Some(builds(Some("beef"), vec![entry("app2", false)]));
    let second = build(&nix, &options).unwrap();
    assert!(second.held.unwrap().is_ok());
    assert_eq!(links(), ["lock-beef"]);

    // Uncommitted work writes no lock, so holds nothing new.
    *nix.builds.borrow_mut() = Some(builds(None, vec![entry("app3", false)]));
    assert!(build(&nix, &options).unwrap().held.is_none());
    assert_eq!(links(), ["lock-beef"]);
    options.roots = None;
    *nix.builds.borrow_mut() = Some(builds(Some("cafe"), vec![entry("app4", false)]));
    assert!(build(&nix, &options).unwrap().held.is_none());
}

/// An interrupt while what a check needs is being built stops the build too. The check did
/// not start: nothing is said to have failed to build. The same refusal in a run nobody
/// interrupted is the check's failure.
#[test]
fn a_build_the_interrupt_stopped_is_no_failure_to_build() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &["say fine"]);
    let nix = FakeNix::new(store.path(), vec![spec("look", &tool, &src)]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    *nix.interrupts.borrow_mut() = Some(options.interrupted.clone());
    let report = check(&nix, &options).unwrap();
    assert!(report.interrupted);
    assert_eq!(states(&report), [("look".into(), State::NotStarted)], "{report:#?}");
    let cause = report.outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "interrupted");
    // What the build said is kept.
    assert_eq!(cause.details["stopped"]["code"], "realise_failed");
    assert_eq!(
        cause.details["stopped"]["details"]["error"],
        "error: interrupted by the user"
    );

    // Raised for another run, not this one: here it is a build that failed.
    *nix.interrupts.borrow_mut() = Some(Default::default());
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("look".into(), State::Failed)], "{report:#?}");
    assert_eq!(report.outcomes[0].record.cause.as_ref().unwrap().code, "realise_failed");
}

/// What Nix says it will build, before it builds anything, is read from under its heading
/// and no other: what it will fetch from a cache is not a build.
#[test]
fn what_nix_plans_to_build_is_read_from_its_dry_run() {
    use crate::nix::planned_builds;
    let said = "these 2 derivations will be built:\n  /nix/store/aaa-weights.drv\n  /nix/store/bbb-bundle.drv\n\
                these 3 paths will be fetched (1.2 MiB download, 4.0 MiB unpacked):\n  /nix/store/ccc-tool\n  \
                /nix/store/ddd-other.drv\n";
    assert_eq!(
        planned_builds(said),
        ["/nix/store/aaa-weights.drv", "/nix/store/bbb-bundle.drv"]
    );
    assert!(planned_builds("").is_empty());
    assert!(planned_builds("these 2 paths will be fetched (1 MiB download):\n  /nix/store/ccc-tool\n").is_empty());
    // One derivation, as Nix words it for one.
    assert_eq!(
        planned_builds("this derivation will be built:\n  /nix/store/eee-one.drv\n"),
        ["/nix/store/eee-one.drv"]
    );
}

/// Real Nix: what a build would download is fetched before the build, by itself. Of the
/// derivations Nix would build, the one whose output is named by its content is realised,
/// and the one that computes from it is left for the build; asked again, there is nothing
/// left to fetch.
#[test]
fn real_nix_a_builds_downloads_are_fetched_before_it() {
    use sha2::{Digest, Sha256};
    let stamp = format!("fetched {:?} {}", std::time::SystemTime::now(), std::process::id());
    let hash: String = Sha256::digest(format!("{stamp}\n").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // A download, as Nix sees one: an output named by the hash of what it holds. And a
    // derivation that reads it.
    let expression = |attribute: &str| {
        format!(
            r#"let
  system = builtins.currentSystem;
  fetched = derivation {{
    name = "fetched"; inherit system; builder = "/bin/sh";
    args = [ "-c" "echo '{stamp}' > $out" ];
    outputHashMode = "flat"; outputHashAlgo = "sha256"; outputHash = "{hash}";
  }};
  built = derivation {{
    name = "built"; inherit system; builder = "/bin/sh";
    args = [ "-c" "read line < ${{fetched}}; echo \"$line, built\" > $out" ];
  }};
in {attribute}"#
        )
    };
    let evaluated = |attribute: &str| {
        run_in(
            Path::new("/"),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--raw",
                "--impure",
                "--expr",
                &expression(attribute),
            ],
        )
    };
    let (fetched_drv, fetched_out) = (evaluated("fetched.drvPath"), evaluated("fetched.outPath"));
    let (built_drv, built_out) = (evaluated("built.drvPath"), evaluated("built.outPath"));
    assert!(!Path::new(&fetched_out).exists() && !Path::new(&built_out).exists());

    let installables = [format!("{built_drv}^*")];
    assert_eq!(NixCli.fetch_first(&installables).unwrap(), [fetched_drv]);
    assert_eq!(fs::read_to_string(&fetched_out).unwrap().trim(), stamp);
    assert!(!Path::new(&built_out).exists(), "what computes is the build's to make");
    // Nothing is left to fetch: only what computes would be built.
    assert!(NixCli.fetch_first(&installables).unwrap().is_empty());

    assert!(NixCli.delete(&fetched_out).unwrap());
}
