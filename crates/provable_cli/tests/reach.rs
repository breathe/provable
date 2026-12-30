//! Asking another machine: `provable sample --machine`, a run there read by that machine's own
//! provable, and `provable root`. `ssh` is a script that hands the line it was given to a shell,
//! as the login shell there would be, or fails as `ssh` does when it reaches nothing.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The built command: where nextest put it when the tests run from an archive, else where
/// Cargo built it.
fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

fn sampled(programs: &Path, arguments: &[&str]) -> Output {
    let path = format!("{}:{}", programs.display(), std::env::var("PATH").unwrap());
    Command::new(provable())
        .arg("sample")
        .args(arguments)
        .env("PATH", path)
        .output()
        .unwrap()
}

#[test]
fn a_run_on_another_machine_is_read_there_and_a_machine_not_reached_says_nothing_of_it() {
    let there = tempfile::tempdir().unwrap();
    // A folder whose name a shell would take apart.
    let state = there.path().join("a state $HOME 'folder'");
    let run = state.join("runs/2026-01-01T00-00-00.000Z-1");
    fs::create_dir_all(run.join("events")).unwrap();
    fs::write(
        run.join("events/unit.jsonl"),
        "{\"at\":\"2026-01-01T00:00:01.000Z\",\"log_bytes\":0,\"by\":\"command\",\"event\":{\"kind\":\"progress\",\"done\":3}}\n",
    )
    .unwrap();
    let programs = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(provable(), programs.path().join("provable")).unwrap();
    let ssh = |script: &str| {
        let file = programs.path().join("ssh");
        fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    };
    // The machine is the word before the last, and the line the last.
    ssh("while [ $# -gt 2 ]; do shift; done\n[ \"$1\" = other ] || exit 9\nexec sh -c \"$2\"");
    let state_there = state.to_str().unwrap();
    let asked = [
        "--machine",
        "other",
        "--state",
        state_there,
        "--kind",
        "progress",
        "unit",
    ];
    let found = sampled(programs.path(), &asked);
    assert!(found.status.success(), "{found:?}");
    let sample: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    assert!(sample.to_string().contains("\"done\":3"), "{sample}");
    // It is recorded there, beside the run it read.
    assert!(state.join("samples").is_dir());

    // That machine's own refusal is its answer, with its exit status and its words.
    let none = sampled(
        programs.path(),
        &["--machine", "other", "--state", state_there, "absent"],
    );
    assert_eq!(none.status.code(), Some(1), "{none:?}");
    assert!(
        String::from_utf8_lossy(&none.stderr).contains("recorded anything of absent"),
        "{none:?}"
    );

    // A machine that is not reached is another answer: nothing is said of the run.
    ssh("echo 'ssh: connect to host other: Connection refused' >&2; exit 255");
    let lost = sampled(programs.path(), &asked);
    assert_eq!(lost.status.code(), Some(255), "{lost:?}");
    let error = String::from_utf8_lossy(&lost.stderr);
    assert!(
        error.contains("Connection refused") && error.contains("says nothing of the run"),
        "{error}"
    );

    // And one that names nothing to read there is refused here.
    let vague = sampled(programs.path(), &["--machine", "other", "unit"]);
    assert_eq!(vague.status.code(), Some(2), "{vague:?}");
}

/// Every shell a login shell may be reads each word back as it was given: every printing
/// character there is, alone and among others.
#[test]
fn real_shells_read_each_word_as_it_was_given() {
    let mut words: Vec<String> = (' '..='~').map(|c| c.to_string()).collect();
    words.extend((' '..='~').map(|c| format!("a{c}b")));
    words.extend((' '..='~').map(|c| format!("{c}{c}n")));
    words.extend(["", "~/a", "é $HOME (x)", "=ls", "{a,b}", "%1", "\\'\\"].map(str::to_owned));
    let line = provable_cli::reach::line(&words).unwrap();
    for (shell, defined) in [
        ("sh", "provable() { printf '%s\\n' \"$@\"; }"),
        ("bash", "provable() { printf '%s\\n' \"$@\"; }"),
        ("zsh", "provable() { printf '%s\\n' \"$@\"; }"),
        ("fish", "function provable; printf '%s\\n' $argv; end"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(shell)
            .args(["-c", &format!("{defined}\n{line}")])
            .env("HOME", home.path())
            .output()
            .unwrap_or_else(|error| panic!("{shell}: {error}"));
        let read = String::from_utf8(output.stdout).unwrap();
        let read: Vec<&str> = read.strip_suffix('\n').unwrap_or(&read).split('\n').collect();
        assert_eq!(read, words, "{shell}: {}", String::from_utf8_lossy(&output.stderr));
    }
}

/// A machine that restarts while it is asked something ends no connection: `ssh` waits for
/// ever unless it was told to notice.
#[test]
fn a_machine_that_goes_away_while_its_root_service_is_asked_ends_the_wait() {
    let programs = tempfile::tempdir().unwrap();
    let ssh = programs.path().join("ssh");
    fs::write(
        &ssh,
        "#!/bin/sh\ncase \"$*\" in *ServerAliveInterval=*) exit 255 ;; esac\nsleep 5\nexit 7\n",
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", programs.path().display(), std::env::var("PATH").unwrap());
    let lost = Command::new(provable())
        .args(["root", "pending", "other"])
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(lost.status.code(), Some(2), "{lost:?}");
    let error = String::from_utf8_lossy(&lost.stderr);
    assert!(
        error.contains("connection to it was lost") && error.contains("may have been done"),
        "{error}"
    );
}
