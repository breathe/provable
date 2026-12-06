//! Restarting a service, with every stage confirmed.
//!
//! Putting a new build or a new configuration of a long-lived program in place means
//! stopping what runs, swapping what it is started from, starting it, and knowing that it
//! runs. Each project that deploys one wrote those steps itself, in shell, and got one
//! wrong in its own way: `launchctl bootout` returns while the job is still ending, so a
//! `bootstrap` straight after it fails with an input/output error, the service is left
//! unloaded, and nothing says so. Here the steps are written once, each one waits for what
//! it did to be true, and a stage that does not get there by its time is a failure that
//! names the stage, never something to carry on past.
//!
//! The stages, for a launchd agent:
//! 1. **Stop**, when its property list changed and it is loaded: `bootout`, then wait until
//!    launchd no longer has the job.
//! 2. **Swap**: the new property list takes the place of the installed one, whole or not at
//!    all.
//! 3. **Start**: `bootstrap` when it was unloaded (by the stop, or found so); when only what
//!    it runs changed, `kickstart -k`, which restarts it in place.
//! 4. **Confirm**: launchd has the job; and, for one that should be running, it runs as a
//!    process that is not the one from before, and still does a while later. A program
//!    that starts and exits at once, because a copy of it already runs outside the agent,
//!    was started and restarted nothing.
//!
//! A command may be given to run while the agent is stopped, between the stop and the
//! start: what replaces the program it runs. One restart of a label runs at a time.
//!
//! For a systemd unit `systemctl restart` already waits for the stop, so the steps are
//! restart and confirm.
//!
//! What asks launchd is a trait, so the tests can stand in a launchd that is slow to let a
//! job go, which is the case the steps exist for.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// What is asked of launchd.
pub trait Launchd {
    /// What `launchctl print` says of the job `target` (`<domain>/<label>`); none when
    /// launchd has no such job.
    fn print(&self, target: &str) -> Option<String>;
    /// Unload the job. That it was not loaded is no error.
    fn bootout(&self, target: &str) -> Result<(), String>;
    /// Load the job `plist` describes into `domain`.
    fn bootstrap(&self, domain: &str, plist: &Path) -> Result<(), String>;
    /// Restart the loaded job in place.
    fn kickstart(&self, target: &str) -> Result<(), String>;
}

/// The system's launchd, asked through `launchctl`.
pub struct Launchctl;

const LAUNCHCTL: &str = "/bin/launchctl";

fn ran(command: &mut Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| format!("{LAUNCHCTL} could not be started: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

impl Launchd for Launchctl {
    fn print(&self, target: &str) -> Option<String> {
        ran(Command::new(LAUNCHCTL).args(["print", target])).ok()
    }
    fn bootout(&self, target: &str) -> Result<(), String> {
        match ran(Command::new(LAUNCHCTL).args(["bootout", target])) {
            // Not loaded: what was wanted is already so.
            Err(why) if why.contains("No such process") || why.contains("Could not find") => Ok(()),
            other => other.map(drop),
        }
    }
    fn bootstrap(&self, domain: &str, plist: &Path) -> Result<(), String> {
        ran(Command::new(LAUNCHCTL).arg("bootstrap").arg(domain).arg(plist)).map(drop)
    }
    fn kickstart(&self, target: &str) -> Result<(), String> {
        ran(Command::new(LAUNCHCTL).args(["kickstart", "-k", target])).map(drop)
    }
}

/// The process a job runs as, from what `launchctl print` says of it.
pub fn pid(printed: &str) -> Option<u32> {
    printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid = "))
        .and_then(|pid| pid.trim().parse().ok())
}

/// One agent to bring to what is declared of it.
#[derive(Debug, Clone)]
pub struct Agent {
    pub label: String,
    /// The launchd domain it is loaded into, `gui/<uid>` for a person's agents.
    pub domain: String,
    /// The property list it should be loaded from, as it was made.
    pub plist: PathBuf,
    /// Where the property list it is loaded from is kept.
    pub installed: PathBuf,
    /// When it should be running once started (a program that stays, not one that is
    /// started when something asks or does its work and exits): how long after it starts
    /// it must still be running as the process it started as. A program that starts and
    /// exits at once, because another copy of it runs outside the agent, was started and is
    /// not running.
    pub running: Option<Duration>,
    /// Leave alone an agent that is loaded, unchanged and not running: one started by an
    /// interval or a socket is not started for having a new program to start.
    pub if_running: bool,
    /// A command to run while the agent is stopped, between the confirmed stop and the
    /// start: what replaces the program it runs, which must not be swapped under it. With
    /// one, the agent is stopped whether or not its property list changed.
    pub while_stopped: Option<Vec<String>>,
    /// The program the agent runs, by its place. With it, a stop also ends any process that
    /// runs that program and that the agent did not start (one a person opened): the agent's
    /// stop does not reach it, and what is swapped would be swapped under it. And once
    /// started, the one process that runs the program must be the agent's.
    pub program: Option<PathBuf>,
    /// How long each stage may take.
    pub within: Duration,
}

/// The stage that did not get there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Stop,
    Swap,
    Start,
    Confirm,
}

impl Stage {
    pub fn said(self) -> &'static str {
        match self {
            Stage::Stop => "stop",
            Stage::Swap => "swap",
            Stage::Start => "start",
            Stage::Confirm => "confirm",
        }
    }
}

/// A restart that failed: at which stage, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub stage: Stage,
    pub why: String,
}

/// What was done to an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    /// Unloaded, what it is loaded from or what it runs replaced, and loaded again.
    Replaced,
    /// Restarted in place.
    Restarted,
    /// Found unloaded, and loaded.
    Loaded,
    /// Left as it was: loaded, unchanged and not running.
    Left,
}

/// What a restart did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restarted {
    pub did: Did,
    /// Whether launchd had the job before.
    pub was_loaded: bool,
    /// The process it ran as before, and runs as now.
    pub before: Option<u32>,
    pub now: Option<u32>,
    /// How long each stage it went through took, in order.
    pub took: Vec<(Stage, Duration)>,
    /// Each process that ran the program outside its agent and was ended by the stop.
    pub outside: Vec<u32>,
}

/// How often a stage looks while it waits.
const LOOK: Duration = Duration::from_millis(100);

/// Wait until `there` holds, looking every [`LOOK`], for `within` at most: whether it came
/// to hold. `pause` waits; a test gives one that only counts.
fn until(within: Duration, pause: &dyn Fn(Duration), mut there: impl FnMut() -> bool) -> bool {
    let began = Instant::now();
    let mut waited = Duration::ZERO;
    loop {
        if there() {
            return true;
        }
        if waited >= within || began.elapsed() >= within {
            return false;
        }
        pause(LOOK);
        waited += LOOK;
    }
}

/// What a restart is given to act with: how it waits, and how it runs the command that is
/// to run while the agent is stopped. A test gives ones that only count and record.
pub struct Hands<'a> {
    pub pause: &'a dyn Fn(Duration),
    /// Run the command; an error is why it did not succeed.
    pub run: &'a dyn Fn(&[String]) -> Result<(), String>,
    /// The processes that run a program now, by its place.
    pub running: &'a dyn Fn(&Path) -> Vec<u32>,
    /// Ask a process to end.
    pub end: &'a dyn Fn(u32),
}

/// What launchd last said of how a job that is not running ended, for a failure's reason.
fn ended(printed: &str) -> String {
    printed
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("last exit code") || line.starts_with("last terminating signal"))
        .map(|line| format!(" ({line})"))
        .unwrap_or_default()
}

/// Bring `agent` to what is declared of it, each stage confirmed.
pub fn restart(launchd: &dyn Launchd, agent: &Agent, hands: &Hands) -> Result<Restarted, Failed> {
    let pause = hands.pause;
    let target = format!("{}/{}", agent.domain, agent.label);
    let failed = |stage: Stage, why: String| Failed { stage, why };
    let declared = fs::read(&agent.plist).map_err(|error| {
        failed(
            Stage::Swap,
            format!("the property list {} cannot be read: {error}", agent.plist.display()),
        )
    })?;
    let replaced = fs::read(&agent.installed).ok().as_ref() != Some(&declared);
    let printed = launchd.print(&target);
    let was_loaded = printed.is_some();
    let before = printed.as_deref().and_then(pid);
    let mut took: Vec<(Stage, Duration)> = vec![];

    // Loaded, nothing of it changed, and not running: left, when asked to leave such alone.
    if agent.if_running && was_loaded && before.is_none() && !replaced && agent.while_stopped.is_none() {
        return Ok(Restarted {
            did: Did::Left,
            was_loaded,
            before,
            now: None,
            took,
            outside: vec![],
        });
    }

    let mut loaded = was_loaded;
    let stops = replaced || agent.while_stopped.is_some();
    if stops && loaded {
        let began = Instant::now();
        launchd.bootout(&target).map_err(|why| failed(Stage::Stop, why))?;
        if !until(agent.within, pause, || launchd.print(&target).is_none()) {
            return Err(failed(
                Stage::Stop,
                format!(
                    "launchd still has {target} {}s after it was told to let it go",
                    agent.within.as_secs()
                ),
            ));
        }
        loaded = false;
        took.push((Stage::Stop, began.elapsed()));
    }
    // A copy of the program that something else started is not the agent's to stop, and is
    // still running: it is asked to end, and waited for, before anything is swapped.
    let mut outside: Vec<u32> = vec![];
    if let (true, Some(program)) = (stops, &agent.program) {
        let began = Instant::now();
        outside = (hands.running)(program);
        for process in &outside {
            (hands.end)(*process);
        }
        if !outside.is_empty() && !until(agent.within, pause, || (hands.running)(program).is_empty()) {
            return Err(failed(
                Stage::Stop,
                format!(
                    "{} still runs as process {:?}, started outside its agent, {}s after it was asked to end",
                    program.display(),
                    (hands.running)(program),
                    agent.within.as_secs()
                ),
            ));
        }
        if !outside.is_empty() {
            took.push((Stage::Stop, began.elapsed()));
        }
    }
    if stops {
        let began = Instant::now();
        if replaced {
            // Whole or not at all: written beside its place, as the declared one is kept
            // (who may read and write it), then given its place.
            let beside = agent.installed.with_extension(format!("{}.part", std::process::id()));
            let swap = || -> std::io::Result<()> {
                if let Some(folder) = agent.installed.parent() {
                    fs::create_dir_all(folder)?;
                }
                fs::write(&beside, &declared)?;
                fs::set_permissions(&beside, fs::metadata(&agent.plist)?.permissions())?;
                fs::rename(&beside, &agent.installed)
            };
            swap().map_err(|error| {
                let _ = fs::remove_file(&beside);
                failed(Stage::Swap, format!("{}: {error}", agent.installed.display()))
            })?;
        }
        // What replaces the program it runs, while nothing runs it.
        if let Some(command) = &agent.while_stopped {
            (hands.run)(command).map_err(|why| {
                failed(
                    Stage::Swap,
                    format!("the command to run while it was stopped did not succeed, and it is left stopped: {why}"),
                )
            })?;
        }
        took.push((Stage::Swap, began.elapsed()));
    }
    let began = Instant::now();
    if loaded {
        launchd.kickstart(&target).map_err(|why| failed(Stage::Start, why))?;
    } else {
        launchd
            .bootstrap(&agent.domain, &agent.installed)
            .map_err(|why| failed(Stage::Start, why))?;
    }
    took.push((Stage::Start, began.elapsed()));

    // Confirmed: launchd has it; and one that should be running runs as a new process, and
    // still does a while later.
    let began = Instant::now();
    let mut now = None;
    let there = until(agent.within, pause, || match launchd.print(&target) {
        None => false,
        Some(printed) => {
            now = pid(&printed);
            agent.running.is_none() || now.is_some_and(|now| Some(now) != before)
        }
    });
    if !there {
        let why = match (launchd.print(&target), now) {
            (None, _) => format!("launchd does not have {target} after it was started"),
            (Some(printed), None) => format!("{target} is loaded and not running{}", ended(&printed)),
            (Some(_), Some(same)) => format!("{target} still runs as process {same}, the one from before"),
        };
        return Err(failed(Stage::Confirm, why));
    }
    if let (Some(settle), Some(started)) = (agent.running, now) {
        pause(settle);
        let printed = launchd.print(&target);
        if printed.as_deref().and_then(pid) != Some(started) {
            return Err(failed(
                Stage::Confirm,
                format!(
                    "{target} started as process {started} and was not running as it {}s later{}: what it starts \
                     may exit because the program already runs outside the agent",
                    settle.as_secs(),
                    printed.as_deref().map(ended).unwrap_or_default()
                ),
            ));
        }
    }
    // And the one process that runs the program is the agent's.
    if let (Some(program), Some(started)) = (&agent.program, now) {
        let others: Vec<u32> = (hands.running)(program)
            .into_iter()
            .filter(|process| *process != started)
            .collect();
        if agent.running.is_some() && !others.is_empty() {
            return Err(failed(
                Stage::Confirm,
                format!(
                    "{} also runs as process {others:?}, which its agent did not start",
                    program.display()
                ),
            ));
        }
    }
    took.push((Stage::Confirm, began.elapsed()));
    Ok(Restarted {
        outside,
        did: match (stops, was_loaded) {
            (true, _) => Did::Replaced,
            (false, true) => Did::Restarted,
            (false, false) => Did::Loaded,
        },
        was_loaded,
        before,
        now,
        took,
    })
}

/// Unload `label` from `domain` and wait until launchd no longer has it, then remove the
/// property list it was loaded from: for an agent that is no longer declared. Whether there
/// was anything to take away.
pub fn remove(
    launchd: &dyn Launchd,
    domain: &str,
    label: &str,
    installed: &Path,
    within: Duration,
    pause: &dyn Fn(Duration),
) -> Result<bool, Failed> {
    let target = format!("{domain}/{label}");
    let failed = |why: String| Failed {
        stage: Stage::Stop,
        why,
    };
    let was_loaded = launchd.print(&target).is_some();
    if was_loaded {
        launchd.bootout(&target).map_err(failed)?;
        if !until(within, pause, || launchd.print(&target).is_none()) {
            return Err(failed(format!(
                "launchd still has {target} {}s after it was told to let it go",
                within.as_secs()
            )));
        }
    }
    match fs::remove_file(installed) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(was_loaded),
        Err(error) => Err(Failed {
            stage: Stage::Swap,
            why: format!("{}: {error}", installed.display()),
        }),
    }
}

/// The processes that run `program` now, by its place, this one aside: asked of the system
/// (`ps` on macOS, `/proc` on Linux), with no tool of the machine's but that.
pub fn running_as(program: &Path) -> Vec<u32> {
    let own = std::process::id();
    #[cfg(target_os = "linux")]
    let found: Vec<u32> = fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let process: u32 = entry.file_name().to_string_lossy().parse().ok()?;
            (fs::read_link(entry.path().join("exe")).ok()? == program).then_some(process)
        })
        .collect();
    #[cfg(not(target_os = "linux"))]
    let found: Vec<u32> = Command::new("/bin/ps")
        .args(["-axo", "pid=,comm="])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (process, path) = line.trim().split_once(char::is_whitespace)?;
            (Path::new(path.trim()) == program).then(|| process.parse().ok())?
        })
        .collect();
    found.into_iter().filter(|process| *process != own).collect()
}

/// Hold the lock of `label` until what is returned is dropped: two that restart one service
/// at once (a deployment and a configuration's activation) take their turns, where their
/// steps would otherwise interleave. `<state>/provable-service/<label>.lock`.
pub fn locked(label: &str) -> Result<fs::File, String> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or("no state folder: set HOME or XDG_STATE_HOME")?;
    let folder = state.join("provable-service");
    fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let name: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = folder.join(format!("{name}.lock"));
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            eprintln!("provable service: another restart of {label} is under way; waiting for it");
            lock.lock().map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Err(fs::TryLockError::Error(error)) => return Err(format!("{}: {error}", path.display())),
    }
    Ok(lock)
}

/// Restart the systemd unit `unit` and confirm it is active as a new process. `user`: a
/// unit of the user's own manager.
pub fn restart_unit(unit: &str, user: bool, within: Duration) -> Result<Restarted, Failed> {
    let systemctl = |arguments: &[&str]| -> Result<String, String> {
        let mut command = Command::new("systemctl");
        if user {
            command.arg("--user");
        }
        let output = command
            .args(arguments)
            .output()
            .map_err(|error| format!("systemctl could not be started: {error}"))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    };
    let main = || {
        systemctl(&["show", "--property=MainPID", "--value", unit])
            .ok()
            .and_then(|pid| pid.parse::<u32>().ok())
            .filter(|pid| *pid != 0)
    };
    let before = main();
    // It waits for the stop itself.
    systemctl(&["restart", unit]).map_err(|why| Failed {
        stage: Stage::Start,
        why,
    })?;
    let mut now = None;
    let there = until(within, &|long| std::thread::sleep(long), || {
        now = main();
        systemctl(&["is-active", "--quiet", unit]).is_ok() && now.is_some_and(|now| Some(now) != before)
    });
    if !there {
        return Err(Failed {
            stage: Stage::Confirm,
            why: format!(
                "{unit} is not active as a new process {}s after its restart",
                within.as_secs()
            ),
        });
    }
    Ok(Restarted {
        did: Did::Restarted,
        was_loaded: before.is_some(),
        before,
        now,
        took: vec![],
        outside: vec![],
    })
}
