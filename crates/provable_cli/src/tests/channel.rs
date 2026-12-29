//! The signed record of what a target admitted (`crate::channel`).

use super::*;

/// A target's channel offers the outputs of a check it requires. The gate publishes an
/// admitted commit to a ref that is no branch, forward only; holds what the channel names
/// now and named before; and deletes what it no longer holds.
#[test]
fn an_admitted_commit_moves_the_targets_channel_forward() {
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_observation::channel::{Channel, Offer};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two", "three"]);
    // A commit beside the others, which none of them is after.
    run_in(repo.path(), "git", &["checkout", "-q", "-b", "side", &ids[0]]);
    let side = commits_more(repo.path(), "aside");
    run_in(repo.path(), "git", &["checkout", "-q", "main"]);

    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    // Each version of the check makes other outputs.
    let release = |version: &str| Spec {
        outputs: Some("OUT".into()),
        command: vec![
            acts(store.path(), "release", &["write $OUT/app.txt $1"]),
            version.into(),
        ],
        ..spec("release", "unused", &src)
    };
    let plain = acts(store.path(), "plain", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("plain", &plain, &src), release("v1")]);
    let target = |offers: &[(&str, &str)]| provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["release".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            offers
                .iter()
                .map(|(name, check)| {
                    (
                        name.to_string(),
                        provable_judgement::declared::Offered::Check(check.to_string()),
                    )
                })
                .collect(),
        )]
        .into(),
        ..Default::default()
    };
    nix.targets
        .borrow_mut()
        .insert("main".into(), target(&[("app", "release")]));
    let checked = Options {
        flake: repo.path().into(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let gated = |commit: &str| {
        gate(
            &nix,
            &GateOptions {
                commit: Some(commit.into()),
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let named = || -> Channel {
        let json = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:channel.json"]);
        Channel::decode(json.as_bytes()).unwrap()
    };
    let links = || -> Vec<(String, PathBuf)> {
        let root = fs::read_dir(cache.path().join("roots"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name().unwrap().to_str().unwrap().starts_with("channel-main-"))
            .unwrap();
        let mut links: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter_map(|p| Some((p.file_name()?.to_str()?.to_owned(), fs::read_link(&p).ok()?)))
            .collect();
        links.sort();
        links
    };
    // What the channel let go, and whether the store deleted it.
    let let_go = || -> Vec<(String, Option<bool>)> {
        crate::roots::releases(cache.path())
            .into_iter()
            .filter(|release| release.why == "channel")
            .filter_map(|release| Some((release.path?, release.deleted)))
            .collect()
    };

    // No pass yet: the offer is not met, the commit not admitted, nothing published.
    let report = gated(&ids[0]);
    assert!(!report.admission.admitted && report.channel.is_none());
    let offer = report
        .admission
        .requirements
        .iter()
        .find(|r| r.kind == "channel")
        .unwrap();
    assert!(offer.why.as_ref().unwrap().contains("has no pass"), "{offer:?}");

    // Passed and admitted: the ref names the commit and the exact outputs.
    assert!(check(&nix, &checked).unwrap().all_passed());
    let report = gated(&ids[0]);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let Some(Ok(Published::Moved {
        reference,
        before: None,
        ..
    })) = &report.channel
    else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(reference, "refs/provable/channel/main");
    assert!(let_go().is_empty());
    let first = named();
    assert_eq!(
        (first.target.as_str(), first.commit.as_str()),
        ("main", ids[0].as_str())
    );
    let v1 = first.systems["test-system"].offers["app"].clone();
    let Offer::Check {
        check: of,
        nar_hash,
        pass,
        ..
    } = &v1
    else {
        panic!("{v1:?}")
    };
    assert_eq!(of, "release");
    assert_eq!(
        fs::read_to_string(Path::new(v1.path()).join("app.txt")).unwrap(),
        "v1\n"
    );
    assert!(nar_hash.starts_with("sha256-") && pass.starts_with("passes/"));
    let flake = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:flake.nix"]);
    assert_eq!(flake, provable_effect::channel::FLAKE);
    // No branch: only a ref of provable's own.
    assert_eq!(run_in(repo.path(), "git", &["branch", "--list", "*channel*"]), "");
    assert_eq!(
        links(),
        [("current-test-system-app".to_owned(), PathBuf::from(&v1.path()))]
    );
    // The same commit again changes nothing.
    assert!(matches!(gated(&ids[0]).channel, Some(Ok(Published::Unchanged { .. }))));

    // A later commit with other outputs: the channel moves, and holds the ones before too.
    // The check's own root let v1 go, but the channel holds it, so it is not deleted.
    *nix.specs.borrow_mut() = vec![spec("plain", &plain, &src), release("v2")];
    let again = check(&nix, &checked).unwrap();
    assert!(again.all_passed(), "{:#?}", again.outcomes);
    assert!(matches!(
        gated(&ids[1]).channel,
        Some(Ok(Published::Moved { before: Some(_), .. }))
    ));
    let v2 = named().systems["test-system"].offers["app"].clone();
    assert_eq!(
        fs::read_to_string(Path::new(&v2.path()).join("app.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        links(),
        [
            ("current-test-system-app".to_owned(), PathBuf::from(&v2.path())),
            ("previous-test-system-app".to_owned(), PathBuf::from(&v1.path())),
        ]
    );
    assert!(Path::new(&v1.path()).exists());
    // They are a check's outputs, which no binary cache is given: the channel needs nothing
    // kept there, and a gate asks for no cache and says nothing of one.
    let (_, held) = provable_observation::channel::held(repo.path(), "main")
        .unwrap()
        .unwrap();
    assert_eq!(held, Vec::<String>::new());
    let report = gated(&ids[1]);
    assert_eq!((report.holds, report.holds_unrecorded), (None, None));
    assert_eq!(crate::holds::newest(state.path(), "main", &ids[1]), None);

    // A commit the channel's is not an ancestor of, and an earlier one: it stays.
    for behind in [&side, &ids[0]] {
        let report = gated(behind);
        assert!(report.admission.admitted);
        assert!(matches!(&report.channel, Some(Ok(Published::NotAfter { names, .. })) if *names == ids[1]));
    }
    assert_eq!(named().commit, ids[1]);

    // Once more forward: what the channel named two moves ago is let go and deleted.
    *nix.specs.borrow_mut() = vec![spec("plain", &plain, &src), release("v3")];
    assert!(check(&nix, &checked).unwrap().all_passed());
    let report = gated(&ids[2]);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{:#?}",
        report.channel
    );
    assert_eq!(let_go(), [(v1.path().clone(), Some(true))]);
    assert!(!Path::new(&v1.path()).exists() && Path::new(&v2.path()).exists());
    // The channel's history is its commits: one for each move.
    let log = run_in(
        repo.path(),
        "git",
        &["log", "--format=%s", "refs/provable/channel/main"],
    );
    assert_eq!(log.lines().count(), 3, "{log}");

    // An offer of a check the target does not require, or one without outputs, is not met.
    nix.targets
        .borrow_mut()
        .insert("main".into(), target(&[("app", "plain")]));
    let report = gated(&ids[2]);
    assert!(!report.admission.admitted && report.channel.is_none());
    let offer = report
        .admission
        .requirements
        .iter()
        .find(|r| r.kind == "channel")
        .unwrap();
    assert!(offer.why.as_ref().unwrap().contains("does not require"), "{offer:?}");
}

/// A channel may also offer a build entry the target requires: its output `out`, as the
/// commit evaluates it, once the binary cache holds it and it is in this machine's store.
#[test]
fn a_channel_offers_a_build_entry_the_target_requires() {
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Offered, Target};
    use provable_observation::channel::{Offer, current};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out.clone())].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool, entry("other", false)]));
    let target = |required: &str, offered: &str| Target {
        builds: [("test-system".to_owned(), vec![required.to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [(
                "tool".to_owned(),
                Offered::Build {
                    build: offered.to_owned(),
                },
            )]
            .into(),
        )]
        .into(),
        ..Default::default()
    };
    let gated = |required: &str, offered: &str| {
        nix.targets
            .borrow_mut()
            .insert("main".into(), target(required, offered));
        gate(
            &nix,
            &GateOptions {
                commit: Some(ids[0].clone()),
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let refused = |report: &crate::gate::GateReport| {
        assert!(!report.admission.admitted && report.channel.is_none(), "{report:#?}");
        let offer = report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "channel")
            .unwrap();
        offer.why.clone().unwrap()
    };

    // Not in the binary cache: the offer is not met, for the build's own reason.
    let why = refused(&gated("tool", "tool"));
    assert!(
        why.contains("not held") && why.contains("provable prove --builds"),
        "{why}"
    );
    // In the cache but not in this machine's store, which is what the channel's flake names.
    nix.cached.borrow_mut().insert(out.clone());
    let why = refused(&gated("tool", "tool"));
    assert!(why.contains("nix copy --from file:///cache"), "{why}");
    // An entry the target does not require, and one the flake does not declare.
    fs::create_dir(&out).unwrap();
    let why = refused(&gated("tool", "other"));
    assert!(why.contains("does not require"), "{why}");
    let why = refused(&gated("absent", "absent"));
    assert!(why.contains("no build entry \"absent\""), "{why}");

    // Held and here: admitted, and the channel names the entry's output and holds it.
    let report = gated("tool", "tool");
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{report:#?}"
    );
    let kinds: Vec<_> = report.admission.requirements.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["channel", "build"]);
    let (_, named) = current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(
        named.systems["test-system"].offers["tool"],
        Offer::Build {
            build: "tool".into(),
            path: out.clone(),
            drv: "/nix/store/tool.drv".into(),
            // Where this gate read the cache is this machine's own word for it, and no
            // part of what is published: a machine that follows says where it fetches from.
            binary_cache: String::new(),
            // What the path holds, from this machine's own store, for what fetches it to
            // compare with.
            nar_hash: nix.nar_hash(&out).unwrap(),
        }
    );
    let json = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:channel.json"]);
    let record: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(record["schema"], "provable.channel.v5");
    assert_eq!(record["systems"]["test-system"]["offers"]["tool"]["of"], "build");
    assert!(
        !json.contains("file:///cache") && !json.contains("binary_cache"),
        "{json}"
    );
    // The record names what the path holds.
    let hash = record["systems"]["test-system"]["offers"]["tool"]["nar_hash"]
        .as_str()
        .unwrap();
    assert!(hash.starts_with("sha256-"), "{json}");
    assert!(
        nix.links
            .borrow()
            .iter()
            .any(|link| link.ends_with("current-test-system-tool") && fs::read_link(link).unwrap() == Path::new(&out))
    );
    // A build is fetched from the binary cache, so the channel needs it kept there. The gate
    // could not write to that cache, says so, and records it beside the admission, where a
    // reader of the change finds it.
    let (at, held) = provable_observation::channel::held(repo.path(), "main")
        .unwrap()
        .unwrap();
    assert_eq!(held, std::slice::from_ref(&out));
    let not_said = report.holds.clone().unwrap();
    assert!(not_said.object.is_none() && not_said.why.is_some(), "{not_said:?}");
    assert_eq!(report.holds_unrecorded, None);
    assert_eq!(crate::holds::newest(state.path(), "main", &ids[0]), Some(not_said));
    // Written to a cache, it says the channel's commit and that path, under the repository
    // and target.
    let folder = tempfile::tempdir().unwrap();
    let objects = crate::objects::Objects::Folder(folder.path().into());
    let (name, holds) = crate::holds::write(repo.path(), "git+https://example.invalid/app", "main", &objects, None)
        .unwrap()
        .unwrap();
    let said = crate::holds::HoldsSaid::of("main", &ids[0], Ok((objects.named(&name), holds))).said();
    assert!(said.contains("(1 path)") && said.contains(&name), "{said}");
    assert_eq!(name, crate::holds::object("git+https://example.invalid/app", "main"));
    let written: crate::holds::Holds = serde_json::from_slice(&objects.get(&name, None).unwrap().unwrap()).unwrap();
    assert_eq!(
        (written.at, written.paths, written.target),
        (at, held, "main".to_owned())
    );
    assert!(nix.built.borrow().is_empty(), "the gate builds nothing");
}

/// A file is written beside its place and given its name once whole. A reader of a folder of
/// objects may look between the two, or after a writer was killed there: it is told of the
/// objects, and never of the file being written.
#[test]
fn an_object_being_written_is_not_listed() {
    let folder = tempfile::tempdir().unwrap();
    let objects = crate::objects::Objects::Folder(folder.path().into());
    assert!(objects.put("holds/one.json", b"{}", None).unwrap());
    fs::write(folder.path().join("holds/.two.json.7.0.tmp"), b"{\"ha").unwrap();
    assert_eq!(objects.list("holds", None).unwrap(), ["holds/one.json"]);
    let listed = objects.listed("holds", None).unwrap();
    let names: Vec<&str> = listed.iter().map(|object| object.name.as_str()).collect();
    assert_eq!(names, ["holds/one.json"]);
    // No such folder holds nothing.
    assert_eq!(objects.list("none", None).unwrap(), Vec::<String>::new());
    assert_eq!(objects.listed("none", None).unwrap(), vec![]);
}

/// A build entry for a system this machine is not is offered on the binary cache's word
/// alone: its output is not in this store, and nothing here holds it.
#[test]
fn a_channel_offers_another_systems_build_entry_from_the_cache() {
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Offered, Target};
    use provable_observation::channel::{Offer, current};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    // Never made here: only the cache has it.
    let out = store.path().join("tool-out").display().to_string();
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out.clone())].into(),
        ..entry("tool", false)
    };
    let mut declared = builds(Some(&ids[0]), vec![tool]);
    // Pushed to at one URL, read by followers at another: the record names the second.
    declared.binary_cache.as_mut().unwrap().substituter = Some("http://cache.example/nix".into());
    *nix.builds.borrow_mut() = Some(declared);
    let offered = Offered::Build { build: "tool".into() };
    let target = Target {
        builds: [("other-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [("other-system".to_owned(), [("tool".to_owned(), offered)].into())].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(
            &nix,
            &GateOptions {
                commit: Some(ids[0].clone()),
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    // The cache lacks it: refused, as a build of this system would be.
    let report = gated();
    assert!(!report.admission.admitted && report.channel.is_none(), "{report:#?}");

    nix.cached.borrow_mut().insert(out.clone());
    let report = gated();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{report:#?}"
    );
    let (_, named) = current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(named.systems["other-system"].offers["tool"].path(), &out);
    // What it holds, as the cache records it, since this machine has not got it.
    let name = out.rsplit('/').next().unwrap();
    assert_eq!(
        named.systems["other-system"].offers["tool"].nar_hash(),
        format!("sha256-of-{name}")
    );
    assert!(matches!(
        &named.systems["other-system"].offers["tool"],
        Offer::Build { binary_cache, .. } if binary_cache == "http://cache.example/nix"
    ));
    assert!(!Path::new(&out).exists());
    assert!(nix.links.borrow().is_empty(), "{:?}", nix.links.borrow());
    assert!(nix.built.borrow().is_empty() && nix.realised.borrow().is_empty());
}

/// A target may name a Git remote for its channel. The gate pushes the channel's ref there
/// before it moves the repository's own, so what is woken by this ref finds the commit
/// there; a push that fails leaves the channel where it was, and the same gate again
/// pushes again.
#[test]
fn the_gate_pushes_the_channel_to_its_remote_before_moving_it() {
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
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
    let target = Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        channel_remote: Some(remote.display().to_string()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(
            &nix,
            &GateOptions {
                commit: Some(ids[0].clone()),
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let named = |repository: &Path| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/channel/main"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };

    // No such remote: admitted, but the channel is not published, here either.
    let report = gated();
    assert!(report.admission.admitted);
    let Some(Err(why)) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert!(
        why.contains("could not be pushed to") && why.contains("remote.git"),
        "{why}"
    );
    assert_eq!(named(repo.path()), "");

    // The remote is there: pushed, then moved, and both name the same commit.
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let report = gated();
    let Some(Ok(Published::Moved { at, pushed, .. })) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(pushed.as_deref(), Some(remote.to_str().unwrap()));
    assert_eq!((named(repo.path()), named(&remote)), (at.clone(), at.clone()));
    // No branch reached the remote, and nothing but the channel's own commits.
    assert_eq!(
        run_in(&remote, "git", &["for-each-ref", "--format=%(refname)"]).trim(),
        "refs/provable/channel/main"
    );

    // A remote that lost the ref gets it again from the same gate.
    run_in(&remote, "git", &["update-ref", "-d", "refs/provable/channel/main"]);
    let report = gated();
    assert!(
        matches!(&report.channel, Some(Ok(Published::Unchanged { pushed: Some(_), .. }))),
        "{:#?}",
        report.channel
    );
    assert_eq!(named(&remote), *at);

    // Another machine that gates moved the channel on the remote since this checkout
    // looked: the gate takes what the remote names before it publishes, where publishing on
    // top of what it last saw would be refused. Nobody fetches by hand.
    let tree = run_in(repo.path(), "git", &["rev-parse", &format!("{at}^{{tree}}")]);
    let theirs = run_in(
        repo.path(),
        "git",
        &[
            "-c",
            "user.name=other",
            "-c",
            "user.email=other@example.invalid",
            "commit-tree",
            tree.trim(),
            "-p",
            at,
            "-m",
            "moved by another machine",
        ],
    );
    let theirs = theirs.trim();
    run_in(
        repo.path(),
        "git",
        &[
            "push",
            "--quiet",
            remote.to_str().unwrap(),
            &format!("{theirs}:refs/provable/channel/main"),
        ],
    );
    assert_eq!((named(repo.path()), named(&remote)), (at.clone(), theirs.to_owned()));
    let report = gated();
    assert!(
        matches!(&report.channel, Some(Ok(Published::Unchanged { pushed: Some(_), .. }))),
        "{:#?}",
        report.channel
    );
    assert_eq!(
        (named(repo.path()), named(&remote)),
        (theirs.to_owned(), theirs.to_owned())
    );

    // A target that says where an admitted commit lands: once the channel names the commit,
    // it is pushed to that branch of that remote, by the gate, and the report says so. A
    // branch that cannot be pushed is said, and the gate's answer is then no success.
    let landing = |branch: &str| {
        let mut targets = nix.targets.borrow_mut();
        let declared = targets.get_mut("main").unwrap();
        declared.land = Some(provable_judgement::declared::Land {
            remote: remote.display().to_string(),
            branch: branch.into(),
        });
    };
    landing("main");
    let report = gated();
    assert_eq!(
        report.landed,
        Some(Ok(format!("refs/heads/main of {}", remote.display())))
    );
    assert_eq!(run_in(&remote, "git", &["rev-parse", "refs/heads/main"]).trim(), ids[0]);
    landing("not a branch name");
    let report = gated();
    let Some(Err(why)) = &report.landed else {
        panic!("{:#?}", report.landed)
    };
    assert!(why.contains("could not be pushed"), "{why}");
}

/// The channel and the branch a commit lands on move together, or neither does. Someone
/// pushes to the branch while a commit is being proven: the channel once moved to that
/// commit, the push of the branch was then refused, and no later commit of the branch was
/// after what the channel named, so it could never move again. The branch is a take's, which
/// pushes it itself (`gate::Caller`), or the target's own (`land`).
#[test]
fn a_channel_moves_with_its_branch_or_not_at_all() {
    use crate::gate::{Caller, GateOptions, gate_for};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Land, Offered, Target};
    for by_a_take in [true, false] {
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
        // By name for the branch and by its URL for the channel: one remote.
        git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&["push", "-q", "origin", "main"]);
        // The commit being admitted, and the one someone pushed meanwhile.
        let taken = commits_more(repo.path(), "taken");
        git(&["reset", "-q", "--hard", &one]);
        let theirs = commits_more(repo.path(), "theirs");
        let merged = {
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
                &taken,
            ]);
            git(&["rev-parse", "HEAD"])
        };
        let onto = Land {
            remote: "origin".into(),
            branch: "main".into(),
        };

        let nix = FakeNix::new(store.path(), vec![]);
        let out = store.path().join("tool-out").display().to_string();
        fs::create_dir(&out).unwrap();
        nix.cached.borrow_mut().insert(out.clone());
        let tool = provable_judgement::declared::Entry {
            outputs: [("out".to_owned(), out)].into(),
            ..entry("tool", false)
        };
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_remote: Some(remote.display().to_string()),
            land: (!by_a_take).then(|| onto.clone()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        let gated = |commit: &str| {
            *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
            let report = gate_for(
                &nix,
                &GateOptions {
                    commit: Some(commit.into()),
                    cache_root: cache.path().into(),
                    ..plain_gate_options(repo.path(), state.path())
                },
                Caller {
                    onto: by_a_take.then_some(&onto),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(report.admission.admitted, "{:#?}", report.admission);
            report
        };
        let there = |reference: &str| {
            let listed = run_in(repo.path(), "git", &["ls-remote", remote.to_str().unwrap(), reference]);
            listed.split_whitespace().next().map(str::to_owned)
        };
        let channel = || there("refs/provable/channel/main");
        let branch = || there("refs/heads/main").unwrap();

        // The branch moved to where the commit is not after it: neither moves, and why is said.
        git(&["push", "-q", "origin", &format!("{theirs}:refs/heads/main")]);
        let report = gated(&taken);
        let Some(Err(why)) = &report.channel else {
            panic!("{:#?}", report.channel)
        };
        assert!(
            why.contains(&format!("has moved to {theirs}")) && why.contains("the channel is left where it is"),
            "{why}"
        );
        assert_eq!((channel(), branch()), (None, theirs.clone()));
        assert_eq!(report.landed, None);

        // The branch refuses the push itself, as when it moves after it was asked: neither.
        let hook = remote.join("hooks/update");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\ntest \"$1\" != refs/heads/main\n").unwrap();
        fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let report = gated(&merged);
        assert!(
            matches!(&report.channel, Some(Err(why)) if why.contains("together")),
            "{:#?}",
            report.channel
        );
        assert_eq!((channel(), branch()), (None, theirs.clone()));
        fs::remove_file(&hook).unwrap();

        // On the branch's line: both move.
        let report = gated(&merged);
        let Some(Ok(Published::Moved { at, .. })) = &report.channel else {
            panic!("{:#?}", report.channel)
        };
        assert_eq!((channel(), branch()), (Some(at.clone()), merged.clone()));

        // One the branch has already: the channel stays, and the branch does not go back.
        let report = gated(&taken);
        assert!(matches!(&report.channel, Some(Ok(Published::NotAfter { .. }))));
        // Whoever records how it ended has the reason, and not only that there is one.
        assert_eq!(
            report.unpublished(),
            Some(format!(
                "refs/provable/channel/main names {merged}, which this commit is not after"
            ))
        );
        assert_eq!((channel(), branch()), (Some(at.clone()), merged.clone()));
        assert!(matches!(&report.landed, Some(Err(why)) if why.contains("could not follow")));
    }
}

/// A machine signs for every project with one pair of keys, so a good signature does not
/// say whose a record is: the record does. Whoever follows a project names it, and refuses
/// what the same key signed for another project, or signed naming none: a channel read for
/// the first time, a request to prove, and what another machine says of its part of a commit
/// both projects have. A project whose flake declares no name asks no machine to prove for
/// it, since none could tell whose the request is.
#[test]
fn what_a_machine_signs_for_one_project_is_not_taken_for_anothers() {
    use crate::shared::{Place, answer, working};
    use provable_effect::channel::Published;
    use provable_effect::refs::Publication;
    use provable_effect::request::ask;
    use provable_observation::channel::{Channel, Offer, System};
    use provable_observation::request::requested;
    use provable_trust::hardware::{Helper, Key};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let (key, public) = ssh_key(keys.path(), "machine");
    let pinned = [public.clone()];
    let path = store.path().join("tool").display().to_string();
    fs::create_dir(&path).unwrap();

    // Two projects and one that declares no name, each with its repository, and each with a
    // channel of one commit and what became of asking for it, all signed by the machine's
    // one key.
    let of = |project: Option<&str>| {
        let repo = tempfile::tempdir().unwrap();
        let remote = repo.path().join("remote.git");
        let commit = commits(repo.path(), &["one"]).remove(0);
        run_in(repo.path(), "git", &["init", "-q", "--bare", "remote.git"]);
        let to = Publication {
            project,
            remote: Some(remote.to_str().unwrap()),
            key: Some(&key),
            keys: &pinned,
            ..Default::default()
        };
        let channel = Channel {
            project: project.map(str::to_owned),
            target: "main".into(),
            commit: commit.clone(),
            source: None,
            systems: [(
                "test-system".to_owned(),
                System {
                    offers: [(
                        "tool".to_owned(),
                        Offer::Build {
                            build: "tool".into(),
                            path: path.clone(),
                            drv: format!("{path}.drv"),
                            binary_cache: String::new(),
                            nar_hash: "sha256-tool".into(),
                        },
                    )]
                    .into(),
                },
            )]
            .into(),
        };
        let published = publish(&nix, repo.path(), cache.path(), &channel, "main at one", &to).unwrap();
        assert!(matches!(published, Published::Moved { .. }), "{published:?}");
        let asked = ask(repo.path(), "main", &commit, &[], &[], &to);
        (repo, remote, commit, asked)
    };
    let app = of(Some("app"));
    let other = of(Some("other"));
    let unnamed = of(None);
    let refused = unnamed.3.as_ref().unwrap_err();
    assert!(refused.contains("declares no provable.project"), "{refused}");

    // A deployment that has followed nothing yet, which nothing but the name protects.
    let follow = |remote: &Path, project: &str| {
        let fresh = tempfile::tempdir().unwrap();
        crate::offered::read(
            fresh.path(),
            &crate::offered::From {
                url: remote.display().to_string(),
                project: project.to_owned(),
                target: "main".into(),
                offer: "tool".into(),
                system: "test-system".into(),
                signed_by: pinned.to_vec(),
            },
        )
        .map(|offered| offered.unwrap().commit)
    };
    assert_eq!(follow(&app.1, "app").unwrap(), app.2);
    assert_eq!(follow(&other.1, "other").unwrap(), other.2);
    let refused = follow(&other.1, "app").unwrap_err();
    assert!(
        refused.contains("is of the project \"other\" and not of \"app\""),
        "{refused}"
    );
    let refused = follow(&unnamed.1, "app").unwrap_err();
    assert!(refused.contains("names no project"), "{refused}");

    // A machine that proves when asked.
    let asked = |(repo, _, _, at): &(tempfile::TempDir, PathBuf, String, Result<String, String>), project: &str| {
        requested(repo.path(), project, "main", at.as_ref().unwrap(), &pinned)
    };
    assert_eq!(asked(&app, "app").unwrap(), app.2);
    assert_eq!(asked(&other, "other").unwrap(), other.2);
    assert!(asked(&other, "app").unwrap_err().contains("is of the project"));

    // A machine's word of its part of a commit that two projects have (one began as a copy
    // of the other), beside the builds they share.
    let helper = post_quantum_helper(keys.path());
    let made: serde_json::Value =
        serde_json::from_str(&run_in(keys.path(), helper.to_str().unwrap(), &["make-key", "mldsa65"])).unwrap();
    let handle = keys.path().join("machine.handle");
    fs::write(&handle, made["handle"].as_str().unwrap()).unwrap();
    let signer = Key {
        helper: Helper { program: helper },
        handle,
    };
    let shared = tempfile::tempdir().unwrap();
    let place = |project: Option<&str>| {
        let url = format!("file://{}", shared.path().display());
        Place {
            objects: crate::objects::Objects::of(&url).unwrap(),
            url,
            reads: None,
            keys: vec![made["public"].as_str().unwrap().to_owned()],
            project: project.map(str::to_owned),
        }
    };
    let part = ("main", app.2.as_str(), "test-system");
    assert!(working(&place(Some("other")), None, &signer, part, "then".into()).unwrap());
    assert!(answer(&place(Some("other")), None, &signer, part, "then".into(), vec![]).unwrap());
    let answers = |project: Option<&str>| place(project).answers(part.0, part.1, part.2);
    let taken = |project: Option<&str>| place(project).working(part.0, part.1, part.2, 1);
    assert_eq!(answers(Some("other")).unwrap().len(), 1);
    assert!(taken(Some("other")).unwrap().is_some());
    assert!(
        answers(Some("app"))
            .unwrap_err()
            .contains("is of the project \"other\"")
    );
    assert!(taken(Some("app")).unwrap_err().contains("is of the project \"other\""));
    // And its name is signed: the same words with another project's name are not its word.
    let object = shared
        .path()
        .join(format!("provable/answers/main/{}/test-system.json", app.2));
    let said = fs::read_to_string(&object).unwrap();
    fs::write(&object, said.replace("\"other\"", "\"app\"")).unwrap();
    let refused = answers(Some("app")).unwrap_err();
    assert!(refused.contains("does not verify"), "{refused}");
}

/// A project that comes to declare its name says so at once: the commit its channel names
/// already is published again, now naming it, and once.
#[test]
fn a_channel_is_published_again_when_its_project_gets_a_name() {
    use provable_effect::channel::Published;
    use provable_observation::channel::{Channel, current};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let commit = commits(repo.path(), &["one"]).remove(0);
    let nix = FakeNix::new(store.path(), vec![]);
    let published = |project: Option<&str>| {
        let channel = Channel {
            project: project.map(str::to_owned),
            target: "main".into(),
            commit: commit.clone(),
            source: None,
            systems: Default::default(),
        };
        publish(
            &nix,
            repo.path(),
            cache.path(),
            &channel,
            "main at one",
            &Default::default(),
        )
        .unwrap()
    };
    let named = || current(repo.path(), "main").unwrap().unwrap().1.project;
    assert!(matches!(published(None), Published::Moved { .. }));
    assert_eq!(named(), None);
    assert!(matches!(published(Some("app")), Published::Moved { .. }));
    assert_eq!(named().as_deref(), Some("app"));
    assert!(matches!(published(Some("app")), Published::Unchanged { .. }));
}

/// A target may list the keys its channel is signed by. The gate then signs the channel's
/// commit with one of them or does not publish; a channel published before, unsigned, is
/// published again, signed; and Git itself tells whose signature a commit has.
#[test]
fn the_gate_signs_the_channel_with_one_of_the_targets_keys() {
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Offered, Target};
    use provable_observation::signed::signed_by;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, other_public) = ssh_key(keys.path(), "other");
    let ids = commits(repo.path(), &["one"]);
    // The person's own Git settings name another program to sign with. It has no part in this.
    run_in(repo.path(), "git", &["config", "gpg.ssh.program", "false"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let target = |keys: &[&String]| Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        // As a public key file has it, with a comment.
        channel_keys: keys.iter().map(|key| format!("{key} someone@somewhere")).collect(),
        ..Default::default()
    };
    // A key signs by name: the target's authority, which the machine has as a key file.
    let gated = |keys: &[&String], with: Option<&Path>| {
        let mut declared = target(keys);
        declared.channel_authority = with.map(|_| "channel".to_owned());
        let routes = match with {
            Some(key) => provable_trust::Routes::parse(&format!("channel={}", key.display())).unwrap(),
            None => Default::default(),
        };
        nix.targets.borrow_mut().insert("main".into(), declared);
        gate(
            &nix,
            &GateOptions {
                commit: Some(ids[0].clone()),
                cache: crate::binary_cache::CacheOverride {
                    routes,
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let tip = || {
        run_in(repo.path(), "git", &["rev-parse", "refs/provable/channel/main"])
            .trim()
            .to_owned()
    };

    // A machine that only makes its system's part of the evidence judges and publishes
    // nothing: the commit is admitted, and no channel names it.
    nix.targets.borrow_mut().insert("main".into(), target(&[]));
    let judged = gate(
        &nix,
        &GateOptions {
            commit: Some(ids[0].clone()),
            cache_root: cache.path().into(),
            publish: false,
            ..plain_gate_options(repo.path(), state.path())
        },
    )
    .unwrap();
    assert!(judged.admission.admitted && judged.channel.is_none(), "{judged:#?}");
    assert!(
        !std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/channel/main"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Published without a key, as before: no signature.
    let report = gated(&[], None);
    assert!(
        matches!(&report.channel, Some(Ok(Published::Moved { signed: None, .. }))),
        "{:#?}",
        report.channel
    );
    let unsigned = tip();
    assert!(!signed_by(repo.path(), &unsigned, std::slice::from_ref(&public)).unwrap());

    // The target now lists a key: no key given, or another's, publishes nothing.
    let report = gated(&[&public], None);
    assert!(report.admission.admitted);
    let Some(Err(why)) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert!(why.contains("channelAuthority"), "{why}");
    let Some(Err(why)) = &gated(&[&public], Some(&other)).channel else {
        panic!("another's key signed")
    };
    assert!(why.contains("is not one of the target's channelKeys"), "{why}");
    assert_eq!(tip(), unsigned);

    // The listed key: the same record is published again, signed, after the unsigned one.
    let report = gated(&[&public], Some(&key));
    let Some(Ok(Published::Moved { at, before, signed, .. })) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(
        (before.as_deref(), signed.as_deref()),
        (Some(unsigned.as_str()), Some(public.as_str()))
    );
    assert_eq!(tip(), *at);
    assert!(signed_by(repo.path(), at, std::slice::from_ref(&public)).unwrap());
    assert!(!signed_by(repo.path(), at, std::slice::from_ref(&other_public)).unwrap());
    // Signed already: the same gate changes nothing.
    assert!(matches!(
        gated(&[&public], Some(&key)).channel,
        Some(Ok(Published::Unchanged { .. }))
    ));
    assert_eq!(tip(), *at);
}

/// The way from a quantum-vulnerable channel key to a post-quantum one, a step at a time.
/// The gate says the next step at every judgement: with only the old key pinned, to add a
/// post-quantum one beside it; with both pinned, to sign with the new one, which it does
/// with a key kept sealed (no hardware holds that algorithm as an SSH key) and Git verifies;
/// with only the new one pinned, nothing more.
#[test]
fn a_channel_moves_to_a_post_quantum_key_a_step_at_a_time() {
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_effect::signing::public_of;
    use provable_judgement::declared::{Offered, Target};
    use provable_observation::signed::signed_by;
    use provable_trust::algorithms::SSH_POST_QUANTUM;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (_, old_public) = ssh_key(keys.path(), "old");
    // The new key, as `ssh-keygen -t mldsa44-ed25519` makes one, kept "sealed": the helper
    // that stands in for the machine's hardware opens the box by handing back what is in it.
    let sealed = keys.path().join("channel.sealed");
    run_in(
        keys.path(),
        "ssh-keygen",
        &[
            "-q",
            "-t",
            "mldsa44-ed25519",
            "-N",
            "",
            "-C",
            "",
            "-f",
            sealed.to_str().unwrap(),
        ],
    );
    let new_public = public_of(&sealed).unwrap();
    assert!(new_public.starts_with(SSH_POST_QUANTUM), "{new_public}");
    let helper = keys.path().join("helper");
    fs::write(&helper, "#!/bin/sh\n[ \"$1\" = open ] || exit 2\ncat \"$2\"\n").unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let written = keys.path().join("routes.json");
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": { "channel-key": { "domain": "home", "form": "sealed", "source": sealed } },
        })
        .to_string(),
    )
    .unwrap();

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
    let gated = |pinned: &[&String], authority: Option<&str>| {
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_keys: pinned.iter().map(|key| key.to_string()).collect(),
            channel_authority: authority.map(str::to_owned),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                commit: Some(ids[0].clone()),
                cache: CacheOverride {
                    routes: provable_trust::Routes::read(&written).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let said = |report: &crate::gate::GateReport, words: &str| report.trust.iter().any(|next| next.contains(words));

    // Only the old key pinned: the gate says to add a post-quantum one beside it. (No key
    // is given, so nothing is published; what it says of the keys does not wait on that.)
    let first = gated(&[&old_public], None);
    assert!(
        said(&first, "Step 1 of 3") && said(&first, "provable.targets.main.channelKeys"),
        "{:#?}",
        first.trust
    );
    // A build's key has nothing to move to yet, and the gate says that too.
    assert!(said(&first, "provable.binaryCache.publicKeys") && said(&first, "Nothing to do now"));

    // Both pinned, and the authority the sealed new key: the channel's commit is signed
    // with it, Git verifies that, and the next step is to drop the old one.
    let second = gated(&[&old_public, &new_public], Some("channel-key"));
    let Some(Ok(Published::Moved { at, signed, .. })) = &second.channel else {
        panic!("{:#?}", second.channel)
    };
    assert_eq!(signed.as_deref(), Some(new_public.as_str()));
    assert!(signed_by(repo.path(), at, std::slice::from_ref(&new_public)).unwrap());
    assert!(!signed_by(repo.path(), at, std::slice::from_ref(&old_public)).unwrap());
    assert!(said(&second, "Step 2 of 3"), "{:#?}", second.trust);
    // The key was unsealed for that publication only.
    let left: Vec<_> = fs::read_dir(provable_trust::opened::place().unwrap())
        .unwrap()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(&format!("provable-authority-{}-", std::process::id()))
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Only the new key pinned: nothing more is said of the channel's keys.
    let third = gated(&[&new_public], Some("channel-key"));
    assert!(
        matches!(third.channel, Some(Ok(Published::Unchanged { .. }))),
        "{:#?}",
        third.channel
    );
    assert!(!said(&third, "channelKeys"), "{:#?}", third.trust);
}

/// A request to prove is asked as the channel is signed: its commit by an SSH key the
/// target pins, and, where the target pins a co-signing key, its record by that key too
/// (`request.sig`), over what is not a channel's. A machine that proves for the gate builds
/// what such a request names and nothing else: not a request another key signed, nor one
/// without the co-signature its keys name, nor one whose record names another commit or
/// target.
#[test]
fn a_request_to_prove_is_co_signed_as_its_channel_is() {
    use provable_effect::refs::Publication;
    use provable_effect::request::ask;
    use provable_observation::request::requested;
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let ids = commits(repo.path(), &["one", "two"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, other_public) = ssh_key(keys.path(), "other");
    let helper = provable_trust::hardware::Helper {
        program: post_quantum_helper(keys.path()),
    };
    let (handle, cosigner) = helper.make_key_of("mldsa65").unwrap();
    let kept = keys.path().join("cosigner.handle");
    fs::write(&kept, handle).unwrap();
    let held = provable_trust::hardware::Key { helper, handle: kept };
    let both = [public.clone(), cosigner.clone()];
    let classical = [public.clone()];
    let remote = remote.to_str().unwrap();
    let ask_after = |commit: &str, after: &[String], with: &Path, keys: &[String], cosign: bool| {
        ask(
            repo.path(),
            "main",
            commit,
            &[],
            after,
            &Publication {
                project: Some("app"),
                remote: Some(remote),
                key: Some(with),
                keys,
                cosign: cosign.then_some(&held),
                ..Default::default()
            },
        )
    };
    let ask = |commit: &str, with: &Path, keys: &[String], cosign: bool| ask_after(commit, &[], with, keys, cosign);

    // Asked with both keys: a machine that names both builds the commit asked for, and so
    // does one that names only the SSH key.
    let at = ask(&ids[0], &key, &both, true).unwrap();
    assert_eq!(requested(repo.path(), "app", "main", &at, &both), Ok(ids[0].clone()));
    assert_eq!(
        requested(repo.path(), "app", "main", &at, &classical),
        Ok(ids[0].clone())
    );
    // Asked as the same request again: nothing is signed, nothing moves.
    assert_eq!(ask(&ids[0], &key, &both, true).unwrap(), at);
    // Asked again after a refusal: another request, for the same commit, that a machine
    // which answered the first has not seen; and once, however often the gate looks.
    let after = ["there refused it at 2026-12-22T00:00:00.000Z".to_owned()];
    let again = ask_after(&ids[0], &after, &key, &both, true).unwrap();
    assert_ne!(again, at);
    assert_eq!(requested(repo.path(), "app", "main", &again, &both), Ok(ids[0].clone()));
    assert_eq!(ask_after(&ids[0], &after, &key, &both, true).unwrap(), again);
    assert_eq!(ask(&ids[0], &key, &both, true).unwrap(), again);
    // Of another target, the co-signature is not over it, and the record names another.
    assert!(requested(repo.path(), "app", "other", &at, &both).is_err());

    // Asked with the SSH key alone: a machine that names the co-signing key builds nothing.
    let unsigned = ask(&ids[1], &key, &classical, false).unwrap();
    assert_eq!(
        requested(repo.path(), "app", "main", &unsigned, &classical),
        Ok(ids[1].clone())
    );
    let refused = requested(repo.path(), "app", "main", &unsigned, &both).unwrap_err();
    assert!(
        refused.contains("not co-signed by a co-signing key named for it"),
        "{refused}"
    );
    // A target that pins a co-signing key is not asked without one.
    let refused = ask(&ids[1], &key, &both, false).unwrap_err();
    assert!(refused.contains("names no channelCosigner"), "{refused}");

    // Signed by a key the target does not pin: refused, whatever it holds.
    let forged = ask(&ids[1], &other, &[other_public], false).unwrap();
    let refused = requested(repo.path(), "app", "main", &forged, &both).unwrap_err();
    assert!(refused.contains("not signed by a key named for it"), "{refused}");
}

/// A channel may be signed twice: its commit by an SSH key, as ever, and its record by a
/// post-quantum key the machine's hardware holds (`channelCosigner`, an `mldsa65` key in
/// `channelKeys`). The second signature is over the record, the generated flake and the
/// count of the channel's moves, and verifies with a tool that knows nothing of provable.
/// A target that pins such a key is not published without it, and with it the channel's
/// keys have nowhere further to migrate.
#[test]
fn a_channel_is_co_signed_by_a_post_quantum_key_the_hardware_holds() {
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, gate};
    use provable_effect::channel::Published;
    use provable_judgement::declared::{Offered, Target};
    use provable_observation::channel::{cosignature, cosigned};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    let (handle, cosigner) = made.make_key_of("mldsa65").unwrap();
    assert!(cosigner.starts_with("mldsa65 "), "{cosigner}");
    let kept = keys.path().join("cosigner.handle");
    fs::write(&kept, handle).unwrap();
    fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let written = keys.path().join("routes.json");
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "channel": { "domain": "home", "form": "file", "source": key },
                "channel-pq": { "domain": "home", "form": "hardware", "source": kept },
            },
        })
        .to_string(),
    )
    .unwrap();

    let first = commits(repo.path(), &["one"])[0].clone();
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    let gated = |commit: &str, pinned: &[&String], cosigner: Option<&str>| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_keys: pinned.iter().map(|key| key.to_string()).collect(),
            channel_authority: Some("channel".into()),
            channel_cosigner: cosigner.map(str::to_owned),
            project: Some("app".into()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                commit: Some(commit.into()),
                cache: CacheOverride {
                    routes: provable_trust::Routes::read(&written).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let held = |at: &str| {
        let show = |file: &str| run_in(repo.path(), "git", &["show", &format!("{at}:{file}")]).into_bytes();
        let signature = cosignature(repo.path(), at).unwrap();
        let message = cosigned("main", signature.moves, &show("channel.json"), &show("flake.nix"));
        (signature, message)
    };

    // A co-signing key is pinned and the target names no co-signer: not published.
    let refused = gated(&first, &[&public, &cosigner], None);
    assert!(
        matches!(&refused.channel, Some(Err(why)) if why.contains("is co-signed") && why.contains("channelCosigner")),
        "{:#?}",
        refused.channel
    );

    // With the co-signer: both signatures, and the second verifies by OpenSSL alone.
    let report = gated(&first, &[&public, &cosigner], Some("channel-pq"));
    let Some(Ok(Published::Moved {
        at,
        signed,
        cosigned: by,
        ..
    })) = &report.channel
    else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(
        (signed.as_deref(), by.as_deref()),
        (Some(public.as_str()), Some(cosigner.as_str()))
    );
    assert!(provable_observation::signed::signed_by(repo.path(), at, std::slice::from_ref(&public)).unwrap());
    // A reader is told which of the keys it pins signed, and that one it does not pin did not.
    let read = |pinned: &[&String]| {
        let pinned: Vec<String> = pinned.iter().map(|key| (*key).clone()).collect();
        let named = provable_observation::channel::named(repo.path(), "main", &first, &pinned)
            .unwrap()
            .unwrap();
        (named.signed, named.signed_by)
    };
    assert_eq!(
        read(&[&public, &cosigner]),
        (true, vec![public.clone(), cosigner.clone()])
    );
    assert_eq!(read(&[&public]), (true, vec![public.clone()]));
    assert_eq!(read(&[&cosigner]), (false, vec![cosigner.clone()]));
    let (signature, message) = held(at);
    assert_eq!((signature.algorithm.as_str(), signature.moves), ("mldsa65", 1));
    assert_eq!(format!("mldsa65 {}", signature.public), cosigner);
    assert!(ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &message,
        &signature.signature
    ));
    // Not over anything else: another count of moves, or another record, does not verify.
    let other = cosigned("main", 2, b"another record", provable_effect::channel::FLAKE.as_bytes());
    assert!(!ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &other,
        &signature.signature
    ));
    // Both kinds pinned, both required: the keys have nowhere further to go.
    assert!(
        !report.trust.iter().any(|next| next.contains("channelKeys")),
        "{:#?}",
        report.trust
    );
    // The same again changes nothing; the next move counts one more.
    assert!(matches!(
        gated(&first, &[&public, &cosigner], Some("channel-pq")).channel,
        Some(Ok(Published::Unchanged { .. }))
    ));
    let second = commits_more(repo.path(), "two");
    let Some(Ok(Published::Moved { at, .. })) = gated(&second, &[&public, &cosigner], Some("channel-pq")).channel
    else {
        panic!()
    };
    let (signature, message) = held(&at);
    assert_eq!(signature.moves, 2);
    assert!(ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &message,
        &signature.signature
    ));

    // A second machine that may gate, with keys of its own that the target pins too, and
    // its own name for the binary cache: the channel names the commit already, signed and
    // co-signed by pinned keys, so it leaves it as the first machine published it.
    let (other_key, other_public) = ssh_key(keys.path(), "other-channel");
    let (other_handle, other_cosigner) = made.make_key_of("mldsa65").unwrap();
    let other_kept = keys.path().join("other-cosigner.handle");
    fs::write(&other_kept, other_handle).unwrap();
    fs::set_permissions(&other_kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let other_routes = keys.path().join("other-routes.json");
    fs::write(
        &other_routes,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "channel": { "domain": "home", "form": "file", "source": other_key },
                "channel-pq": { "domain": "home", "form": "hardware", "source": other_kept },
            },
        })
        .to_string(),
    )
    .unwrap();
    let both = [&public, &cosigner, &other_public, &other_cosigner];
    let Some(Ok(Published::Unchanged { at: stays, .. })) = gated(&second, &both, Some("channel-pq")).channel else {
        panic!()
    };
    assert_eq!(stays, at);
    let other_state = tempfile::tempdir().unwrap();
    let elsewhere = gate(
        &nix,
        &GateOptions {
            commit: Some(second.clone()),
            cache: CacheOverride {
                url: Some("file:///the/same/cache/by/another/name".into()),
                routes: provable_trust::Routes::read(&other_routes).unwrap(),
                ..Default::default()
            },
            cache_root: cache.path().into(),
            ..plain_gate_options(repo.path(), other_state.path())
        },
    )
    .unwrap();
    assert!(
        matches!(&elsewhere.channel, Some(Ok(Published::Unchanged { at: stays, .. })) if *stays == at),
        "{:#?} {:#?}",
        elsewhere.channel,
        elsewhere.admission.requirements
    );
    assert_eq!(cosignature(repo.path(), &at).unwrap().moves, 2);

    // A deployment that reads what it wants from this channel, pinning both keys, accepts
    // the move: the admitted commit and the offer's path, as the record names them.
    let reads = |keys: &[&String]| crate::offered::From {
        url: repo.path().display().to_string(),
        project: "app".into(),
        target: "main".into(),
        offer: "tool".into(),
        system: "test-system".into(),
        signed_by: keys.iter().map(|key| key.to_string()).collect(),
    };
    let both_pinned = tempfile::tempdir().unwrap();
    let offered = crate::offered::read(both_pinned.path(), &reads(&[&public, &cosigner]))
        .unwrap()
        .unwrap();
    assert_eq!(
        (offered.commit.as_str(), offered.at.as_str(), offered.path.as_str()),
        (
            second.as_str(),
            at.as_str(),
            store.path().join("tool-out").to_str().unwrap()
        )
    );
    // Whoever waits there for a commit is answered by the order of the channel's moves: the
    // first admitted commit was reached, since what is wanted was admitted after it. One the
    // channel never named was not. And once the channel's next move is accepted, what is
    // still wanted is of an earlier commit, and the next is not reached until it is wanted.
    let deployments = tempfile::tempdir().unwrap();
    let app = deployments.path().join("app");
    let accept = || {
        crate::offered::read(&app, &reads(&[&public, &cosigner]))
            .unwrap()
            .unwrap()
    };
    let install = |offered: crate::offered::Offered| {
        let wanted = crate::deploy::Deployment {
            name: "app".into(),
            repository: None,
            target: "main".into(),
            commit: offered.commit,
            path: offered.path,
            command: acts(store.path(), "install", &["say installed"]),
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
        crate::deploy::want(deployments.path(), &wanted).unwrap();
        crate::deploy::run(
            deployments.path(),
            "app",
            &crate::deploy::RunOptions {
                agent: false,
                force: false,
                observer: None,
            },
        )
        .unwrap();
    };
    let reached = |commit: &str| {
        let options = crate::deploy::WaitOptions {
            commit: Some(commit.into()),
            verified: false,
            timeout: std::time::Duration::ZERO,
            poll: std::time::Duration::ZERO,
        };
        crate::deploy::wait(deployments.path(), "app", &options)
            .unwrap()
            .map(|_| ())
            .map_err(|why| why.to_string())
    };
    install(accept());
    assert_eq!(reached(&second), Ok(()));
    assert_eq!(reached(&first), Ok(()));
    assert_eq!(reached(&first[..10]), Ok(()));
    let next = commits_more(repo.path(), "next");
    let why = reached(&next).unwrap_err();
    assert!(why.contains(&format!("what is wanted is of {second}")), "{why}");
    let Some(Ok(Published::Moved { at: after, .. })) = gated(&next, &[&public, &cosigner], Some("channel-pq")).channel
    else {
        panic!()
    };
    let offered = accept();
    assert!(reached(&next).is_err());
    install(offered);
    assert_eq!(reached(&next), Ok(()));
    assert_eq!(reached(&second), Ok(()));
    let at = after;

    // Whoever can write the ref, and has broken or taken the first key, offers an earlier
    // move's record again, with the co-signature it had, on a commit after the newest. The
    // co-signature is a real one and the commit comes after the one accepted; the count of
    // moves it was signed with does not, and it is not accepted.
    let co_pinned = tempfile::tempdir().unwrap();
    crate::offered::read(co_pinned.path(), &reads(&[&cosigner]))
        .unwrap()
        .unwrap();
    let channel_ref = provable_observation::channel::reference("main");
    let again = run_in(
        repo.path(),
        "git",
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &format!("{at}~1^{{tree}}"),
            "-p",
            &at,
            "-m",
            "an earlier record again",
        ],
    );
    let again = again.trim();
    run_in(repo.path(), "git", &["update-ref", &channel_ref, again]);
    let refused = crate::offered::read(co_pinned.path(), &reads(&[&cosigner])).unwrap_err();
    assert!(
        refused.contains("co-signed as move 2") && refused.contains("move 3 was accepted already"),
        "{refused}"
    );
    // With the first key pinned too, it is refused sooner: nobody's key signed the commit.
    let refused = crate::offered::read(both_pinned.path(), &reads(&[&public, &cosigner])).unwrap_err();
    assert!(refused.contains("is not signed by a key named for it"), "{refused}");
    // A co-signing key that did not co-sign it is no co-signature.
    let refused = crate::offered::read(co_pinned.path(), &reads(&[&other_cosigner])).unwrap_err();
    assert!(refused.contains("is not co-signed"), "{refused}");
    run_in(repo.path(), "git", &["update-ref", &channel_ref, &at]);

    // One whose co-signature only names the pinned key is not co-signed, whoever signed its
    // commit: no follower would take it, so the commit it names is published again, and the
    // moves are not counted from what it says.
    let mut forged = cosignature(repo.path(), &at).unwrap();
    (forged.moves, forged.signature) = (u64::MAX, provable_trust::base64::base64(&[7; 3309]));
    let shown = |file: &str| provable_observation::refs::file_at(repo.path(), &at, file).unwrap();
    let files: [(&str, &[u8]); 3] = [
        ("channel.json", &shown("channel.json")),
        ("flake.nix", &shown("flake.nix")),
        ("channel.sig", &provable_records::encode(&forged).unwrap()),
    ];
    let tree = provable_effect::refs::tree_of(repo.path(), "", &files).unwrap();
    let signer = Some((provable_effect::signing::Signer::Key(key.clone()), public.clone()));
    let bad = provable_effect::signing::commit_signed(repo.path(), &tree, "forged", &[&at], &signer).unwrap();
    run_in(repo.path(), "git", &["update-ref", &channel_ref, &bad]);
    let Some(Ok(Published::Moved { at: mended, .. })) = gated(&next, &[&public, &cosigner], Some("channel-pq")).channel
    else {
        panic!("a co-signature that does not verify was left on the channel")
    };
    let pinned = [public.clone(), cosigner.clone()];
    let refused = provable_observation::channel::not_signed(repo.path(), "main", &mended, &pinned).unwrap();
    assert_eq!((refused, held(&mended).0.moves), (None, 5));

    // A co-signer whose key the target does not pin does not co-sign.
    let third = commits_more(repo.path(), "three");
    let unpinned = gated(&third, &[&public], Some("channel-pq"));
    assert!(
        matches!(&unpinned.channel, Some(Err(why)) if why.contains("is not one of the target's channelKeys")),
        "{:#?}",
        unpinned.channel
    );
}

/// A target may have its channel give the admitted commit's own flake outputs too
/// (`channelSource`). The gate then names the commit's source in the record, pinned by its
/// hash, with what its flake gives: every output's name, each package's derivation, and
/// what stands for the rest. The commit is carried to a ref of its own where the channel is
/// published, before the channel names it. A channel without a source is the record it was.
#[test]
fn a_channel_gives_the_admitted_commits_own_outputs() {
    use crate::gate::{GateOptions, gate};
    use crate::nix::Outputs;
    use provable_effect::channel::Published;
    use provable_judgement::declared::{ChannelSource, Offered, Target};
    use provable_observation::channel::{Channel, flake_url};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    let given = Outputs {
        nar_hash: "sha256-source".into(),
        names: vec!["lib".into(), "templates".into()],
        packages: [(
            "test-system".to_owned(),
            [("tool".to_owned(), "/nix/store/tool.drv".to_owned())].into(),
        )]
        .into(),
    };
    *nix.outputs.borrow_mut() = given.clone();
    let target = |source: Option<ChannelSource>, remote: Option<&Path>| Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        channel_remote: remote.map(|remote| remote.display().to_string()),
        channel_source: source,
        ..Default::default()
    };
    let gated = |commit: &str, declared: Target| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        nix.targets.borrow_mut().insert("main".into(), declared);
        let report = gate(
            &nix,
            &GateOptions {
                commit: Some(commit.into()),
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap();
        assert!(report.admission.admitted, "{:#?}", report.admission);
        report.channel.unwrap()
    };
    let record = |repository: &Path| -> serde_json::Value {
        let json = run_in(repository, "git", &["show", "refs/provable/channel/main:channel.json"]);
        serde_json::from_str(&json).unwrap()
    };
    let names = |repository: &Path, reference: &str| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["rev-parse", "--verify", "--quiet", reference])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };

    // Without `channelSource`: the record a channel always was, and no ref for the source.
    assert!(matches!(
        gated(&ids[0], target(None, None)),
        Ok(Published::Moved { .. })
    ));
    assert_eq!(record(repo.path())["schema"], "provable.channel.v5");
    assert!(record(repo.path()).get("source").is_none());
    assert_eq!(names(repo.path(), "refs/provable/source/main"), "");

    // With it, at the same commit: published again, now naming the source. With no remote
    // the source is the repository itself, and with no `code` the source's hash stands for
    // every output but the packages.
    let published = gated(&ids[0], target(Some(ChannelSource::default()), None));
    assert!(matches!(published, Ok(Published::Moved { .. })), "{published:?}");
    let named = record(repo.path());
    assert_eq!(named["schema"], "provable.channel.v5");
    let here = format!("git+file://{}", repo.path().canonicalize().unwrap().display());
    assert_eq!(
        named["source"],
        serde_json::json!({
            "url": here,
            "ref": "refs/provable/source/main",
            "nar_hash": "sha256-source",
            "code": "sha256-source",
            "outputs": ["lib", "templates"],
            "packages": { "test-system": { "tool": "/nix/store/tool.drv" } },
        })
    );
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[0]);
    // The outputs were named from the commit itself.
    assert!(
        nix.evaluated_at
            .borrow()
            .last()
            .unwrap()
            .ends_with(&format!("rev={}", ids[0]))
    );
    // The same again changes nothing.
    assert!(matches!(
        gated(&ids[0], target(Some(ChannelSource::default()), None)),
        Ok(Published::Unchanged { .. })
    ));
    // It is read back as it was written.
    let (_, read) = provable_observation::channel::current(repo.path(), "main")
        .unwrap()
        .unwrap();
    assert_eq!(read.source.as_ref().unwrap().outputs, given.names);
    assert_eq!(Channel::decode(&read.encode().unwrap()).unwrap(), read);

    // A later commit, with a remote and what the flake says its other outputs are made of:
    // the remote has the commit on the source's ref and the channel that names it, and the
    // record says where.
    let code = Some("/nix/store/code".to_owned());
    let published = gated(&ids[1], target(Some(ChannelSource { code }), Some(&remote)));
    assert!(matches!(published, Ok(Published::Moved { .. })), "{published:?}");
    let named = record(&remote);
    assert_eq!(named["commit"], ids[1].as_str());
    assert_eq!(named["source"]["code"], "/nix/store/code");
    assert_eq!(
        named["source"]["url"],
        format!("git+file://{}", remote.display()).as_str()
    );
    assert_eq!(names(&remote, "refs/provable/source/main"), ids[1]);
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[1]);
    // The source's ref is no branch either.
    assert_eq!(run_in(&remote, "git", &["branch", "--list"]), "");

    // A remote that cannot take the commit: neither ref moves, here or there.
    let gone = elsewhere.path().join("gone.git");
    let third = commits_more(repo.path(), "three");
    let refused = gated(&third, target(Some(ChannelSource::default()), Some(&gone)));
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("refs/provable/source/main")),
        "{refused:?}"
    );
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[1]);
    assert_eq!(record(repo.path())["commit"], ids[1].as_str());

    // A target that offers nothing and gives its source has a channel all the same: the
    // record names the source and no system, and the keys the target pins are the
    // admission's.
    let fourth = commits_more(repo.path(), "four");
    let only_source = Target {
        channel_source: Some(ChannelSource::default()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), only_source.clone());
    *nix.builds.borrow_mut() = Some(builds(Some(&fourth), vec![]));
    let options = |commit: &str| GateOptions {
        commit: Some(commit.into()),
        cache_root: cache.path().into(),
        ..plain_gate_options(repo.path(), state.path())
    };
    let report = gate(&nix, &options(&fourth)).unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{:?}",
        report.channel
    );
    assert_eq!(report.no_channel, None);
    assert_eq!(report.admission.channel_keys, Some(vec![]));
    let named = record(repo.path());
    assert_eq!(named["commit"], fourth.as_str());
    assert_eq!(named["systems"], serde_json::json!({}));
    assert_eq!(named["source"]["nar_hash"], "sha256-source");
    assert_eq!(names(repo.path(), "refs/provable/source/main"), fourth);

    // A target that names who signs a channel and where it goes, and neither offers
    // anything nor gives its source, has none: the commit is admitted, nothing is
    // published, and the gate says which attributes name a channel that is not there.
    let fifth = commits_more(repo.path(), "five");
    let declared_only = Target {
        channel_authority: Some("channel".into()),
        channel_remote: Some(remote.display().to_string()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), declared_only);
    *nix.builds.borrow_mut() = Some(builds(Some(&fifth), vec![]));
    let report = gate(&nix, &options(&fifth)).unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(report.channel.is_none());
    let why = report.no_channel.unwrap();
    assert!(
        why.contains("provable.targets.main names channelAuthority, channelRemote and has no channel")
            && why.contains("channelSource"),
        "{why}"
    );
    assert_eq!(record(repo.path())["commit"], fourth.as_str());
    // A target that declares nothing of a channel says nothing of one.
    nix.targets.borrow_mut().insert("main".into(), Target::default());
    let report = gate(&nix, &options(&fifth)).unwrap();
    assert!(report.channel.is_none() && report.no_channel.is_none());

    // What Git calls a repository, as a flake names it.
    for (address, flake) in [
        (
            "https://host.example/owner/repository.git",
            "git+https://host.example/owner/repository.git",
        ),
        (
            "ssh://git@host.example/owner/repository",
            "git+ssh://git@host.example/owner/repository",
        ),
        (
            "git@host.example:owner/repository.git",
            "git+ssh://git@host.example/owner/repository.git",
        ),
        ("/srv/git/repository", "git+file:///srv/git/repository"),
        ("file:///srv/git/repository", "git+file:///srv/git/repository"),
        (
            "git+ssh://git@host.example/owner/repository",
            "git+ssh://git@host.example/owner/repository",
        ),
    ] {
        assert_eq!(flake_url(address).unwrap(), flake, "{address}");
    }
    assert!(flake_url("origin").is_err());
}

/// Real Nix: a channel with a source is a flake that gives the admitted commit's own
/// outputs. An offer lies over the package of its name; a package the channel does not
/// offer has the derivation the record names and builds from the admitted source; nothing
/// is fetched for an offer; and the source can be read from another place that has the
/// commit.
#[test]
fn real_nix_a_channel_with_a_source_gives_the_commits_own_flake() {
    use crate::nix::at_commit;
    use provable_effect::channel::Published;
    use provable_observation::channel::{Channel, Offer, Source, System, source_reference, source_url};
    let publisher = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let repo = publisher.path().canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let stamp = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    // The publisher's own flake: a library, a package the channel will offer prebuilt, and
    // one it will not.
    let package = |name: &str| {
        format!(
            r#"{name} = derivation {{
        name = "{name}"; system = {system:?}; builder = "/bin/sh";
        args = [ "-c" "echo '{name} from source, {stamp}' > $out" ];
      }};"#
        )
    };
    fs::write(
        repo.join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    lib.said = "from the admitted commit";
    packages.{system:?} = {{
      {tool}
      {other}
      # The same package under another name.
      default = self.packages.{system:?}.tool;
    }};
    # A package another system has and this one does not.
    packages.elsewhere.only = throw "not evaluated here";
  }};
}}
"#,
            tool = package("tool"),
            other = package("other")
        ),
    )
    .unwrap();
    let git = |args: &[&str]| run_in(&repo, "git", args);
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    git(&[&identity[..], &["commit", "-qm", "a publisher"]].concat());
    let commit = git(&["rev-parse", "HEAD"]).trim().to_owned();

    // What the gate names: the outputs as real Nix evaluates them at the commit.
    let here = source_url(&repo, None).unwrap();
    assert_eq!(here, format!("git+file://{}", repo.display()));
    let given = NixCli.outputs_at(&at_commit(&here, &commit)).unwrap();
    assert_eq!(given.names, ["lib"]);
    assert!(given.nar_hash.starts_with("sha256-"), "{given:?}");
    let packages = &given.packages[&system];
    assert_eq!(packages.keys().collect::<Vec<_>>(), ["default", "other", "tool"]);
    assert_eq!(packages["default"], packages["tool"]);
    assert!(packages["other"].ends_with("-other.drv"), "{packages:?}");
    // The package that does not evaluate is left out, not fatal.
    assert!(given.packages["elsewhere"].is_empty(), "{given:?}");

    // The offer: a store path that stands for the prebuilt tool.
    fs::write(made.path().join("prebuilt"), &stamp).unwrap();
    let prebuilt = NixCli.add_to_store("tool", made.path()).unwrap();
    let channel = |url: &str| Channel {
        project: None,
        target: "main".into(),
        commit: commit.clone(),
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "tool".to_owned(),
                    Offer::Build {
                        build: "tool".into(),
                        path: prebuilt.clone(),
                        drv: packages["tool"].clone(),
                        binary_cache: "file:///cache".into(),
                        nar_hash: "sha256-of-tool".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
        source: Some(Source {
            url: url.to_owned(),
            reference: source_reference("main"),
            nar_hash: given.nar_hash.clone(),
            code: given.nar_hash.clone(),
            outputs: given.names.clone(),
            packages: given.packages.clone(),
        }),
    };
    let published = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&here),
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    assert_eq!(git(&["rev-parse", "refs/provable/source/main"]).trim(), commit);

    let reference = format!("git+file://{}?ref=refs/provable/channel/main", repo.display());
    let nix = |args: &[&str]| nix_in(&repo, args);
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{attribute}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    // The commit's own output, the offer over the package of its name, and the package that
    // is not offered, as the record names it.
    assert_eq!(evaluated("lib.said"), "from the admitted commit");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);
    assert_eq!(
        evaluated(&format!("packages.{system}.other.drvPath")),
        packages["other"]
    );
    assert_eq!(evaluated("channel.source.nar_hash"), given.nar_hash);
    // The offer as the admitted source derives it: the derivation the record names, which
    // asks for no path of whoever evaluates it.
    assert_eq!(
        evaluated(&format!("packages.{system}.tool.fromSource.drvPath")),
        packages["tool"]
    );
    // The offer lies over the package under every name the flake gives its derivation:
    // which name is written does not decide whether what is used is what was admitted.
    assert_eq!(evaluated(&format!("packages.{system}.default.outPath")), prebuilt);
    assert_eq!(
        evaluated(&format!("packages.{system}.default.fromSource.drvPath")),
        packages["tool"]
    );
    // What is not offered builds from the admitted source.
    let built = nix(&[
        "build",
        "--no-link",
        "--print-out-paths",
        &format!("{reference}#packages.{system}.other"),
    ]);
    assert!(built.status.success(), "{built:?}");
    let other = String::from_utf8(built.stdout).unwrap().trim().to_owned();
    assert_eq!(
        fs::read_to_string(&other).unwrap().trim(),
        format!("other from source, {stamp}")
    );

    // A record that says the source is somewhere it is not: the offer needs no source, so
    // nothing is fetched for it; another output says where it looked; and the same commit
    // read from a place that has it gives the output.
    let nowhere = format!("git+file://{}/nowhere", repo.display());
    // Published again as it is, it changes nothing: a channel that names the commit stays,
    // however another machine would have written where its source is. So the channel is
    // begun anew to hold the record that names the wrong place.
    let again = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&nowhere),
        "main at one, elsewhere",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(again, Published::Unchanged { .. }), "{again:?}");
    run_in(&repo, "git", &["update-ref", "-d", "refs/provable/channel/main"]);
    let published = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&nowhere),
        "main at one, elsewhere",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);
    let lost = nix(&["eval", "--raw", &format!("{reference}#lib.said")]);
    let said = String::from_utf8_lossy(&lost.stderr).into_owned();
    assert!(!lost.status.success() && said.contains("nowhere"), "{said}");
    let from = nix(&[
        "eval",
        "--raw",
        &format!("{reference}#sourceFrom"),
        "--apply",
        &format!("from: (from {here:?}).lib.said"),
    ]);
    assert!(from.status.success(), "{from:?}");
    assert_eq!(String::from_utf8(from.stdout).unwrap(), "from the admitted commit");

    // A source that is not the one admitted is refused, whatever the commit says.
    let mut other_source = channel(&here);
    other_source.source.as_mut().unwrap().nar_hash = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    publish(
        &NixCli,
        &repo,
        cache.path(),
        &other_source,
        "main at one, another hash",
        &Default::default(),
    )
    .unwrap();
    let refused = nix(&["eval", "--raw", &format!("{reference}#lib.said")]);
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(!refused.status.success() && said.contains("was admitted"), "{said}");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);

    // A channel of the source alone, with no offer for any system: its flake gives the
    // commit's outputs, and every package is the one the admitted source derives.
    let bare = Channel {
        target: "bare".into(),
        systems: Default::default(),
        source: Some(Source {
            reference: source_reference("bare"),
            ..channel(&here).source.unwrap()
        }),
        ..channel(&here)
    };
    let published = publish(&NixCli, &repo, cache.path(), &bare, "bare at one", &Default::default()).unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    let reference = format!("git+file://{}?ref=refs/provable/channel/bare", repo.display());
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{attribute}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(evaluated("lib.said"), "from the admitted commit");
    for name in ["tool", "other", "default"] {
        let derived = if name == "default" { "tool" } else { name };
        assert_eq!(
            evaluated(&format!("packages.{system}.{name}.drvPath")),
            packages[derived]
        );
    }

    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    let _ = NixCli.delete(&other);
    assert!(NixCli.delete(&prebuilt).unwrap());
}

/// Real Nix: a published channel is a flake whose package is the admitted store path
/// itself, found in the store and never built; a consumer names the ref as a flake input.
#[test]
fn real_nix_a_channels_offer_is_the_admitted_store_path() {
    use provable_effect::channel::Published;
    use provable_observation::channel::{Channel, Offer, System};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let system = NixCli.system().unwrap();
    // Outputs as a check's pass names them: a folder added to the store by its content.
    fs::create_dir(made.path().join("app")).unwrap();
    fs::write(
        made.path().join("app/made_at"),
        format!("{:?} {}", std::time::SystemTime::now(), std::process::id()),
    )
    .unwrap();
    let path = NixCli.add_to_store("release-outputs", made.path()).unwrap();
    let channel = Channel {
        project: None,
        target: "main".into(),
        commit: ids[0].clone(),
        source: None,
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "app".to_owned(),
                    Offer::Check {
                        check: "release".into(),
                        nar_hash: NixCli.nar_hash(&path).unwrap(),
                        path: path.clone(),
                        pass: "passes/0.json".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
    };
    let published = publish(
        &NixCli,
        repo.path(),
        cache.path(),
        &channel,
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");

    let reference = format!(
        "git+file://{}?ref=refs/provable/channel/main",
        repo.path().canonicalize().unwrap().display()
    );
    let evaluated = |attribute: &str| {
        run_in(
            repo.path(),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--raw",
                &format!("{reference}#{attribute}"),
            ],
        )
    };
    assert_eq!(evaluated(&format!("packages.{system}.app.outPath")), path);
    assert_eq!(evaluated("channel.commit"), ids[0]);
    // Building it builds nothing: the path is in the store, held by the channel's root.
    let built = run_in(
        repo.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--no-link",
            "--print-out-paths",
            &format!("{reference}#packages.{system}.app"),
        ],
    );
    assert_eq!(built.trim(), path);
    // Held while the channel names it, and deletable once its root is gone.
    assert!(!NixCli.delete(&path).unwrap());
    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    assert!(NixCli.delete(&path).unwrap());
}

/// Real Nix: a channel's offer of a build entry is the admitted store path by name. What a
/// consumer makes from it depends on it and builds nothing else; once the path is gone,
/// Nix says which path is missing.
#[test]
fn real_nix_a_channels_build_offer_is_the_store_path_by_name() {
    use provable_effect::channel::Published;
    use provable_observation::channel::{Channel, Offer, System};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let system = NixCli.system().unwrap();
    // Any store path stands for a build's output: the channel's flake only names it.
    fs::create_dir(made.path().join("bin")).unwrap();
    fs::write(
        made.path().join("bin/made_at"),
        format!("{:?} {}", std::time::SystemTime::now(), std::process::id()),
    )
    .unwrap();
    let path = NixCli.add_to_store("tool-1.0", made.path()).unwrap();
    let channel = Channel {
        project: None,
        target: "main".into(),
        commit: ids[0].clone(),
        source: None,
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "tool".to_owned(),
                    Offer::Build {
                        build: "tool".into(),
                        path: path.clone(),
                        drv: "/nix/store/00000000000000000000000000000000-tool-1.0.drv".into(),
                        binary_cache: "file:///cache".into(),
                        nar_hash: "sha256-of-tool".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
    };
    let published = publish(
        &NixCli,
        repo.path(),
        cache.path(),
        &channel,
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");

    let reference = format!(
        "git+file://{}?ref=refs/provable/channel/main",
        repo.path().canonicalize().unwrap().display()
    );
    let nix = |args: &[&str]| nix_in(repo.path(), args);
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), path);
    assert_eq!(evaluated(&format!("packages.{system}.tool.name")), "tool-1.0");
    assert_eq!(
        evaluated(&format!("channel.systems.{system}.offers.tool.build")),
        "tool"
    );

    // A consumer's derivation that uses the package depends on the path.
    let consumer = format!(
        r#"let channel = builtins.getFlake "{reference}"; in derivation {{
          name = "uses-tool";
          system = "{system}";
          builder = "/bin/sh";
          args = [ "-c" "echo ${{channel.packages.{system}.tool}} > $out" ];
        }}"#
    );
    let build = || {
        nix(&[
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &consumer,
        ])
    };
    let built = build();
    assert!(built.status.success(), "{built:?}");
    let out = String::from_utf8(built.stdout).unwrap().trim().to_owned();
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), path);
    let references = run_in(repo.path(), "nix-store", &["--query", "--references", &out]);
    assert_eq!(references.trim(), path);

    // Held while the channel names it; once it is gone, using the package fails naming it.
    // The consumer's derivation names the path too, so it goes first.
    let deriver = run_in(repo.path(), "nix-store", &["--query", "--deriver", &out]);
    assert!(NixCli.delete(&out).unwrap());
    assert!(NixCli.delete(deriver.trim()).unwrap());
    assert!(!NixCli.delete(&path).unwrap());
    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    assert!(NixCli.delete(&path).unwrap());
    let gone = build();
    let said = String::from_utf8_lossy(&gone.stderr).into_owned();
    assert!(!gone.status.success() && said.contains(&path), "{said}");
}

/// A remote that wants a sign-in nobody has set up is an error that says so. Git does not ask
/// for a name on the terminal, where it would wait for ever with nobody told that it does.
#[test]
fn a_remote_that_wants_a_name_is_refused_and_nobody_is_asked() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = format!("http://{}/private.git", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"private\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let folder = tempfile::tempdir().unwrap();
    // Nothing of whoever runs this test signs in for it.
    let nobody = ["GIT_CONFIG_GLOBAL", "GIT_ASKPASS", "SSH_ASKPASS", "GIT_CONFIG_NOSYSTEM"];
    let nobody: Vec<(&str, &std::ffi::OsStr)> = nobody
        .into_iter()
        .zip(["/dev/null", "", "", "1"].map(std::ffi::OsStr::new))
        .collect();
    let said = provable_supervise::git::given(folder.path(), &nobody, &["ls-remote", &remote]).unwrap_err();
    assert!(said.contains("terminal prompts disabled"), "{said}");
}

/// A channel's history is read in whatever form each of its moves was written: a move made
/// before the record changed named its commit all the same. One whose record names no commit
/// is an error, and not an answer that nothing named the commit asked for.
#[test]
fn a_move_of_a_channel_names_its_commit_in_whatever_form_it_was_written() {
    use provable_observation::channel::{FILE, named, reference};
    let repo = tempfile::tempdir().unwrap();
    let folder = repo.path();
    run_in(folder, "git", &["init", "-q", "-b", "main"]);
    let commit = |n: usize| n.to_string().repeat(40);
    let moved = |to: &str, record: serde_json::Value| {
        fs::write(folder.join(FILE), record.to_string()).unwrap();
        git_in(folder, &["add", FILE]);
        git_in(folder, &["commit", "-q", "-m", &format!("main at {to}")]);
        git_in(folder, &["update-ref", &reference("main"), "HEAD"]);
        git_in(folder, &["rev-parse", "HEAD"])
    };
    // Each form's own way to say what is offered, which this provable does not read.
    let moves: Vec<String> = (1..=4)
        .map(|n| {
            let schema = format!("provable.channel.v{n}");
            let systems = serde_json::json!({ "s": [n] });
            moved(
                &commit(n),
                serde_json::json!({ "schema": schema, "target": "main", "commit": commit(n), "systems": systems }),
            )
        })
        .collect();
    let now = serde_json::json!({
        "schema": "provable.channel.v6", "project": "app", "target": "main", "commit": commit(5), "systems": {},
    });
    let tip = moved(&commit(5), now);
    for (n, at) in moves.iter().chain([&tip]).enumerate() {
        let found = named(folder, "main", &commit(n + 1), &[]).unwrap().unwrap();
        assert_eq!((&found.names, &found.at), (&commit(n + 1), at));
    }
    // A commit it never named: what it names now.
    assert_eq!(
        named(folder, "main", &commit(7), &[]).unwrap().unwrap().names,
        commit(5)
    );
    moved(&commit(8), serde_json::json!({ "schema": "provable.channel.v6" }));
    moved(
        &commit(5),
        serde_json::json!({
            "schema": "provable.channel.v6", "project": "app", "target": "main", "commit": commit(5), "systems": {},
        }),
    );
    assert!(named(folder, "main", &commit(8), &[]).unwrap_err().contains(FILE));
}
