use crate::*;
use std::fs;
use std::path::Path;

fn sh(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

/// Whether process `pid` still exists, waiting a little for its new parent to reap it.
fn exists(pid: i32) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        let pid = Pid::from_raw(pid).unwrap();
        if matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH)) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// The process id a script wrote to `file`, once it has.
fn pid_in(file: &Path) -> i32 {
    let started = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(file)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "no pid in {file:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn limits(timeout_ms: Option<u64>, grace_ms: u64) -> Limits {
    Limits {
        timeout: timeout_ms.map(Duration::from_millis),
        grace: Duration::from_millis(grace_ms),
    }
}

#[test]
fn an_exit_is_reported_and_nothing_is_signalled() {
    let never = AtomicBool::new(false);
    let ended = run(sh("exit 3"), limits(None, 100), &never).unwrap();
    assert_eq!(ended.reason, Reason::Exited);
    assert_eq!(ended.status.unwrap().code(), Some(3));
    assert!(!ended.strays && ended.gone && ended.signals.is_empty(), "{ended:?}");
}

#[test]
fn a_timeout_stops_the_whole_group_including_a_background_job() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!("sleep 100 & echo $! > {pid_file:?}; sleep 100");
    let never = AtomicBool::new(false);
    let started = Instant::now();
    let ended = run(sh(&script), limits(Some(300), 1000), &never).unwrap();
    let background = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::TimedOut);
    assert_eq!(ended.signals, ["TERM"]);
    assert!(ended.gone && started.elapsed() < Duration::from_secs(3), "{ended:?}");
    assert!(!exists(background), "the background sleep {background} is gone");
}

#[test]
fn a_group_that_ignores_term_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    // The trap is in place before the timeout can fire.
    let script = format!("trap '' TERM; echo $$ > {ready:?}; while :; do sleep 1; done");
    let never = AtomicBool::new(false);
    let ended = run(sh(&script), limits(Some(300), 300), &never).unwrap();
    pid_in(&ready);
    assert_eq!(ended.reason, Reason::TimedOut);
    assert_eq!(ended.signals, ["TERM", "KILL"], "{ended:?}");
    assert!(ended.gone);
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&ended.status.unwrap()),
        Some(9)
    );
}

#[test]
fn an_interrupt_stops_the_group() {
    let flag = Arc::new(AtomicBool::new(false));
    let raise = Arc::clone(&flag);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        raise.store(true, Ordering::SeqCst);
    });
    let ended = run(sh("sleep 100"), limits(None, 1000), &flag).unwrap();
    assert_eq!(ended.reason, Reason::Interrupted);
    assert!(ended.gone, "{ended:?}");
}

#[test]
fn strays_left_by_an_exit_are_stopped_and_named() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!("sleep 100 & echo $! > {pid_file:?}; exit 0");
    let never = AtomicBool::new(false);
    let ended = run(sh(&script), limits(None, 1000), &never).unwrap();
    let stray = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::Exited);
    assert_eq!(ended.status.unwrap().code(), Some(0));
    assert!(ended.strays && ended.gone, "{ended:?}");
    assert!(!exists(stray));
}

#[test]
fn a_program_that_cannot_start_is_an_error() {
    let never = AtomicBool::new(false);
    assert!(run(Command::new("/nonexistent/program"), Limits::default(), &never).is_err());
}

/// A process that moves itself into a process group of its own (`setpgid`), as `cargo nextest`
/// does with each test, is followed out of the group and stopped. (Not the shell's `set -m`:
/// some shells without a terminal leave background jobs in the group.)
#[test]
fn a_job_in_its_own_group_is_followed_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        r#"/usr/bin/perl -MPOSIX -e 'setpgid(0, 0); exec @ARGV' sleep 100 & echo $! > {pid_file:?}; sleep 100"#
    );
    let never = AtomicBool::new(false);
    let ended = run(sh(&script), limits(Some(500), 1000), &never).unwrap();
    let job = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::TimedOut);
    assert!(ended.gone, "{ended:?}");
    if cfg!(target_os = "macos") {
        assert_eq!(ended.containment, Containment::Followed);
        let found = ended.outside.iter().find(|o| o.pid == job);
        assert!(found.is_some_and(|o| !o.name.is_empty()), "{ended:?}");
        assert!(!exists(job), "the job {job} in its own group is gone");
    } else {
        unfollowed(&ended, job);
    }
}

/// Where processes are not followed out of the group (everywhere but macOS until cgroup v2):
/// the run says the group alone held it, names nothing outside, and the escaped process is
/// still running, so the test stops it.
fn unfollowed(ended: &Supervision, escaped: i32) {
    assert_eq!(ended.containment, Containment::Group, "{ended:?}");
    assert!(ended.outside.is_empty(), "{ended:?}");
    let pid = Pid::from_raw(escaped).unwrap();
    assert!(
        rustix::process::test_kill_process(pid).is_ok(),
        "{escaped} left the group and is not followed, so it still runs"
    );
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    assert!(!exists(escaped));
}

/// A daemon that leaves by the usual double fork and `setsid`, its starters exiting once the
/// daemon is up, is followed, stopped and named as a stray. Each starter stays a moment after
/// its fork: one that forks and exits before it is watched leaves its child unseen, which is
/// the race `follow_macos` names and no test can hold.
#[test]
fn a_daemon_that_calls_setsid_is_followed_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        r#"/usr/bin/perl -MPOSIX -e 'sub leave {{ select(undef, undef, undef, 0.3); exit }} fork and leave; POSIX::setsid(); fork and leave; open F, ">", $ARGV[0]; print F $$; close F; sleep 100' {pid_file:?}; while [ ! -s {pid_file:?} ]; do :; done; exit 0"#
    );
    let never = AtomicBool::new(false);
    let ended = run(sh(&script), limits(None, 1000), &never).unwrap();
    let daemon = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::Exited);
    assert!(ended.gone, "{ended:?}");
    if cfg!(target_os = "macos") {
        assert!(ended.strays, "{ended:?}");
        assert!(ended.outside.iter().any(|o| o.pid == daemon), "{ended:?}");
        assert!(!exists(daemon), "the daemon {daemon} is gone");
    } else {
        unfollowed(&ended, daemon);
    }
}

/// A process outside the group that ignores `SIGTERM` gets `SIGKILL`, like the group.
#[test]
fn a_process_outside_the_group_that_ignores_term_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // It ignores TERM and leaves the group before it says so; only then does the leader exit.
    let script = format!(
        r#"/usr/bin/perl -MPOSIX -e '$SIG{{TERM}} = "IGNORE"; setpgid(0, 0); open F, ">", $ARGV[0]; print F $$; close F; exec "sleep", "100"' {pid_file:?} & while [ ! -s {pid_file:?} ]; do :; done; exit 0"#
    );
    let never = AtomicBool::new(false);
    let ended = run(sh(&script), limits(None, 300), &never).unwrap();
    let job = pid_in(&pid_file);
    assert!(ended.gone, "{ended:?}");
    if cfg!(target_os = "macos") {
        assert!(ended.strays, "{ended:?}");
        assert_eq!(ended.signals, ["TERM", "KILL"], "{ended:?}");
        assert!(!exists(job));
    } else {
        unfollowed(&ended, job);
    }
}
