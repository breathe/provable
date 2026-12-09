//! A host check whose command the machine's service manager starts (`detached`), apart
//! from provable's own processes.
//!
//! Why: on macOS a process below one that is not the system's own (provable, or any program
//! from the Nix store) is shown less of the machine than the same process started by the
//! system: `netstat` lists no other process's sockets while such a process is a live
//! ancestor of it, and lists them all when launchd started it. A check that observes the
//! machine is then given the machine's view by being started as launchd starts a job: a job
//! of the user's, run by the system's `/bin/sh`, which runs the command in the check's
//! folder with the check's environment, writes to the step's log, and leaves the command's
//! exit status in a file provable waits for. Stopping it (its time is up, or the run is
//! interrupted) is removing the job, which ends its processes. A job's processes are not
//! provable's descendants, so the run's observer does not see them, and the step says so.

use provable_supervise::{Containment, Limits, Reason, Supervision};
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
/// The system's own shell, which starts the command inside the job.
const SHELL: &str = "/bin/sh";

/// What a job is asked to run, as launchd takes it.
pub struct Job<'a> {
    pub label: String,
    pub program: &'a str,
    pub arguments: &'a [String],
    pub directory: &'a Path,
    pub environment: &'a BTreeMap<String, String>,
    pub log: &'a Path,
    /// A folder of the step's own, for the job's definition and its status.
    pub scratch: &'a Path,
}

/// `text` in single quotes, for `/bin/sh`.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `text` for a property list.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The job's definition: the system's shell, which goes to the folder, runs the command and
/// writes its status, and the environment, the log and the label it runs under.
pub fn property_list(job: &Job, status: &Path) -> String {
    let script = format!(
        "cd {} || exit 127; \"$@\" < /dev/null; echo $? > {}",
        quoted(&job.directory.display().to_string()),
        quoted(&status.display().to_string())
    );
    let mut arguments = vec![
        SHELL.to_owned(),
        "-c".to_owned(),
        script,
        "provable-detached".to_owned(),
        job.program.to_owned(),
    ];
    arguments.extend(job.arguments.iter().cloned());
    let strings = |items: &[String]| {
        items
            .iter()
            .map(|item| format!("    <string>{}</string>\n", escaped(item)))
            .collect::<String>()
    };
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
         \x20 <key>EnvironmentVariables</key>\n  <dict>\n{}  </dict>\n\
         \x20 <key>StandardOutPath</key>\n  <string>{log}</string>\n\
         \x20 <key>StandardErrorPath</key>\n  <string>{log}</string>\n\
         \x20 <key>RunAtLoad</key>\n  <true/>\n\
         \x20 <key>LaunchOnlyOnce</key>\n  <true/>\n\
         </dict>\n</plist>\n",
        escaped(&job.label),
        strings(&arguments),
        environment,
    )
}

/// Ask launchd, as `launchctl` does: its output when it succeeds, or why not.
fn launchctl(arguments: &[&str]) -> Result<(), String> {
    let output = Command::new(LAUNCHCTL)
        .args(arguments)
        .output()
        .map_err(|e| format!("{LAUNCHCTL}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "launchctl {}: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Run `job` as a job of the user's, wait for it to end, its time to be up or the run to be
/// interrupted, and remove it. What it came to, said as a supervised run says it.
pub fn run(job: &Job, limits: Limits, interrupted: &AtomicBool) -> io::Result<Supervision> {
    if !cfg!(target_os = "macos") {
        return Err(io::Error::other(
            "a detached check is started by launchd, which only macOS has",
        ));
    }
    fs::create_dir_all(job.scratch)?;
    let status_path = job.scratch.join("status");
    let _ = fs::remove_file(&status_path);
    let definition = job.scratch.join(format!("{}.plist", job.label));
    fs::write(&definition, property_list(job, &status_path))?;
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
    let reason = loop {
        if let Ok(text) = fs::read_to_string(&status_path)
            && !text.trim().is_empty()
        {
            break Reason::Exited;
        }
        if interrupted.load(Ordering::SeqCst) {
            break Reason::Interrupted;
        }
        if limits.timeout.is_some_and(|timeout| started.elapsed() >= timeout) {
            break Reason::TimedOut;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // Removing the job ends what of it still runs; one that ended is only forgotten.
    let removed = launchctl(&["bootout", &target]);
    let code = fs::read_to_string(&status_path)
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok());
    Ok(Supervision {
        group: 0,
        containment: Containment::ServiceManager,
        reason,
        status: code.map(|code| ExitStatus::from_raw((code & 0xff) << 8)),
        strays: false,
        outside: vec![],
        signals: if reason == Reason::Exited {
            vec![]
        } else {
            vec!["bootout"]
        },
        gone: removed.is_ok() || reason == Reason::Exited,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The job's definition says what to run, where and with what, in a property list
    /// launchd reads, whatever the words hold.
    #[test]
    fn a_jobs_definition_quotes_what_it_runs() {
        let environment: BTreeMap<String, String> = [
            ("HOME".to_owned(), "/Users/me".to_owned()),
            ("A".to_owned(), "x & <y>".to_owned()),
        ]
        .into();
        let arguments = vec!["-c".to_owned(), "echo 'it's' \"$HOME\"".to_owned()];
        let job = Job {
            label: "provable.check.run.audit".into(),
            program: "/bin/sh",
            arguments: &arguments,
            directory: Path::new("/tmp/it's here"),
            environment: &environment,
            log: Path::new("/tmp/log"),
            scratch: Path::new("/tmp/scratch"),
        };
        let list = property_list(&job, Path::new("/tmp/scratch/status"));
        assert!(list.contains("<string>provable.check.run.audit</string>"), "{list}");
        assert!(list.contains("<string>x &amp; &lt;y&gt;</string>"), "{list}");
        assert!(list.contains("cd '/tmp/it'\\''s here' || exit 127"), "{list}");
        assert!(
            list.contains("<string>echo 'it's' &quot;$HOME&quot;</string>"),
            "{list}"
        );
        assert!(list.contains("echo $? &gt; '/tmp/scratch/status'"), "{list}");
    }
}
