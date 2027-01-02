//! What a machine knows of itself, kept in a file, for when no variable says.
//!
//! Where a machine's binary cache is, how it has each authority and which machines it
//! tells to look are facts of the machine, not of any repository: no flake attribute names
//! them. They were variables alone (`PROVABLE_BINARY_CACHE`, `PROVABLE_AUTHORITIES`,
//! `PROVABLE_HINTS`), which whoever starts provable must remember to set, in every shell,
//! service and agent. The file says them once, and the machine's configuration writes it
//! (`nix/machine.nix`): `provable/machine.json` in the user's configuration folder
//! (`XDG_CONFIG_HOME`, else `~/.config`), or where that is not there,
//! `/etc/provable/machine.json`. A variable that is set, and not empty, is taken over the
//! file's word.

use provable_records::Schema;
use serde::Deserialize;
use std::path::PathBuf;

/// `provable/machine.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Machine {
    /// This machine's binary cache, as `PROVABLE_BINARY_CACHE` holds it.
    #[serde(default)]
    pub binary_cache: Option<String>,
    /// How it has each authority, as `PROVABLE_AUTHORITIES` holds it: the routes
    /// themselves, or the file they are in.
    #[serde(default)]
    pub authorities: Option<String>,
    /// The machines it tells to look, `host:port` each, as `PROVABLE_HINTS` lists them.
    #[serde(default)]
    pub hints: Vec<String>,
    /// The repositories that follow others, as this machine knows them: who takes what, and
    /// by which key each signs what it says of its takes.
    #[serde(default)]
    pub takers: Vec<Taker>,
}

/// One repository that follows another: `of` is the repository followed, as a checkout of
/// it on this machine or an address one of its Git remotes has; `repository` is the one
/// that takes, a folder or an address Git fetches; `signed_by` are the SSH public keys one
/// of which signs what it says of its takes. Which repositories follow which, and their
/// keys, is known where they are kept and not to the repository followed, whose own
/// declaration is public where it is: so the machine's file says, and no flake attribute.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Taker {
    pub of: String,
    pub repository: String,
    #[serde(default)]
    pub signed_by: Vec<String>,
}

/// The repository an address is of, however it is reached: its host and path, without the
/// protocol, the user, a trailing slash or `.git`. `https://host/a/b`, `ssh://git@host/a/b`
/// and `git@host:a/b.git` are one repository. A folder is its path.
pub(crate) fn plain(address: &str) -> String {
    let address = address.trim_end_matches('/');
    let address = address.strip_suffix(".git").unwrap_or(address).trim_end_matches('/');
    let (host, path) = match address.split_once("://") {
        Some((_, rest)) => rest.split_at(rest.find('/').unwrap_or(rest.len())),
        // Git's short form: a host, a colon, and a path. A slash before the colon is a folder.
        None => match address.split_once(':') {
            Some((host, path)) if !host.contains('/') => (host, path),
            _ => return address.to_owned(),
        },
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    match host.is_empty() {
        true => path.to_owned(),
        false => format!("{host}/{}", path.trim_start_matches('/')),
    }
}

impl Machine {
    /// [`Machine::takers_of`], with the addresses its Git remotes have.
    pub fn followers(&self, repository: &std::path::Path) -> Vec<Taker> {
        let remotes = provable_supervise::git::git(repository, &["config", "--get-regexp", r"^remote\..*\.url$"]);
        let remotes: Vec<String> = remotes
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1).map(str::to_owned))
            .collect();
        self.takers_of(repository, &remotes)
    }

    /// The repositories this machine says follow the one checked out at `repository`,
    /// whose remotes have the addresses `remotes`.
    pub fn takers_of(&self, repository: &std::path::Path, remotes: &[String]) -> Vec<Taker> {
        let here = repository.canonicalize().unwrap_or_else(|_| repository.to_path_buf());
        self.takers
            .iter()
            .filter(|taker| {
                let of = std::path::Path::new(&taker.of);
                of.canonicalize().is_ok_and(|of| of == here)
                    || remotes.iter().any(|remote| plain(remote) == plain(&taker.of))
            })
            .cloned()
            .collect()
    }
}

impl Schema for Machine {
    const SCHEMA: &'static str = "provable.machine.v1";
}

/// What this machine's file says, and why when it cannot be read: the user's own, or where
/// there is none, the system's.
pub fn here() -> Result<Machine, String> {
    let own = file().filter(|file| file.exists());
    read(&own.unwrap_or_else(|| PathBuf::from("/etc/provable/machine.json")))
}

/// The same, where one that cannot be read is said and says nothing.
pub fn known() -> Machine {
    here().unwrap_or_else(|why| {
        eprintln!("provable: {why}");
        Machine::default()
    })
}

/// The user's own file, when they have a configuration folder.
fn file() -> Option<PathBuf> {
    let folder = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(folder.join("provable/machine.json"))
}

/// What `file` holds: nothing when it is not there, and why when it cannot be read as one.
pub fn read(file: &std::path::Path) -> Result<Machine, String> {
    match std::fs::read(file) {
        Ok(bytes) => provable_records::decode(&bytes).map_err(|error| format!("{}: {error}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Machine::default()),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// What the machine is told by `variable`: the variable when it is set and not empty, else
/// the file's word for it. A file that cannot be read is said on standard error, once for
/// each ask, and gives nothing.
pub fn told(variable: &str) -> Option<String> {
    if let Some(set) = std::env::var(variable).ok().filter(|set| !set.is_empty()) {
        return Some(set);
    }
    let machine = known();
    match variable {
        "PROVABLE_BINARY_CACHE" => machine.binary_cache,
        "PROVABLE_AUTHORITIES" => machine.authorities,
        "PROVABLE_HINTS" => Some(machine.hints.join(",")).filter(|hints| !hints.is_empty()),
        _ => None,
    }
    .filter(|word| !word.is_empty())
}
