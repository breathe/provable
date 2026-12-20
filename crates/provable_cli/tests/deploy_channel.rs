//! `provable deploy want --channel`: a deployment reads what it wants from a channel, as a
//! machine does for its own configuration, whose target's channel says what it is to run.
//!
//! The command itself, with a home folder of the test's and real Git: a channel is
//! published by hand into a repository (signed commits holding the record), and the
//! deployment is asked what it wants after each thing that happens to the channel.

use provable_cli::channel::{Channel, FLAKE, Offer, System, public_of, reference};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

fn git(dir: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=test", "-c", "user.email=test@example.invalid"])
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A commit of the channel in `repository`, after `parent` when there is one, whose record
/// says `admitted` offers the system `path` as `system`, signed with `key` when one is given.
fn channel_commit(repository: &Path, parent: Option<&str>, admitted: &str, path: &str, key: Option<&Path>) -> String {
    let channel = Channel {
        target: "machine".into(),
        commit: admitted.into(),
        source: None,
        systems: [(
            "test-system".to_owned(),
            System {
                offers: [(
                    "system".to_owned(),
                    Offer::Build {
                        build: "system".into(),
                        path: path.into(),
                        drv: format!("{path}.drv"),
                        binary_cache: "file:///the/channels/cache".into(),
                        nar_hash: format!("sha256-of-{path}"),
                    },
                )]
                .into(),
            },
        )]
        .into(),
    };
    let work = tempfile::tempdir().unwrap();
    let record = work.path().join("channel.json");
    let flake = work.path().join("flake.nix");
    // As a gate writes it once every reader reads `provable.channel.v5`: naming what the
    // build's path holds.
    let written = String::from_utf8(channel.encode().unwrap()).unwrap();
    let hashed = written.replace("provable.channel.v4", "provable.channel.v5").replace(
        "\"build\":\"system\"",
        &format!("\"build\":\"system\",\"nar_hash\":\"sha256-of-{path}\""),
    );
    std::fs::write(&record, hashed).unwrap();
    std::fs::write(&flake, FLAKE).unwrap();
    let blob = |file: &Path| git(repository, &["hash-object", "-w", file.to_str().unwrap()]);
    let listed = format!(
        "100644 blob {}\tchannel.json\n100644 blob {}\tflake.nix\n",
        blob(&record),
        blob(&flake)
    );
    let listing = work.path().join("tree");
    std::fs::write(&listing, listed).unwrap();
    let tree = {
        let output = Command::new("git")
            .arg("-C")
            .arg(repository)
            .arg("mktree")
            .stdin(std::fs::File::open(&listing).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let mut arguments: Vec<String> = vec![];
    if let Some(key) = key {
        arguments.extend([
            "-c".into(),
            "gpg.format=ssh".into(),
            "-c".into(),
            format!("user.signingkey={}", key.display()),
        ]);
    }
    arguments.extend([
        "commit-tree".into(),
        tree,
        "-m".into(),
        format!("machine at {admitted}"),
    ]);
    if let Some(parent) = parent {
        arguments.extend(["-p".into(), parent.into()]);
    }
    if key.is_some() {
        arguments.push("-S".into());
    }
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    git(repository, &arguments)
}

#[test]
fn a_deployment_wants_what_its_channel_offers_and_only_what_was_signed_and_comes_after() {
    let home = tempfile::tempdir().unwrap();
    let publisher = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let repository = publisher.path();
    git(repository, &["init", "-q", "-b", "main"]);
    let key = keys.path().join("channel");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let public = public_of(&key).unwrap();
    let url = repository.display().to_string();
    let channel = reference("machine");

    let deploy = |arguments: &[&str]| -> Output {
        Command::new(provable())
            .arg("deploy")
            .args(arguments)
            .env("HOME", home.path())
            .output()
            .unwrap()
    };
    let want = |name: &str, more: &[&str]| {
        deploy(
            &[
                &[
                    "want",
                    name,
                    "--channel",
                    &url,
                    "--target",
                    "machine",
                    "--system",
                    "test-system",
                    "--signed-by",
                    &public,
                    "--command",
                    "/bin/switch",
                ][..],
                more,
            ]
            .concat(),
        )
    };
    let status =
        |name: &str| -> serde_json::Value { serde_json::from_slice(&deploy(&["status", name]).stdout).unwrap() };
    let wanted = |name: &str| {
        let status = status(name);
        (
            status["wanted"]["commit"].as_str().map(str::to_owned),
            status["wanted"]["path"].as_str().map(str::to_owned),
            status["refused"].as_str().map(str::to_owned),
        )
    };
    let offer = ["--offer", "system"];

    // What is wanted is told or read from a channel, never both.
    let both = want("machine", &["--offer", "system", "--path", "/nix/store/told"]);
    assert_eq!(both.status.code(), Some(2), "{both:?}");
    assert!(
        String::from_utf8_lossy(&both.stderr).contains("takes no --commit and no --path"),
        "{both:?}"
    );

    // No channel published yet: nothing is wanted, and that is no failure.
    let none = want("machine", &offer);
    assert!(none.status.success(), "{none:?}");
    assert!(String::from_utf8_lossy(&none.stdout).contains("yet"), "{none:?}");
    assert_eq!(wanted("machine"), (None, None, None));

    // The channel names a signed commit: the deployment wants the admitted commit's offer,
    // fetched from the cache the record names, and is pending.
    let first = channel_commit(repository, None, "admitted-one", "/nix/store/one-system", Some(&key));
    git(repository, &["update-ref", &channel, &first]);
    let took = want("machine", &offer);
    assert!(took.status.success(), "{took:?}");
    assert_eq!(
        wanted("machine"),
        (Some("admitted-one".into()), Some("/nix/store/one-system".into()), None)
    );
    let now = status("machine");
    assert_eq!(
        (now["pending"].as_bool(), now["wanted"]["from"].as_str()),
        (Some(true), Some("file:///the/channels/cache"))
    );
    // And with the hash the record names for what the path holds, which what is fetched is
    // compared with.
    assert_eq!(
        now["wanted"]["nar_hash"].as_str(),
        Some("sha256-of-/nix/store/one-system")
    );
    // Where it is fetched from is the machine's to say, over the record.
    let mine = want(
        "machine",
        &["--offer", "system", "--from", "file:///this/machines/cache"],
    );
    assert!(mine.status.success(), "{mine:?}");
    assert_eq!(
        status("machine")["wanted"]["from"].as_str(),
        Some("file:///this/machines/cache")
    );

    // Someone who can write the ref moves it to a commit no pinned key signed: not accepted,
    // and the status says why; what is wanted is what was accepted before.
    let unsigned = channel_commit(
        repository,
        Some(&first),
        "never-admitted",
        "/nix/store/evil-system",
        None,
    );
    git(repository, &["update-ref", &channel, &unsigned]);
    let refused = want("machine", &offer);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let (commit, path, why) = wanted("machine");
    assert_eq!(
        (commit.as_deref(), path.as_deref()),
        (Some("admitted-one"), Some("/nix/store/one-system"))
    );
    assert!(
        why.as_deref()
            .is_some_and(|why| why.contains(&unsigned) && why.contains("is not signed by a key named for it")),
        "{why:?}"
    );
    // A wait for a commit the deployment does not want ends at once with that reason.
    let waited = deploy(&["wait", "machine", "--commit", "never-admitted", "--timeout", "30"]);
    assert!(!waited.status.success(), "{waited:?}");
    assert!(
        String::from_utf8_lossy(&waited.stderr).contains("is not signed by a key named for it")
            || String::from_utf8_lossy(&waited.stdout).contains("is not signed by a key named for it"),
        "{waited:?}"
    );

    // Or to a signed commit that does not come after the one accepted (an earlier state of
    // the channel, or another history): signed though it is, the machine is not led back.
    let aside = channel_commit(repository, None, "admitted-before", "/nix/store/old-system", Some(&key));
    git(repository, &["update-ref", &channel, &aside]);
    let refused = want("machine", &offer);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let (commit, _, why) = wanted("machine");
    assert_eq!(commit.as_deref(), Some("admitted-one"));
    assert!(
        why.as_deref()
            .is_some_and(|why| why.contains("does not come after") && why.contains(&first)),
        "{why:?}"
    );

    // The gate admits the next commit and moves the channel forward, signed: accepted, the
    // reason is gone, and the new path is wanted.
    let second = channel_commit(
        repository,
        Some(&first),
        "admitted-two",
        "/nix/store/two-system",
        Some(&key),
    );
    git(repository, &["update-ref", &channel, &second]);
    let took = want("machine", &offer);
    assert!(took.status.success(), "{took:?}");
    assert_eq!(
        wanted("machine"),
        (Some("admitted-two".into()), Some("/nix/store/two-system".into()), None)
    );

    // A deployment that names an offer the channel does not have is told what it has.
    let other = want("other", &["--offer", "home"]);
    assert_eq!(other.status.code(), Some(1), "{other:?}");
    let (commit, _, why) = wanted("other");
    assert_eq!(commit, None);
    assert!(
        why.as_deref()
            .is_some_and(|why| why.contains("no \"home\"") && why.contains("it offers: system")),
        "{why:?}"
    );
}
