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
use provable_steps::held::{Held, since_left};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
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
    let open = |path: &Path| {
        fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
    };
    fs::create_dir_all(&roots).map_err(|e| said(&roots, e))?;
    let lock = {
        // One at a time makes its folder or looks for old ones: a folder just made, whose
        // lock is not yet taken, is not one a run left.
        let making = roots.join("runs.lock");
        let turn = open(&making).map_err(|e| said(&making, e))?;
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
        let lock = open(&dir.join("lock")).map_err(|e| said(&dir, e))?;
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

/// The lock of the checkout `flake`, taken for `run`: `<cache>/locks/run-<flake digest>`,
/// held until the file is dropped. When another run holds it, says so and waits, and gives
/// the seconds waited. The file names its holder (`<run> <pid>`).
pub fn run_lock(cache: &Path, flake: &Path, run: &str) -> io::Result<(fs::File, Option<f64>)> {
    use std::io::{Seek, Write};
    let folder = cache.join("locks");
    fs::create_dir_all(&folder)?;
    let path = folder.join(format!("run-{}", digest(&flake.display().to_string())));
    let mut lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)?;
    let waited = match lock.try_lock() {
        Ok(()) => None,
        Err(fs::TryLockError::Error(error)) => return Err(error),
        Err(fs::TryLockError::WouldBlock) => {
            let holder = fs::read_to_string(&path).unwrap_or_default();
            eprintln!(
                "provable prove: waiting for run {} in this checkout, which holds its checks' outputs",
                holder.trim()
            );
            let started = std::time::Instant::now();
            lock.lock()?;
            Some(started.elapsed().as_secs_f64())
        }
    };
    lock.set_len(0)?;
    lock.rewind()?;
    writeln!(lock, "{run} {}", std::process::id())?;
    Ok((lock, waited))
}

/// The machine held while a step's command runs: shared by every step, so that an exclusive one
/// can hold it alone (`exclusive = true`). Held until dropped; its note goes with it. The
/// command is given what holds it ([`Machine::lent`]), so were this process killed, the
/// machine is held until the command has ended.
#[derive(Debug)]
pub struct Machine {
    pub exclusive: bool,
    /// How long the step waited for it, when it did.
    pub waited: Option<f64>,
    /// The steps it waited for, as each wrote itself: its run, check and checkout.
    pub waited_for: Vec<String>,
    /// Dropped first: the note goes before what it says is held.
    note: Note,
    lock: Held,
    /// An exclusive step holds the gate too, so that no step starts while it waits or runs.
    gate: Option<Held>,
}

impl Machine {
    /// What the step's command is given, so that the machine is held while any of it runs.
    pub fn lent(&self) -> io::Result<Vec<OwnedFd>> {
        let held = [Some(&self.lock), self.gate.as_ref(), self.note.alive.as_ref()];
        held.into_iter().flatten().map(Held::lent).collect()
    }

    /// Leave the machine to the step's command, some of which still runs.
    pub fn leave(mut self) {
        if let Some(alive) = self.note.alive.take() {
            alive.leave();
        }
        self.lock.leave();
        if let Some(gate) = self.gate {
            gate.leave();
        }
    }
}

/// A note a holder writes of itself, for whoever waits to say, removed when it is dropped.
/// The holder keeps the note's file locked for as long as it lives, so a note one that was
/// killed left behind is known for what it is: nobody's ([`notes_in`]). One left to a step's
/// command stays, and is the command's.
#[derive(Debug)]
struct Note {
    path: PathBuf,
    alive: Option<Held>,
}

impl Note {
    /// `holder`'s note in `folder`, which is made. It is there under its name only once it is
    /// locked and written, so that no reader takes it for a dead one's.
    fn write(folder: &Path, holder: &str) -> io::Result<Note> {
        use std::io::Write;
        static NOTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fs::create_dir_all(folder)?;
        let name = format!(
            "{}-{}",
            std::process::id(),
            NOTES.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        );
        let (made, path) = (folder.join(format!(".{name}")), folder.join(name));
        let mut alive = fs::File::create(&made)?;
        alive.lock()?;
        writeln!(alive, "{holder}")?;
        fs::rename(&made, &path)?;
        Ok(Note {
            path,
            alive: Some(Held::new(alive)),
        })
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        if self.alive.is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The notes in `folder` of the holders that live, each as its holder wrote itself, sorted.
/// One whose holder is gone says nothing of now: it is removed, and not given. One that a
/// killed provable left to what it started says so.
pub fn notes_in(folder: &Path) -> Vec<String> {
    let live = |path: PathBuf| -> Option<String> {
        if path.file_name()?.to_str()?.starts_with('.') {
            return None;
        }
        let file = fs::File::open(&path).ok()?;
        match file.try_lock_shared() {
            Ok(()) => {
                let _ = fs::remove_file(&path);
                None
            }
            Err(_) => {
                let said = fs::read_to_string(&path).ok()?;
                // `<process>-<count>`, as `Note::write` names it.
                let process = path.file_name()?.to_str()?.split('-').next()?.parse();
                let left = process.map_or("", since_left);
                Some(format!("{}{left}", said.trim()))
            }
        }
    };
    let mut notes: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| live(entry.ok()?.path()))
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    notes.sort();
    notes
}

/// The folder a holder is of, as its note names it: whole, since who reads it is elsewhere.
pub fn named(folder: &Path) -> String {
    folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf())
        .display()
        .to_string()
}

/// Hold the machine (`<cache>/machine/machine`) for a step: shared, or alone when `exclusive`.
///
/// A step that holds it shared runs beside any other; an exclusive one waits until none holds it,
/// and then none starts until it ends. The gate (`<cache>/machine/gate`) comes first: a
/// shared step passes through it, and an exclusive one holds it while it waits, so that steps
/// starting one after another cannot keep an exclusive one waiting for ever. Each holder writes a
/// note of itself (`<cache>/machine/held/`), removed when it lets go, so that an exclusive step
/// can say what it waited for. Only provable's steps take it: what else runs on the machine, it does not
/// hold back.
///
/// So an exclusive step that waits is certain of its turn, and for as long as it waits nothing
/// else starts: that is what exclusive means, and what it costs. An exclusive check is for when
/// someone asks for its answer (`on.named`), not for a schedule that runs it beside
/// whatever the machine is doing.
pub fn machine(
    cache: &Path,
    exclusive: bool,
    holder: &str,
    interrupted: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Machine, ExclusiveError> {
    let io = |error| ExclusiveError::Io("machine".into(), error);
    let folder = cache.join("machine");
    let notes = folder.join("held");
    fs::create_dir_all(&notes).map_err(io)?;
    let open = |name: &str| {
        fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(folder.join(name))
    };
    // Not `lock`: a folder of the cache with a file of that name is a slot (`cache::held`).
    let (gate, lock) = (open("gate").map_err(io)?, open("machine").map_err(io)?);
    let started = std::time::Instant::now();
    let mut waited_for: Option<Vec<String>> = None;
    let waiting = folder.join("waiting");
    let mut wait = |what: &str| -> Result<(), ExclusiveError> {
        if waited_for.is_none() {
            let holders = notes_in(&notes);
            // Held at the gate, a step waits for the exclusive check that holds it, which waits
            // in turn for the steps that hold the machine: both are said, the exclusive one first.
            let exclusive = match what {
                "an exclusive check" => notes_in(&waiting),
                _ => vec![],
            };
            match exclusive.is_empty() {
                true => eprintln!("provable: waiting for {what}, held by {}", holders.join("; ")),
                false => eprintln!(
                    "provable: waiting for an exclusive check ({}), which waits for {}",
                    exclusive.join("; "),
                    match holders.is_empty() {
                        true => "nothing now".to_owned(),
                        false => holders.join("; "),
                    }
                ),
            }
            waited_for = Some(exclusive.into_iter().chain(holders).collect());
        }
        if interrupted.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err(ExclusiveError::Interrupted("machine".into()));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        Ok(())
    };
    // Through the gate: held, by an exclusive step, for as long as it waits and runs.
    // A step that is not exclusive passes through it shared, so two of them starting at the
    // same moment do not find each other in it: only an exclusive step holds one back, and
    // only then does a step say it waited for one. An exclusive step takes it alone, and
    // may find a step passing through, which is gone in a moment and is not waited for by
    // name.
    let mut passing = 0;
    loop {
        let taken = if exclusive {
            gate.try_lock()
        } else {
            gate.try_lock_shared()
        };
        match taken {
            Ok(()) => break,
            Err(fs::TryLockError::Error(error)) => return Err(io(error)),
            Err(fs::TryLockError::WouldBlock) if exclusive && passing < 40 => {
                passing += 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(fs::TryLockError::WouldBlock) => wait("an exclusive check")?,
        }
    }
    // An exclusive step that holds the gate says so while it waits for the machine, so that a
    // step held at the gate can name it; the note goes when it holds the machine or gives up.
    let waiting_note = exclusive.then(|| Note::write(&waiting, holder).ok()).flatten();
    loop {
        let taken = if exclusive {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        };
        match taken {
            Ok(()) => break,
            Err(fs::TryLockError::Error(error)) => return Err(io(error)),
            Err(fs::TryLockError::WouldBlock) => wait(if exclusive {
                "the machine alone"
            } else {
                "an exclusive check"
            })?,
        }
    }
    drop(waiting_note);
    let gate = if exclusive {
        Some(gate)
    } else {
        let _ = gate.unlock();
        None
    };
    Ok(Machine {
        note: Note::write(&notes, holder).map_err(io)?,
        exclusive,
        waited: waited_for.is_some().then(|| started.elapsed().as_secs_f64()),
        waited_for: waited_for.unwrap_or_default(),
        lock: Held::new(lock),
        gate: gate.map(Held::new),
    })
}

/// The store held by a run of provable's (shared), or by a collection (alone): between a
/// path Nix makes and the root provable gives it, only this keeps a collection from
/// deleting it. Held until dropped; its note goes with it.
#[derive(Debug)]
pub struct Store {
    /// How long it was waited for, in seconds, when a collection held it.
    pub waited: Option<f64>,
    /// Dropped first: the note goes before what it says is held.
    _note: Note,
    _lock: fs::File,
}

/// The folder of the store's lock (`<cache>/machine/store`) and its holders' notes.
fn store_folder(cache: &Path) -> PathBuf {
    cache.join("machine").join("store")
}

/// Open the store's lock under `cache`, ready to take.
fn store_lock(cache: &Path) -> io::Result<fs::File> {
    let folder = store_folder(cache);
    fs::create_dir_all(folder.join("held"))?;
    fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("lock"))
}

/// Write `holder`'s note beside the store's lock, for whoever waits to say.
fn store_note(cache: &Path, holder: &str) -> io::Result<Note> {
    let since = provable_steps::timestamp(SystemTime::now());
    Note::write(&store_folder(cache).join("held"), &format!("{holder}, since {since}"))
}

/// Who holds the store under `cache` now, each as it wrote itself, and since when.
pub fn store_held(cache: &Path) -> Vec<String> {
    notes_in(&store_folder(cache).join("held"))
}

/// Hold the store under `cache` for a run of provable's, shared with every other run. Only
/// a collection holds it alone; while one runs, this waits for it, and says so.
pub fn store(cache: &Path, holder: &str) -> io::Result<Store> {
    let lock = store_lock(cache)?;
    let mut waited = None;
    match lock.try_lock_shared() {
        Ok(()) => {}
        Err(fs::TryLockError::Error(error)) => return Err(error),
        Err(fs::TryLockError::WouldBlock) => {
            let by = match store_held(cache) {
                held if held.is_empty() => "it has not said which it is".to_owned(),
                held => held.join("; "),
            };
            eprintln!("provable: waiting for the store's garbage collection to end ({by})");
            let since = std::time::Instant::now();
            // Asked for again rather than waited for: of several that wait to share a lock,
            // macOS wakes one when it is free, and the next only when that one lets it go,
            // so runs that waited out one collection would then run one after another.
            loop {
                std::thread::sleep(std::time::Duration::from_millis(50));
                match lock.try_lock_shared() {
                    Ok(()) => break,
                    Err(fs::TryLockError::WouldBlock) => {}
                    Err(fs::TryLockError::Error(error)) => return Err(error),
                }
            }
            let seconds = since.elapsed().as_secs_f64();
            eprintln!("provable: the garbage collection ended; waited {seconds:.0}s for it");
            waited = Some(seconds);
        }
    }
    Ok(Store {
        waited,
        _note: store_note(cache, holder)?,
        _lock: lock,
    })
}

/// Hold the store under `cache` alone, for a collection, when no run of provable's holds
/// it; when one does, it is not waited for, and those that hold it are given instead. A
/// collection waits for nobody, so nobody waits behind one that waits.
pub fn collecting(cache: &Path, holder: &str) -> io::Result<Result<Store, Vec<String>>> {
    let lock = store_lock(cache)?;
    match lock.try_lock() {
        Ok(()) => Ok(Ok(Store {
            waited: None,
            _note: store_note(cache, holder)?,
            _lock: lock,
        })),
        Err(fs::TryLockError::Error(error)) => Err(error),
        Err(fs::TryLockError::WouldBlock) => Ok(Err(store_held(cache))),
    }
}

/// The turn to run what a key names: one step at a time runs the command a key is of, among
/// the machine's runs in whichever checkout, so a second that needs the same pass finds the
/// one the first made (docs/design.md, A run's subject). Held until dropped, and its file
/// removed then; one a killed process left is taken by whoever comes next.
#[derive(Debug)]
pub struct KeyTurn {
    /// How long the step waited for it, when another held it.
    pub waited: Option<f64>,
    /// Who held it then, as the holder wrote it.
    pub holder: Option<provable_effect::service::Holder>,
    path: PathBuf,
    _lock: fs::File,
}

impl Drop for KeyTurn {
    fn drop(&mut self) {
        // While it is still held, so that it is this turn's file and no later one's.
        let _ = fs::remove_file(&self.path);
    }
}

/// Take the turn of `key` on the machine (`<cache>/turns/<key>`), for `purpose`. One
/// another step holds is waited for: `waiting` is told, once, who holds it; `interrupted`
/// ends the wait, which gives none.
pub fn key_turn(
    cache: &Path,
    key: &str,
    purpose: &str,
    waiting: &mut dyn FnMut(Option<&provable_effect::service::Holder>),
    interrupted: &std::sync::atomic::AtomicBool,
) -> io::Result<Option<KeyTurn>> {
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    let folder = cache.join("turns");
    fs::create_dir_all(&folder)?;
    let path = folder.join(key);
    let started = std::time::Instant::now();
    let mut waited_for: Option<Option<provable_effect::service::Holder>> = None;
    loop {
        let mut lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        match lock.try_lock() {
            Ok(()) => {
                // The one who held it removes the file as it lets go: a lock on a file that
                // is no longer there is nobody's turn.
                let here = fs::metadata(&path).ok().map(|there| (there.dev(), there.ino()));
                let held = lock.metadata()?;
                if here != Some((held.dev(), held.ino())) {
                    continue;
                }
                let holder = provable_effect::service::Holder {
                    pid: std::process::id(),
                    purpose: purpose.to_owned(),
                    since: provable_steps::timestamp(SystemTime::now()),
                };
                lock.set_len(0)?;
                lock.write_all(&serde_json::to_vec(&holder).expect("plain data"))?;
                return Ok(Some(KeyTurn {
                    waited: waited_for.is_some().then(|| started.elapsed().as_secs_f64()),
                    holder: waited_for.flatten(),
                    path,
                    _lock: lock,
                }));
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Err(fs::TryLockError::WouldBlock) => {
                if waited_for.is_none() {
                    let holder = provable_records::files::json(&path);
                    waiting(holder.as_ref());
                    waited_for = Some(holder);
                }
                if interrupted.load(std::sync::atomic::Ordering::SeqCst) {
                    return Ok(None);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

/// A machine-wide lock a check holds while its command runs.
#[derive(Debug)]
pub struct Exclusive {
    pub name: String,
    /// How long the check waited for it, when another held it.
    pub waited: Option<f64>,
    /// Who held it then, as the holder wrote it: its run, check and checkout.
    pub holder: Option<String>,
    /// Given to the check's command too, so that it is held while any of that runs.
    pub lock: Held,
}

/// Why the locks of a check were not taken.
#[derive(Debug)]
pub enum ExclusiveError {
    /// A name that cannot name a lock.
    Name(String),
    /// The run was interrupted while it waited for the lock of this name.
    Interrupted(String),
    Io(String, io::Error),
}

/// Take the lock of each of `names` (`<cache>/locks/exclusive-<name>`), in sorted order so
/// that two checks naming the same locks cannot each hold one the other waits for, and
/// hold them until they are dropped. A lock another holds is waited for, saying who holds
/// it; `interrupted` ends the wait. `holder` is written to each lock for those who wait, and
/// this process on the line after it.
pub fn exclusive(
    cache: &Path,
    names: &[String],
    holder: &str,
    interrupted: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<Exclusive>, ExclusiveError> {
    use std::io::{Seek, Write};
    let mut names: Vec<&String> = names.iter().collect();
    names.sort();
    names.dedup();
    let plain = |name: &str| {
        !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if let Some(name) = names.iter().find(|name| !plain(name)) {
        return Err(ExclusiveError::Name((*name).clone()));
    }
    let mut held = vec![];
    for name in names {
        let io = |error| ExclusiveError::Io(name.clone(), error);
        let folder = cache.join("locks");
        fs::create_dir_all(&folder).map_err(io)?;
        let path = folder.join(format!("exclusive-{name}"));
        let mut lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(io)?;
        let started = std::time::Instant::now();
        let mut waited_for = None;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::Error(error)) => return Err(io(error)),
                Err(fs::TryLockError::WouldBlock) => {
                    if waited_for.is_none() {
                        let said = fs::read_to_string(&path).unwrap_or_default();
                        let mut lines = said.lines();
                        let other = lines.next().unwrap_or_default();
                        let left = lines.next().and_then(|pid| pid.parse().ok()).map_or("", since_left);
                        let other = format!("{other}{left}");
                        eprintln!("provable: waiting for the lock {name:?}, held by {other}");
                        waited_for = Some(other);
                    }
                    if interrupted.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
                        return Err(ExclusiveError::Interrupted(name.clone()));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        lock.set_len(0).map_err(io)?;
        lock.rewind().map_err(io)?;
        writeln!(lock, "{holder}\n{}", std::process::id()).map_err(io)?;
        held.push(Exclusive {
            name: name.clone(),
            waited: waited_for.is_some().then(|| started.elapsed().as_secs_f64()),
            holder: waited_for,
            lock: Held::new(lock),
        });
    }
    Ok(held)
}
