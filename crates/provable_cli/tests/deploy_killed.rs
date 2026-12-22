//! A run of a deployment killed outright while its command runs on: the command itself, with
//! a home folder of the test's. The next run waits for that command and then calls it
//! again, and never beside it.

use provable_cli::deploy::{Deployment, STATE, status, want};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

fn until(what: &str, there: &dyn Fn() -> bool) {
    let began = Instant::now();
    while !there() {
        assert!(began.elapsed() < Duration::from_secs(30), "not in time: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A deployment `app` under `root` whose command says in `log` when it begins and ends, and
/// what it read of its standard input, and ends once `go` is there.
fn declare(root: &Path, work: &Path, service: Option<&str>) -> (PathBuf, PathBuf) {
    let (log, go) = (work.join("log"), work.join("go"));
    let command = work.join("command");
    fs::write(
        &command,
        format!(
            "#!/bin/sh\necho \"begins with '$(cat)'\" >> '{log}'\nwhile [ ! -e '{go}' ]; do sleep 0.02; done\necho ends >> '{log}'\n",
            log = log.display(),
            go = go.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&command, fs::Permissions::from_mode(0o755)).unwrap();
    want(
        root,
        &Deployment {
            name: "app".into(),
            repository: None,
            target: "main".into(),
            commit: "one".into(),
            path: "/nix/store/app-one".into(),
            command: command.display().to_string(),
            log: None,
            timeout: None,
            verify: None,
            retry_interval: None,
            qualified_authority: None,
            routes: None,
            qualified_remote: None,
            approved_by: vec![],
            approve_authority: None,
            service: service.map(str::to_owned),
            from: None,
            from_authority: None,
            nar_hash: None,
            verify_detached: false,
            state: STATE,
        },
    )
    .unwrap();
    (log, go)
}

fn a_killed_runs_command_is_waited_for(service: Option<&str>) {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join(".local/state");
    if let Some(service) = service {
        let folder = state.join("provable-service");
        fs::create_dir_all(&folder).unwrap();
        let declared = serde_json::json!({
            "schema": "provable.service.v1",
            "name": service,
            "label": service,
            "stop": ["true"],
            "start": ["true"],
        });
        fs::write(folder.join(format!("{service}.json")), declared.to_string()).unwrap();
    }
    let root = state.join("provable-deploy");
    let (log, go) = declare(&root, work.path(), service);
    let said = || fs::read_to_string(&log).unwrap_or_default();
    let run = || {
        Command::new(provable())
            .args(["deploy", "run", "app"])
            .env("HOME", work.path())
            .env("XDG_STATE_HOME", &state)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };

    let mut killed = run();
    until("the command runs", &|| said() == "begins with ''\n");
    killed.kill().unwrap();
    killed.wait().unwrap();

    // The command runs on, so what it does is under way and not cut short; and the next run
    // waits for it.
    let next = run();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(said(), "begins with ''\n", "the command was called beside itself");
    if service.is_none() {
        let now = status(&root, "app").unwrap();
        assert!(!now.done && now.cut_short.is_none(), "{now:?}");
    }
    fs::write(&go, "").unwrap();
    let ended = next.wait_with_output().unwrap();
    let told = String::from_utf8(ended.stderr).unwrap();
    assert!(ended.status.success(), "{told}");
    assert!(told.contains("waiting for"), "{told}");
    assert!(told.contains("was cut short"), "{told}");
    assert_eq!(said(), "begins with ''\nends\nbegins with ''\nends\n");
    let now = status(&root, "app").unwrap();
    assert!(now.done && now.cut_short.is_none(), "{now:?}");
}

#[test]
fn a_killed_deployments_command_is_waited_for_and_then_called_again() {
    a_killed_runs_command_is_waited_for(None);
}

/// A service it replaces is not started by the next run while the command still replaces it.
#[test]
fn a_killed_deployments_command_keeps_the_turn_of_the_service_it_replaces() {
    a_killed_runs_command_is_waited_for(Some("app-service"));
}
