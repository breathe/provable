//! A command the machine's service manager starts (`detached`), apart from provable's own
//! processes: a host check's, or a deployment's verify.
//!
//! Why: on macOS a process below one that is not the system's own (provable, or any program
//! from the Nix store) is shown less of the machine than the same process started by the
//! system: `netstat` lists no other process's sockets while such a process is a live
//! ancestor of it, and lists them all when launchd started it. A command that observes the
//! machine is then given the machine's view by being started as launchd starts a job: the
//! job is the command itself, with nothing between, and launchd sets its folder, its
//! standard input (`/dev/null`), its log and its environment, and keeps its exit status,
//! which provable reads from launchd. Stopping it (its time is up, or the run is
//! interrupted) is removing the job, which ends its processes. A job's processes are not
//! provable's descendants, so the run's observer does not see them, and the step says so.

use provable_steps::output::Usage;
use provable_supervise::{Containment, Limits, Meter, Reason, Supervision};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Where launchd is told about jobs.
const LAUNCHCTL: &str = "/bin/launchctl";

/// What a job is asked to run, as launchd takes it.
pub struct Job<'a> {
    pub label: String,
    pub program: &'a str,
    pub arguments: &'a [String],
    pub directory: &'a Path,
    /// The whole of the job's environment: launchd adds only what it gives every job of
    /// the user's.
    pub environment: &'a BTreeMap<String, String>,
    pub log: &'a Path,
    /// A folder of the step's own, for the job's definition.
    pub scratch: &'a Path,
}

/// `text` as XML and HTML write it.
pub fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The job's definition: the command and its arguments as the program launchd starts, its
/// folder, its standard input, its log and its environment. It is started when loaded, and
/// not again: with no `KeepAlive`, launchd keeps it loaded once it ends, with its exit
/// status, until it is removed.
pub fn property_list(job: &Job) -> String {
    let strings = |items: &[String]| {
        items
            .iter()
            .map(|item| format!("    <string>{}</string>\n", escaped(item)))
            .collect::<String>()
    };
    let mut arguments = vec![job.program.to_owned()];
    arguments.extend(job.arguments.iter().cloned());
    let environment: String = job
        .environment
        .iter()
        .map(|(name, value)| {
            format!(
                "    <key>{}</key>\n    <string>{}</string>\n",
                escaped(name),
                escaped(value)
            )
        })
        .collect();
    let log = escaped(&job.log.display().to_string());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \x20 <key>Label</key>\n  <string>{}</string>\n\
         \x20 <key>ProgramArguments</key>\n  <array>\n{}  </array>\n\
         \x20 <key>WorkingDirectory</key>\n  <string>{}</string>\n\
         \x20 <key>EnvironmentVariables</key>\n  <dict>\n{}  </dict>\n\
         \x20 <key>StandardInPath</key>\n  <string>/dev/null</string>\n\
         \x20 <key>StandardOutPath</key>\n  <string>{log}</string>\n\
         \x20 <key>StandardErrorPath</key>\n  <string>{log}</string>\n\
         \x20 <key>RunAtLoad</key>\n  <true/>\n\
         </dict>\n</plist>\n",
        escaped(&job.label),
        strings(&arguments),
        escaped(&job.directory.display().to_string()),
        environment,
    )
}

/// How a job that ran has ended, as `launchctl print` says it: `Some(status)` once it has
/// run and is no longer running, `None` while it has not started or still runs.
pub fn ended(printed: &str) -> Option<ExitStatus> {
    let field = |name: &str| {
        printed.lines().find_map(|line| {
            let line = line.trim();
            line.strip_prefix(name)
                .and_then(|rest| rest.trim_start().strip_prefix('='))
                .map(str::trim)
        })
    };
    let ran = field("runs").and_then(|runs| runs.parse::<u64>().ok()).unwrap_or(0) > 0;
    if !ran || field("state") != Some("not running") {
        return None;
    }
    // A signal is said "Terminated: 15"; an exit code "3", or "78: EX_CONFIG" where
    // launchd could not start the command.
    let signal = field("last terminating signal")
        .and_then(|text| text.rsplit(':').next())
        .and_then(|n| n.trim().parse::<i32>().ok());
    if let Some(signal) = signal {
        return Some(ExitStatus::from_raw(signal & 0x7f));
    }
    field("last exit code")
        .and_then(|text| text.split(':').next())
        .and_then(|n| n.trim().parse::<i32>().ok())
        .map(|code| ExitStatus::from_raw((code & 0xff) << 8))
}

/// The process a job runs as now, as `launchctl print` says it.
fn process(printed: &str) -> Option<i32> {
    printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid = ")?.trim().parse().ok())
}

/// Ask launchd, as `launchctl` does: its output when it succeeds, or why not.
fn launchctl(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(LAUNCHCTL)
        .args(arguments)
        .output()
        .map_err(|e| format!("{LAUNCHCTL}: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "launchctl {}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// How long launchd may take to remove a job. It asks the job's processes to end and kills
/// them after 20 seconds.
const REMOVED_WITHIN: Duration = Duration::from_secs(30);

/// Run `job` as a job of the user's, wait for it to end, its time to be up or the run to be
/// interrupted, and remove it. What it came to, said as a supervised run says it.
pub fn run(
    job: &Job,
    limits: Limits,
    interrupted: &AtomicBool,
    told: &mut dyn FnMut(&Usage),
) -> io::Result<Supervision> {
    if !cfg!(target_os = "macos") {
        return Err(io::Error::other(
            "a detached command is started by launchd, which only macOS has",
        ));
    }
    fs::create_dir_all(job.scratch)?;
    let definition = job.scratch.join(format!("{}.plist", job.label));
    fs::write(&definition, property_list(job))?;
    let user = rustix::process::getuid().as_raw();
    // The user's graphical session where there is one, which is where a person's own agents
    // run; else the user's own domain, for a session without one.
    let domain = ["gui", "user"]
        .iter()
        .map(|kind| format!("{kind}/{user}"))
        .find(|domain| launchctl(&["bootstrap", domain, &definition.display().to_string()]).is_ok())
        .ok_or_else(|| {
            io::Error::other(format!(
                "launchd would not take the job {}: {}",
                job.label,
                launchctl(&["bootstrap", &format!("user/{user}"), &definition.display().to_string()])
                    .err()
                    .unwrap_or_default()
            ))
        })?;
    let target = format!("{domain}/{}", job.label);
    let started = Instant::now();
    // The job's processes are launchd's children and this user's: they are read as a step's
    // own are, from when launchd says which process the job is.
    let mut meter: Option<Meter> = None;
    let (reason, status) = loop {
        let printed = launchctl(&["print", &target]).ok();
        if meter.is_none()
            && let Some(pid) = printed.as_deref().and_then(process)
        {
            meter = Meter::of(pid).ok();
        }
        if let Some(status) = printed.as_deref().and_then(ended) {
            break (Reason::Exited, Some(status));
        }
        if interrupted.load(Ordering::SeqCst) {
            break (Reason::Interrupted, None);
        }
        if limits.timeout.is_some_and(|timeout| started.elapsed() >= timeout) {
            break (Reason::TimedOut, None);
        }
        let until = Instant::now() + Duration::from_millis(100);
        while let Some(left) = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            match &mut meter {
                Some(meter) => {
                    if meter.wait(left)
                        && let Some(used) = meter.usage()
                    {
                        told(&used);
                    }
                }
                None => std::thread::sleep(left),
            }
        }
    };
    // Removing the job ends what of it still runs; one that ended is only forgotten. launchd
    // is asked and may answer before it has done so: the job is gone once launchd has no
    // such job, which is what is waited for and said.
    let _ = launchctl(&["bootout", &target]);
    let asked = Instant::now();
    let removed = loop {
        if launchctl(&["print", &target]).is_err() {
            break true;
        }
        if asked.elapsed() >= REMOVED_WITHIN {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let (usage, activity) = meter.map_or((None, None), |mut meter| {
        meter.finish();
        (meter.usage(), meter.activity())
    });
    Ok(Supervision {
        group: 0,
        containment: Containment::ServiceManager,
        reason,
        status,
        strays: false,
        outside: vec![],
        usage,
        activity,
        signals: if reason == Reason::Exited {
            vec![]
        } else {
            vec!["bootout"]
        },
        gone: removed || reason == Reason::Exited,
    })
}

/// Remove the job `label` that a killed provable left with launchd, and wait until launchd
/// has no such job, however long that takes: its processes were given no lock, so whoever
/// calls holds what they need for them.
pub fn stop_left(label: &str) {
    let user = rustix::process::getuid().as_raw();
    let targets = ["gui", "user"].map(|kind| format!("{kind}/{user}/{label}"));
    let there = |target: &String| launchctl(&["print", target]).is_ok();
    while let Some(target) = targets.iter().find(|target| there(target)) {
        let _ = launchctl(&["bootout", target]);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The job's definition is the command itself, with its folder, input, log and
    /// environment, in a property list launchd reads, whatever the words hold.
    #[test]
    fn a_jobs_definition_is_the_command_itself() {
        let environment: BTreeMap<String, String> = [
            ("HOME".to_owned(), "/Users/me".to_owned()),
            ("A".to_owned(), "x & <y>".to_owned()),
        ]
        .into();
        let arguments = vec!["--notify".to_owned(), "it's \"so\"".to_owned()];
        let job = Job {
            label: "provable.check.run.audit".into(),
            program: "/usr/sbin/audit",
            arguments: &arguments,
            directory: Path::new("/tmp/it's <here>"),
            environment: &environment,
            log: Path::new("/tmp/log"),
            scratch: Path::new("/tmp/scratch"),
        };
        let list = property_list(&job);
        assert!(list.contains("<string>provable.check.run.audit</string>"), "{list}");
        assert!(
            list.contains(
                "<array>\n    <string>/usr/sbin/audit</string>\n    <string>--notify</string>\n    \
                 <string>it's &quot;so&quot;</string>\n  </array>"
            ),
            "{list}"
        );
        assert!(
            list.contains("<key>WorkingDirectory</key>\n  <string>/tmp/it's &lt;here&gt;</string>"),
            "{list}"
        );
        assert!(list.contains("<string>x &amp; &lt;y&gt;</string>"), "{list}");
        assert!(
            list.contains("<key>StandardInPath</key>\n  <string>/dev/null</string>"),
            "{list}"
        );
        assert!(!list.contains("/bin/sh") && !list.contains("LaunchOnlyOnce"), "{list}");
    }

    /// What launchd says of a job is read as how it ended: not yet while it has not run or
    /// still runs, its exit code once it has, and the signal that ended it when one did.
    #[test]
    fn how_a_job_ended_is_read_from_launchd() {
        let printed = |state: &str, runs: u32, last: &str| {
            format!(
                "gui/501/provable.check.x = {{\n\tactive count = 0\n\tstate = {state}\n\n\tprogram = /bin/x\n\
                 \truns = {runs}\n\t{last}\n\tspawn type = daemon (3)\n\tjetsam properties = {{\n\t\tstate = active\n\t}}\n}}\n"
            )
        };
        assert_eq!(
            ended(&printed("not running", 0, "last exit code = (never exited)")),
            None
        );
        assert_eq!(ended(&printed("running", 1, "last exit code = (never exited)")), None);
        assert_eq!(
            ended(&printed("not running", 1, "last exit code = 3")).and_then(|s| s.code()),
            Some(3)
        );
        assert_eq!(
            ended(&printed("not running", 1, "last exit code = 0")).and_then(|s| s.code()),
            Some(0)
        );
        assert_eq!(
            ended(&printed("not running", 1, "last exit code = 78: EX_CONFIG")).and_then(|s| s.code()),
            Some(78)
        );
        let killed = ended(&printed("not running", 1, "last terminating signal = Terminated: 15")).unwrap();
        assert_eq!((killed.code(), killed.signal()), (None, Some(15)));
    }
}
