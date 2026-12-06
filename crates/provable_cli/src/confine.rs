//! Confining a check to its own folders.
//!
//! A check that is not a host check may write only where provable gave it a folder (its
//! scratch folder, and the kept folders of its slot) and may signal only the processes it
//! started. So it cannot change the checkout it runs from, the caller's home folder or
//! another process: only a host check, which says so in the flake, can affect the machine.
//! And it reaches no network but its own machine's loopback, unless it declares `network`:
//! what it would fetch is outside its key.
//!
//! On macOS the command starts under a sandbox profile. On Linux it starts in namespaces of
//! its own, made by bubblewrap: the whole filesystem read-only but its own folders, a
//! process namespace in which only what it started exists, and, unless it declares a
//! network, a network namespace with a loopback and nothing else. A process that cannot be
//! given provable's confinement (an agent's session on macOS, a container that allows no
//! namespaces on Linux) runs the check under what it inherits, and its record says so. Where
//! provable was built without bubblewrap, and on other systems, nothing confines a check,
//! and its record says that, and that its network is open.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What confines a check's command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confinement {
    /// A host check: nothing, by its own declaration.
    Host,
    /// Provable's own confinement: the words a command is started behind (the system's
    /// sandbox program and a profile, or bubblewrap and its namespaces), and whether it cuts
    /// the network.
    Provable { start: Vec<String>, network_cut: bool },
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

    /// What confines a check that may write under each of `writable`, folders that exist,
    /// and that declares it reaches a network or does not.
    pub fn of(host: bool, writable: &[PathBuf], network: bool) -> Confinement {
        if host {
            return Confinement::Host;
        }
        platform::confinement(writable, network)
    }

    /// What a step record says of the check's network; nothing for a host check. `cut`:
    /// provable's profile cut it. `declared`: the check declares that it reaches one.
    /// `open`: it declares none and nothing of provable's cut it.
    pub fn network(&self, declared: bool) -> Option<&'static str> {
        match self {
            Confinement::Host => None,
            _ if declared => Some("declared"),
            Confinement::Provable { network_cut: true, .. } => Some("cut"),
            _ => Some("open"),
        }
    }

    /// The command that starts `program` with `arguments` under this confinement.
    pub fn command(&self, program: &str, arguments: &[String]) -> Command {
        match self {
            Confinement::Provable { start, .. } => {
                let mut command = Command::new(&start[0]);
                command.args(&start[1..]).arg(program).args(arguments);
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

/// Where the Nix daemon listens, as its clients find it. A check with no network still
/// reaches it: a test of real Nix builds through it, and what it builds is named by its
/// inputs.
pub const NIX_DAEMON_SOCKET: &str = "/nix/var/nix/daemon-socket/socket";

/// The profile of a check that may write under each of `writable`: every other write is
/// denied, and so is a signal to a process outside the sandbox. With `cut`, the network is
/// denied too, but for the machine's own loopback (a test's own servers), sockets under
/// `writable`, and each socket `cut` names by its resolved path. Reads and starting
/// processes are as without it.
pub fn profile(writable: &[PathBuf], cut: Option<&[PathBuf]>) -> String {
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
    let mut profile = format!(
        "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write* {})\n(deny signal)\n\
         (allow signal (target self) (target same-sandbox))\n",
        allowed.join(" ")
    );
    if let Some(sockets) = cut {
        // Each operation by name: `network*` with a local address would allow every
        // outbound connection, whose local end is not yet bound.
        profile.push_str(
            "(deny network*)\n(allow network-bind (local ip \"*:*\"))\n\
             (allow network-inbound (local ip \"localhost:*\"))\n\
             (allow network-outbound (remote ip \"localhost:*\"))\n",
        );
        let own: Vec<String> = writable
            .iter()
            .map(|path| format!("(subpath {})", quoted(path)))
            .collect();
        if !own.is_empty() {
            profile.push_str(&format!(
                "(allow network-bind network-inbound network-outbound {})\n",
                own.join(" ")
            ));
        }
        for socket in sockets {
            profile.push_str(&format!("(allow network-outbound (literal {}))\n", quoted(socket)));
        }
    }
    profile
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Confinement, NIX_DAEMON_SOCKET, SANDBOX_EXEC, profile};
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

    pub fn confinement(writable: &[PathBuf], network: bool) -> Confinement {
        match applies() {
            Err(why) => Confinement::Inherited { why: why.clone() },
            Ok(()) => {
                // The sandbox compares resolved paths (`/private/var`, not `/var`).
                let resolved: Vec<PathBuf> = writable
                    .iter()
                    .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
                    .collect();
                // The daemon's socket is a link on some machines; the sandbox sees where it leads.
                let daemon: Vec<PathBuf> = PathBuf::from(NIX_DAEMON_SOCKET).canonicalize().into_iter().collect();
                Confinement::Provable {
                    start: vec![
                        SANDBOX_EXEC.into(),
                        "-p".into(),
                        profile(&resolved, (!network).then_some(daemon.as_slice())),
                    ],
                    network_cut: !network,
                }
            }
        }
    }
}

/// The words a command is started behind on Linux: `bwrap`, bubblewrap, and what it is
/// told. The whole filesystem is there, read-only, with a `/dev` and a `/proc` of the
/// command's own; each of `writable` is there to write; the command is alone in a process
/// namespace, so it can signal only what it started, and it ends when provable does; and
/// with `cut` it has a network namespace of its own, which holds a loopback and nothing
/// else. The Nix daemon's socket is a file, and files are all still there.
pub fn namespaces(bwrap: &str, writable: &[PathBuf], cut: bool) -> Vec<String> {
    let mut start: Vec<String> = [
        bwrap,
        "--die-with-parent",
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
    ]
    .map(str::to_owned)
    .into();
    for folder in writable {
        let folder = folder.display().to_string();
        start.extend(["--bind".to_owned(), folder.clone(), folder]);
    }
    if cut {
        start.push("--unshare-net".into());
    }
    // What follows is the command, whatever its first word looks like.
    start.push("--".into());
    start
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Confinement, namespaces};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    /// bubblewrap, as whoever built this provable had it: the package and the development
    /// shell set `PROVABLE_BWRAP` when it is compiled. Built without, nothing confines.
    const BWRAP: Option<&str> = option_env!("PROVABLE_BWRAP");

    /// Whether this process may make namespaces, asked once: bubblewrap's place, or why it
    /// could not be used (a container that allows none), or nothing when there is none.
    fn applies() -> &'static Result<&'static str, Option<String>> {
        static APPLIES: OnceLock<Result<&'static str, Option<String>>> = OnceLock::new();
        APPLIES.get_or_init(|| {
            let bwrap = BWRAP.filter(|bwrap| !bwrap.is_empty()).ok_or(None)?;
            let mut start = namespaces(bwrap, &[], true);
            start.push("/bin/sh".into());
            start.extend(["-c".to_owned(), ":".to_owned()]);
            let output = Command::new(&start[0])
                .args(&start[1..])
                .stdin(Stdio::null())
                .output()
                .map_err(|error| Some(format!("{bwrap} could not be started: {error}")))?;
            if output.status.success() {
                Ok(bwrap)
            } else {
                Err(Some(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
            }
        })
    }

    pub fn confinement(writable: &[PathBuf], network: bool) -> Confinement {
        match applies() {
            Err(None) => Confinement::None,
            Err(Some(why)) => Confinement::Inherited { why: why.clone() },
            Ok(bwrap) => {
                // A folder is bound by the name the kernel knows it by.
                let resolved: Vec<PathBuf> = writable
                    .iter()
                    .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
                    .collect();
                Confinement::Provable {
                    start: namespaces(bwrap, &resolved, !network),
                    network_cut: !network,
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::Confinement;
    use std::path::PathBuf;

    pub fn confinement(_writable: &[PathBuf], _network: bool) -> Confinement {
        Confinement::None
    }
}
