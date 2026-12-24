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
    assert!(
        refusal.to_string().contains("no route for the authority \"deployer\""),
        "{refusal}"
    );
    let refusal = routes.acquire("cache-reader").unwrap_err();
    assert!(matches!(refusal, Refusal::Unreadable { .. }), "{refusal}");
    // A folder is had as a file is, when it and everything in it are its owner's alone.
    let folder = dir.path().join("config");
    fs::create_dir_all(folder.join("inner")).unwrap();
    fs::write(folder.join("inner/token"), "").unwrap();
    let modes = |top: u32, inner: u32, file: u32| {
        fs::set_permissions(&folder, fs::Permissions::from_mode(top)).unwrap();
        fs::set_permissions(folder.join("inner"), fs::Permissions::from_mode(inner)).unwrap();
        fs::set_permissions(folder.join("inner/token"), fs::Permissions::from_mode(file)).unwrap();
        Routes::parse(&format!("tool={}", folder.display()))
            .unwrap()
            .acquire("tool")
    };
    assert_eq!(modes(0o700, 0o700, 0o600).unwrap().file, folder);
    let exposed = modes(0o700, 0o700, 0o644).unwrap_err();
    assert!(
        matches!(&exposed, Refusal::Exposed { file, mode: 0o644, .. } if file.ends_with("inner/token")),
        "{exposed}"
    );
    assert!(matches!(
        modes(0o755, 0o700, 0o600),
        Err(Refusal::Exposed { mode: 0o755, .. })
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

/// A machine may write its routes down in one file both this and other programs read:
/// each authority with its form, its source and, when it has them, its domain and the
/// authority it is had from. A use then names the whole chain, root first. A chain that is
/// broken, circular or leaves its domain is refused, as is a form not built yet and a file
/// others can write.
#[test]
fn a_routes_file_names_each_authority_s_chain_and_domain() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key");
    fs::write(&key, "").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let file = dir.path().join("routes.json");
    let write = |authorities: serde_json::Value| {
        let written = serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": "/run/current-system/sw/bin/hardware-key",
            "authorities": authorities,
        });
        fs::write(&file, written.to_string()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        Routes::read(&file)
    };
    let route = |domain: &str, parent: Option<&str>, form: &str| serde_json::json!({ "domain": domain, "parent": parent, "form": form, "source": key });

    let routes = write(serde_json::json!({
        "home-root": route("home", None, "file"),
        "home-cloud": route("home", Some("home-root"), "file"),
        "cache-writer": route("home", Some("home-cloud"), "file"),
        "work-root": route("work", None, "file"),
        "stray": route("home", Some("work-root"), "file"),
        "orphan": route("home", Some("nobody"), "file"),
        "enclave": route("home", None, "hardware"),
    }))
    .unwrap();
    assert_eq!(
        routes.helper.as_ref().unwrap().program,
        Path::new("/run/current-system/sw/bin/hardware-key")
    );
    assert_eq!(routes.named().count(), 7);
    let acquired = routes.acquire("cache-writer").unwrap();
    assert_eq!(acquired.chain, ["home-root", "home-cloud", "cache-writer"]);
    assert_eq!(acquired.domain.as_deref(), Some("home"));
    assert!(
        acquired
            .used()
            .starts_with("home: home-root > home-cloud > cache-writer (key file "),
        "{}",
        acquired.used()
    );
    // A root is its own chain.
    assert_eq!(routes.acquire("work-root").unwrap().chain, ["work-root"]);

    let refused = |name: &str| routes.acquire(name).unwrap_err().to_string();
    assert!(
        refused("stray").contains("a chain stays in one domain"),
        "{}",
        refused("stray")
    );
    assert!(refused("orphan").contains("\"nobody\", which this machine has no route for"));
    assert!(refused("enclave").contains("cannot use yet"), "{}", refused("enclave"));
    let circular = write(serde_json::json!({
        "a": route("home", Some("b"), "file"),
        "b": route("home", Some("a"), "file"),
    }))
    .unwrap();
    assert!(
        circular
            .acquire("a")
            .unwrap_err()
            .to_string()
            .contains("had from itself")
    );

    // What is written wrongly is refused where it is read.
    assert!(
        write(serde_json::json!({ "a": { "form": "file", "source": "relative" } }))
            .unwrap_err()
            .contains("not an absolute path")
    );
    assert!(write(serde_json::json!({ "a": { "form": "paper", "source": "/x" } })).is_err());
    assert!(write(serde_json::json!({ "a": { "form": "file", "source": "/x", "secret": "s" } })).is_err());
    write(serde_json::json!({ "a": route("home", None, "file") })).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(
        Routes::read(&file)
            .unwrap_err()
            .contains("others than its owner can write it")
    );

    // Routes given for one run stand over the file's, name by name.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let other = dir.path().join("other");
    fs::write(&other, "").unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    let over = Routes::read(&file)
        .unwrap()
        .with(Routes::parse(&format!("a={}", other.display())).unwrap());
    assert_eq!(over.acquire("a").unwrap().file, other);
}

/// The same for a caller that builds an environment and starts the child by other means:
/// what is ambient for the families is gone, by name and by prefix, their tools point at
/// nothing, and what was given is where its tool looks.
#[test]
fn an_environment_is_made_without_what_is_ambient() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("git-config");
    fs::write(&file, "").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let identity = Routes::parse(&format!("identity={}", file.display()))
        .unwrap()
        .acquire("identity")
        .unwrap();
    let base = [
        ("PATH", "/bin"),
        ("ANTHROPIC_API_KEY", "leaked"),
        ("TF_TOKEN_app_terraform_io", "leaked"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "credential.helper"),
        ("GIT_CONFIG_VALUE_0", "leaked"),
        ("CARGO_REGISTRIES_MINE_TOKEN", "leaked"),
        ("DOCKER_CONFIG", "leaked"),
        ("TFX", "kept: no pattern names it"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()));
    let made = environment(
        base.clone(),
        &FAMILIES,
        &[Given {
            acquired: &identity,
            delivery: Delivery::GIT_CONFIG,
        }],
    );
    let value = |name: &str| made.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert!(made.iter().all(|(_, value)| value != "leaked"), "{made:?}");
    for gone in [
        "ANTHROPIC_API_KEY",
        "TF_TOKEN_app_terraform_io",
        "GIT_CONFIG_KEY_0",
        "CARGO_REGISTRIES_MINE_TOKEN",
    ] {
        assert_eq!(value(gone), None, "{gone}");
    }
    assert_eq!(value("PATH"), Some("/bin"));
    assert_eq!(value("TFX"), Some("kept: no pattern names it"));
    assert_eq!(value("DOCKER_CONFIG"), Some("/var/empty"));
    assert_eq!(value("GIT_CONFIG_GLOBAL"), file.to_str());
    assert_eq!(value("KUBECONFIG"), Some("/dev/null"));
    // A caller adds what it knows of as a family of its own.
    const MINE: Family = Family {
        name: "mine",
        remove: &["TF*"],
        point_away: &[],
    };
    let all: Vec<Family> = FAMILIES.iter().copied().chain([MINE]).collect();
    assert!(environment(base, &all, &[]).iter().all(|(name, _)| name != "TFX"));
}

/// Whether a machine has an authority can be asked without using it, whatever its form; and
/// a hardware key's public key is had from the machine's helper.
#[test]
fn an_authority_is_checked_without_being_used() {
    let dir = tempfile::tempdir().unwrap();
    let handle = dir.path().join("handle");
    fs::write(&handle, "opaque").unwrap();
    let helper = dir.path().join("helper");
    fs::write(
        &helper,
        "#!/bin/sh\n[ \"$1\" = public ] && [ \"$(cat \"$2\")\" = opaque ] && echo 'ecdsa-sha2-nistp256 AAAA' && exit 0\necho 'helper: no such key' >&2; exit 1\n",
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let file = dir.path().join("routes.json");
    let written = serde_json::json!({
        "schema": "provable.routes.v1",
        "helper": helper,
        "authorities": {
            "root": { "domain": "home", "form": "hardware", "source": handle },
            "sealed": { "domain": "home", "parent": "root", "form": "sealed", "source": handle },
            "gone": { "domain": "home", "form": "sealed", "source": dir.path().join("absent") },
        },
    });
    fs::write(&file, written.to_string()).unwrap();
    let routes = Routes::read(&file).unwrap();

    let had = routes.check("sealed").unwrap();
    assert_eq!(
        (had.form, had.chain.as_slice()),
        (Form::Sealed, &["root".to_owned(), "sealed".to_owned()][..])
    );
    assert_eq!(routes.check("root").unwrap().form, Form::Hardware);
    assert!(matches!(routes.check("gone"), Err(Refusal::Unreadable { .. })));
    assert!(matches!(routes.check("nobody"), Err(Refusal::NoRoute { .. })));
    // A hardware key is never read, so it is not acquired; checking it is enough to know.
    assert!(matches!(routes.acquire("root"), Err(Refusal::NotBuilt { .. })));

    assert_eq!(routes.public_key("root").unwrap(), "ecdsa-sha2-nistp256 AAAA");
    assert!(
        routes
            .public_key("sealed")
            .unwrap_err()
            .contains("only a key the hardware holds")
    );
}

/// A signature the Mac's Secure Enclave made over a commit, kept here: the SSH signature
/// built around it is one `ssh-keygen` verifies for that commit and refuses for another.
/// The numbers of this one need no padding; that a number with its top bit set gets a zero
/// byte before it, and one with leading zeros loses them, is checked beside it.
#[test]
fn an_ssh_signature_is_built_around_a_hardware_key_s_raw_signature() {
    use crate::hardware::{armor, signed_data};
    let public = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBE7z/UhlMmA3UlSiB8OATVP7QSoy0Ph1bHbO0Vf+lBNBVLJKKGscxMwCFUpC7ZfjlRmeBWdx6nAKtDFYabcOf5Y=";
    let raw_hex = "6cfe194f99e4a78c329fd33896bb852de0e337e52b2a14da76983d7105dc43bc6ea60344ca9376c9fec3351ee328233e86f9675501793559105ecf21309336da";
    let raw: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&raw_hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let raw = <[u8; 64]>::try_from(raw.as_slice()).unwrap();
    let commit = "tree 14cb8df0e16b2c0e7427b97264c7b07b7797d6a5\nauthor provable <provable@localhost> 1700000000 +0000\ncommitter provable <provable@localhost> 1700000000 +0000\n\na channel commit\n";
    // What the key was asked to sign for that commit.
    use sha2::Digest;
    let asked: String = sha2::Sha256::digest(signed_data("git", commit.as_bytes()))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        asked,
        "5655173fda6ef520fd85b6c85a1eb1b5a2035d2104cfc52f8d94fe08b5aa8227"
    );

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("sig"), armor(public, "git", &raw).unwrap()).unwrap();
    fs::write(dir.path().join("allowed"), format!("gate {public}\n")).unwrap();
    let verify = |message: &str| {
        let mut child = Command::new("ssh-keygen")
            .args(["-Y", "verify", "-f", "allowed", "-I", "gate", "-n", "git", "-s", "sig"])
            .current_dir(dir.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), message.as_bytes()).unwrap();
        child.wait().unwrap().success()
    };
    assert!(verify(commit));
    assert!(!verify("another commit\n"));

    // The same signature under another key's name is refused where it is made.
    assert!(
        armor("ssh-ed25519 AAAA", "git", &raw)
            .unwrap_err()
            .contains("not an ecdsa-sha2-nistp256")
    );
}

/// A sealed secret is unsealed by the machine's helper for whoever acquires it, into a file
/// in a folder only this user can enter, and is gone when the last holder of it is. A
/// record of its use names the sealed box, not where it was unsealed.
#[test]
fn a_sealed_secret_is_unsealed_for_as_long_as_it_is_held() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let sealed = dir.path().join("credentials.sealed");
    fs::write(&sealed, "box:the secret").unwrap();
    // The helper: opens a box of its own kind and refuses any other.
    let helper = dir.path().join("helper");
    fs::write(
        &helper,
        "#!/bin/sh\n[ \"$1\" = open ] || exit 2\ncase \"$(cat \"$2\")\" in\n  box:*) printf '%s' \"$(cat \"$2\" | cut -c5-)\" ;;\n  *) echo 'helper: not a sealed box' >&2; exit 1 ;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let file = dir.path().join("routes.json");
    let write = |helper: Option<&Path>, sealed: &Path| {
        let written = serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": { "cache-writer": { "domain": "home", "form": "sealed", "source": sealed } },
        });
        fs::write(&file, written.to_string()).unwrap();
        Routes::read(&file).unwrap()
    };

    let acquired = write(Some(&helper), &sealed).acquire("cache-writer").unwrap();
    assert_eq!(fs::read_to_string(&acquired.file).unwrap(), "the secret");
    assert_eq!(fs::metadata(&acquired.file).unwrap().mode() & 0o777, 0o600);
    let folder = acquired.file.parent().unwrap().to_path_buf();
    assert_eq!(fs::metadata(&folder).unwrap().mode() & 0o777, 0o700);
    assert!(!acquired.file.starts_with(dir.path()));
    assert_eq!(
        acquired.used(),
        format!("home: cache-writer (sealed in {})", sealed.display())
    );
    // A copy holds it too; it goes with the last one.
    let copy = acquired.clone();
    drop(acquired);
    assert!(copy.file.exists());
    drop(copy);
    assert!(!folder.exists());

    // What the helper will not open, and a machine with no helper, are refused, saying why.
    let stray = dir.path().join("stray");
    fs::write(&stray, "nonsense").unwrap();
    let refused = write(Some(&helper), &stray)
        .acquire("cache-writer")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("not a sealed box"), "{refused}");
    let refused = write(None, &sealed).acquire("cache-writer").unwrap_err().to_string();
    assert!(refused.contains("no helper"), "{refused}");
}

/// A machine makes what its routes keep with its helper: a secret sealed into a box, a key
/// made and its handle kept, each in a new file only its owner reads and never written over.
#[test]
fn a_secret_is_sealed_and_a_key_made_into_new_files() {
    use crate::hardware::{Helper, keep};
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("helper");
    fs::write(
        &program,
        "#!/bin/sh\ncase \"$1\" in\n  seal) printf 'box:'; cat ;;\n  make-key) echo '{\"handle\":\"aGFuZGxl\\/Zm9v\",\"public\":\"ecdsa-sha2-nistp256 AAAA\"}' ;;\n  *) exit 2 ;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let helper = Helper { program };

    let sealed = helper.seal(b"a third party's secret").unwrap();
    assert_eq!(sealed, b"box:a third party's secret");
    let out = dir.path().join("credentials.sealed");
    keep(&out, &sealed).unwrap();
    assert_eq!(fs::metadata(&out).unwrap().mode() & 0o777, 0o600);
    assert!(keep(&out, b"again").unwrap_err().contains("exists"), "not written over");
    assert_eq!(fs::read(&out).unwrap(), sealed);

    // The handle as the helper's JSON gives it, escapes undone.
    assert_eq!(
        helper.make_key().unwrap(),
        ("aGFuZGxl/Zm9v".to_owned(), "ecdsa-sha2-nistp256 AAAA".to_owned())
    );
}

/// One answer of a server that stands for a vault: the status and the body.
type Answer = (u16, String);

/// What answers one request: given its first line, its headers and its body.
type Answering = Box<dyn Fn(&str, &str, &str) -> Answer + Send>;

/// A server on this machine that answers each request in turn with what `answers` gives
/// for it (the request's first line, its headers and its body), then ends. Its address.
fn serve(answers: Vec<Answering>) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        for answer in answers {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let (mut headers, mut length) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                headers.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let (status, said) = answer(first.trim(), &headers, &String::from_utf8_lossy(&body));
            let mut stream = reader.into_inner();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
                said.len()
            )
            .unwrap();
        }
    });
    (address, served)
}

/// A hardware key's public half, as a real one is written, a helper that "signs" with it,
/// and the key's handle.
fn hardware_in(dir: &Path) -> (String, PathBuf, PathBuf) {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ecdsa", "-b", "256", "-N", "", "-C", "", "-f"])
        .arg(dir.join("root"))
        .status()
        .unwrap();
    assert!(made.success());
    let public = fs::read_to_string(dir.join("root.pub")).unwrap().trim().to_owned();
    let helper = dir.join("helper");
    fs::write(
        &helper,
        format!("#!/bin/sh\ncase \"$1\" in\n  public) echo '{public}' ;;\n  sign) cat > /dev/null; printf 'S%.0s' $(seq 64) ;;\n  *) exit 2 ;;\nesac\n"),
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let handle = dir.join("root.handle");
    fs::write(&handle, "a handle").unwrap();
    (public, helper, handle)
}

/// A secret a vault keeps is had from the route's parent, a key the hardware holds: that key
/// signs a token good for a few minutes, the vault's token service exchanges it for an
/// access token, and that reads the secret, into a private file that goes with the use.
/// Nothing but where the secret is lies on the machine. A step that fails says which, with
/// the service's own answer.
#[test]
fn a_secret_a_vault_keeps_is_had_by_a_token_the_hardware_key_signs() {
    let dir = tempfile::tempdir().unwrap();
    let (public, helper, handle) = hardware_in(dir.path());

    // What the provider is given of the key: its two coordinates, and the name tokens use.
    let key = vault::jwk(&public).unwrap();
    assert_eq!((key["kty"].as_str(), key["crv"].as_str()), (Some("EC"), Some("P-256")));
    assert_eq!(vault::unbase64(key["x"].as_str().unwrap()).unwrap().len(), 32);
    assert_eq!(vault::unbase64(key["y"].as_str().unwrap()).unwrap().len(), 32);
    let kid = vault::key_id(&public);
    assert_eq!(key["kid"].as_str(), Some(kid.as_str()));

    let audience = "//iam.googleapis.com/projects/1/locations/global/workloadIdentityPools/machines/providers/keys";
    let routes_with = |address: &str| {
        let kept = dir.path().join("kept.json");
        fs::write(
            &kept,
            serde_json::json!({
                "schema": "provable.vault.v1",
                "kind": "gcp-secret-manager",
                "issuer": "https://machines.invalid",
                "subject": "machine-1",
                "audience": audience,
                "secret": "projects/p/secrets/s/versions/latest",
                "token_endpoint": format!("{address}/v1/token"),
                "secrets_endpoint": format!("{address}/v1"),
            })
            .to_string(),
        )
        .unwrap();
        let written = dir.path().join("routes.json");
        fs::write(
            &written,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": {
                    "root": { "domain": "home", "parent": null, "form": "hardware", "source": handle },
                    "kept": { "domain": "home", "parent": "root", "form": "vault", "source": kept },
                    "loose": { "domain": "home", "parent": null, "form": "vault", "source": kept },
                },
            })
            .to_string(),
        )
        .unwrap();
        Routes::read(&written).unwrap()
    };

    // The exchange, as the token service sees it, and the read, as the secrets service does.
    let expected_kid = kid.clone();
    let exchange = move |first: &str, _: &str, body: &str| -> Answer {
        assert_eq!(first, "POST /v1/token HTTP/1.1");
        let field = |name: &str| {
            body.split('&')
                .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                .unwrap_or_else(|| panic!("no {name} in {body}"))
                .to_owned()
        };
        assert_eq!(
            field("grant_type"),
            "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Atoken-exchange"
        );
        assert!(field("audience").ends_with("providers%2Fkeys"));
        assert_eq!(
            field("subject_token_type"),
            "urn%3Aietf%3Aparams%3Aoauth%3Atoken-type%3Ajwt"
        );
        let token = field("subject_token");
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3, "{token}");
        let json =
            |part: &str| -> serde_json::Value { serde_json::from_slice(&vault::unbase64(part).unwrap()).unwrap() };
        let (header, claims) = (json(parts[0]), json(parts[1]));
        assert_eq!(
            (header["alg"].as_str(), header["kid"].as_str()),
            (Some("ES256"), Some(expected_kid.as_str()))
        );
        assert_eq!(claims["iss"], "https://machines.invalid");
        assert_eq!(claims["sub"], "machine-1");
        assert_eq!(claims["aud"], format!("https:{audience}"));
        assert_eq!(claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap(), 300);
        // The signature is what the hardware key gave, over the first two parts.
        assert_eq!(vault::unbase64(parts[2]).unwrap(), [b'S'; 64]);
        (
            200,
            serde_json::json!({ "access_token": "minted", "expires_in": 3600 }).to_string(),
        )
    };
    let read = |first: &str, headers: &str, _: &str| -> Answer {
        assert_eq!(first, "GET /v1/projects/p/secrets/s/versions/latest:access HTTP/1.1");
        assert!(headers.contains("Authorization: Bearer minted"), "{headers}");
        // "the secret\n"
        (
            200,
            serde_json::json!({ "payload": { "data": "dGhlIHNlY3JldAo=" } }).to_string(),
        )
    };
    let (address, served) = serve(vec![Box::new(exchange), Box::new(read)]);
    let routes = routes_with(&address);
    let acquired = routes.acquire("kept").unwrap();
    served.join().unwrap();
    assert_eq!(fs::read_to_string(&acquired.file).unwrap(), "the secret\n");
    assert_eq!(
        fs::metadata(&acquired.file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The record names the chain and where the secret is kept, not the secret.
    assert_eq!(acquired.chain, ["root", "kept"]);
    let used = acquired.used();
    assert!(
        used.contains("home: root > kept") && used.contains("vault") && !used.contains("the secret"),
        "{used}"
    );
    let folder = acquired.file.parent().unwrap().to_path_buf();
    drop(acquired);
    assert!(!folder.exists());

    // The vault refuses the exchange: the refusal says which step and what it answered.
    let (address, served) = serve(vec![Box::new(|_: &str, _: &str, _: &str| -> Answer {
        (
            403,
            r#"{"error":"invalid_grant","error_description":"the key is not one the provider has"}"#.into(),
        )
    })]);
    let refusal = routes_with(&address).acquire("kept").unwrap_err().to_string();
    served.join().unwrap();
    assert!(
        refusal.contains("exchanging this machine's token")
            && refusal.contains("answered 403")
            && refusal.contains("not one the provider has"),
        "{refusal}"
    );

    // A token whose key the provider was not given is answered as if the issuer could not
    // be reached: the refusal says what that answer means here.
    let (address, served) = serve(vec![Box::new(|_: &str, _: &str, _: &str| -> Answer {
        (
            400,
            r#"{"error":"invalid_grant","error_description":"Error connecting to the given credential's issuer."}"#
                .into(),
        )
    })]);
    let refusal = routes_with(&address).acquire("kept").unwrap_err().to_string();
    served.join().unwrap();
    assert!(
        refusal.contains("answered 400")
            && refusal.contains("whose key it was not given")
            && refusal.contains("authority jwk"),
        "{refusal}"
    );
    assert!(
        refusal.starts_with("what this machine keeps for the authority"),
        "{refusal}"
    );

    // What a vault keeps is had from a hardware key, and from nothing else.
    let refusal = routes_with("http://127.0.0.1:9").acquire("loose").unwrap_err();
    assert!(
        matches!(&refusal, Refusal::Chain { why, .. } if why.contains("a key the hardware holds")),
        "{refusal}"
    );
}

/// A key a vault signs with is never had, only what it signs: here a GitHub App's own token,
/// which GitHub exchanges for one good where the app is installed, no wider than the route
/// says. That last token is what the use has. A machine the key is not granted to is told so
/// by the vault, and GitHub is not asked.
#[test]
fn an_apps_token_is_made_by_a_key_the_vault_signs_with() {
    use sha2::Digest as _;
    use std::sync::{Arc, Mutex};
    const KEY: &str = "projects/p/locations/global/keyRings/r/cryptoKeys/k/cryptoKeyVersions/1";
    let dir = tempfile::tempdir().unwrap();
    let (_, helper, handle) = hardware_in(dir.path());
    let kept = |address: &str, kind: &str, app: serde_json::Value| {
        let source = dir.path().join("kept.json");
        let said = serde_json::json!({
            "schema": "provable.vault.v1",
            "kind": kind,
            "issuer": "https://machines.invalid",
            "subject": "machine-1",
            "audience": "//iam.googleapis.com/projects/1/locations/global/workloadIdentityPools/m/providers/k",
            "app": app,
            "token_endpoint": format!("{address}/v1/token"),
            "keys_endpoint": format!("{address}/v1"),
        });
        fs::write(&source, said.to_string()).unwrap();
        let written = dir.path().join("routes.json");
        let routes = serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "root": { "domain": "home", "parent": null, "form": "hardware", "source": handle },
                "forge": { "domain": "home", "parent": "root", "form": "vault", "source": source },
            },
        });
        fs::write(&written, routes.to_string()).unwrap();
        Routes::read(&written).unwrap()
    };
    let app = |address: &str| {
        serde_json::json!({
            "client": "Iv1.app", "installation": 42, "key": KEY,
            "repositories": ["one"], "permissions": { "contents": "write" },
            "endpoint": address,
        })
    };
    let exchange =
        || -> Answering { Box::new(|_: &str, _: &str, _: &str| (200, r#"{"access_token":"minted"}"#.to_owned())) };

    // What the vault was asked to sign, for GitHub's side to hold against what it is shown.
    let digest = Arc::new(Mutex::new(String::new()));
    let asked = digest.clone();
    let sign = move |first: &str, headers: &str, body: &str| -> Answer {
        assert_eq!(first, format!("POST /v1/{KEY}:asymmetricSign HTTP/1.1"));
        assert!(headers.contains("Authorization: Bearer minted"), "{headers}");
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        *asked.lock().unwrap() = body["digest"]["sha256"].as_str().unwrap().to_owned();
        // "signed"
        (200, r#"{"signature":"c2lnbmVk"}"#.to_owned())
    };
    let github = move |first: &str, headers: &str, body: &str| -> Answer {
        assert_eq!(first, "POST /app/installations/42/access_tokens HTTP/1.1");
        let own = headers
            .lines()
            .find_map(|line| line.strip_prefix("Authorization: Bearer "))
            .unwrap();
        let (said, signature) = own.rsplit_once('.').unwrap();
        assert_eq!(vault::unbase64(signature).unwrap(), b"signed");
        assert_eq!(
            vault::unbase64(&digest.lock().unwrap()).unwrap(),
            sha2::Sha256::digest(said).to_vec()
        );
        let (header, claims) = said.split_once('.').unwrap();
        let json =
            |part: &str| -> serde_json::Value { serde_json::from_slice(&vault::unbase64(part).unwrap()).unwrap() };
        assert_eq!(json(header)["alg"], "RS256");
        let claims = json(claims);
        assert_eq!(claims["iss"], "Iv1.app");
        // GitHub takes no token that says it is good for more than ten minutes.
        assert!(claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap() <= 600);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            serde_json::json!({ "repositories": ["one"], "permissions": { "contents": "write" } })
        );
        (201, r#"{"token":"for an hour","expires_at":"later"}"#.to_owned())
    };
    let (address, served) = serve(vec![exchange(), Box::new(sign), Box::new(github)]);
    let acquired = kept(&address, "gcp-kms", app(&address)).acquire("forge").unwrap();
    served.join().unwrap();
    assert_eq!(fs::read_to_string(&acquired.file).unwrap(), "for an hour");
    assert_eq!(acquired.chain, ["root", "forge"]);
    assert!(!acquired.used().contains("for an hour"));

    // The key is not granted to this machine.
    let (address, served) = serve(vec![
        exchange(),
        Box::new(|_: &str, _: &str, _: &str| (403, r#"{"error":"PERMISSION_DENIED"}"#.to_owned())),
    ]);
    let refusal = kept(&address, "gcp-kms", app(&address)).acquire("forge").unwrap_err();
    served.join().unwrap();
    let refusal = refusal.to_string();
    assert!(
        refusal.contains(&format!("signing with {KEY}: answered 403")) && refusal.contains("PERMISSION_DENIED"),
        "{refusal}"
    );

    // What names less than one thing, or a kind that does not give it, is asked of no one.
    let nowhere = "http://127.0.0.1:9";
    let mut none = app(nowhere);
    none["repositories"] = serde_json::json!([]);
    for (kind, app, why) in [
        ("gcp-kms", none, "names no repository"),
        ("gcp-kms", serde_json::Value::Null, "names an app"),
        ("gcp-secret-manager", app(nowhere), "names a secret, and no app"),
        ("another", app(nowhere), "knows gcp-secret-manager and gcp-kms"),
    ] {
        let refusal = kept(nowhere, kind, app).acquire("forge").unwrap_err().to_string();
        assert!(refusal.contains(why), "{refusal}");
    }
}
