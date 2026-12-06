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
//!    process that is not the one from before.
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
    /// Whether it should be running once started: a program that stays, not one that is
    /// started when something asks or does its work and exits.
    pub running: bool,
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

/// What a restart did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restarted {
    /// Whether the property list was replaced, and the job so unloaded and loaded again;
    /// else it was restarted in place, or loaded for having been found unloaded.
    pub replaced: bool,
    /// Whether launchd had the job before.
    pub was_loaded: bool,
    /// The process it ran as before, and runs as now.
    pub before: Option<u32>,
    pub now: Option<u32>,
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

/// Bring `agent` to what is declared of it, each stage confirmed.
pub fn restart(launchd: &dyn Launchd, agent: &Agent, pause: &dyn Fn(Duration)) -> Result<Restarted, Failed> {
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

    let mut loaded = was_loaded;
    if replaced {
        if loaded {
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
        }
        // Whole or not at all: written beside its place, then given it.
        let beside = agent.installed.with_extension(format!("{}.part", std::process::id()));
        let swap = || -> std::io::Result<()> {
            if let Some(folder) = agent.installed.parent() {
                fs::create_dir_all(folder)?;
            }
            fs::write(&beside, &declared)?;
            fs::rename(&beside, &agent.installed)
        };
        swap().map_err(|error| {
            let _ = fs::remove_file(&beside);
            failed(Stage::Swap, format!("{}: {error}", agent.installed.display()))
        })?;
    }
    if loaded {
        launchd.kickstart(&target).map_err(|why| failed(Stage::Start, why))?;
    } else {
        launchd
            .bootstrap(&agent.domain, &agent.installed)
            .map_err(|why| failed(Stage::Start, why))?;
    }
    // Confirmed: launchd has it, and one that should be running runs as a new process.
    let mut now = None;
    let there = until(agent.within, pause, || match launchd.print(&target) {
        None => false,
        Some(printed) => {
            now = pid(&printed);
            !agent.running || now.is_some_and(|now| Some(now) != before)
        }
    });
    if !there {
        let why = match (launchd.print(&target), now) {
            (None, _) => format!("launchd does not have {target} after it was started"),
            (Some(_), None) => format!("{target} is loaded and not running"),
            (Some(_), Some(same)) => format!("{target} still runs as process {same}, the one from before"),
        };
        return Err(failed(Stage::Confirm, why));
    }
    Ok(Restarted {
        replaced,
        was_loaded,
        before,
        now,
    })
}

/// Unload `label` from `domain` and wait until launchd no longer has it, then remove the
/// property list it was loaded from: for an agent that is no longer declared.
pub fn remove(
    launchd: &dyn Launchd,
    domain: &str,
    label: &str,
    installed: &Path,
    within: Duration,
    pause: &dyn Fn(Duration),
) -> Result<(), Failed> {
    let target = format!("{domain}/{label}");
    let failed = |why: String| Failed {
        stage: Stage::Stop,
        why,
    };
    if launchd.print(&target).is_some() {
        launchd.bootout(&target).map_err(failed)?;
        if !until(within, pause, || launchd.print(&target).is_none()) {
            return Err(failed(format!(
                "launchd still has {target} {}s after it was told to let it go",
                within.as_secs()
            )));
        }
    }
    match fs::remove_file(installed) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failed {
            stage: Stage::Swap,
            why: format!("{}: {error}", installed.display()),
        }),
    }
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
        replaced: false,
        was_loaded: before.is_some(),
        before,
        now,
    })
}
