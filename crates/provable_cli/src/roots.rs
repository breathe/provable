//! Nix garbage-collection roots for what provable needs to keep: a development shell's whole
//! environment, and a check's shell and last passing inputs. provable never deletes store
//! paths. It holds roots, and leaves collection to Nix.
//!
//! Each root is a folder under `<cache>/roots/`: `used` (its last use), and the links Nix
//! registers as indirect roots. A shell root is a Nix profile, `shell`, whose older
//! generations are removed when a newer one is made. [`expire`] removes root folders unused
//! for [`TTL`], so Nix may collect what they held.

use crate::nix::{Nix, ShellRef};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a root is kept after its last use: 30 days.
pub const TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const ROOTS: &str = "roots";
const USED: &str = "used";
/// The profile a shell root holds, as `nix print-dev-env --profile` makes it.
pub const SHELL_PROFILE: &str = "shell";

/// A short, stable name for `text`: the first 16 hex digits of its SHA-256.
fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The root folder of the shell at `attribute` of `flake`: one per project and shell.
pub fn shell_root(cache: &Path, flake: &Path, attribute: &str) -> PathBuf {
    cache
        .join(ROOTS)
        .join(format!("shell-{}", digest(&format!("{}#{attribute}", flake.display()))))
}

/// The root folder of `check` of `flake`: its shell, and the inputs and programs of its last
/// pass.
pub fn check_root(cache: &Path, flake: &Path, check: &str) -> PathBuf {
    cache
        .join(ROOTS)
        .join(format!("check-{check}-{}", digest(&flake.display().to_string())))
}

/// The root folder of the newest lock of `flake` on `system`: its entries' outputs.
pub fn lock_root(cache: &Path, flake: &Path, system: &str) -> PathBuf {
    cache
        .join(ROOTS)
        .join(format!("lock-{system}-{}", digest(&flake.display().to_string())))
}

/// Create `dir` if missing and mark it used now.
pub fn mark_used(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join(USED), provable_steps::timestamp(SystemTime::now()))
}

/// Remove the generations of `profile` other than the one it points to: each is a root, and
/// an older one would keep an older shell from collection.
pub fn prune_profile(profile: &Path) -> io::Result<()> {
    let (Some(dir), Some(name)) = (profile.parent(), profile.file_name().and_then(|n| n.to_str())) else {
        return Ok(());
    };
    let current = fs::read_link(profile)?;
    let prefix = format!("{name}-");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        let generation = file
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix("-link"))
            .is_some_and(|number| number.chars().all(|c| c.is_ascii_digit()));
        if generation && Path::new(file) != current {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Remove the links in `dir` that start with `prefix` but are not `keep` or one of its
/// numbered siblings (`keep-1`, `keep-2`, …, as `nix build --out-link` names them).
pub fn remove_links_except(dir: &Path, prefix: &str, keep: &str) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some(file) = file.to_str() else { continue };
        let kept = file == keep
            || file
                .strip_prefix(keep)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if file.starts_with(prefix) && !kept {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// A root folder removed because it was not used for [`TTL`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Expired {
    pub root: String,
    pub last_used: String,
}

/// Remove root folders under `cache` last used before `now - ttl`. A folder with no `used`
/// file is left alone: it is not one of provable's.
pub fn expire(cache: &Path, now: SystemTime, ttl: Duration) -> io::Result<Vec<Expired>> {
    let dir = cache.join(ROOTS);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    let mut expired = vec![];
    for entry in entries {
        let root = entry?.path();
        let Ok(modified) = fs::metadata(root.join(USED)).and_then(|m| m.modified()) else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > ttl) {
            let last_used = fs::read_to_string(root.join(USED)).unwrap_or_default();
            fs::remove_dir_all(&root)?;
            expired.push(Expired {
                root: root.display().to_string(),
                last_used,
            });
        }
    }
    Ok(expired)
}

/// Why a shell could not be read with its environment held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevEnvError {
    /// The root folder or its profile could not be made or kept: nothing would hold the
    /// shell from garbage collection, so it is not used.
    Unrooted(String),
    /// Nix could not give the shell's environment.
    Unreadable(String),
}

/// What `nix print-dev-env --json` prints for `shell`, with its whole environment held by
/// the profile [`SHELL_PROFILE`] in the root folder `dir`. There is no unrooted reading: a
/// shell that cannot be held is an error, never a shell used without its root.
pub fn rooted_dev_env(nix: &dyn Nix, shell: &ShellRef, dir: &Path) -> Result<String, DevEnvError> {
    mark_used(dir).map_err(|error| DevEnvError::Unrooted(format!("{}: {error}", dir.display())))?;
    let profile = dir.join(SHELL_PROFILE);
    let json = nix.dev_env(shell, Some(&profile)).map_err(DevEnvError::Unreadable)?;
    prune_profile(&profile).map_err(|error| DevEnvError::Unrooted(format!("{}: {error}", profile.display())))?;
    Ok(json)
}

/// Hold `paths` (store paths, or `<drv>^<outputs>`) by links named `name` in the root folder
/// `dir`, then remove the links an earlier call made under `prefix`.
pub fn hold(nix: &dyn Nix, dir: &Path, prefix: &str, name: &str, paths: &[String]) -> Result<(), String> {
    mark_used(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    nix.add_root(&dir.join(name), paths)?;
    remove_links_except(dir, prefix, name).map_err(|e| format!("{}: {e}", dir.display()))
}
