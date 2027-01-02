//! The authorities a machine has, and who endorsed them (`crate::authorities`, `crate::root`).

use super::*;

/// A flake names the authorities its binary cache needs; a machine says how it has them.
/// The cache is then read as the one and written as the other, each use on the step's
/// record; a machine with no route is refused before anything runs, and one that can only
/// read is refused the push, saying which authority it lacks.
#[test]
fn the_binary_cache_is_reached_as_named_authorities() {
    use crate::binary_cache::CacheOverride;
    use crate::build::{BuildOptions, build};
    use crate::gate::{GateOptions, gate};
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signing = state.path().join("signing.key");
    fs::write(&signing, "test-1:secret").unwrap();
    let key = |name: &str| {
        let file = keys.path().join(name);
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        format!("{name}={}", file.display())
    };
    let (reader, writer) = (key("cache-reader"), key("cache-writer"));
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let mut declared = builds(Some("c0ffee"), vec![entry("app", false)]);
    let cache = declared.binary_cache.as_mut().unwrap();
    cache.read_authority = Some("cache-reader".into());
    cache.write_authority = Some("cache-writer".into());
    // A store that asks for credentials: a folder asks for none (below).
    cache.url = Some("s3://shared?endpoint=http://store.invalid".into());
    *nix.builds.borrow_mut() = Some(declared);
    // The key that signs is had by name too, on every machine here.
    fs::set_permissions(&signing, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let signer = format!("signer={}", signing.display());
    let with = |routes: &[&String]| CacheOverride {
        routes: provable_trust::Routes::parse(
            &routes
                .iter()
                .map(|r| r.as_str())
                .chain([signer.as_str()])
                .collect::<Vec<_>>()
                .join(","),
        )
        .unwrap(),
        ..Default::default()
    };
    // A folder given for the run is reached with neither authority, on a machine that has
    // neither: only the store the flake shares asks for them.
    let shared = nix.builds.borrow().as_ref().unwrap().binary_cache.clone();
    let folder = CacheOverride {
        url: Some("file:///mine".into()),
        ..Default::default()
    }
    .apply(shared)
    .unwrap();
    assert!(folder.cache.reads.is_none() && matches!(folder.cache.writes, Ok(None)));
    let building = |routes: &[&String]| {
        build(
            &nix,
            &BuildOptions {
                flake: PathBuf::from("."),
                state: state.path().into(),
                only: vec![],
                cache: with(routes),
                roots: None,
                of: Default::default(),
            },
        )
    };

    // No route for the reader: nothing is asked of the cache.
    let refused = building(&[]).unwrap_err();
    assert!(
        refused.contains("no route for the authority \"cache-reader\""),
        "{refused}"
    );
    assert!(nix.accessed.borrow().is_empty());

    // A machine that may only read: it asks, as the reader, and may not push.
    let report = building(&[&reader]).unwrap();
    let record = &report.report.outcomes[0].record;
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "no_authority");
    assert!(
        cause.details["refusal"].as_str().unwrap().contains("cache-writer"),
        "{cause:?}"
    );
    assert_eq!(*nix.accessed.borrow(), [("ask", Some("cache-reader".to_owned()))]);
    assert!(nix.pushed.borrow().is_empty());

    // With both: asked and read back as the reader, pushed as the writer, and the record
    // names each authority used and no key.
    nix.accessed.borrow_mut().clear();
    let report = building(&[&reader, &writer]).unwrap();
    assert!(report.report.all_passed(), "{report:#?}");
    assert_eq!(
        *nix.accessed.borrow(),
        [
            ("ask", Some("cache-reader".to_owned())),
            ("push", Some("cache-writer".to_owned())),
            ("read", Some("cache-reader".to_owned())),
        ]
    );
    let trust = &report.report.outcomes[0].record.trust;
    // Each authority it acted as: to read, to sign (with what), to write.
    assert_eq!(trust.len(), 3, "{trust:?}");
    assert!(
        trust[0].starts_with("cache-reader ")
            && trust[1].starts_with("signer ")
            && trust[1].ends_with("signing with ed25519")
            && trust[2].starts_with("cache-writer "),
        "{trust:?}"
    );

    // A path the cache does not answer for may be one this machine's key does not open:
    // the gate says both, naming the authority.
    nix.targets.borrow_mut().insert(
        "main".into(),
        provable_judgement::declared::Target {
            builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
            ..Default::default()
        },
    );
    let held = std::mem::take(&mut *nix.cached.borrow_mut());
    let judging = || {
        gate(
            &nix,
            &GateOptions {
                cache: with(&[&reader]),
                ..plain_gate_options(Path::new("."), state.path())
            },
        )
        .unwrap()
    };
    let why = judging().admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("run provable prove --builds") && why.contains("read as cache-reader"),
        "{why}"
    );
    *nix.cached.borrow_mut() = held;

    // The key that signs may be an authority too, and a sealed one: it is unsealed for the
    // build, used, named on the record, and gone when the build ends.
    let sealed = keys.path().join("build.sealed");
    fs::write(&sealed, "box:test-1:secret").unwrap();
    let helper = keys.path().join("helper");
    fs::write(
        &helper,
        "#!/bin/sh\n[ \"$1\" = open ] || exit 2\nprintf '%s' \"$(cat \"$2\" | cut -c5-)\"\n",
    )
    .unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let written = keys.path().join("routes.json");
    let route = |file: &Path, form: &str| serde_json::json!({ "domain": "home", "form": form, "source": file });
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "cache-reader": route(&keys.path().join("cache-reader"), "file"),
                "cache-writer": route(&keys.path().join("cache-writer"), "file"),
                "build-key": route(&sealed, "sealed"),
            },
        })
        .to_string(),
    )
    .unwrap();
    let mut signed = builds(Some("c0ffee"), vec![entry("fresh", false)]);
    let cache = signed.binary_cache.as_mut().unwrap();
    cache.read_authority = Some("cache-reader".into());
    cache.write_authority = Some("cache-writer".into());
    cache.sign_authority = Some("build-key".into());
    *nix.builds.borrow_mut() = Some(signed);
    let by_authority = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: CacheOverride {
                routes: provable_trust::Routes::read(&written).unwrap(),
                ..Default::default()
            },
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(by_authority.report.all_passed(), "{by_authority:#?}");
    let trust = &by_authority.report.outcomes[0].record.trust;
    assert!(
        trust.contains(&format!(
            "home: build-key (sealed in {}), signing with ed25519",
            sealed.display()
        )),
        "{trust:?}"
    );
    // The fake pushed with a key it could read where it was unsealed; nothing is left there.
    let left: Vec<_> = fs::read_dir(provable_trust::opened::place().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("provable-authority-{}-", std::process::id()))
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
    *nix.builds.borrow_mut() = Some({
        let mut again = builds(Some("c0ffee"), vec![entry("app", false)]);
        let cache = again.binary_cache.as_mut().unwrap();
        cache.read_authority = Some("cache-reader".into());
        cache.write_authority = Some("cache-writer".into());
        cache.url = Some("s3://shared?endpoint=http://store.invalid".into());
        again
    });

    // The gate only reads: the reader's route is enough.
    nix.accessed.borrow_mut().clear();
    nix.targets.borrow_mut().insert(
        "main".into(),
        provable_judgement::declared::Target {
            builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
            ..Default::default()
        },
    );
    let judged = gate(
        &nix,
        &GateOptions {
            cache: with(&[&reader]),
            ..plain_gate_options(Path::new("."), state.path())
        },
    )
    .unwrap();
    assert!(judged.admission.admitted, "{:#?}", judged.admission);
    assert!(
        nix.accessed
            .borrow()
            .iter()
            .all(|(_, as_whom)| as_whom.as_deref() == Some("cache-reader"))
    );
}

/// A binary cache and its keys belong to a machine: given for a run, they stand over what the
/// flake declares, or stand in when it declares none. A cache with no key to read it back
/// with is refused.
#[test]
fn a_binary_cache_given_for_a_run_stands_over_the_flakes() {
    use crate::binary_cache::CacheOverride;
    use crate::build::{BuildOptions, build};
    use crate::gate::gate;
    use provable_judgement::declared::DeclaredCache;
    let declared = DeclaredCache {
        url: Some("file:///declared".into()),
        public_keys: vec!["declared-1:k".into()],
        substituter: None,
        read_authority: None,
        write_authority: None,
        sign_authority: None,
        uncompressed: vec![],
    };
    let given = |url: Option<&str>, keys: &[&str]| CacheOverride {
        url: url.map(str::to_owned),
        public_keys: keys.iter().map(|k| k.to_string()).collect(),
        routes: Default::default(),
    };
    let own = given(None, &[]).apply(Some(declared.clone())).unwrap().cache;
    assert_eq!(
        (own.url.as_str(), own.public_keys.clone()),
        ("file:///declared", vec!["declared-1:k".to_owned()])
    );
    // A flake may declare only who signs, as `{ publicKeys = [ … ]; }` evaluates: each
    // machine then names its cache, and without one the run says so.
    let signers: DeclaredCache = serde_json::from_str(r#"{ "publicKeys": ["declared-1:k"] }"#).unwrap();
    let named = given(Some("file:///mine"), &[])
        .apply(Some(signers.clone()))
        .unwrap()
        .cache;
    assert_eq!(
        (named.url.as_str(), named.public_keys.clone()),
        ("file:///mine", vec!["declared-1:k".to_owned()])
    );
    assert!(
        given(None, &[])
            .apply(Some(signers))
            .unwrap_err()
            .contains("--binary-cache")
    );
    let mine = given(Some("file:///mine"), &[])
        .apply(Some(declared.clone()))
        .unwrap()
        .cache;
    assert_eq!(
        (mine.url.as_str(), mine.public_keys.clone()),
        ("file:///mine", vec!["declared-1:k".to_owned()])
    );
    let keyed = given(Some("file:///mine"), &["mine-1:k"])
        .apply(Some(declared))
        .unwrap()
        .cache;
    assert_eq!(keyed.public_keys, ["mine-1:k"]);
    assert!(
        given(Some("file:///mine"), &[])
            .apply(None)
            .unwrap_err()
            .contains("--public-key")
    );
    assert!(given(None, &[]).apply(None).unwrap_err().contains("--binary-cache"));

    // A cache URL may carry a signing key, as Nix store URLs do: provable finds it there to
    // refuse it, since a key that signs is had by name.
    assert_eq!(
        crate::binary_cache::split_cache_url("file:///c?compression=zstd&secret-key=/k/one.sec"),
        (
            "file:///c?compression=zstd".to_owned(),
            Some(PathBuf::from("/k/one.sec"))
        )
    );
    assert_eq!(
        crate::binary_cache::split_cache_url("file:///c"),
        ("file:///c".to_owned(), None)
    );
    let keys = tempfile::tempdir().unwrap();
    let secret = keys.path().join("one.sec");
    fs::write(&secret, "one-1:secret").unwrap();
    let carried = given(
        Some(&format!("file:///mine?secret-key={}", secret.display())),
        &["one-1:public"],
    )
    .apply(None)
    .unwrap_err();
    assert!(
        carried.contains("names a secret key") && carried.contains("--authority NAME=FILE"),
        "{carried}"
    );

    // A flake that declares no cache builds and gates with one given for the run.
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "mine-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    // The flake says who signs, and no more: where the cache is belongs to the machine.
    let mut undeclared = builds(Some("c0ffee"), vec![entry("app", false)]);
    if let Some(declared) = undeclared.binary_cache.as_mut() {
        declared.url = None;
        declared.public_keys.clear();
    }
    *nix.builds.borrow_mut() = Some(undeclared);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: Default::default(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };
    assert!(build(&nix, &options).unwrap_err().contains("--binary-cache"));
    options.cache = crate::binary_cache::CacheOverride {
        routes: signing(&key).routes,
        ..given(Some("file:///mine"), &["mine-1:k"])
    };
    let built = build(&nix, &options).unwrap();
    assert!(built.report.all_passed(), "{built:#?}");
    assert_eq!(built.report.outcomes[0].record.output["binary_cache"], "file:///mine");
    let mut judged = plain_gate_options(Path::new("."), state.path());
    let refused = gate(&nix, &judged).unwrap();
    assert!(!refused.admission.admitted);
    assert!(
        refused.admission.requirements[0]
            .why
            .as_deref()
            .unwrap()
            .contains("--binary-cache")
    );
    judged.cache = given(Some("file:///mine"), &["mine-1:k"]);
    assert!(gate(&nix, &judged).unwrap().admission.admitted);

    // A flake that says only who signs and which key reads back, and a machine that gives
    // the cache for the run and has the signing key by name: built, signed and recorded.
    *nix.builds.borrow_mut() = Some({
        let mut b = builds(Some("c0ffee"), vec![entry("fresh", false)]);
        if let Some(declared) = b.binary_cache.as_mut() {
            declared.url = None;
        }
        b
    });
    options.cache = crate::binary_cache::CacheOverride {
        url: Some("file:///mine".into()),
        ..signing(&secret)
    };
    let signed = build(&nix, &options).unwrap();
    assert!(signed.report.all_passed(), "{signed:#?}");
    assert_eq!(signed.report.outcomes[0].record.output["binary_cache"], "file:///mine");
    assert!(nix.pushed.borrow().contains(&"/nix/store/fresh".to_owned()));
}

/// A channel's commit is signed by a key the machine's hardware holds: Git made the commit,
/// the hardware's helper signed it, and the signed commit is one Git itself verifies. The
/// signature here is one a Mac's Secure Enclave made for exactly this commit; the helper
/// is stood in for and gives it back.
#[test]
fn a_hardware_key_signs_a_commit_git_verifies() {
    use provable_effect::signing::sign_commit;
    use provable_observation::signed::signed_by;
    let public = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBE7z/UhlMmA3UlSiB8OATVP7QSoy0Ph1bHbO0Vf+lBNBVLJKKGscxMwCFUpC7ZfjlRmeBWdx6nAKtDFYabcOf5Y=";
    let raw_hex = "6cfe194f99e4a78c329fd33896bb852de0e337e52b2a14da76983d7105dc43bc6ea60344ca9376c9fec3351ee328233e86f9675501793559105ecf21309336da";
    let raw: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&raw_hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    // The commit the signature was made for: the same tree, people and time.
    run_in(&repo, "git", &["init", "-q", "-b", "main"]);
    fs::write(repo.join("channel.json"), "{\"fixture\":true}\n").unwrap();
    run_in(&repo, "git", &["add", "channel.json"]);
    let tree = run_in(&repo, "git", &["write-tree"]);
    let made = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["commit-tree", tree.trim(), "-m", "a channel commit"])
        .env("GIT_AUTHOR_NAME", "provable")
        .env("GIT_AUTHOR_EMAIL", "provable@localhost")
        .env("GIT_COMMITTER_NAME", "provable")
        .env("GIT_COMMITTER_EMAIL", "provable@localhost")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .output()
        .unwrap();
    let unsigned = String::from_utf8(made.stdout).unwrap().trim().to_owned();
    assert_eq!(unsigned, "5dd9bfe2e0822d2b6d5fa08a2818af112aec8192");

    // The helper: the key's public key, and the signature it made, for the handle it knows.
    fs::write(dir.path().join("signature"), &raw).unwrap();
    fs::write(dir.path().join("handle"), "opaque").unwrap();
    let helper = dir.path().join("helper");
    fs::write(
        &helper,
        format!(
            "#!/bin/sh\n[ \"$(cat \"$2\")\" = opaque ] || {{ echo 'helper: not a handle' >&2; exit 1; }}\ncase \"$1\" in\n  public) echo '{public}' ;;\n  sign) cat > /dev/null; cat {} ;;\nesac\n",
            dir.path().join("signature").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let held_as = |name: &str| provable_trust::hardware::Key {
        helper: provable_trust::hardware::Helper {
            program: helper.clone(),
        },
        handle: dir.path().join(name),
    };

    let signed = sign_commit(&repo, &unsigned, &held_as("handle")).unwrap();
    assert_ne!(signed, unsigned);
    // Git's own check, with that key as the only one allowed, and with another.
    assert!(signed_by(&repo, &signed, &[public.to_owned()]).unwrap());
    let (_, other) = ssh_key(dir.path(), "other");
    assert!(!signed_by(&repo, &signed, &[other]).unwrap());
    assert!(!signed_by(&repo, &unsigned, &[public.to_owned()]).unwrap());
    // The same commit otherwise: its tree, and its message.
    let show = |commit: &str, format: &str| run_in(&repo, "git", &["log", "-1", &format!("--format={format}"), commit]);
    assert_eq!(show(&signed, "%T %an %at %s"), show(&unsigned, "%T %an %at %s"));
    // A handle the helper does not know is its refusal, kept.
    fs::write(dir.path().join("stray"), "nonsense").unwrap();
    let refused = sign_commit(&repo, &unsigned, &held_as("stray")).unwrap_err();
    assert!(refused.contains("not a handle"), "{refused}");
}

/// Declared authorities: the keys a configuration declares are made on the machine that
/// holds them, where its routes say, and their public keys put in `authorities.lock`; one
/// already there is adopted, one that differs from the lock is said and never re-pinned. The
/// first lock stands as committed; after it, a key new or replaced stands only when a key the
/// parent's lock trusts to endorse (one that asks for its holder) signed for it, the prompt
/// naming what is trusted. A removed key needs nothing. A key held here that is missing or
/// is not the lock's is drift, said by name.
#[test]
fn declared_authorities_are_made_locked_and_endorsed_by_a_key_already_trusted() {
    use crate::authorities::{Declared, Lock, drift, endorse, judge, sync};
    let flake = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let routes_file = keys.path().join("routes.json");
    let routes_of = |names: &[&str]| {
        let authorities: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| {
                (
                    name.to_string(),
                    serde_json::json!({ "domain": "home", "form": "hardware", "source": keys.path().join(format!("{name}.handle")) }),
                )
            })
            .collect();
        fs::write(
            &routes_file,
            serde_json::json!({ "schema": "provable.routes.v1", "helper": helper, "authorities": authorities })
                .to_string(),
        )
        .unwrap();
        provable_trust::Routes::read(&routes_file).unwrap()
    };
    let declare = |holder: &str, presence: bool| Declared {
        holder: holder.into(),
        algorithm: Some("mldsa65".into()),
        presence,
    };
    let mut declared: std::collections::BTreeMap<String, Declared> = [
        ("owner".to_owned(), declare("mac", true)),
        ("approver".to_owned(), declare("mac", true)),
        ("elsewhere".to_owned(), declare("box", true)),
    ]
    .into();
    let routes = routes_of(&["owner", "approver", "deploy"]);
    let whats = |synced: Vec<crate::authorities::Synced>| -> Vec<(String, String)> {
        synced.into_iter().map(|s| (s.authority, s.what)).collect()
    };

    // Keys only, as an activation runs it: the keys are made, and the lock is not written;
    // again, they are here and not in the lock.
    let made = whats(crate::authorities::make_keys(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(
        made,
        [("approver".into(), "made".into()), ("owner".into(), "made".into())]
    );
    assert!(keys.path().join("owner.handle").exists() && !flake.path().join("authorities.lock").exists());
    let again = whats(crate::authorities::make_keys(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(again[0].1, "unlocked");
    fs::remove_file(keys.path().join("owner.handle")).unwrap();
    fs::remove_file(keys.path().join("approver.handle")).unwrap();
    // Made here, where the routes say, and locked; another machine's is not this one's.
    let synced = whats(sync(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(
        synced,
        [("approver".into(), "made".into()), ("owner".into(), "made".into())]
    );
    assert!(provable_trust::hardware::asks_presence(
        &keys.path().join("owner.handle")
    ));
    let first = Lock::read(flake.path()).unwrap();
    assert_eq!(first.authorities.keys().collect::<Vec<_>>(), ["approver", "owner"]);
    assert!(first.authorities["owner"].public.starts_with("mldsa65 "));
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[0].1,
        "unchanged"
    );
    // The first lock stands as committed.
    assert_eq!(judge(&Lock::default(), &first).unwrap(), None);

    // A new key: made and locked, and not trusted until a trusted key endorses it.
    declared.insert("deploy".into(), declare("mac", false));
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[1],
        ("deploy".into(), "made".into())
    );
    let unendorsed = Lock::read(flake.path()).unwrap();
    assert_eq!(
        judge(&first, &unendorsed).unwrap().as_deref(),
        Some("deploy is new or replaced, and nothing endorsed it")
    );
    // A key that does not ask for its holder endorses nothing.
    let refused = endorse(flake.path(), "deploy", "deploy", Some(routes_file.to_str().unwrap())).unwrap_err();
    assert!(refused.contains("may not endorse"), "{refused}");
    endorse(flake.path(), "deploy", "owner", Some(routes_file.to_str().unwrap())).unwrap();
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|l| l == "approve the key deploy, held by the machine mac: what it signs will be trusted"),
        "{said}"
    );
    let endorsed = Lock::read(flake.path()).unwrap();
    assert_eq!(judge(&first, &endorsed).unwrap(), None);
    // The endorsement covers that key: another put in its place does not verify; an
    // endorser the parent does not trust is refused.
    let mut swapped = endorsed.clone();
    swapped.authorities.get_mut("deploy").unwrap().public = first.authorities["owner"].public.clone();
    assert!(judge(&first, &swapped).unwrap().unwrap().contains("does not verify"));
    let mut stranger = endorsed.clone();
    stranger
        .authorities
        .get_mut("deploy")
        .unwrap()
        .endorsement
        .as_mut()
        .unwrap()
        .by = "deploy".into();
    assert!(
        judge(&first, &stranger)
            .unwrap()
            .unwrap()
            .contains("does not trust to endorse")
    );
    // Removing one needs nothing.
    let mut fewer = first.clone();
    fewer.authorities.remove("approver");
    assert_eq!(judge(&first, &fewer).unwrap(), None);

    // Drift: a key here that is missing, or another than the lock's; sync says so and leaves
    // the lock as it is.
    assert_eq!(drift(&endorsed, &routes), Vec::<String>::new());
    fs::remove_file(keys.path().join("approver.handle")).unwrap();
    fs::copy(keys.path().join("deploy.handle"), keys.path().join("owner.handle")).unwrap();
    let drifted = drift(&endorsed, &routes);
    assert_eq!(drifted.len(), 2, "{drifted:?}");
    assert!(drifted[0].starts_with("approver's key, which authorities.lock has, is not here"));
    assert!(drifted[1].starts_with("owner's key here") && drifted[1].contains("is not the one authorities.lock has"));
    declared.remove("approver");
    let refused = sync(flake.path(), &declared, "mac", &routes).unwrap_err();
    assert!(
        refused.contains("owner: the key at") && refused.contains("does not ask"),
        "{refused}"
    );
    fs::copy(keys.path().join("deploy.handle"), keys.path().join("other.handle")).unwrap();
    let (handle, _) = provable_trust::hardware::Helper {
        program: helper.clone(),
    }
    .make_key_asking("mldsa65")
    .unwrap();
    fs::write(keys.path().join("owner.handle"), handle).unwrap();
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[1],
        ("owner".into(), "differs".into())
    );
    assert_eq!(Lock::read(flake.path()).unwrap(), endorsed);
    // Held here, with no route that says where: an error, nothing made.
    declared.insert("unrouted".into(), declare("mac", true));
    let refused = sync(flake.path(), &declared, "mac", &routes).unwrap_err();
    assert!(refused.contains("routes name no route for it"), "{refused}");
}

/// A target that requires its authorities (`requireEndorsed = true`): the gate judges the
/// commit's `authorities.lock` against its parent's, a requirement like a check's. The
/// first lock is admitted as committed; a key added without an endorsement is refused,
/// saying which; endorsed by a key the parent trusted, admitted.
#[test]
fn the_gate_refuses_a_key_no_trusted_key_endorsed() {
    use crate::authorities::{Declared, endorse, sync};
    use crate::gate::gate;
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| git_in(repo.path(), args);
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let helper = post_quantum_helper(keys.path());
    let routes_file = keys.path().join("routes.json");
    let source = |name: &str| keys.path().join(format!("{name}.handle"));
    fs::write(
        &routes_file,
        serde_json::json!({ "schema": "provable.routes.v1", "helper": helper, "authorities": {
            "owner": { "form": "hardware", "source": source("owner") },
            "deploy": { "form": "hardware", "source": source("deploy") },
        } })
        .to_string(),
    )
    .unwrap();
    let routes = provable_trust::Routes::read(&routes_file).unwrap();
    let declare = |presence: bool| Declared {
        holder: "mac".into(),
        algorithm: Some("mldsa65".into()),
        presence,
    };
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    nix.targets.borrow_mut().insert(
        "main".into(),
        provable_judgement::declared::Target {
            checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
            require_endorsed: true,
            ..Default::default()
        },
    );
    let gated = |message: &str| {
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
        let report = gate(&nix, &plain_gate_options(repo.path(), &state)).unwrap();
        let requirement = report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "authorities")
            .cloned()
            .unwrap();
        (report.admission.admitted, requirement.why.unwrap_or_default())
    };
    // The first lock: admitted as committed.
    sync(
        repo.path(),
        &[("owner".to_owned(), declare(true))].into(),
        "mac",
        &routes,
    )
    .unwrap();
    assert_eq!(gated("Trust the owner"), (true, String::new()));
    // A key added that nothing endorsed: refused, saying which.
    let both = [
        ("owner".to_owned(), declare(true)),
        ("deploy".to_owned(), declare(false)),
    ]
    .into();
    sync(repo.path(), &both, "mac", &routes).unwrap();
    assert_eq!(
        gated("Add a deploy key"),
        (false, "deploy is new or replaced, and nothing endorsed it".into())
    );
    // Endorsed by the owner, whom the parent trusted: admitted.
    endorse(repo.path(), "deploy", "owner", Some(routes_file.to_str().unwrap())).unwrap();
    assert_eq!(gated("Endorse the deploy key"), (true, String::new()));
}

/// Root on a machine: a request runs only once a key the machine pins, one that asks for
/// its holder, signed for it: an approval of that request, whose prompt names the command,
/// or a live grant of a declared scope that covers the command and its asker, for at most
/// the machine's limit. A revocation voids what was signed before it. A request for another
/// machine, one that ended or lasts too long, or one that already ran is refused; anything
/// else waits. Real signatures, real commands, run once each and recorded; and the service
/// answers over its socket.
#[test]
fn root_runs_only_what_a_pinned_key_approved_or_granted_by_name() {
    use crate::root::{Answer, Asked, Config, Decision, Request, Service, decide, matches};
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // A person's key, its handle and routes: the owner's asks for them; another does not.
    let person = |name: &str, presence: bool| {
        let (handle, public) = match presence {
            true => made.make_key_asking("mldsa65").unwrap(),
            false => made.make_key_of("mldsa65").unwrap(),
        };
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "root": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (routes.display().to_string(), public)
    };
    let (owner, owner_public) = person("owner", true);
    let (stranger, stranger_public) = person("stranger", true);
    let (careless, careless_public) = person("careless", false);
    // The command run as root: a script of the test's own, which says its words (a NixOS
    // machine has no `/bin/echo`), written `/bin/echo` below for reading.
    let say = keys.path().join("say");
    fs::write(&say, "#!/bin/sh\necho \"$@\"\n").unwrap();
    fs::set_permissions(&say, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let say = say.display().to_string();
    let config = Config {
        machine: "m1".into(),
        approved_by: vec![owner_public, careless_public],
        scopes: [("services".to_owned(), vec![format!("{say} restart *")])].into(),
        grant_limit: 86_400,
    };
    let state = tempfile::tempdir().unwrap();
    let service = Service::new(config.clone(), state.path().into());
    let words = |command: &str| {
        command
            .replace("/bin/echo", &say)
            .split(' ')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let asked = |command: &str, by: &str| Request::new("m1", &words(command), by).unwrap();
    let ran = |answer: Answer| match answer {
        Answer::Ran(ran) => *ran,
        other => panic!("not run: {other:?}"),
    };

    // Asked: it waits, and is pending.
    let restart = asked("/bin/echo restart web", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(restart.clone())),
        Answer::Waiting(restart.id.clone())
    );
    assert_eq!(service.answer(Asked::Pending), Answer::Pending(vec![restart.clone()]));
    // Approved by a key the machine does not pin: refused, and still waiting.
    let theirs = crate::root::approval(&restart, "root", Some(&stranger)).unwrap();
    assert!(matches!(service.answer(Asked::Approve(theirs)), Answer::Refused(why) if why.contains("pins")));
    assert!(!stranger_public.is_empty());
    // A pinned key that does not ask for its holder signs nothing for root.
    let refused = crate::root::approval(&restart, "root", Some(&careless)).unwrap_err();
    assert!(refused.contains("does not ask for its holder's presence"), "{refused}");
    // Approved by the owner, whose prompt named the command: it runs, once, recorded.
    let approved = crate::root::approval(&restart, "root", Some(&owner)).unwrap();
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line == format!("run `{say} restart web` as root on m1 (asked by agent-1)")),
        "{said}"
    );
    let first = ran(service.answer(Asked::Approve(approved.clone())));
    assert_eq!(
        (first.exit_code, first.tail.clone(), first.authorized_by.as_str()),
        (Some(0), vec!["restart web".to_owned()], "approval")
    );
    // Asked again, or its approval sent again: what it came to, not a second run.
    assert_eq!(ran(service.answer(Asked::Status(restart.id.clone()))), first);
    assert_eq!(ran(service.answer(Asked::Ask(restart.clone()))), first);
    assert_eq!(ran(service.answer(Asked::Approve(approved))), first);
    assert_eq!(service.answer(Asked::Pending), Answer::Pending(vec![]));

    // A grant of the services scope to agent-1 for an hour: its requests in scope run
    // without a prompt each; another asker's, or a command outside the scope, wait.
    let declared = match service.answer(Asked::Declared) {
        Answer::Declared(declared) => declared,
        other => panic!("{other:?}"),
    };
    let granted = crate::root::grant(&declared, "services", Some("agent-1"), 3600, "root", Some(&owner)).unwrap();
    assert!(matches!(service.answer(Asked::Grant(granted)), Answer::Granted(_)));
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line == format!("let agent-1 run as root on m1 for 1 hours: {say} restart *")),
        "{said}"
    );
    let db = ran(service.answer(Asked::Ask(asked("/bin/echo restart db", "agent-1"))));
    assert!(db.authorized_by.starts_with("grant grants/"), "{db:?}");
    let other = asked("/bin/echo restart db", "agent-2");
    assert_eq!(
        service.answer(Asked::Ask(other.clone())),
        Answer::Waiting(other.id.clone())
    );
    let outside = asked("/bin/echo remove db", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(outside.clone())),
        Answer::Waiting(outside.id.clone())
    );
    // A grant longer than the machine's limit, or of a scope it does not declare, is not made.
    assert!(crate::root::grant(&declared, "services", None, 86_401, "root", Some(&owner)).is_err());
    assert!(crate::root::grant(&declared, "anything", None, 60, "root", Some(&owner)).is_err());

    // A revocation that cannot be read, as one in a later form, may void the grant: nothing
    // runs by it, and why is said.
    let unread = state.path().join("revocations/1.json");
    fs::create_dir_all(unread.parent().unwrap()).unwrap();
    fs::write(&unread, "{\"schema\":\"provable.root_revocation.v2\"}").unwrap();
    let queue = asked("/bin/echo restart queue", "agent-1");
    assert!(
        matches!(service.answer(Asked::Ask(queue)), Answer::Refused(why) if why.contains("a revocation cannot be read") && why.contains("revocations/1.json"))
    );
    fs::remove_file(&unread).unwrap();
    ran(service.answer(Asked::Ask(asked("/bin/echo restart queue", "agent-1"))));

    // Revoked: what was signed before authorizes nothing.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let revoked = crate::root::revocation("m1", "root", Some(&owner)).unwrap();
    assert!(matches!(service.answer(Asked::Revoke(revoked)), Answer::Revoked(_)));
    let after = asked("/bin/echo restart cache", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(after.clone())),
        Answer::Waiting(after.id.clone())
    );

    // Refused outright: another machine's, one that ended, one that lasts too long.
    let elsewhere = Request::new("m2", &words("/bin/echo hi"), "agent-1").unwrap();
    assert!(matches!(service.answer(Asked::Ask(elsewhere)), Answer::Refused(why) if why.contains("not m1")));
    let mut ended = asked("/bin/echo hi", "agent-1");
    ended.issued -= 1000;
    ended.expires -= 1000;
    assert!(
        matches!(decide(&config, state.path(), &ended, ended.expires + 1), Decision::Refused(why) if why.contains("ended"))
    );
    let mut long = asked("/bin/echo hi", "agent-1");
    long.expires += 1;
    assert!(
        matches!(decide(&config, state.path(), &long, long.issued), Decision::Refused(why) if why.contains("at most"))
    );

    // The patterns: `*` one word, a last `**` any number, every other word itself.
    let command = words("systemctl restart web");
    assert!(matches("systemctl restart *", &command) && matches("systemctl **", &command));
    assert!(!matches("systemctl *", &command) && !matches("systemctl stop *", &command));
    assert!(matches("systemctl restart web **", &command));

    // Over its socket: one message, one answer. A socket's path is short (about a hundred
    // bytes), and a check's folders are deep, so it is named from the state folder: this test
    // runs in a process of its own.
    std::env::set_current_dir(state.path()).unwrap();
    let socket = PathBuf::from("root.sock");
    let serving = std::sync::Arc::new(Service::new(config.clone(), state.path().into()));
    {
        let socket = socket.clone();
        std::thread::spawn(move || crate::root::serve(serving, &socket));
    }
    let mut answered = None;
    for _ in 0..100 {
        if let Ok(answer) = crate::root::ask(&socket, &Asked::Declared) {
            answered = Some(answer);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(answered, Some(Answer::Declared(config)));
}

/// The requests for root that wait on another machine are left where this machine's status
/// reads them (status asks no machine): each not yet ended is said, with what approves it,
/// and wants a person; one that ended, or was approved from here, is not said.
#[test]
fn status_says_the_requests_for_root_that_wait_for_this_machines_approval() {
    use crate::root::{Request, forget_pending, pending_seen, publish_pending};
    let cache = tempfile::tempdir().unwrap();
    let words = |command: &str| command.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let waits = Request::new("box", &words("systemctl restart web"), "agent-1").unwrap();
    let mut ended = Request::new("box", &words("systemctl restart db"), "agent-2").unwrap();
    ended.issued -= 1000;
    ended.expires -= 1000;
    let now = (waits.issued * 1000) as i64;
    let status = || crate::status::status_of(&[], Some(cache.path()), None, None, now);
    assert_eq!(status().level, crate::status::Level::Ok);

    // Nothing waits and nothing was left: nothing changed. Then something does; asked
    // again with the same answer, nothing is written and nothing changed.
    assert!(!publish_pending(cache.path(), "box", &[]).unwrap());
    let both = [ended.clone(), waits.clone()];
    assert!(publish_pending(cache.path(), "box", &both).unwrap());
    assert!(!publish_pending(cache.path(), "box", &both).unwrap());
    assert_eq!(
        pending_seen(cache.path(), waits.issued),
        [("box".to_owned(), waits.clone())]
    );
    let seen = status();
    assert_eq!(seen.level, crate::status::Level::Attention);
    assert_eq!(seen.machine.root_pending.len(), 1);
    let pending = &seen.machine.root_pending[0];
    assert_eq!(
        (
            pending.host.as_str(),
            pending.command.as_str(),
            pending.asked_by.as_str()
        ),
        ("box", "systemctl restart web", "agent-1")
    );
    assert_eq!(pending.approve, format!("provable root approve box {}", waits.id));
    assert_eq!(seen.reasons[0].kind, crate::status::Kind::RootPending);
    assert!(
        seen.reasons[0]
            .text
            .starts_with("machine: root on box: `systemctl restart web`, asked by agent-1")
    );
    assert!(
        crate::status::said(&seen)
            .iter()
            .any(|line| line.starts_with("attention: root on box: `systemctl restart web`")),
    );
    // Past its end, it is no longer said; approved from here, it is taken out at once.
    let later = crate::status::status_of(&[], Some(cache.path()), None, None, (waits.expires as i64 + 1) * 1000);
    assert_eq!(later.level, crate::status::Level::Ok);
    assert!(forget_pending(cache.path(), "box", &waits.id));
    assert!(!forget_pending(cache.path(), "box", &waits.id));
    assert_eq!(status().level, crate::status::Level::Ok);
    // A host's name that could not name a file is refused.
    assert!(publish_pending(cache.path(), "../box", &[]).is_err());
}
