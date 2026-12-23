//! Confining a check to its own folders.
//!
//! A check that is not a host check may write only where provable gave it a folder (its
//! scratch folder, and the kept folders of its slot) and may signal only the processes it
//! started. So it cannot change the checkout it runs from, the caller's home folder or
//! another process: only a host check, which says so in the flake, can affect the machine.
//! And it reaches no network but its own machine's loopback, unless it declares `network`:
//! what it would fetch is outside its key. And it does not read what is in no key: on Linux
//! nothing of the machine but the few files named here (`SHOWN`), on macOS nothing of the
//! home folder of whoever runs provable but its own folders there, and no setting in a
//! folder above its own. What it does not read is not there, rather than refused.
//!
//! On macOS the command starts under a sandbox profile. On Linux it starts in namespaces of
//! its own, made by bubblewrap: a filesystem that holds the Nix store, what is named here
//! and its own folders, so that a folder above those holds nothing else and a tool that
//! looks there for its settings finds none on any machine; a process namespace in which
//! only what it started exists; and, unless it declares a
//! network, a network namespace with a loopback and nothing else. A process that cannot be
//! given provable's confinement (an agent's session on macOS, a container that allows no
//! namespaces on Linux) runs the check under what it inherits, and its record says so. Where
//! provable was built without bubblewrap, and on other systems, nothing confines a check,
//! and its record says that, and that its network is open.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What confines a check's command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confinement {
    /// A host check: nothing, by its own declaration.
    Host,
    /// Provable's own confinement: the words a command is started behind (the system's
    /// sandbox program and a profile, or bubblewrap and its namespaces), and whether it cuts
    /// the network, and what it lets the command read.
    Provable {
        start: Vec<String>,
        network_cut: bool,
        reads: Reads,
    },
    /// The sandbox provable itself runs in, which did not let it apply its own: why.
    Inherited { why: String },
    /// Nothing: this system has no confinement yet.
    None,
}

/// What provable's confinement lets a command read, beside its own folders and the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// Of the machine only what is named here: `SHOWN`, and for a check that declares a
    /// network or a graphics processor what goes with that.
    Named,
    /// Everything but the home folder of whoever runs provable, and the settings in folders
    /// above its own.
    HomeHidden,
    /// Everything: there was no home folder that could be hidden.
    Open,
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
    /// that declares it reaches a network or does not, that declares it uses the machine's
    /// graphics processor or does not, that reads each of `readable` (the Nix store), and
    /// from which `hidden` is hidden where the rest of the machine is not.
    pub fn of(
        host: bool,
        writable: &[PathBuf],
        network: bool,
        gpu: bool,
        readable: &[PathBuf],
        hidden: Option<&Path>,
    ) -> Confinement {
        if host {
            return Confinement::Host;
        }
        platform::confinement(writable, network, gpu, readable, hidden)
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

    /// What a step record says of what the check could read; nothing for a host check.
    /// `named`: of the machine only the files provable names, and the check's own folders.
    /// `home_hidden`: provable's confinement hid the home folder of whoever ran it, but for
    /// the check's own folders. `open`: nothing of provable's hid anything.
    pub fn reads(&self) -> Option<&'static str> {
        match self {
            Confinement::Host => None,
            Confinement::Provable {
                reads: Reads::Named, ..
            } => Some("named"),
            Confinement::Provable {
                reads: Reads::HomeHidden,
                ..
            } => Some("home_hidden"),
            _ => Some("open"),
        }
    }

    /// This confinement, letting the command ask how large `log` is: the file its output
    /// goes to, which is in the hidden folder when the state folder is. A command that
    /// sends events asks, to say where in its output each falls; refused, every event was
    /// placed where provable found it, later. Only the system's sandbox refuses it: a
    /// namespace does not come between a command and a file it was started holding. The
    /// file's contents stay hidden.
    pub fn seeing(&self, log: &Path) -> Confinement {
        match self {
            Confinement::Provable {
                start,
                network_cut,
                reads: Reads::HomeHidden,
            } if start.first().is_some_and(|program| program == SANDBOX_EXEC) && start.len() == 3 => {
                let log = log.canonicalize().unwrap_or_else(|_| log.to_path_buf());
                let text = log.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
                let mut start = start.clone();
                start[2].push_str(&format!("(allow file-read-metadata (literal \"{text}\"))\n"));
                Confinement::Provable {
                    start,
                    network_cut: *network_cut,
                    reads: Reads::HomeHidden,
                }
            }
            other => other.clone(),
        }
    }

    /// What a command under this confinement is given as Nix's settings (`NIX_CONFIG`), when
    /// it is `given` these: nothing to change, but for a network provable cut. The Nix
    /// daemon is left reachable so that a check can ask Nix for what it needs, and the
    /// daemon fetches it, outside the confinement. But Nix's command, finding no network
    /// of its own, tells the daemon not to fetch: what is not in the store must then be
    /// built from source, which needs the network it does not have, and a store whose
    /// garbage was collected fails every such check. So `substitute = true` is said, first:
    /// a setting the check's shell gives, which comes after, still decides.
    pub fn nix_config(&self, given: Option<&str>) -> Option<String> {
        match self {
            Confinement::Provable { network_cut: true, .. } => Some(match given {
                Some(given) => format!("{SUBSTITUTE}\n{given}"),
                None => SUBSTITUTE.to_owned(),
            }),
            _ => None,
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

/// The home folder of whoever runs provable, `home`, as the folder a check does not read:
/// it holds what no key names (the checkout as it is being edited, a user's settings,
/// credentials and tool caches). None when there is no such folder, or hiding it would hide
/// the system (`/`, or a folder that holds one of `needed`, such as the Nix store's).
pub fn hidden_home(home: Option<&Path>, needed: &[&Path]) -> Option<PathBuf> {
    let folder = home?.canonicalize().ok()?;
    let holds_the_system = folder.parent().is_none() || needed.iter().any(|needed| needed.starts_with(&folder));
    (!holds_the_system).then_some(folder)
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

/// The variable Nix reads settings from, after its configuration files.
pub const NIX_CONFIG: &str = "NIX_CONFIG";

/// The setting a command whose network provable cut is given (`Confinement::nix_config`).
const SUBSTITUTE: &str = "substitute = true";

/// The profile of a check that may write under each of `writable`: every other write is
/// denied, and so is a signal to a process outside the sandbox. With `cut`, the network is
/// denied too, but for the machine's own loopback (a test's own servers), sockets under
/// `writable`, and each socket `cut` names by its resolved path.
///
/// And some of the machine is not there for it, to read or to start: all of the folder
/// `hidden`; and, in each folder above one of `writable`, what is no folder and what has a
/// name that begins with a dot, which is where a tool that looks upward for its settings
/// finds them (`.cargo/config.toml`, `clippy.toml`, `.git`). Each of `writable` and of
/// `readable` (the Nix store) is there all the same, wherever it is, and the folders on the
/// way to it can be passed through. The answer for the rest is "no such file" and not
/// "refused", since a tool takes the first for an answer and fails at the second. `/` is
/// left alone: the system makes it, and nobody can put a file there.
pub fn profile(writable: &[PathBuf], readable: &[PathBuf], cut: Option<&[PathBuf]>, hidden: Option<&Path>) -> String {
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
    let above = |paths: &[PathBuf]| -> BTreeSet<PathBuf> {
        let folders = paths.iter().flat_map(|path| path.ancestors().skip(1));
        let folders = folders.filter(|folder| folder.parent().is_some());
        folders.map(Path::to_path_buf).collect()
    };
    let mut absent: Vec<String> = hidden
        .iter()
        .map(|folder| format!("(subpath {})", quoted(folder)))
        .collect();
    for folder in above(writable) {
        if hidden.is_some_and(|hidden| folder.starts_with(hidden)) {
            continue;
        }
        let folder = matching(&folder);
        absent.push(format!("(regex #\"^{folder}/\\.\")"));
        absent.push(format!(
            "(require-all (regex #\"^{folder}/[^/]+$\") (require-not (vnode-type DIRECTORY)))"
        ));
    }
    if absent.is_empty() {
        return profile;
    }
    // A later rule decides over an earlier one.
    let own: Vec<PathBuf> = writable.iter().chain(readable).cloned().collect();
    let named = |filter: &str, paths: &mut dyn Iterator<Item = &PathBuf>| -> String {
        let paths: Vec<String> = paths.map(|path| format!("({filter} {})", quoted(path))).collect();
        paths.join(" ")
    };
    profile.push_str(&format!(
        "(deny file-read* process-exec* (with errno ENOENT) {})\n\
         (allow file-read* process-exec* {})\n(allow file-read-metadata {})\n",
        absent.join(" "),
        named("subpath", &mut own.iter()),
        named("literal", &mut above(&own).iter())
    ));
    profile
}

/// `path` as a profile's pattern matches it and nothing else, but for a quote, which no
/// pattern can hold: there, any character.
fn matching(path: &Path) -> String {
    let mut pattern = String::new();
    for c in path.to_string_lossy().chars() {
        match c {
            '"' => pattern.push('.'),
            c if ".^$*+?()[]{}|\\".contains(c) => pattern.extend(['\\', c]),
            c => pattern.push(c),
        }
    }
    pattern
}

/// Each of `paths` by the name the system knows it by (`/private/var`, not `/var`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolved(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
        .collect()
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Confinement, NIX_DAEMON_SOCKET, Reads, SANDBOX_EXEC, profile, resolved};
    use std::path::{Path, PathBuf};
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

    // The profile denies no device a graphics processor is reached by, so `gpu` changes
    // nothing here.
    pub fn confinement(
        writable: &[PathBuf],
        network: bool,
        _gpu: bool,
        readable: &[PathBuf],
        hidden: Option<&Path>,
    ) -> Confinement {
        match applies() {
            Err(why) => Confinement::Inherited { why: why.clone() },
            Ok(()) => {
                // The daemon's socket is a link on some machines; the sandbox sees where it leads.
                let daemon: Vec<PathBuf> = PathBuf::from(NIX_DAEMON_SOCKET).canonicalize().into_iter().collect();
                let cut = (!network).then_some(daemon.as_slice());
                Confinement::Provable {
                    start: vec![
                        SANDBOX_EXEC.into(),
                        "-p".into(),
                        profile(&resolved(writable), &resolved(readable), cut, hidden),
                    ],
                    network_cut: !network,
                    reads: if hidden.is_some() {
                        Reads::HomeHidden
                    } else {
                        Reads::Open
                    },
                }
            }
        }
    }
}

/// Where Linux keeps the devices a graphics processor is rendered with.
const DRI: &str = "/dev/dri";

/// The variable by which macOS gives a program's per-user folders a name of their own: its
/// cache folder (`DARWIN_USER_CACHE_DIR`) is then `<the user's>/<suffix>`. Read by a
/// program that is not the system's own; the system's ignore it.
pub const USER_DIR_SUFFIX: &str = "DIRHELPER_USER_DIR_SUFFIX";

/// The folders, in a program's per-user cache folder, where Metal keeps the shaders it
/// compiled.
pub const SHADER_CACHES: &[&str] = &["com.apple.metal", "com.apple.metalfe"];

/// A check's own shader cache, for one that declares a graphics processor (docs/design.md,
/// A graphics processor's shader cache): the suffix its per-user folders are given, and the
/// folder that names, under the user's cache folder, for the check's root folder `root`.
/// Metal writes the shaders it compiled there, so a later run of the check does not compile
/// them again, and nothing of it reaches the user's own programs, whose cache is beside it.
/// None on a system without one, or where the user's cache folder cannot be had.
pub fn shader_cache(root: &Path) -> Option<(String, PathBuf)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    // The system's own `getconf`, which ignores the suffix: the user's folder itself.
    let output = std::process::Command::new("/usr/bin/getconf")
        .arg("DARWIN_USER_CACHE_DIR")
        .env_remove(USER_DIR_SUFFIX)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let base = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
        .canonicalize()
        .ok()?;
    let suffix = format!("provable-{}", crate::roots::digest(&root.display().to_string()));
    let folder = base.join(&suffix);
    Some((suffix, folder))
}

/// Where Linux says what each render device is.
pub const RENDER_NODES: &str = "/sys/class/drm";

/// The graphics processors under `nodes` (`RENDER_NODES`), each as the vendor and device
/// its bus names it by (`1002:1586`), sorted; none where the system keeps no such folder.
pub fn gpus(nodes: &std::path::Path) -> Vec<String> {
    let read = |file: PathBuf| {
        std::fs::read_to_string(file)
            .ok()
            .map(|said| said.trim().trim_start_matches("0x").to_owned())
    };
    let mut found: Vec<String> = std::fs::read_dir(nodes)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
        .filter_map(|entry| {
            let device = entry.path().join("device");
            Some(format!(
                "{}:{}",
                read(device.join("vendor"))?,
                read(device.join("device"))?
            ))
        })
        .collect();
    found.sort();
    found
}

/// What a check sees of a Linux machine, each where the machine has it, read-only. The Nix
/// store, its daemon and its database, which says of the store what the daemon does; the
/// system's own programs and libraries, which on most systems are what `/bin/sh` and a
/// program built elsewhere run on, and are in no key; who the user is; what the loopback is
/// called; and the settings Nix's command reads. A file not here is not there, and that is
/// the same answer on every machine.
pub const SHOWN: &[&str] = &[
    "/nix/store",
    "/nix/var/nix/daemon-socket",
    "/nix/var/nix/db",
    "/bin",
    "/lib",
    "/lib64",
    "/usr",
    "/etc/alternatives",
    "/etc/group",
    "/etc/hosts",
    "/etc/ld.so.cache",
    "/etc/nix/nix.conf",
    "/etc/nix/registry.json",
    "/etc/nsswitch.conf",
    "/etc/passwd",
];

/// What a check that declares a network sees as well: how a name is looked up, and whom the
/// system trusts. `/etc/static` is where the links of NixOS's certificates lead.
pub const SHOWN_WITH_NETWORK: &[&str] = &[
    "/etc/pki",
    "/etc/resolv.conf",
    "/etc/ssl",
    "/etc/static",
    "/run/nscd",
    "/run/systemd/resolve",
];

/// And one that declares a graphics processor: its drivers, and what the system says of the
/// devices.
pub const SHOWN_WITH_GPU: &[&str] = &["/etc/vulkan", "/run/opengl-driver", "/sys"];

/// The words a command is started behind on Linux: `bwrap`, bubblewrap, and what it is
/// told. Its filesystem holds what is named above and each of `readable`, read-only, a
/// `/dev` and a `/proc` of the command's own, and each of `writable` to write. The folders
/// above those are there and hold nothing else, and nothing can be made in them. The
/// command is alone in a process
/// namespace, so it can signal only what it started, and it ends when provable does; and
/// with `cut` it has a network namespace of its own, which holds a loopback and nothing
/// else. With `gpu`, the machine's render devices (`/dev/dri`) are put in
/// that `/dev`, where there are any: without, a command finds no graphics processor.
pub fn namespaces(bwrap: &str, writable: &[PathBuf], cut: bool, gpu: bool, readable: &[PathBuf]) -> Vec<String> {
    let mut start: Vec<String> = [bwrap, "--die-with-parent", "--unshare-pid"].map(str::to_owned).into();
    let mut shown = SHOWN.to_vec();
    if !cut {
        shown.extend(SHOWN_WITH_NETWORK);
    }
    if gpu {
        shown.extend(SHOWN_WITH_GPU);
    }
    // `try`, since a machine has only some of them.
    for path in shown {
        start.extend(["--ro-bind-try", path, path].map(str::to_owned));
    }
    start.extend(["--dev", "/dev", "--proc", "/proc"].map(str::to_owned));
    if gpu {
        // After the `/dev` it is laid over.
        start.extend(["--dev-bind-try", DRI, DRI].map(str::to_owned));
    }
    for folder in readable {
        let folder = folder.display().to_string();
        start.extend(["--ro-bind-try".to_owned(), folder.clone(), folder]);
    }
    for folder in writable {
        let folder = folder.display().to_string();
        start.extend(["--bind".to_owned(), folder.clone(), folder]);
    }
    // Two empty folders: `/tmp`, which tools expect (a check's own temporary one is in its
    // scratch folder), and `/var/empty`, which provable points a tool at to find nothing
    // (`provable_trust`). Last, what is left between the mounts: a write there is refused,
    // as it is on macOS, and not kept for as long as the command runs and then lost.
    start.extend(["--dir", "/tmp", "--dir", "/var/empty", "--remount-ro", "/"].map(str::to_owned));
    if cut {
        start.push("--unshare-net".into());
    }
    // What follows is the command, whatever its first word looks like.
    start.push("--".into());
    start
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{Confinement, Reads, namespaces, resolved};
    use std::path::{Path, PathBuf};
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
            let mut start = namespaces(bwrap, &[], true, false, &[]);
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

    // No folder needs hiding: only what is named is there.
    pub fn confinement(
        writable: &[PathBuf],
        network: bool,
        gpu: bool,
        readable: &[PathBuf],
        _hidden: Option<&Path>,
    ) -> Confinement {
        match applies() {
            Err(None) => Confinement::None,
            Err(Some(why)) => Confinement::Inherited { why: why.clone() },
            Ok(bwrap) => Confinement::Provable {
                start: namespaces(bwrap, &resolved(writable), !network, gpu, &resolved(readable)),
                network_cut: !network,
                reads: Reads::Named,
            },
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::Confinement;
    use std::path::{Path, PathBuf};

    pub fn confinement(
        _writable: &[PathBuf],
        _network: bool,
        _gpu: bool,
        _readable: &[PathBuf],
        _hidden: Option<&Path>,
    ) -> Confinement {
        Confinement::None
    }
}
