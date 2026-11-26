//! Confining a check to its own folders.
//!
//! A check that is not a host check may write only where provable gave it a folder (its
//! scratch folder, and the kept folders of its slot) and may signal only the processes it
//! started. So it cannot change the checkout it runs from, the caller's home folder or
//! another process: only a host check, which says so in the flake, can affect the machine.
//!
//! On macOS the command starts under a sandbox profile. A process that is already in a
//! sandbox that forbids applying another (an agent's session, for one) cannot be given
//! provable's: the check then runs under the sandbox it inherits, and its record says so.
//! Elsewhere nothing confines a check yet, and its record says that.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What confines a check's command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confinement {
    /// A host check: nothing, by its own declaration.
    Host,
    /// Provable's sandbox profile.
    Provable { profile: String },
    /// The sandbox provable itself runs in, which did not let it apply its own: why.
    Inherited { why: String },
    /// Nothing: this system has no confinement yet.
    None,
}

impl Confinement {
    /// As a step record names it; nothing for a host check, whose record has `host`.
    pub fn by(&self) -> Option<&'static str> {
        match self {
            Confinement::Host => None,
            Confinement::Provable { .. } => Some("provable"),
            Confinement::Inherited { .. } => Some("inherited"),
            Confinement::None => Some("none"),
        }
    }

    /// What confines a check that may write under each of `writable`, folders that exist.
    pub fn of(host: bool, writable: &[PathBuf]) -> Confinement {
        if host {
            return Confinement::Host;
        }
        platform::confinement(writable)
    }

    /// The command that starts `program` with `arguments` under this confinement.
    pub fn command(&self, program: &str, arguments: &[String]) -> Command {
        match self {
            Confinement::Provable { profile } => {
                let mut command = Command::new(SANDBOX_EXEC);
                command.arg("-p").arg(profile).arg(program).args(arguments);
                command
            }
            _ => {
                let mut command = Command::new(program);
                command.args(arguments);
                command
            }
        }
    }
}

/// The system's program that starts a command under a sandbox profile.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The devices any command may write: none holds anything.
const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/tty",
    "/dev/ptmx",
    "/dev/random",
    "/dev/urandom",
    "/dev/dtracehelper",
];

/// The profile of a check that may write under each of `writable`: every other write is
/// denied, and so is a signal to a process outside the sandbox. Reads, the network and
/// starting processes are as without it.
pub fn profile(writable: &[PathBuf]) -> String {
    let quoted = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{text}\"")
    };
    let mut allowed: Vec<String> = writable
        .iter()
        .map(|path| format!("(subpath {})", quoted(path)))
        .collect();
    allowed.extend(DEVICES.iter().map(|device| format!("(literal \"{device}\")")));
    // A terminal the command was started on, and its own open files by number.
    allowed.push("(regex #\"^/dev/ttys[0-9]+$\")".into());
    allowed.push("(subpath \"/dev/fd\")".into());
    format!(
        "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write* {})\n(deny signal)\n\
         (allow signal (target self) (target same-sandbox))\n",
        allowed.join(" ")
    )
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Confinement, SANDBOX_EXEC, profile};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    /// Whether this process may apply a sandbox, asked once: a process already in a sandbox
    /// that forbids it gets "Operation not permitted" from every attempt.
    fn applies() -> &'static Result<(), String> {
        static APPLIES: OnceLock<Result<(), String>> = OnceLock::new();
        APPLIES.get_or_init(|| {
            let output = Command::new(SANDBOX_EXEC)
                .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                .stdin(Stdio::null())
                .output()
                .map_err(|error| format!("{SANDBOX_EXEC} could not be started: {error}"))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
            }
        })
    }

    pub fn confinement(writable: &[PathBuf]) -> Confinement {
        match applies() {
            Err(why) => Confinement::Inherited { why: why.clone() },
            Ok(()) => {
                // The sandbox compares resolved paths (`/private/var`, not `/var`).
                let resolved: Vec<PathBuf> = writable
                    .iter()
                    .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
                    .collect();
                Confinement::Provable {
                    profile: profile(&resolved),
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::Confinement;
    use std::path::PathBuf;

    pub fn confinement(_writable: &[PathBuf]) -> Confinement {
        Confinement::None
    }
}
