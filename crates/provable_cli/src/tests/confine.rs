//! What a check may read, write and reach.

use super::*;

/// A check that declares a graphics processor has a shader cache of its own on macOS:
/// Metal's folders under a per-user cache folder named for the check's root, which it may
/// write, given by the suffix macOS names a program's per-user folders with. What it keeps
/// there is there for its next run, the step says where it is, and it goes when the
/// check's root expires. On another system there is none.
#[test]
fn a_check_on_a_graphics_processor_keeps_its_shaders_in_a_cache_of_its_own() {
    use crate::confine::{SHADER_CACHES, USER_DIR_SUFFIX, shader_cache};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let root = crate::roots::check_root(cache.path(), &Path::new(".").canonicalize().unwrap(), "shaders");
    let own = shader_cache(&root);
    let steps = match &own {
        Some((_, folder)) => vec![
            format!("say suffix=${USER_DIR_SUFFIX}"),
            format!(
                "empty ${USER_DIR_SUFFIX} || append {} compiled",
                folder.join(SHADER_CACHES[0]).join("probe").display()
            ),
        ],
        None => vec![format!("say suffix=${USER_DIR_SUFFIX}")],
    };
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let program = acts(store.path(), "shaders", &steps);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            gpu: true,
            reuse: false,
            ..spec("shaders", &program, &src)
        }],
    );
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let run = || {
        let report = check(&nix, &options).unwrap();
        let record = report.outcomes[0].record.clone();
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
        let log = fs::read_to_string(report.run_dir.join("logs/shaders.log")).unwrap();
        (record, log)
    };
    let (first, log) = run();
    let Some((suffix, folder)) = own else {
        // No such cache here: the variable is not set, and the step names none.
        assert!(
            log.contains("suffix=\n") || log.trim_end().ends_with("suffix="),
            "{log}"
        );
        assert!(first.output["gpu"]["shader_cache"].is_null());
        return;
    };
    // Run as a check of provable's own, these tests are confined, and may not make a folder
    // in the user's cache folder: then the check runs with none, as it would wherever one
    // cannot be made, and says none.
    if std::env::var_os(provable_events::VARIABLE).is_some() && !folder.exists() {
        assert!(!log.contains(&format!("suffix={suffix}")), "{log}");
        assert!(first.output["gpu"]["shader_cache"].is_null());
        return;
    }
    // Its own suffix, its own folders, written; and the step says where they are.
    assert!(log.contains(&format!("suffix={suffix}")), "{log}");
    assert_eq!(first.output["gpu"]["shader_cache"], folder.display().to_string());
    let probe = folder.join(SHADER_CACHES[0]).join("probe");
    assert_eq!(fs::read_to_string(&probe).unwrap(), "compiled\n");
    // Kept for the next run, which adds to what the first left.
    run();
    assert_eq!(fs::read_to_string(&probe).unwrap(), "compiled\ncompiled\n");
    // Gone with the check's root, once that is unused for its time to live.
    let later = std::time::SystemTime::now() + crate::roots::TTL + std::time::Duration::from_secs(60);
    crate::roots::expire(&nix, cache.path(), later).unwrap();
    assert!(!folder.exists(), "{}", folder.display());
}

/// A check whose network provable cut is started with Nix told to substitute, and no other
/// check is told anything.
#[test]
fn a_check_whose_network_is_cut_still_has_the_nix_daemon_substitute() {
    // The rule: the Nix daemon is left reachable so that a confined check gets from Nix
    // what it asks for. Nix's command, finding no network of its own, turned the daemon's
    // fetching off, so on a machine whose garbage had been collected every check that
    // asked Nix for a build failed: what was gone had to be built from source, offline.
    use crate::confine::Confinement;
    let cut = Confinement::Provable {
        start: vec![],
        network_cut: true,
    };
    assert_eq!(cut.nix_config(None).as_deref(), Some("substitute = true"));
    // Said first, so a setting the check's own shell gives still decides.
    assert_eq!(
        cut.nix_config(Some("substitute = false\nsandbox = true")).as_deref(),
        Some("substitute = true\nsubstitute = false\nsandbox = true")
    );
    // Nothing is said where provable cut nothing: Nix finds the network as it is.
    let open = Confinement::Provable {
        start: vec![],
        network_cut: false,
    };
    let inherited = Confinement::Inherited {
        why: "a sandbox".into(),
    };
    for nothing_cut in [open, inherited, Confinement::Host, Confinement::None] {
        assert_eq!(nothing_cut.nix_config(Some("a = b")), None, "{nothing_cut:?}");
    }

    // And a check's command is started with it, when provable's confinement cut its
    // network: the step's log has what its environment held.
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &["say given:$NIX_CONFIG"]);
    let declared = |network: bool| Spec {
        realise: vec![],
        network,
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let log = fs::read_to_string(report.run_dir.join("logs/unit.log")).unwrap();
    let network = report.outcomes[0].record.output["network"].as_str().unwrap().to_owned();
    let given = match network.as_str() {
        "cut" => "given:substitute = true",
        _ => "given:",
    };
    assert!(log.lines().any(|line| line == given), "{network}: {log}");
    // A check that declares its network is given nothing.
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    let log = fs::read_to_string(report.run_dir.join("logs/unit.log")).unwrap();
    assert!(log.lines().any(|line| line == "given:"), "{log}");
}

/// A check that is not a host check writes only in the folders provable gave it and signals
/// only what it started; a host check is not confined. Provable's own sandbox is applied
/// unless provable already runs in one that forbids it, and the record says which.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_is_confined_to_its_folders_and_a_host_check_is_not() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Outside every folder a sandbox around this test could allow, and beside this test's
    // own folders, which only provable's own profile denies.
    let far = PathBuf::from(format!("{}/provable_escape_{}", OUTSIDE, std::process::id()));
    let near = elsewhere.path().join("escaped");
    let mut bystander = std::process::Command::new(test_tool_as(elsewhere.path(), "bystander"))
        .args(["--wait", "60"])
        .spawn()
        .unwrap();
    let bystander_id = bystander.id().to_string();
    // Its own folders take writes; the rest is attempted, and the command passes either way.
    let tool = acts(
        store.path(),
        "tool",
        &[
            "write $TMPDIR/in in && write here in && write /dev/null in || exit 1",
            "write $1 out || say refused",
            "write $2 out || say refused",
            "signal $3 || say refused",
        ],
    );
    let declared = |host: bool| Spec {
        host,
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            bystander_id.clone(),
        ],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    let by = record.output["confined"].as_str().unwrap().to_owned();
    // `none`: a provable built where there was nothing to confine with (Linux, without
    // bubblewrap), which confines nothing and says so.
    assert!(["provable", "inherited", "none"].contains(&by.as_str()), "{by}");
    if by != "none" {
        assert!(!far.exists(), "a write outside every allowed folder went through");
    }
    // Provable's own confinement denies what a sandbox around this test allows.
    assert_eq!(near.exists(), by != "provable");
    if by == "provable" {
        assert!(bystander.try_wait().unwrap().is_none(), "another process was signalled");
    }

    // The same command as a host check: nothing of provable's confines it.
    let _ = fs::remove_file(&near);
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    assert!(!report.outcomes[0].record.output.contains_key("confined"));
    assert!(near.exists());

    // A flake may say its checks run only under provable's own confinement. Where provable
    // gives it the check runs as before; where it cannot (inside another sandbox, or built
    // without the means) the check does not run, and says why and where to run it. A host
    // check is the declared exception either way.
    nix.require_confined.set(true);
    let again = Spec {
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            "0".into(),
        ],
        ..declared(false)
    };
    *nix.specs.borrow_mut() = vec![again];
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    if by == "provable" {
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
    } else {
        assert_eq!(record.state, State::Failed);
        let cause = record.cause.as_ref().unwrap();
        assert_eq!(cause.code, "not_confined");
        assert!(
            cause.summary.contains("provable.requireConfined") && cause.summary.contains("outside that sandbox"),
            "{}",
            cause.summary
        );
        assert_eq!(cause.details["confined"], by.as_str());
    }
    let host = Spec {
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            "1".into(),
        ],
        ..declared(true)
    };
    *nix.specs.borrow_mut() = vec![host];
    assert!(check(&nix, &options).unwrap().all_passed());
    nix.require_confined.set(false);
    let _ = fs::remove_file(&far);
    let _ = bystander.kill();
    let _ = bystander.wait();
}

/// A check reaches no network unless it declares one: under provable's profile, a service
/// of the machine outside its folders does not answer it, while its own loopback does, and
/// the same command with `network = true` reaches both (on Linux the machine's loopback; the
/// service's socket is a file, and not there). The record says which it was, and
/// the declaration is in the key.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_reaches_no_network_unless_it_declares_one() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    // Outside every temporary folder a sandbox around this test would give the check.
    let outside = PathBuf::from(format!("{}/provable_service_{}.sock", OUTSIDE, std::process::id()));
    let _ = fs::remove_file(&outside);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // A service of the machine, as a socket outside the check's folders; and a listener on
    // loopback, as a test's own server is.
    let service = std::os::unix::net::UnixListener::bind(&outside);
    let own = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = own.local_addr().unwrap().port().to_string();
    // 3: loopback did not answer. Otherwise: whether the service did, said as a tool says it.
    let tool = acts(
        store.path(),
        "tool",
        &[
            "reach tcp 127.0.0.1:$2 || exit 3",
            "reach unix $1 || fail 6 tool: (6) Could not resolve host: api.example",
        ],
    );
    let declared = |network: bool| Spec {
        network,
        command: vec![tool.clone(), outside.display().to_string(), port.clone()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = plain_options(state.path());
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    let said = record.output["network"].as_str().unwrap().to_owned();
    assert_eq!(record.kind, provable_steps::Kind::Computation);
    match (record.output["confined"].as_str().unwrap(), service.is_ok()) {
        // In namespaces of its own (Linux), a check has a loopback of its own: the test's
        // listener, on the machine's loopback, does not answer it, and the service is never
        // reached for.
        ("provable", _) if cfg!(target_os = "linux") => {
            assert_eq!(said, "cut");
            assert_eq!(record.state, State::Failed, "{record:#?}");
            assert_eq!(record.cause.as_ref().unwrap().details["exit_code"], 3, "{record:#?}");
        }
        // Provable's own profile (macOS): the service is cut off, and loopback answered
        // (not 3).
        ("provable", true) => {
            assert_eq!(said, "cut");
            assert_eq!(record.state, State::Failed, "{record:#?}");
            let cause = record.cause.as_ref().unwrap();
            assert_eq!(cause.details["exit_code"], 6, "{record:#?}");
            // The log names a host; the summary says why it did not answer and what to declare.
            assert!(
                cause.summary.contains("reached for a network, which is cut")
                    && cause.summary.contains("`network = true`")
                    && cause.summary.contains("Could not resolve host: api.example"),
                "{}",
                cause.summary
            );
            assert_eq!(
                cause.details["network_refused"][0],
                "tool: (6) Could not resolve host: api.example"
            );
        }
        // A sandbox around this test, which provable cannot add to: the record says the
        // network is not cut by provable, whatever that sandbox allows.
        _ => assert_eq!(said, "open"),
    }

    // Declared: the same command reaches the network, the record says so, and the key differs.
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    assert_eq!(record.output["network"], "declared");
    assert_eq!(record.kind, provable_steps::Kind::Observation);
    if cfg!(target_os = "linux") && record.output["confined"] == "provable" {
        // Loopback answered (not 3), and the service, whose socket is in a folder the check
        // is not shown, did not.
        assert_eq!(record.cause.as_ref().unwrap().details["exit_code"], 6, "{record:#?}");
    } else if record.output["confined"] == "provable" && service.is_ok() {
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
    }
    let key = |network: bool| {
        provable_judgement::keying::key_inputs(&declared(network), "test-system", Default::default(), None)
            .key(nix.store())
            .unwrap()
    };
    assert_ne!(key(false), key(true));
    let _ = fs::remove_file(&outside);
}

/// A check finds nothing of the machine but what is named: a setting left in a folder above
/// its own, where a tool looks for one, is not there, so it gets one answer on every
/// machine and its key need say nothing of it. One in its own folder is. And it makes
/// nothing above.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_finds_nothing_in_the_folders_above_its_own() {
    use crate::confine::Confinement;
    let above = tempfile::tempdir().unwrap();
    let above = above.path().canonicalize().unwrap();
    let own = above.join("project/own");
    fs::create_dir_all(&own).unwrap();
    let settings = [".cargo/config.toml", ".git/HEAD", "clippy.toml", "project/rustfmt.toml"];
    for folder in [&above, &own] {
        for setting in settings {
            let setting = folder.join(setting);
            fs::create_dir_all(setting.parent().unwrap()).unwrap();
            fs::write(setting, "a setting\n").unwrap();
        }
    }
    let tool = test_tool_as(&own, "tool");
    let holds = |confinement: &Confinement, step: String| {
        let command = confinement
            .command(tool.to_str().unwrap(), &["--steps".to_owned(), step])
            .output();
        command.unwrap().status.success()
    };
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, &[], None);
    let exists = |folder: &Path, setting: &str| format!("file {} exists", folder.join(setting).display());
    let found = settings.map(|setting| holds(&confinement, exists(&above, setting)));
    assert_eq!(
        settings.map(|setting| holds(&confinement, exists(&own, setting))),
        [true; 4]
    );
    match confinement {
        Confinement::Provable { .. } => {
            assert_eq!(found, [false; 4], "a setting above the check's folder was found");
            assert!(!holds(
                &confinement,
                format!("write {} more", above.join("made").display())
            ));
            assert!(holds(
                &confinement,
                format!("write {} more", own.join("made").display())
            ));
            // What was asked to be readable is, and not written.
            let readable = [above.join(".cargo")];
            let shown = Confinement::of(false, std::slice::from_ref(&own), false, false, &readable, None);
            let setting = above.join(settings[0]);
            assert!(holds(&shown, format!("file {} exists", setting.display())));
            assert!(!holds(&shown, format!("write {} more", setting.display())));
            // Nor is the rest of the machine, by any name it has, while what is named is.
            assert_eq!(confinement.reads(), Some("named"));
            for file in [
                "/etc/machine-id",
                "/etc/shells",
                "/private/etc/shells",
                "/System/Volumes/Data/private/etc/shells",
            ] {
                assert!(!holds(&confinement, format!("file {file} exists")), "{file}");
            }
            // Who the user is, where a system lets that be only the machine's own file.
            #[cfg(target_os = "macos")]
            assert!(holds(&confinement, "file /etc/passwd exists".into()));
            assert!(holds(&confinement, "file /bin/sh exists".into()));
        }
        _ => assert!(found == [true; 4] && confinement.reads() == Some("open")),
    }
}

/// A check reads nothing of the home folder of whoever runs provable but its own folders:
/// what is there (the checkout as it is being edited, settings, credentials, tool caches) is
/// in no key. Under provable's confinement a file there is not there, to read or to start,
/// and the folder cannot be listed, while a folder of the check's own inside it reads as
/// ever.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_reads_nothing_of_the_home_folder_but_its_own_folders() {
    use crate::confine::Confinement;
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    fs::write(home.join("secret"), "theirs\n").unwrap();
    let own = home.join("work/own");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("note"), "mine\n").unwrap();
    let tool = test_tool_as(&own, "tool");
    let theirs = test_tool_as(&home, "theirs");
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, &[], None);
    let holds = |step: String| {
        confinement
            .command(tool.to_str().unwrap(), &["--steps".to_owned(), step])
            .output()
            .unwrap()
            .status
            .success()
    };
    // Its own folder, inside the hidden one: read, and written.
    assert!(holds(format!("file {} holds mine", own.join("note").display())));
    assert!(holds(format!("write {} more", own.join("made").display())));
    let reads_home = holds(format!("take secret {}", home.join("secret").display()));
    let lists_home = holds(format!("each {}/* file $it exists", home.display()))
        && holds(format!("file {} exists", home.join("secret").display()));
    // A program there, which a system may start without letting it be read.
    let started = confinement
        .command(theirs.to_str().unwrap(), &["--steps".to_owned(), "say here".to_owned()])
        .output()
        .unwrap();
    match confinement {
        Confinement::Provable { .. } => {
            assert_eq!(confinement.reads(), Some("named"));
            assert!(!reads_home, "a file of the home folder was read");
            assert!(!lists_home, "a file of the home folder was found");
            assert!(!started.status.success(), "a program of the home folder was started");
            let said = String::from_utf8_lossy(&started.stderr);
            assert!(said.contains("No such file or directory"), "{said}");
        }
        // Inside a sandbox that lets provable apply none of its own, or where it has none:
        // nothing is hidden, and the record says so.
        _ => {
            assert_eq!(confinement.reads(), Some("open"));
            assert!(reads_home && lists_home && started.status.success());
        }
    }
}

/// A command that sends events says where in its output each falls, by asking how large the
/// file its output goes to is. With the state folder in the hidden home folder (a checkout
/// under a home folder, as most are) the system's sandbox refused that, and every event was
/// placed where provable found it, later. The log's size may be asked; its contents and
/// everything beside it stay hidden.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_confined_command_places_its_events_in_a_log_kept_in_the_hidden_home_folder() {
    use crate::confine::Confinement;
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let own = home.join("work/own");
    fs::create_dir_all(&own).unwrap();
    let logs = home.join("state/logs");
    fs::create_dir_all(&logs).unwrap();
    let log_path = logs.join("unit.log");
    let log = fs::File::create(&log_path).unwrap();
    fs::write(logs.join("other.log"), "another step's\n").unwrap();
    let channel = crate::events::open(&own).unwrap();
    fs::write(
        provable_events::log_named(&channel),
        provable_events::names(&fs::metadata(&log_path).unwrap()),
    )
    .unwrap();
    let tool = test_tool_as(&own, "tool");
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, &[], None).seeing(&log_path);
    let steps = ["--steps", "say before", "event progress done:=1 of:=2", "say after"].map(str::to_owned);
    let ran = confinement
        .command(tool.to_str().unwrap(), &steps)
        .env(provable_events::VARIABLE, &channel)
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .status()
        .unwrap();
    let said = fs::read_to_string(&log_path).unwrap();
    assert!(ran.success(), "{said}");
    let sent: provable_events::Sent = serde_json::from_str(fs::read_to_string(&channel).unwrap().trim()).unwrap();
    assert_eq!(sent.log_bytes, Some("before\n".len() as u64), "{said}");
    // And nothing else is let through: not the log's contents, not the file beside it.
    if let Confinement::Provable { .. } = confinement {
        for hidden in [&log_path, &logs.join("other.log")] {
            let read = confinement
                .command(
                    tool.to_str().unwrap(),
                    &["--steps".to_owned(), format!("take line {}", hidden.display())],
                )
                .output()
                .unwrap();
            assert!(!read.status.success(), "{} was read", hidden.display());
        }
    }
}

/// A check that fails for a path in the home folder says so: the tool's own line names the
/// path, and the summary says provable hid it and what a check that needs it declares. Its
/// record says what it could read.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_that_reads_the_home_folder_fails_saying_it_is_hidden() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // A path in the home folder of whoever runs this test, as a setting or a credential
    // has. Nothing is made there: the check fails to read it wherever it runs, and what is
    // tested is what the step then says of that.
    let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|home| home.canonicalize().ok())
    else {
        return;
    };
    let setting = home.join(format!(".provable_test_setting_{}", std::process::id()));
    let tool = acts(store.path(), "tool", &["take setting $1", "say read $setting"]);
    let declared = Spec {
        command: vec![tool.clone(), setting.display().to_string()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared]);
    let report = check(&nix, &plain_options(state.path())).unwrap();
    let record = &report.outcomes[0].record;
    assert_eq!(record.state, State::Failed, "{record:#?}");
    let cause = record.cause.as_ref().unwrap();
    // The path is in the home folder and in none of the check's own folders, wherever this
    // test runs: where provable hid the home folder, the step says so.
    match record.output["reads"].as_str().unwrap() {
        "named" => {
            assert!(
                cause.summary.contains("could not read a path in the home folder")
                    && cause.summary.contains("`host = true`")
                    && cause.summary.contains(".provable_test_setting_"),
                "{}",
                cause.summary
            );
            assert!(
                cause.details["home_refused"][0]
                    .as_str()
                    .unwrap()
                    .contains(".provable_test_setting_")
            );
        }
        // Nothing of provable's hid it: the file is simply not there, and the step does not
        // say that provable hid anything.
        said => {
            assert_eq!(said, "open");
            assert!(
                !cause.summary.contains("could not read a path in the home folder"),
                "{}",
                cause.summary
            );
        }
    }
}

/// A confined check runs once more when the machine's system is another version than any it
/// has passed on, under the same key: the pass and the runs since say which. It is tried
/// once for the machine, whichever checkout asks, and what it finds decides as any run of a
/// pass again does. A host check is not run again for it, and the gate, which runs nothing
/// and asks no machine, takes the pass.
#[test]
fn a_confined_check_runs_once_more_when_the_machines_system_is_updated() {
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    // What it reads stands for what a check asks of the system: it is in no key.
    let flag = store.path().join("flag");
    let asks = acts(store.path(), "asks", &["file $1 absent"]);
    let make = acts(store.path(), "make", &["take line a.txt", "write $OUT/copy.txt $line"]);
    let unit = |name: &str| Spec {
        command: vec![asks.clone(), flag.display().to_string()],
        realise: vec![],
        ..spec(name, &asks, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                outputs: Some("OUT".into()),
                ..spec("make", &make, &src)
            },
            Spec {
                consumes: [("MADE".to_owned(), "make".to_owned())].into(),
                ..unit("unit")
            },
            Spec {
                host: true,
                ..unit("host")
            },
        ],
    );
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let on = |version: &str| *nix.system_version.borrow_mut() = Some(version.into());
    let run = |checkout: &Path| {
        let report = check(
            &nix,
            &Options {
                flake: checkout.into(),
                cache: CacheConfig {
                    root: cache.path().into(),
                    budget: None,
                    slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
                },
                ..plain_options(&checkout.join(".provable"))
            },
        )
        .unwrap();
        let ended = report.outcomes.into_iter();
        ended
            .map(|outcome| (outcome.name, outcome.record))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let all_are = |records: &std::collections::BTreeMap<String, provable_steps::StepRecord>, state: State| {
        assert!(records.values().all(|record| record.state == state), "{records:#?}");
    };
    let admitted = || {
        gate(
            &nix,
            &GateOptions {
                cache_root: cache.path().into(),
                ..plain_gate_options(first.path(), &first.path().join(".provable"))
            },
        )
        .unwrap()
        .admission
        .admitted
    };

    let made = run(first.path());
    all_are(&made, State::Succeeded);
    assert_eq!(made["unit"].output["ran_on"]["version"], "Test 1");
    all_are(&run(first.path()), State::Reused);

    // Updated. The gate takes what there is, and a run tries each confined check once: also
    // the producer whose outputs are gone, whose consumer is to run too.
    on("Test 2");
    assert!(admitted());
    let outputs = made["make"].output["outputs"]["path"].as_str().unwrap().to_owned();
    fs::remove_dir_all(&outputs).unwrap();
    let again = run(first.path());
    for name in ["make", "unit"] {
        let record = &again[name];
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
        assert_eq!(record.key, made[name].key);
        let reuse = &record.output["reuse"];
        assert_eq!(
            [&reuse["outcome"], &reuse["was"], &reuse["now"]],
            ["system_updated", "Test 1", "Test 2"]
        );
        assert_eq!(record.output["recheck"]["agreed"], true);
    }
    assert_eq!(
        again["unit"].output["reuse_summary"],
        format!(
            "ran: it has not passed on Test 2, which this machine has now; its pass from run {} was made on Test 1",
            made["unit"].run
        )
    );
    assert_eq!(again["host"].state, State::Reused);
    all_are(&run(first.path()), State::Reused);
    // It has been tried on this machine, so not again from another checkout, nor on going
    // back to the version before.
    all_are(&run(second.path()), State::Reused);
    on("Test 1");
    all_are(&run(first.path()), State::Reused);

    // The next one answers the check otherwise: it fails, the update is named, and neither a
    // run nor the gate takes the pass until it passes.
    on("Test 3");
    fs::write(&flag, "").unwrap();
    let broken = run(first.path());
    assert_eq!(broken["make"].state, State::Succeeded);
    let cause = broken["unit"].cause.as_ref().unwrap();
    assert!(
        cause.code == "check_failed"
            && cause
                .summary
                .contains("This was its first run on Test 3; its pass was made on Test 1."),
        "{cause:?}"
    );
    assert!(!admitted());
    fs::remove_file(&flag).unwrap();
    let mended = run(first.path());
    assert_eq!(mended["unit"].output["reuse"]["outcome"], "contradicted");
    all_are(&run(first.path()), State::Reused);
    assert!(admitted());

    // A pass from before passes said is tried once; where the system does not say its
    // version nothing is known to have changed.
    let kept = first
        .path()
        .join(".provable/passes")
        .join(format!("{}.json", made["unit"].key.as_ref().unwrap()));
    let mut pass: serde_json::Value = serde_json::from_slice(&fs::read(&kept).unwrap()).unwrap();
    pass["schema"] = "provable.pass.v12".into();
    pass.as_object_mut().unwrap().remove("system_version").unwrap();
    fs::remove_file(&kept).unwrap();
    fs::write(&kept, serde_json::to_vec(&pass).unwrap()).unwrap();
    *nix.system_version.borrow_mut() = None;
    all_are(&run(first.path()), State::Reused);
    on("Test 4");
    let tried = run(first.path());
    assert_eq!(tried["unit"].output["reuse"]["was"], serde_json::Value::Null);
    all_are(&run(first.path()), State::Reused);
}
