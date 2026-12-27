//! Nix garbage-collection roots for what provable needs to keep: a development shell's whole
//! environment, a check's shell, a check's latest outputs, and the newest lock's outputs.
//! provable holds roots and leaves collection to Nix, with one exception: outputs a check
//! made, which only provable added to the store, are deleted when the check's root lets
//! them go, since a build can leave a large set of them with every edit.
//!
//! Each root is a folder under `<cache>/roots/`: `used` (its last use), and the links Nix
//! registers as indirect roots. A shell root is a Nix profile, `shell`, whose older
//! generations are removed when a newer one is made. [`expire`] removes root folders unused
//! for their time to live ([`TTL`]; [`OUTPUTS_TTL`] for a check's outputs, [`COMMAND_TTL`] for
//! a `provable` that sessions name), so Nix may collect what they held.

use crate::nix::Nix;
use provable_judgement::declared::ShellRef;
use provable_records::digest;
use provable_steps::held::lock_file;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a root is kept after its last use: 30 days.
pub const TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long a check's latest outputs are kept after their last use: 7 days. Shorter than
/// [`TTL`]: they can be large, and the check that made them can make them again.
pub const OUTPUTS_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long a `provable` that sessions name is kept after a session last called it: 7 days.
/// Shorter than [`TTL`]: each version a session started with is another one.
pub const COMMAND_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const ROOTS: &str = "roots";
const USED: &str = "used";
/// What starts the name of a root folder that holds a pass's outputs.
const OUTPUTS_PREFIX: &str = "outputs-";
/// The link, in such a folder, that Nix registers as the root.
const OUTPUTS_LINK: &str = "outputs";
/// What starts the name of a root folder that holds a `provable` sessions name.
const COMMAND_PREFIX: &str = "provable-";
/// What starts the name of a root folder that holds a channel's offers.
const CHANNEL_PREFIX: &str = "channel-";
/// The file, in such a folder, that holds the size of those outputs in bytes.
const BYTES: &str = "bytes";
/// The profile a shell root holds, as `nix print-dev-env --profile` makes it.
pub const SHELL_PROFILE: &str = "shell";

/// The root folder of the shell at `attribute` of `flake`: one per project and shell.
pub fn shell_root(cache: &Path, flake: &Path, attribute: &str) -> PathBuf {
    cache
        .join(ROOTS)
        .join(format!("shell-{}", digest(&format!("{}#{attribute}", flake.display()))))
}

/// The root folder of `check` of `flake`: its shell.
pub fn check_root(cache: &Path, flake: &Path, check: &str) -> PathBuf {
    cache
        .join(ROOTS)
        .join(format!("check-{check}-{}", digest(&flake.display().to_string())))
}

/// The root folder of the outputs of `check` of `flake`: one per check, holding the outputs
/// it last made or reused, so a check keeps one set of outputs and not one for every pass.
pub fn outputs_root(cache: &Path, flake: &Path, check: &str) -> PathBuf {
    cache.join(ROOTS).join(format!(
        "{OUTPUTS_PREFIX}{check}-{}",
        digest(&flake.display().to_string())
    ))
}

/// The root folder of the `provable` at the store path `held`: one for each that a session's
/// lines name, whichever project the session is in.
pub fn command_root(cache: &Path, held: &str) -> PathBuf {
    cache.join(ROOTS).join(format!("{COMMAND_PREFIX}{}", digest(held)))
}

/// How long the root folder named `folder` is kept after its last use.
fn ttl(folder: &str) -> Duration {
    if folder.starts_with(OUTPUTS_PREFIX) {
        OUTPUTS_TTL
    } else if folder.starts_with(COMMAND_PREFIX) {
        COMMAND_TTL
    } else {
        TTL
    }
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

/// Remove the generations of `profile` other than the one it points to and those named in
/// `keep` (file names beside the profile): each is a root, and one nothing uses would keep
/// an older shell from collection.
pub fn prune_profile(profile: &Path, keep: &[String]) -> io::Result<()> {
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
        if generation && Path::new(file) != current && !keep.iter().any(|kept| kept == file) {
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

/// A root folder removed because it was not used for its time to live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Expired {
    pub root: String,
    pub last_used: String,
    /// The time to live it outlasted, in days.
    pub unused_days: u64,
    /// The outputs it held, let go with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<Released>,
    /// The offers a channel's root held, let go with it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Released>,
}

/// Outputs a root let go, and whether the store still has them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Released {
    pub path: String,
    /// Whether they were deleted from the store; not when another root still holds them.
    pub deleted: bool,
    /// Why Nix could not be asked to delete them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A line of [`RELEASED`]: a store path let go (`path`), or a root folder (`root`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub at: String,
    /// The process that let it go, and its command.
    pub pid: u32,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub why: String,
    /// For a path: whether the store deleted it, and why not when that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Release {
    /// One made now, by this process.
    fn now(why: &str) -> Release {
        Release {
            at: provable_steps::timestamp(SystemTime::now()),
            pid: std::process::id(),
            command: std::env::args().collect::<Vec<_>>().join(" "),
            why: why.to_owned(),
            ..Release::default()
        }
    }
}

/// The file, in the roots folder, of every release: what a store path that vanished was
/// let go by, and when.
const RELEASED: &str = "released.jsonl";
/// The most [`RELEASED`] holds: past it, its older half is cut.
const RELEASED_LIMIT: u64 = 1 << 20;

/// Delete `path`, outputs no root of provable's holds any longer, from the store, and say
/// so in `roots` (the roots folder): when, by which process, why, and whether the store
/// deleted it.
pub(crate) fn release(nix: &dyn Nix, roots: &Path, path: &Path, why: &str) -> Released {
    let path = path.display().to_string();
    let (deleted, error) = match nix.delete(&path) {
        Ok(deleted) => (deleted, None),
        Err(error) => (false, Some(error)),
    };
    let line = Release {
        path: Some(path.clone()),
        deleted: Some(deleted),
        error: error.clone(),
        ..Release::now(why)
    };
    // What is said of a release is evidence, never a reason the release fails.
    let _ = note(&roots.join(RELEASED), &line, RELEASED_LIMIT);
    Released { path, deleted, error }
}

/// Add `line` to `file` under its lock, first cutting its older half when it is over
/// `limit` bytes: the release log ([`RELEASED_LIMIT`]), and the collections' log.
pub(crate) fn note(file: &Path, line: &impl Serialize, limit: u64) -> io::Result<()> {
    use std::io::{Seek, Write};
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut notes = fs::File::options().create(true).append(true).read(true).open(file)?;
    notes.lock()?;
    if notes.metadata()?.len() > limit {
        let text = fs::read_to_string(file)?;
        let half = text.len() / 2;
        let kept = text[half..].split_once('\n').map_or("", |(_, rest)| rest).to_owned();
        notes.set_len(0)?;
        notes.rewind()?;
        notes.write_all(kept.as_bytes())?;
    }
    writeln!(notes, "{}", serde_json::to_string(line)?)
}

/// The lines of `file`, a log that [`note`] writes, oldest first.
pub(crate) fn noted<T: serde::de::DeserializeOwned>(file: &Path) -> Vec<T> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Every release the roots folder under `cache` recorded, oldest first.
pub fn releases(cache: &Path) -> Vec<Release> {
    noted(&cache.join(ROOTS).join(RELEASED))
}

/// What the roots folder under `cache` says let go of `path`: each release of it, oldest first.
pub fn releases_of(cache: &Path, path: &str) -> Vec<Release> {
    releases(cache)
        .into_iter()
        .filter(|release| release.path.as_deref() == Some(path))
        .collect()
}

/// Remove root folders under `cache` unused at `now` for their time to live: [`OUTPUTS_TTL`]
/// for a check's outputs, which are then deleted from the store, [`COMMAND_TTL`] for a
/// `provable` that sessions name, [`TTL`] for the rest. A folder with no `used` file is left
/// alone: it is not one of provable's.
pub fn expire(nix: &dyn Nix, cache: &Path, now: SystemTime) -> io::Result<Vec<Expired>> {
    let dir = cache.join(ROOTS);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    // In name order, so what a step records does not depend on how the folder lists.
    let mut roots = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    roots.sort();
    let mut expired = vec![];
    for root in roots {
        let Ok(modified) = fs::metadata(root.join(USED)).and_then(|m| m.modified()) else {
            continue;
        };
        let name = root.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let ttl = ttl(&name);
        if now.duration_since(modified).is_ok_and(|age| age > ttl) {
            let last_used = fs::read_to_string(root.join(USED)).unwrap_or_default();
            let held = name
                .starts_with(OUTPUTS_PREFIX)
                .then(|| fs::read_link(root.join(OUTPUTS_LINK)).ok())
                .flatten();
            // A channel's root holds offers: checks' outputs and build entries' outputs.
            let mut offered = vec![];
            if name.starts_with(CHANNEL_PREFIX) {
                for entry in fs::read_dir(&root)? {
                    if let Ok(path) = fs::read_link(entry?.path()) {
                        offered.push(path);
                    }
                }
                offered.sort();
                offered.dedup();
            }
            fs::remove_dir_all(&root)?;
            // And the shader cache a check that declares a graphics processor kept for it.
            if let Some((_, folder)) = crate::confine::shader_cache(&root) {
                let _ = fs::remove_dir_all(folder);
            }
            // The folder's release, said as a path's is: what it held is the store's to
            // collect now, so a collection is due.
            let line = Release {
                root: Some(root.display().to_string()),
                ..Release::now("expired")
            };
            let _ = note(&dir.join(RELEASED), &line, RELEASED_LIMIT);
            expired.push(Expired {
                root: root.display().to_string(),
                last_used,
                unused_days: ttl.as_secs() / (24 * 60 * 60),
                released: held.map(|path| release(nix, &dir, &path, "expired")),
                offers: offered.iter().map(|path| release(nix, &dir, path, "expired")).collect(),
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
/// the profile [`SHELL_PROFILE`] in the root folder `dir`. The profile's other generations
/// go, but for those named in `keep`. There is no unrooted reading: a shell that cannot be
/// held is an error, never a shell used without its root.
pub fn rooted_dev_env(nix: &dyn Nix, shell: &ShellRef, dir: &Path, keep: &[String]) -> Result<String, DevEnvError> {
    mark_used(dir).map_err(|error| DevEnvError::Unrooted(format!("{}: {error}", dir.display())))?;
    let profile = dir.join(SHELL_PROFILE);
    let json = nix.dev_env(shell, Some(&profile)).map_err(DevEnvError::Unreadable)?;
    prune_profile(&profile, keep).map_err(|error| DevEnvError::Unrooted(format!("{}: {error}", profile.display())))?;
    Ok(json)
}

/// Hold `paths` (store paths, or `<drv>^<outputs>`) by links named `name` in the root folder
/// `dir`, then remove the links an earlier call made under `prefix`.
pub fn hold(nix: &dyn Nix, dir: &Path, prefix: &str, name: &str, paths: &[String]) -> Result<(), String> {
    mark_used(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    nix.add_root(&dir.join(name), paths)?;
    remove_links_except(dir, prefix, name).map_err(|e| format!("{}: {e}", dir.display()))
}

/// What starts the name of the root folder of one run: what it reads, while it runs.
const RUN_PREFIX: &str = "run-";

/// What a run reads, held from its evaluation to its end: the store paths its checks take
/// as their `inputs`, which nothing else holds and any collection but provable's own could
/// take. The folder goes when this is dropped, and a run that was killed left its lock
/// free, by which the next run finds the folder and removes it.
#[derive(Debug)]
pub struct RunRoot {
    dir: PathBuf,
    _lock: fs::File,
}

impl Drop for RunRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Hold `paths` for `run`, and remove what runs that are over left (see [`RunRoot`]).
pub fn hold_run(nix: &dyn Nix, cache: &Path, run: &str, paths: &[String]) -> Result<RunRoot, String> {
    let roots = cache.join(ROOTS);
    let dir = roots.join(format!("{RUN_PREFIX}{run}"));
    let said = |at: &Path, error: io::Error| format!("{}: {error}", at.display());
    fs::create_dir_all(&roots).map_err(|e| said(&roots, e))?;
    let lock = {
        // One at a time makes its folder or looks for old ones: a folder just made, whose
        // lock is not yet taken, is not one a run left.
        let making = roots.join("runs.lock");
        let turn = lock_file(&making).map_err(|e| said(&making, e))?;
        turn.lock().map_err(|e| said(&making, e))?;
        for entry in fs::read_dir(&roots).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with(RUN_PREFIX) {
                continue;
            }
            let over = match fs::File::open(entry.path().join("lock")) {
                Ok(lock) => lock.try_lock().is_ok(),
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            };
            if over {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        fs::create_dir_all(&dir).map_err(|e| said(&dir, e))?;
        let lock = lock_file(&dir.join("lock")).map_err(|e| said(&dir, e))?;
        lock.lock().map_err(|e| said(&dir, e))?;
        lock
    };
    let root = RunRoot { dir, _lock: lock };
    if !paths.is_empty() {
        hold(nix, &root.dir, "reads", "reads", paths)?;
    }
    Ok(root)
}

/// Why a check's outputs are not held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputsError {
    /// The store no longer has them: they were released and collected. Only the check can
    /// make them again.
    Gone,
    /// They are in the store, and the root that would keep them there could not be made.
    Unrooted(String),
}

/// Hold `path`, a check's outputs, by the link `outputs` in the root folder `dir`, and mark
/// the folder used now. A link already there to the same path is the root Nix registered
/// when it was made, so Nix is not asked again. Other outputs the link held are let go and
/// deleted from the store, and returned: the root holds the check's latest outputs only.
pub fn hold_outputs(nix: &dyn Nix, dir: &Path, path: &str) -> Result<Option<Released>, OutputsError> {
    let link = dir.join(OUTPUTS_LINK);
    let in_store = || fs::symlink_metadata(path).is_ok();
    // Asked first, so that outputs that are gone leave no root folder behind.
    if !in_store() {
        return Err(OutputsError::Gone);
    }
    let earlier = fs::read_link(&link).ok();
    if earlier.as_deref() == Some(Path::new(path)) && in_store() {
        return mark_used(dir)
            .map(|()| None)
            .map_err(|error| OutputsError::Unrooted(format!("{}: {error}", dir.display())));
    }
    hold(nix, dir, OUTPUTS_LINK, OUTPUTS_LINK, &[path.to_owned()]).map_err(|error| {
        if in_store() {
            OutputsError::Unrooted(error)
        } else {
            OutputsError::Gone
        }
    })?;
    // Their size, counted toward the cache budget without reading the store again.
    fs::write(dir.join(BYTES), crate::cache::size(Path::new(path)).to_string())
        .map_err(|error| OutputsError::Unrooted(format!("{}: {error}", dir.display())))?;
    Ok(earlier
        .filter(|earlier| earlier != Path::new(path))
        .map(|earlier| release(nix, dir.parent().unwrap_or(dir), &earlier, "replaced")))
}

/// The root folders under `cache` that hold a check's outputs, least recently used first:
/// each one's last use, its folder and the bytes it holds.
fn held_outputs(cache: &Path) -> Vec<(String, PathBuf, u64)> {
    let Ok(entries) = fs::read_dir(cache.join(ROOTS)) else {
        return vec![];
    };
    let mut held: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|root| {
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(OUTPUTS_PREFIX))
        })
        .filter_map(|root| {
            let bytes = fs::read_to_string(root.join(BYTES)).ok()?.trim().parse().ok()?;
            Some((fs::read_to_string(root.join(USED)).unwrap_or_default(), root, bytes))
        })
        .collect();
    held.sort();
    held
}

/// The bytes of all the outputs held under `cache`, which count toward the cache budget.
pub fn outputs_bytes(cache: &Path) -> u64 {
    held_outputs(cache).iter().map(|(_, _, bytes)| bytes).sum()
}

/// Outputs let go to hold the cache to its budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EvictedOutputs {
    pub root: String,
    pub last_used: String,
    pub bytes: u64,
    pub released: Released,
}

/// Let go of the least recently used outputs under `cache`, and delete them from the
/// store, until `over` bytes are freed or none but `keep`'s are left. The outputs of
/// another checkout in which a run is going on (its run lock is held, [`run_lock`]) are
/// left: that run made them, or reused them, to read them, and a step of it would find them
/// gone (time to explain, case 38). They go once that run has ended. Those of `keep`'s own
/// checkout are this run's to let go, as before.
pub fn evict_outputs(nix: &dyn Nix, cache: &Path, keep: &Path, over: u64) -> io::Result<Vec<EvictedOutputs>> {
    // A root folder's checkout: the digest its name ends with.
    let checkout = |root: &Path| -> String {
        root.file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.rsplit('-').next())
            .unwrap_or_default()
            .to_owned()
    };
    let own = checkout(keep);
    let (mut freed, mut evicted) = (0, vec![]);
    for (last_used, root, bytes) in held_outputs(cache) {
        if freed >= over {
            break;
        }
        if root == keep {
            continue;
        }
        // Another checkout's run lock, held here while its outputs go: none there, no run
        // has been; held by another, a run is going on.
        let digest = checkout(&root);
        let _unused = match (digest != own)
            .then(|| fs::File::open(cache.join("locks").join(format!("run-{digest}"))).ok())
            .flatten()
        {
            Some(lock) => match lock.try_lock() {
                Ok(()) => Some(lock),
                Err(_) => continue,
            },
            None => None,
        };
        let Ok(path) = fs::read_link(root.join(OUTPUTS_LINK)) else {
            continue;
        };
        fs::remove_dir_all(&root)?;
        freed += bytes;
        evicted.push(EvictedOutputs {
            root: root.display().to_string(),
            last_used,
            bytes,
            released: release(nix, &cache.join(ROOTS), &path, "evicted"),
        });
    }
    Ok(evicted)
}
