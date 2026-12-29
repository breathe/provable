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
pub(crate) fn pid_in(file: &Path) -> i32 {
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

/// The variables that make this test binary, run again, play a part in a test: which part,
/// and the file a process says its id in.
const ROLE: &str = "PROVABLE_SUPERVISE_TEST_ROLE";
const PID_FILE: &str = "PROVABLE_SUPERVISE_TEST_PID_FILE";

/// This test binary, started again to play `role`: what a test supervises is a process of
/// its own making, which leaves its group or its session as a real one does, with no other
/// program between (a shell cannot leave its group, and a tool to do it is not on every
/// machine).
pub(crate) fn actor(role: &str, pid_file: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "tests::an_actor_plays_its_part", "--nocapture"])
        .env(ROLE, role)
        .env(PID_FILE, pid_file);
    command
}

/// No test of its own: what this binary does when a test started it with a role. Without
/// one it does nothing.
// A part starts another and goes: what it leaves behind is what the tests supervise.
#[allow(clippy::zombie_processes)]
#[test]
fn an_actor_plays_its_part() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let pid_file = std::path::PathBuf::from(std::env::var(PID_FILE).unwrap());
    let start = |role: &str| actor(role, &pid_file).spawn().unwrap();
    let says_its_id = || fs::write(&pid_file, std::process::id().to_string()).unwrap();
    let stays = || std::thread::sleep(Duration::from_secs(100));
    // Long enough for whoever follows this process to see what it started before it goes.
    let lingers = || std::thread::sleep(Duration::from_millis(300));
    // A leader waits for what it started to say its id, and no longer than a test may take.
    let waits = || {
        pid_in(&pid_file);
    };
    match role.as_str() {
        // A leader whose job moves into a group of its own; both stay.
        "starts_a_job" => {
            let job = start("a_job");
            fs::write(&pid_file, job.id().to_string()).unwrap();
            stays();
        }
        "a_job" => {
            rustix::process::setpgid(None, None).unwrap();
            stays();
        }
        // A leader that exits once the daemon it started is up: the usual double start and
        // new session, each starter gone a moment after.
        "starts_a_daemon" => {
            start("leaves_its_session");
            waits();
        }
        "starts_a_daemon_and_stays" => {
            start("leaves_its_session");
            waits();
            stays();
        }
        "leaves_its_session" => {
            start("becomes_a_daemon");
            lingers();
        }
        "becomes_a_daemon" => {
            rustix::process::setsid().unwrap();
            start("a_daemon");
            lingers();
        }
        "a_daemon" => {
            says_its_id();
            stays();
        }
        // One that leaves a program behind which holds a processor, for as long as a test
        // that failed to stop it would want at most.
        "starts_a_load" => {
            start("a_load");
            waits();
        }
        "a_load" => {
            says_its_id();
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(30) {
                std::hint::spin_loop();
            }
        }
        // A leader that exits once its job, which ignores TERM and has left the group, says so.
        "starts_one_that_ignores_term" => {
            start("ignores_term");
            waits();
        }
        "ignores_term" => {
            let asked = std::sync::Arc::new(AtomicBool::new(false));
            signal_hook::flag::register(signal_hook::consts::SIGTERM, asked).unwrap();
            rustix::process::setpgid(None, None).unwrap();
            says_its_id();
            stays();
        }
        // A leader that does little itself and waits for a child that does the work.
        "waits_for_work" => {
            start("works").wait().unwrap();
        }
        // A leader that ends once the work is done, and does not wait for whoever did it, as
        // a program that confines a command does.
        "leaves_work" => {
            start("waits_for_work_and_says_so");
            waits();
        }
        "waits_for_work_and_says_so" => {
            start("works").wait().unwrap();
            says_its_id();
        }
        // A command that says which session it is in.
        "says_its_session" => {
            let session = rustix::process::getsid(None).unwrap();
            fs::write(&pid_file, session.as_raw_nonzero().to_string()).unwrap();
        }
        // Work of a known size: memory held for longer than two readings are apart, a file
        // on the disk, and processor time.
        "works" => {
            let held = vec![1u8; WORK_BYTES];
            let mut file = fs::File::create(pid_file.with_extension("written")).unwrap();
            std::io::Write::write_all(&mut file, &held).unwrap();
            file.sync_all().unwrap();
            let used = || rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
            while used().tv_sec < WORK_SECONDS {
                std::hint::black_box(&held);
            }
        }
        other => panic!("no part named {other:?}"),
    }
    std::process::exit(0);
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

/// A command leads a session of its own, which has no terminal, so it runs as it would
/// anywhere else when its caller has one. A check that touched its caller's terminal was
/// once suspended by it for two hours, and would have been for ever.
#[test]
fn a_command_does_not_have_its_callers_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let said = dir.path().join("session");
    let never = AtomicBool::new(false);
    let ended = run(actor("says_its_session", &said), limits(None, 1000), &never).unwrap();
    assert_eq!(pid_in(&said), ended.group, "{ended:?}");
}

/// Commands run beside one another each keep their own exit: no thread takes the end of
/// another's command.
#[test]
fn commands_run_at_once_each_have_their_own_exit() {
    std::thread::scope(|scope| {
        for exit in 1..=8 {
            scope.spawn(move || {
                let never = AtomicBool::new(false);
                for _ in 0..40 {
                    let ended = run(sh(&format!("exit {exit}")), limits(None, 1000), &never).unwrap();
                    assert_eq!(ended.status.unwrap().code(), Some(exit), "{ended:?}");
                }
            });
        }
    });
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

/// What holds a run's processes here.
const HOLDS: Containment = match cfg!(target_os = "macos") {
    true => Containment::Followed,
    false => Containment::Held,
};

/// A process that moves itself into a process group of its own (`setpgid`), as `cargo nextest`
/// does with each test, is stopped with the rest and named.
#[test]
fn a_job_in_its_own_group_is_followed_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let never = AtomicBool::new(false);
    let ended = run(actor("starts_a_job", &pid_file), limits(Some(500), 1000), &never).unwrap();
    let job = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::TimedOut);
    assert!(ended.gone, "{ended:?}");
    assert_eq!(ended.containment, HOLDS);
    let found = ended.outside.iter().find(|o| o.pid == job);
    assert!(found.is_some_and(|o| !o.name.is_empty()), "{ended:?}");
    assert!(!exists(job), "the job {job} in its own group is gone");
}

/// A daemon that leaves by the usual double fork and `setsid`, its starters exiting once the
/// daemon is up, is stopped and named as a stray. Each starter stays a moment after its fork:
/// on macOS one that forks and exits before it is watched leaves its child unseen, which is
/// the race `follow_macos` names and no test can hold.
#[test]
fn a_daemon_that_calls_setsid_is_followed_and_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let never = AtomicBool::new(false);
    let ended = run(actor("starts_a_daemon", &pid_file), limits(None, 1000), &never).unwrap();
    let daemon = pid_in(&pid_file);
    assert_eq!(ended.reason, Reason::Exited);
    assert!(ended.gone, "{ended:?}");
    assert!(ended.strays, "{ended:?}");
    assert!(ended.outside.iter().any(|o| o.pid == daemon), "{ended:?}");
    assert!(!exists(daemon), "the daemon {daemon} is gone");
}

/// Commands run beside one another each stop what they started themselves, and leave what
/// another did, though none of it is in any command's group or session.
#[test]
fn a_command_stops_no_other_commands_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let (waits, leaves) = (dir.path().join("waits"), dir.path().join("leaves"));
    let over = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let other = scope.spawn(|| run(actor("starts_a_daemon_and_stays", &waits), limits(None, 1000), &over).unwrap());
        let daemon = pid_in(&waits);
        let never = AtomicBool::new(false);
        let ended = run(actor("starts_a_daemon", &leaves), limits(None, 1000), &never).unwrap();
        assert!(ended.gone && !exists(pid_in(&leaves)), "{ended:?}");
        assert!(ended.outside.iter().all(|o| o.pid != daemon), "{ended:?}");
        let there = rustix::process::test_kill_process(Pid::from_raw(daemon).unwrap());
        over.store(true, Ordering::SeqCst);
        let other = other.join().unwrap();
        assert!(
            there.is_ok(),
            "the other command's daemon runs until that command is stopped"
        );
        assert!(other.gone && !exists(daemon), "{other:?}");
    });
}

/// Whoever ran a command was killed when the command had exited, and a daemon it started is
/// in no group or session of the command's: a guard, which is told the holder and nothing
/// else, still finds it and stops it.
#[cfg(target_os = "linux")]
#[test]
fn a_guard_stops_what_a_command_that_has_exited_left() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let mut meter = Meter::ready().unwrap();
    let mut session = Session::start(&mut actor("starts_a_daemon", &pid_file)).unwrap();
    let daemon = pid_in(&pid_file);
    while !session.ended(&mut meter).unwrap() {
        std::thread::sleep(POLL);
    }
    let (signals, gone) = stop_left(session.root(), Duration::from_secs(1)).unwrap();
    assert_eq!((signals, gone), (vec!["TERM"], true));
    assert!(!exists(daemon), "the daemon {daemon} is gone");
    assert!(session.close(&mut meter));
}

/// A process outside the group that ignores `SIGTERM` gets `SIGKILL`, like the rest.
#[test]
fn a_process_outside_the_group_that_ignores_term_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // It ignores TERM and leaves the group before it says so; only then does the leader exit.
    let never = AtomicBool::new(false);
    let ended = run(
        actor("starts_one_that_ignores_term", &pid_file),
        limits(None, 300),
        &never,
    )
    .unwrap();
    let job = pid_in(&pid_file);
    assert!(ended.gone, "{ended:?}");
    assert!(ended.strays, "{ended:?}");
    assert_eq!(ended.signals, ["TERM", "KILL"], "{ended:?}");
    assert!(!exists(job));
}

const WORK_BYTES: usize = 64 << 20;
const WORK_SECONDS: i64 = 1;
/// How far below what was used a reading of it may be. Linux gives the time in user code and
/// the time in the system each in ticks of 10 ms, and each is rounded down.
const ROUNDED_AWAY: f64 = 0.02;

/// What a command used is what its children did for it, whether they still run or not: the
/// processor time is the system's own account of it, read before the command is reaped.
#[test]
fn what_a_command_used_holds_what_its_children_did() {
    let dir = tempfile::tempdir().unwrap();
    let never = AtomicBool::new(false);
    let mut told: Vec<Usage> = vec![];
    let ended = run_telling(
        actor("waits_for_work", &dir.path().join("pid")),
        limits(None, 100),
        &never,
        &mut |usage| told.push(usage.clone()),
    )
    .unwrap();
    assert!(ended.status.unwrap().success(), "{ended:?}");
    let used = ended.usage.unwrap();
    let seconds = used.user_seconds + used.system_seconds;
    let least = WORK_SECONDS as f64 - ROUNDED_AWAY;
    assert!((least..10.0).contains(&seconds), "{used:?}");
    assert!(used.memory_peak_bytes >= WORK_BYTES as u64, "{used:?}");
    assert!(used.disk_written_bytes >= WORK_BYTES as u64, "{used:?}");
    assert!(used.whole && used.processes >= 2, "{used:?}");
    // It was told while the work was done, and no count it was told went back.
    let mid = |usage: &Usage| usage.user_seconds + usage.system_seconds;
    assert!(told.len() >= 3 && told.iter().any(|usage| mid(usage) > 0.0), "{told:?}");
    assert!(
        told.iter().all(|usage| mid(usage) <= seconds + ROUNDED_AWAY),
        "{told:?} {used:?}"
    );
    // Only the last may be of a command that has ended: its end can come in the moment
    // before a reading.
    let (_, before) = told.split_last().unwrap();
    assert!(before.iter().all(|usage| !usage.whole), "{told:?}");
    assert!(told.windows(2).all(|pair| mid(&pair[0]) <= mid(&pair[1])), "{told:?}");
    assert!(
        told.iter().any(|usage| usage.memory_bytes >= WORK_BYTES as u64),
        "{told:?}"
    );
}

/// Whether a command has ended is asked twice, and the second time reaps it. One that ends
/// between the two is not reaped there: it is read first, at the next look. Here the first
/// answer is of a command that still runs, and the second would be of one that has ended.
#[cfg(target_os = "macos")]
#[test]
fn a_command_that_ends_between_two_questions_is_read_before_it_is_reaped() {
    use rustix::process::{WaitId, WaitIdOptions, waitid};
    let own_group = |script: &str| {
        use std::os::unix::process::CommandExt;
        sh(script).process_group(0).spawn().unwrap()
    };
    let id = |child: &std::process::Child| i32::try_from(child.id()).unwrap();
    let (mut runs, ended) = (own_group("exec sleep 60"), own_group("exit 0"));
    let there = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    waitid(WaitId::Pid(Pid::from_raw(id(&ended)).unwrap()), there).unwrap();
    let command = id(&ended);
    let mut meter = Meter::of(command).unwrap();
    let mut session = Session::of(ended, id(&runs));
    let first = session.ended(&mut meter).unwrap();
    session.leader = command;
    let next = session.ended(&mut meter).unwrap();
    runs.kill().unwrap();
    runs.wait().unwrap();
    assert!(!first && next);
    assert!(session.status().unwrap().success());
    assert!(meter.usage().unwrap().whole);
}

/// What a command used holds the work of a process that its parent did not wait for: the
/// system adds a process's time to whoever waits for it, and a program that confines a
/// command ends without. On Linux the holder waits for it, so all of it is known.
#[test]
fn work_whose_parent_did_not_wait_for_it_is_in_what_was_used() {
    let dir = tempfile::tempdir().unwrap();
    let never = AtomicBool::new(false);
    let ended = run(
        actor("leaves_work", &dir.path().join("pid")),
        limits(None, 1000),
        &never,
    )
    .unwrap();
    assert!(ended.status.unwrap().success() && ended.gone, "{ended:?}");
    let used = ended.usage.unwrap();
    let seconds = used.user_seconds + used.system_seconds;
    let least = WORK_SECONDS as f64 - ROUNDED_AWAY;
    assert!(used.whole && (least..10.0).contains(&seconds), "{used:?}");
    assert!(used.disk_written_bytes >= WORK_BYTES as u64, "{used:?}");
}

/// Children that each live for less than a reading are in the processor time all the same,
/// and the part that was read is said where there is any that was not.
#[test]
fn children_too_short_to_read_are_in_the_time() {
    let never = AtomicBool::new(false);
    let script = "i=0; while [ $i -lt 300 ]; do (j=0; while [ $j -lt 400 ]; do j=$((j+1)); done); i=$((i+1)); done";
    let ended = run(sh(script), limits(None, 100), &never).unwrap();
    let used = ended.usage.unwrap();
    assert!(used.user_seconds + used.system_seconds > 0.1, "{used:?}");
    match cfg!(target_os = "macos") {
        true => assert!(used.covered.is_some_and(|part| (0.0..=1.0).contains(&part)), "{used:?}"),
        false => assert_eq!(used.covered, None, "{used:?}"),
    }
}

/// The system works out what a process wrote from two counts it does not change together, so
/// a reading made between the two is below zero. That is nothing written yet, and not more
/// than any disk holds.
#[cfg(target_os = "macos")]
#[test]
fn a_count_read_below_zero_is_nothing_written() {
    let mut words = [0; crate::follow::USAGE_WORDS];
    (words[18], words[19]) = (8192, 4096_u64.wrapping_sub(8192));
    let between = crate::follow::counts(&words);
    assert_eq!((between.disk_read, between.disk_written), (8192, 0));
    words[19] = 4096;
    assert_eq!(crate::follow::counts(&words).disk_written, 4096);
}

/// A command that was stopped used what it used.
#[test]
fn a_stopped_command_says_what_it_used() {
    let never = AtomicBool::new(false);
    let ended = run(sh("while :; do :; done"), limits(Some(600), 1000), &never).unwrap();
    assert_eq!(ended.reason, Reason::TimedOut);
    let used = ended.usage.unwrap();
    // How much of the time it had a processor is the machine's to say: a busy one gave it a
    // sixth. A shell that only starts uses a few thousandths.
    assert!(used.user_seconds + used.system_seconds > 0.02, "{used:?}");
}
