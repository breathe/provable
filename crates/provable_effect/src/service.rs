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
//! What asks launchd is a trait, so the tests can stand in a launchd that is slow to let a
//! job go, which is the case the steps exist for.

use provable_judgement::{Answer, MayNotStop, MayStop, judge_stop};
use provable_steps::transaction::{Began, End, Open, Transactions};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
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
    // still running: it is asked to end, and waited for, before anything is swapped. And
    // before an agent that is not loaded is started, whoever stopped it: what the agent
    // starts may see the copy and exit.
    let mut outside: Vec<u32> = vec![];
    if !loaded {
        let began = Instant::now();
        outside = clear(agent, hands, None)?;
        // One stop, however much of it was the agent's and however much the copy's.
        if !outside.is_empty() {
            match took.last_mut() {
                Some((Stage::Stop, long)) => *long += began.elapsed(),
                _ => took.push((Stage::Stop, began.elapsed())),
            }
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

    let began = Instant::now();
    let now = match confirmed(launchd, agent, hands, before) {
        Ok(now) => now,
        // Something else may have opened the program after it was looked for and before the
        // agent started it (the system, which opens an application again to show what a
        // copy of it showed). Once that copy has ended the agent is started once more; a
        // second time is a failure.
        Err(first) => {
            let current = launchd.print(&target).as_deref().and_then(pid);
            match clear(agent, hands, current) {
                Ok(late) if !late.is_empty() => outside.extend(late),
                _ => return Err(first),
            }
            launchd.kickstart(&target).map_err(|why| failed(Stage::Start, why))?;
            confirmed(launchd, agent, hands, current)?
        }
    };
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

/// End each process that runs the agent's program and is not `own`, the agent's: those that
/// were ended, once they are gone. None when the agent does not say its program's place.
fn clear(agent: &Agent, hands: &Hands, own: Option<u32>) -> Result<Vec<u32>, Failed> {
    let Some(program) = &agent.program else {
        return Ok(vec![]);
    };
    let outside = || -> Vec<u32> {
        (hands.running)(program)
            .into_iter()
            .filter(|process| Some(*process) != own)
            .collect()
    };
    let found = outside();
    for process in &found {
        (hands.end)(*process);
    }
    if !found.is_empty() && !until(agent.within, hands.pause, || outside().is_empty()) {
        return Err(Failed {
            stage: Stage::Stop,
            why: format!(
                "{} still runs as process {:?}, started outside its agent, {}s after it was asked to end",
                program.display(),
                outside(),
                agent.within.as_secs()
            ),
        });
    }
    Ok(found)
}

/// See that an agent that was started is there: launchd has it; one that should be running
/// runs as a process other than `before`, and still does a while later; and that process is
/// the only one that runs its program. The process.
fn confirmed(launchd: &dyn Launchd, agent: &Agent, hands: &Hands, before: Option<u32>) -> Result<Option<u32>, Failed> {
    let pause = hands.pause;
    let target = format!("{}/{}", agent.domain, agent.label);
    let failed = |stage: Stage, why: String| Failed { stage, why };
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
    Ok(now)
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

/// The copies of the service that run now, this process aside: each process that runs
/// `program`, by its place, and was started with no arguments, as opening an application
/// starts it. The same program started with arguments is something else it does (a command
/// of its own, run from a terminal), and is no copy of the service. Asked of the system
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
            let runs = fs::read_link(entry.path().join("exe")).ok()? == program;
            // Its words, each ended by a zero byte: exactly one, and it had no arguments. A
            // process that is still starting has none to read yet, and is not counted.
            let words = fs::read(entry.path().join("cmdline")).ok()?;
            let bare = !words.is_empty() && words.iter().filter(|byte| **byte == 0).count() == 1;
            (runs && bare).then_some(process)
        })
        .collect();
    #[cfg(not(target_os = "linux"))]
    let found: Vec<u32> = {
        let asked = |columns: &str| -> std::collections::BTreeMap<u32, String> {
            Command::new("/bin/ps")
                .args(["-axo", columns])
                .output()
                .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
                .unwrap_or_default()
                .lines()
                .filter_map(|line| {
                    let (process, rest) = line.trim().split_once(char::is_whitespace)?;
                    Some((process.parse().ok()?, rest.trim().to_owned()))
                })
                .collect()
        };
        // The program each process runs, then the words it was started with: with no
        // arguments, those words are the program alone, by its place or by its name.
        let words = asked("pid=,args=");
        let name = program.file_name().map(|name| name.to_string_lossy().into_owned());
        asked("pid=,comm=")
            .into_iter()
            .filter(|(process, path)| {
                Path::new(path) == program
                    && words
                        .get(process)
                        .is_some_and(|words| words == path || Some(words) == name.as_ref())
            })
            .map(|(process, _)| process)
            .collect()
    };
    found.into_iter().filter(|process| *process != own).collect()
}

/// Stop `label` and leave it stopped, its property list where it is: unload it, wait until
/// launchd no longer has it, and, told the program's place, end and wait out any copy of it
/// running outside the agent. For a check that borrows the service stopped; `restart`
/// starts it again. The processes ended outside the agent.
pub fn stop(
    launchd: &dyn Launchd,
    domain: &str,
    label: &str,
    program: Option<&Path>,
    within: Duration,
    hands: &Hands,
) -> Result<Vec<u32>, Failed> {
    let target = format!("{domain}/{label}");
    let failed = |why: String| Failed {
        stage: Stage::Stop,
        why,
    };
    if launchd.print(&target).is_some() {
        launchd.bootout(&target).map_err(failed)?;
        if !until(within, hands.pause, || launchd.print(&target).is_none()) {
            return Err(failed(format!(
                "launchd still has {target} {}s after it was told to let it go",
                within.as_secs()
            )));
        }
    }
    let Some(program) = program else {
        return Ok(vec![]);
    };
    let outside = (hands.running)(program);
    for process in &outside {
        (hands.end)(*process);
    }
    if !outside.is_empty() && !until(within, hands.pause, || (hands.running)(program).is_empty()) {
        return Err(failed(format!(
            "{} still runs as process {:?}, started outside its agent, {}s after it was asked to end",
            program.display(),
            (hands.running)(program),
            within.as_secs()
        )));
    }
    Ok(outside)
}

/// The turn of `label` for a service command: its lock, or nothing when whoever calls says
/// it already holds it (`--holding`: a deployment or a check that took the turn and stops
/// and starts the service through that command). The lock is not asked for then at all: it
/// is held by the caller, and asking would wait for the caller to end, which waits for this.
pub fn turn(label: &str, holding: bool, purpose: &str) -> Result<Option<fs::File>, String> {
    match holding {
        true => Ok(None),
        false => locked(label, purpose, &mut |_| {}).map(Some),
    }
}

/// Who holds a service's turn, as whoever took it wrote in its lock file: so one that waits
/// can say for whom, where a wait for a lock otherwise says nothing while it lasts (time to
/// explain, case 29).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    pub pid: u32,
    /// What it holds the turn for: `deployment <name>`, `check <name> in run <run>`, ...
    pub purpose: String,
    pub since: String,
}

/// A service's turn as it is now: held, and by whom when the lock file says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Turn {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder: Option<Holder>,
    /// Why whether it is held could not be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `<state>/provable-service/<label>.lock`, its folder made.
fn lock_path(label: &str) -> Result<PathBuf, String> {
    let folder = folder()?;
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
    Ok(folder.join(format!("{name}.lock")))
}

fn read_holder(path: &Path) -> Option<Holder> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Hold the lock of `label` until what is returned is dropped: two that restart one service
/// at once (a deployment and a configuration's activation) take their turns, where their
/// steps would otherwise interleave. `<state>/provable-service/<label>.lock`. Whoever takes
/// it writes who it is (`Holder`) in the file; one that has to wait is told who holds it,
/// through `on_wait` (with none when the file does not say) and on standard error, before
/// it waits.
pub fn locked(label: &str, purpose: &str, on_wait: &mut dyn FnMut(Option<&Holder>)) -> Result<fs::File, String> {
    let path = lock_path(label)?;
    let lock = lock_file(&path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            let holder = read_holder(&path);
            on_wait(holder.as_ref());
            match &holder {
                Some(h) => eprintln!(
                    "provable machine service: {label}'s turn is held by process {} ({}, since {}); waiting for it",
                    h.pid, h.purpose, h.since
                ),
                None => eprintln!("provable machine service: another restart of {label} is under way; waiting for it"),
            }
            lock.lock().map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Err(fs::TryLockError::Error(error)) => return Err(format!("{}: {error}", path.display())),
    }
    held_for(lock, &path, purpose)
}

/// The lock of `label` as `locked` has it, when nobody has it now; none when somebody has.
fn locked_if_free(label: &str, purpose: &str) -> Result<Option<fs::File>, String> {
    let path = lock_path(label)?;
    let lock = lock_file(&path)?;
    match lock.try_lock() {
        Ok(()) => held_for(lock, &path, purpose).map(Some),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(format!("{}: {error}", path.display())),
    }
}

fn lock_file(path: &Path) -> Result<fs::File, String> {
    fs::File::options()
        .create(true)
        .truncate(false)
        // Read by a command that is given it as its standard input, to hold the turn.
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// `lock`, which this process has, with who has it and what for written in it.
fn held_for(mut lock: fs::File, path: &Path, purpose: &str) -> Result<fs::File, String> {
    let me = Holder {
        pid: std::process::id(),
        purpose: purpose.to_owned(),
        since: provable_steps::timestamp(std::time::SystemTime::now()),
    };
    let said = serde_json::to_vec(&me).expect("plain data");
    lock.set_len(0)
        .and_then(|()| lock.seek(SeekFrom::Start(0)))
        .and_then(|_| lock.write_all(&said))
        .map_err(|error| format!("{}: who holds the turn could not be written: {error}", path.display()))?;
    Ok(lock)
}

/// Whether `label`'s turn is held now, without waiting for it: `None` when it is free (or was
/// never taken), and who holds it when the lock file says.
pub fn held(label: &str) -> Option<Turn> {
    let turn = |holder, error| {
        Some(Turn {
            label: label.to_owned(),
            holder,
            error,
        })
    };
    let path = match lock_path(label) {
        Ok(path) => path,
        Err(why) => return turn(None, Some(why)),
    };
    let Ok(lock) = fs::File::options().write(true).open(&path) else {
        return None;
    };
    match lock.try_lock() {
        Ok(()) => {
            let _ = lock.unlock();
            None
        }
        Err(fs::TryLockError::WouldBlock) => turn(read_holder(&path), None),
        Err(fs::TryLockError::Error(error)) => turn(None, Some(format!("{}: {error}", path.display()))),
    }
}

/// Where a machine keeps what it knows of its services, and their locks:
/// `<state>/provable-service`, where `<state>` is `XDG_STATE_HOME` or `~/.local/state`.
pub fn folder() -> Result<PathBuf, String> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or("no state folder: set HOME or XDG_STATE_HOME")?;
    Ok(state.join("provable-service"))
}

/// A service as a machine declares it: `<folder>/<name>.json`, written by whatever
/// configures the machine. A check is declared in a repository and a service on a machine,
/// so a check that borrows one names it, and the machine says what that is: the label its
/// lock is by, how it is stopped and started, and how its health is asked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Registered {
    pub name: String,
    /// What the service's lock is named for: its launchd label, or its systemd unit.
    pub label: String,
    /// The command that stops it and waits until it is stopped.
    pub stop: Vec<String>,
    /// The command that starts it and confirms that it runs.
    pub start: Vec<String>,
    /// The command that says whether it is healthy: status 0 when it is.
    #[serde(default)]
    pub health: Vec<String>,
    /// How many seconds after a start health is first asked.
    #[serde(default)]
    pub health_delay: u64,
    /// For how many seconds health is asked again before it is not healthy.
    #[serde(default)]
    pub health_within: u64,
    /// The command that says whether it may be stopped now: status 0 when it may, 75 when
    /// not now (it is doing something a stop would cut short), anything else when that
    /// could not be told. Asked before every stop on a deployment's or a check's behalf,
    /// while the service still runs: what a stop would end can only be seen before it.
    /// Empty: it may always be stopped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub may_stop: Vec<String>,
}

impl provable_records::Schema for Registered {
    const SCHEMA: &'static str = "provable.service.v1";
}

impl Registered {
    /// Stop it, and wait until it is stopped: its declared command. Whoever calls holds its
    /// turn, and has had it judged that this service may be stopped.
    pub fn stopped(&self, judged: MayStop) -> Result<(), String> {
        if judged.service() != self.name {
            return Err(format!(
                "it was judged that {} may be stopped, not {}",
                judged.service(),
                self.name
            ));
        }
        commanded(&self.stop)
    }

    /// Start it, and confirm that it runs: its declared command.
    pub fn started(&self) -> Result<(), String> {
        commanded(&self.start)
    }

    /// Whether it may be stopped now, judged from what its declared command answers. Asked
    /// while it runs.
    pub fn may_stop(&self) -> Result<MayStop, MayNotStop> {
        judge_stop(&self.name, self.asked_to_stop())
    }

    fn asked_to_stop(&self) -> Answer {
        let Some((program, arguments)) = self.may_stop.split_first() else {
            return Answer::NoneDeclared;
        };
        let output = match Command::new(program)
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(output) => output,
            Err(error) => return Answer::None(format!("{program} could not be started: {error}")),
        };
        let said = last_lines(&[output.stderr, output.stdout].concat());
        match output.status.code() {
            Some(status) => Answer::Ended {
                program: program.clone(),
                status,
                said,
            },
            None => Answer::None(format!("{program} ended with {}: {said}", output.status)),
        }
    }
}

/// The last three lines of what a command said, on one line.
fn last_lines(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let last: Vec<&str> = said
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    last.join(" | ")
}

/// What this machine declares of the service `name`; none when it declares none.
pub fn registered(name: &str) -> Result<Option<Registered>, String> {
    let file = folder()?.join(format!("{name}.json"));
    match fs::read(&file) {
        Ok(bytes) => provable_records::decode(&bytes)
            .map(Some)
            .map_err(|error| format!("{}: {error}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// Run one of a service's commands; an error is its status and the end of what it said.
fn commanded(command: &[String]) -> Result<(), String> {
    let Some((program, arguments)) = command.split_first() else {
        return Ok(());
    };
    let output = Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = last_lines(&[output.stderr, output.stdout].concat());
    Err(format!("{program} ended with {}: {said}", output.status))
}

/// Whether the service is healthy: its health command, asked again each second for as long
/// as it allows; why not, when it is not. A service that declares no health is not asked.
pub fn healthy(service: &Registered, after_start: bool) -> Result<(), String> {
    if service.health.is_empty() {
        return Ok(());
    }
    if after_start {
        std::thread::sleep(Duration::from_secs(service.health_delay));
    }
    let began = Instant::now();
    loop {
        match commanded(&service.health) {
            Ok(()) => return Ok(()),
            Err(why) if began.elapsed() >= Duration::from_secs(service.health_within) => return Err(why),
            Err(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}

/// How a check has a service while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Stopped for the check, and started after it.
    Stopped,
    /// Left running, and held: nothing swaps it under the check.
    Running,
}

/// A service a check holds: its lock, and what to do to give it back.
pub struct Borrowed {
    pub name: String,
    pub mode: Mode,
    /// What this machine declares of it; none when it declares none, and nothing is held.
    service: Option<Registered>,
    /// Only of one that was stopped: that it is, on record, and what starts it again if this
    /// process ends first.
    stopped: Option<(Open, Keeper)>,
    _turn: Option<fs::File>,
}

/// What a borrower tells its keeper once it has given the service back itself.
const RETURNED: &str = "returned";

/// The process that starts a stopped service again when its borrower does not: killed
/// outright, say, where nothing of the borrower's own runs any more. It is started before the
/// service is stopped, holds the service's turn with its borrower, and waits for its standard
/// input to end, which the end of the borrower brings about however it comes. So the turn
/// is not free before the service was started, and no deployment comes between.
///
/// It makes that sooner, and nothing depends on it: were it killed too, the transaction is
/// open and the turn free, and whoever next has the turn settles it.
struct Keeper(std::process::Child);

impl Keeper {
    fn start(name: &str, turn: &fs::File) -> Result<Keeper, String> {
        use std::os::unix::process::CommandExt as _;
        let turn = turn.try_clone().map_err(|error| format!("its turn: {error}"))?;
        let provable = provable()?;
        Command::new(&provable)
            .args(["machine", "service", "return", name, "--holding"])
            .stdin(std::process::Stdio::piped())
            // The turn is held by whoever has its file open. The keeper has it as its
            // standard output, where it writes nothing.
            .stdout(turn)
            // Its own group: what stops the borrower's (an interrupt typed at it) is not
            // for the keeper.
            .process_group(0)
            .spawn()
            .map(Keeper)
            .map_err(|error| format!("{}: {error}", provable.display()))
    }

    /// The borrower has given the service back: there is nothing left to do.
    fn dismiss(mut self) {
        if let Some(said) = &mut self.0.stdin {
            let _ = said.write_all(RETURNED.as_bytes());
        }
    }
}

impl Drop for Keeper {
    /// Its input ends, and it is waited for: one that was not dismissed starts the service.
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// The `provable` command: this program, or the one built beside a program that uses this
/// library, as a test does.
fn provable() -> Result<PathBuf, String> {
    let this = std::env::current_exe().map_err(|error| format!("provable's own executable: {error}"))?;
    this.ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .ok_or_else(|| format!("no provable command is beside {}", this.display()))
}

/// Wait for standard input to end, then settle what was done to the service `name`, unless
/// what was read says that it was given back (`provable machine service return`). `holding`:
/// whoever started this shares the service's turn with it. What was settled, if anything.
pub fn return_when_left(name: &str, holding: bool) -> Result<Option<Settled>, String> {
    let mut said = vec![];
    // What cannot be read is no word that the service was given back.
    let _ = std::io::stdin().read_to_end(&mut said);
    if said == RETURNED.as_bytes() {
        return Ok(None);
    }
    let service = registered(name)?.ok_or_else(|| format!("this machine declares no service {name}"))?;
    let by = format!("return of {name}");
    let _turn = turn(&service.label, holding, &by)?;
    settle(&service, &by)
}

/// The effect of a check that borrows a service: it is stopped, until it is given back.
const STOPPED: &str = "stopped";
/// The effect of a deployment on a service: it is stopped, and what it runs is replaced.
pub const REPLACED: &str = "replaced";

/// The effect of a configuration on a service: it is stopped where it must be, and started
/// as it is declared now.
const RESTARTED: &str = "restarted";

/// The service this machine declares under `label`; none when it declares none.
fn registered_as(label: &str) -> Result<Option<Registered>, String> {
    let folder = folder()?;
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", folder.display())),
    };
    for entry in entries {
        let path = entry.map_err(|error| format!("{}: {error}", folder.display()))?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if let Some(service) = name.strip_suffix(".json").map(registered).transpose()?.flatten()
            && service.label == label
        {
            return Ok(Some(service));
        }
    }
    Ok(None)
}

/// Do `restart` to what launchd or systemd knows as `label`, for `by`: a transaction, when
/// it is a service this machine declares, so that one cut short is settled by whoever next
/// has its turn. Whoever calls has the turn, and nobody lent it: what a deployment or a check
/// does while it holds the turn is part of its own transaction.
///
/// What was cut short before is settled after it and not before: the restart is what may
/// mend a service that does not start as it was declared then. One that fails stays open.
pub fn restarting<T>(
    label: &str,
    by: &str,
    restart: impl FnOnce() -> Result<T, Failed>,
) -> Result<Result<T, Failed>, String> {
    let Some(service) = registered_as(label)? else {
        return Ok(restart());
    };
    let open = transactions(&service.name)?
        .begin(RESTARTED, by)
        .map_err(|why| format!("{label} was not restarted, since that could not be recorded: {why}"))?;
    let done = restart();
    if done.is_ok() {
        open.end(End::Kept, "it is as it is declared now", None)?;
        match settle(&service, by) {
            Ok(Some(settled)) => eprintln!("provable: {settled}"),
            Ok(None) => {}
            Err(why) => eprintln!("provable: {why}"),
        }
    }
    Ok(done)
}

/// What is done to the service `name`, each a transaction: `<folder>/transactions/<name>/`.
pub fn transactions(name: &str) -> Result<Transactions, String> {
    Transactions::new(folder()?.join("transactions"), name)
}

/// Why a service is not back as it should be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Away {
    /// It could not be started: it does not run, and starting it is still to be done.
    NotStarted(String),
    /// It was started, and does not say that it is healthy.
    Unhealthy(String),
}

impl std::fmt::Display for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Away::NotStarted(why) => write!(f, "it could not be started: {why}"),
            Away::Unhealthy(why) => write!(f, "it was started and is not healthy: {why}"),
        }
    }
}

/// What was cut short on a service, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub began: Began,
    pub end: End,
    pub said: String,
}

impl std::fmt::Display for Settled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the service {} was {} by {} at {}, which was cut short; now {}",
            self.began.resource, self.began.effect, self.began.by, self.began.began, self.said
        )
    }
}

/// Settle what was cut short on `service`: what has begun and has no end, when whoever began
/// it no longer has the turn. Whoever calls has it, and calls this before anything else. The
/// service is looked at first, and started only when it does not say that it is healthy. The
/// newest of what was settled; none when nothing was open.
///
/// An error is that it could not be started: it stays open, and whoever next has the turn
/// tries again.
pub fn settle(service: &Registered, by: &str) -> Result<Option<Settled>, String> {
    let open = transactions(&service.name)?.open()?;
    if open.is_empty() {
        return Ok(None);
    }
    let (healthy, seen) = match runs_again(service) {
        Ok(seen) => (true, seen.to_owned()),
        Err(Away::NotStarted(why)) => {
            return Err(format!(
                "the service {} could not be started again: {why}",
                service.name
            ));
        }
        Err(unhealthy) => (false, unhealthy.to_string()),
    };
    let mut settled = None;
    for open in open {
        let (end, said) = match healthy {
            false => (End::Uncertain, seen.clone()),
            true if open.began.effect == STOPPED => (End::Undone, seen.clone()),
            // Whether the command had replaced it is not seen from here. The deployment asks
            // that itself, since its path is not recorded as deployed.
            true => (
                End::Uncertain,
                format!("{seen}; which version it runs was not looked at"),
            ),
        };
        let began = open.began.clone();
        open.end(end, &said, Some(by))?;
        settled = Some(Settled { began, end, said });
    }
    Ok(settled)
}

/// Settle what was cut short on the service `name`, when nobody has its turn: what a job that
/// comes anyway does of it. Nothing is waited for: whoever has the turn settles it.
pub fn settle_if_left(name: &str, by: &str) -> Result<Option<Settled>, String> {
    let Some(service) = registered(name)? else {
        return Ok(None);
    };
    if transactions(name)?.open()?.is_empty() {
        return Ok(None);
    }
    match locked_if_free(&service.label, by)? {
        Some(_turn) => settle(&service, by),
        None => Ok(None),
    }
}

/// See that a service that may have been stopped runs: looked at first, and started, then
/// asked its health, only when it does not say that it is healthy. What was seen.
pub fn runs_again(service: &Registered) -> Result<&'static str, Away> {
    if !service.health.is_empty() && commanded(&service.health).is_ok() {
        return Ok("it runs, and is healthy");
    }
    service.started().map_err(Away::NotStarted)?;
    healthy(service, true).map_err(Away::Unhealthy)?;
    Ok("it was started again")
}

/// Borrow `name` for a check: take its turn, settle what was cut short, ask its health, and
/// stop it when the check wants it stopped. An error is why the check must not start: the
/// machine is not as the check needs it, which is no fault of the commit.
pub fn borrow(
    name: &str,
    mode: Mode,
    purpose: &str,
    on_wait: &mut dyn FnMut(Option<&Holder>),
) -> Result<Borrowed, String> {
    let Some(service) = registered(name)? else {
        return Ok(Borrowed {
            name: name.into(),
            mode,
            service: None,
            stopped: None,
            _turn: None,
        });
    };
    let turn = locked(&service.label, purpose, on_wait)?;
    if let Some(settled) = settle(&service, purpose)? {
        eprintln!("provable: {settled}");
    }
    healthy(&service, false).map_err(|why| format!("the service {name} was not healthy before the check: {why}"))?;
    let mut stopped = None;
    if mode == Mode::Stopped {
        // What a stop would cut short is asked while the service still runs.
        let may = service.may_stop().map_err(|not| match not {
            MayNotStop::NotNow(said) => {
                format!("the service {name} may not be stopped now, so the check did not borrow it: {said}")
            }
            MayNotStop::Unknown(why) => {
                format!("whether the service {name} may be stopped now could not be told: {why}")
            }
        })?;
        // Both before the stop, so that there is no moment at which the service is stopped
        // and nothing says so, or nothing would start it. A stop that fails half way is put
        // right by the keeper, which is let go without the word.
        let open = transactions(name)?
            .begin(STOPPED, purpose)
            .map_err(|why| format!("the service {name} was not stopped, since that could not be recorded: {why}"))?;
        let keeper = match Keeper::start(name, &turn) {
            Ok(keeper) => keeper,
            Err(why) => {
                open.end(End::Undone, "it was not stopped", None)?;
                return Err(format!(
                    "the service {name} was not stopped, since nothing could be left to start it again: {why}"
                ));
            }
        };
        service
            .stopped(may)
            .map_err(|why| format!("the service {name} could not be stopped for the check: {why}"))?;
        stopped = Some((open, keeper));
    }
    Ok(Borrowed {
        name: name.into(),
        mode,
        service: Some(service),
        stopped,
        _turn: Some(turn),
    })
}

impl Borrowed {
    /// Whether this machine has the service at all.
    pub fn here(&self) -> bool {
        self.service.is_some()
    }

    /// Give the service back, whatever became of the check: start it when it was stopped,
    /// and ask its health. An error is what is wrong with the service now.
    pub fn give_back(mut self) -> Result<(), String> {
        let Some(taken) = self.service.take() else {
            return Ok(());
        };
        let name = &self.name;
        // As the machine declares it now: its configuration may have changed meanwhile, and
        // what is started is the version it has, not the one it had.
        let service = registered(name).ok().flatten().unwrap_or(taken);
        let unhealthy = |why: String| format!("the service {name} is not healthy after the check: {why}");
        let Some((open, keeper)) = self.stopped.take() else {
            return healthy(&service, false).map_err(unhealthy);
        };
        // Only one that was started is given back. Otherwise the keeper is let go without the
        // word, and tries as well before the turn is free.
        service
            .started()
            .map_err(|why| format!("the service {name} could not be started again after the check: {why}"))?;
        keeper.dismiss();
        let health = healthy(&service, true);
        let ended = match &health {
            Ok(()) => open.end(End::Undone, "it was started again", None),
            Err(why) => open.end(
                End::Uncertain,
                &format!("it was started and is not healthy: {why}"),
                None,
            ),
        };
        // It is back whether or not that could be written, and is then settled again.
        if let Err(why) = ended {
            eprintln!("provable: that the service {name} is back could not be recorded: {why}");
        }
        health.map_err(unhealthy)
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_wait_for_a_turn_is_told_who_holds_it() {
        // Case 29: a wait for this lock said nothing while it lasted, so a deadlock looked
        // like a slow step.
        let label = format!("provable.test.turn.{}", std::process::id());
        let held_by_me = locked(&label, "deployment held-for-the-test", &mut |_| {}).unwrap();
        let now = held(&label).expect("held now");
        let holder = now.holder.expect("the lock file says who");
        assert_eq!(
            (holder.pid, holder.purpose.as_str()),
            (std::process::id(), "deployment held-for-the-test")
        );

        let (told, heard) = mpsc::channel();
        let (took, taken) = mpsc::channel();
        let waiter_label = label.clone();
        let waiter = std::thread::spawn(move || {
            let lock = locked(&waiter_label, "check waits in run R", &mut |holder| {
                told.send(holder.cloned()).unwrap();
            })
            .unwrap();
            took.send(()).unwrap();
            drop(lock);
        });
        // The waiter is told before it waits, and does not get the turn while it is held.
        let said = heard.recv_timeout(Duration::from_secs(10)).unwrap().expect("a holder");
        assert_eq!(said.purpose, "deployment held-for-the-test");
        assert!(
            taken.recv_timeout(Duration::from_millis(300)).is_err(),
            "took a held turn"
        );
        drop(held_by_me);
        taken.recv_timeout(Duration::from_secs(10)).unwrap();
        waiter.join().unwrap();

        // Free now: nothing holds it, though the file still says who held it last.
        assert_eq!(held(&label), None);
        let _ = fs::remove_file(lock_path(&label).unwrap());
    }
}
