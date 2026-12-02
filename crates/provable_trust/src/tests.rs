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
