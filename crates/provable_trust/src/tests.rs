use super::*;
use std::fs;

/// An authority is had only through a route the machine names, and only from a file that is
/// there and that no one but its owner can read. A refusal says which name, which file and
/// what was found.
#[test]
fn an_authority_is_acquired_by_name_from_a_file_only_its_owner_reads() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("writer");
    fs::write(&key, "[cache]\naws_access_key_id = k\naws_secret_access_key = s\n").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let missing = dir.path().join("reader");
    let routes = Routes::parse(&format!(
        "cache-writer={}, cache-reader={}",
        key.display(),
        missing.display()
    ))
    .unwrap();

    let acquired = routes.acquire("cache-writer").unwrap();
    assert_eq!(
        (acquired.authority.as_str(), acquired.file.as_path()),
        ("cache-writer", key.as_path())
    );
    // What a record says of the use names the authority and the file, not what the file holds.
    assert!(acquired.used().contains("cache-writer") && !acquired.used().contains("aws_secret"));

    let refusal = routes.acquire("deployer").unwrap_err();
    assert!(matches!(&refusal, Refusal::NoRoute { known, .. } if known == &["cache-reader", "cache-writer"]));
    assert!(refusal.to_string().contains("--authority deployer=FILE"), "{refusal}");
    let refusal = routes.acquire("cache-reader").unwrap_err();
    assert!(matches!(refusal, Refusal::Unreadable { .. }), "{refusal}");
    assert!(matches!(
        Routes::parse(&format!("dir={}", dir.path().display()))
            .unwrap()
            .acquire("dir"),
        Err(Refusal::Unreadable { .. })
    ));

    // Readable by the group or by everyone: refused, saying the mode.
    for mode in [0o640, 0o604, 0o644] {
        fs::set_permissions(&key, fs::Permissions::from_mode(mode)).unwrap();
        let refusal = routes.acquire("cache-writer").unwrap_err();
        assert!(
            matches!(refusal, Refusal::Exposed { mode: found, .. } if found == mode),
            "{refusal}"
        );
        assert!(refusal.to_string().contains("chmod 600"), "{refusal}");
    }
}

/// Routes are `NAME=FILE` with an absolute file; anything else is refused where it is read.
#[test]
fn routes_are_names_and_absolute_files() {
    assert!(Routes::parse("").unwrap().is_empty());
    assert!(Routes::parse(" , ").unwrap().is_empty());
    for wrong in ["cache", "cache=relative/file", "=/file", "a b=/file", "cache=/a,other"] {
        assert!(Routes::parse(wrong).unwrap_err().contains("NAME=FILE"), "{wrong}");
    }
    let mut routes = Routes::parse("cache=/one").unwrap();
    routes.add("cache=/two").unwrap();
    assert_eq!(routes, Routes::parse("cache=/two").unwrap());
}

/// A child is started with the authority it was given and no other credential: what the
/// parent had in its environment is gone, the user's own files are not looked at, and the
/// authority's key file is the one credentials file.
#[test]
fn a_child_gets_the_authority_and_nothing_ambient() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("reader");
    fs::write(&key, "").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let acquired = Routes::parse(&format!("cache-reader={}", key.display()))
        .unwrap()
        .acquire("cache-reader")
        .unwrap();
    let seen = |acquired: Option<&Acquired>| {
        let mut command = Command::new("/usr/bin/env");
        // As a parent that has credentials of its own would pass them on.
        command
            .env("AWS_ACCESS_KEY_ID", "leaked-from-parent")
            .env("AWS_SECRET_ACCESS_KEY", "leaked-from-parent")
            .env("AWS_PROFILE", "leaked-from-parent")
            .env("AWS_SESSION_TOKEN", "leaked-from-parent")
            .env("KEPT", "yes");
        deliver(&mut command, acquired);
        let output = command.output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let with = seen(Some(&acquired));
    assert!(!with.contains("leaked-from-parent"), "{with}");
    assert!(
        with.contains(&format!("AWS_SHARED_CREDENTIALS_FILE={}\n", key.display())),
        "{with}"
    );
    assert!(
        with.contains("AWS_CONFIG_FILE=/dev/null\n") && with.contains("KEPT=yes\n"),
        "{with}"
    );
    assert!(with.contains("AWS_EC2_METADATA_DISABLED=true\n"), "{with}");
    let without = seen(None);
    assert!(!without.contains("leaked-from-parent"), "{without}");
    assert!(without.contains("AWS_SHARED_CREDENTIALS_FILE=/dev/null\n"), "{without}");
}

/// A child started with authorities has, of every family of tools, only what it was given:
/// each family's variables are gone or point at nothing, and each authority given is where
/// its tool looks.
#[test]
fn a_started_child_has_no_family_s_ambient_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let key = |name: &str| {
        let file = dir.path().join(name);
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        Routes::parse(&format!("{name}={}", file.display()))
            .unwrap()
            .acquire(name)
            .unwrap()
    };
    let (github, deploy) = (key("github"), key("deploy-key"));
    let seen = |given: &[Given]| {
        let mut command = Command::new("/usr/bin/env");
        // A parent that has something of every family.
        for family in FAMILIES {
            for variable in family.remove {
                command.env(variable, "leaked-from-parent");
            }
            for (variable, _) in family.point_away {
                command.env(variable, "leaked-from-parent");
            }
        }
        command.env("KEPT", "yes");
        start(&mut command, given);
        let output = command.output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };

    // Given nothing: nothing of the parent's, and every tool pointed at nothing.
    let nothing = seen(&[]);
    assert!(!nothing.contains("leaked-from-parent"), "{nothing}");
    for family in FAMILIES {
        for variable in family.remove {
            assert!(
                !nothing.contains(&format!("\n{variable}=")),
                "{} kept {variable}",
                family.name
            );
        }
        for (variable, away) in family.point_away {
            assert!(
                nothing.contains(&format!("{variable}={away}\n")),
                "{} {variable}",
                family.name
            );
        }
    }
    assert!(nothing.contains("KEPT=yes\n"));
    // The places tools are pointed at hold nothing.
    assert_eq!(fs::read("/dev/null").unwrap(), b"");
    assert_eq!(fs::read_dir("/var/empty").unwrap().count(), 0);

    // Given two: each where its tool looks, the rest still nothing.
    let with = seen(&[
        Given {
            acquired: &github,
            delivery: Delivery::GITHUB_CONFIG,
        },
        Given {
            acquired: &deploy,
            delivery: Delivery::SshKey,
        },
    ]);
    assert!(!with.contains("leaked-from-parent"), "{with}");
    assert!(
        with.contains(&format!("GH_CONFIG_DIR={}\n", github.file.display())),
        "{with}"
    );
    assert!(
        with.contains(&format!(
            "GIT_SSH_COMMAND=ssh -F /dev/null -o IdentitiesOnly=yes -i {}\n",
            deploy.file.display()
        )),
        "{with}"
    );
    assert!(with.contains("AWS_SHARED_CREDENTIALS_FILE=/dev/null\n") && with.contains("KUBECONFIG=/dev/null\n"));
    assert!(!with.contains("SSH_AUTH_SOCK="), "{with}");
}

/// What provable's own `nix` calls get: the S3 family's credentials and nothing else of it,
/// with the caller's Git and SSH left for Nix's fetches.
#[test]
fn deliver_touches_only_the_s3_family() {
    let mut command = Command::new("/usr/bin/env");
    command
        .env("SSH_AUTH_SOCK", "/agent")
        .env("GH_TOKEN", "the-callers")
        .env("AWS_PROFILE", "leaked-from-parent");
    deliver(&mut command, None);
    let seen = String::from_utf8(command.output().unwrap().stdout).unwrap();
    assert!(
        seen.contains("SSH_AUTH_SOCK=/agent\n") && seen.contains("GH_TOKEN=the-callers\n"),
        "{seen}"
    );
    assert!(!seen.contains("leaked-from-parent") && seen.contains("AWS_SHARED_CREDENTIALS_FILE=/dev/null\n"));
}
