//! Kept folders that make a check's next miss faster and never change its result.
//!
//! A check that declares `cache` variables gets a [`Slot`] under the cache root, split by the
//! check's name, its shell's store path and the checkout it runs from. The slot holds one kept folder per variable and
//! a kept source tree, which [`sync_tree`] brings to the current inputs by writing only what
//! differs, so tools that compare file times rebuild only what changed. A slot is locked
//! while in use.
//!
//! Four rules keep the cache folder predictable, each recorded where it acts:
//! - a slot whose checkout no longer exists is removed ([`evict`], reason `checkout_gone`),
//!   so removing a worktree frees its build folder;
//! - a slot unused for [`SLOT_TTL`] is removed ([`evict`], reason `unused`);
//! - a slot larger than its limit is emptied when next opened, so one long-lived build folder
//!   cannot grow without end ([`Slot::open`], `reset`);
//! - the slots, with the outputs checks hold in the Nix store, are held to a budget: the
//!   least recently used outputs go first, since a warm slot makes them again quickly
//!   (`roots::evict_outputs`), then the least recently used slots ([`evict`], reason
//!   `budget`). By default the budget is the smaller of [`DEFAULT_BUDGET`] and a quarter of
//!   the volume's free space.
//!
//! A slot says its own size: the step that used it measures it once, when its command has
//! ended ([`Slot::measure`]), and the rules read what was written. So a step walks its own
//! folder and no other's, however many slots the machine keeps.

use serde::Serialize;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Where slots are kept, how much they may hold in all, and how much one may hold.
#[derive(Debug, Clone)]
pub struct CacheConfig {
    pub root: PathBuf,
    /// The most the folder may hold; [`default_budget`] when unset.
    pub budget: Option<u64>,
    /// The most one slot may hold before it is emptied when next opened.
    pub slot_limit: u64,
}

/// The most the default budget is: 20 GiB.
pub const DEFAULT_BUDGET: u64 = 20 << 30;
/// 8 GiB.
pub const DEFAULT_SLOT_LIMIT: u64 = 8 << 30;
/// A slot unused this long is removed: 7 days.
pub const SLOT_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The budget when none is given: the smaller of [`DEFAULT_BUDGET`] and a quarter of the free
/// space on the volume holding `root` (or its nearest existing parent).
pub fn default_budget(root: &Path) -> u64 {
    let free = root
        .ancestors()
        .find_map(|dir| rustix::fs::statvfs(dir).ok())
        .map(|s| s.f_bavail.saturating_mul(s.f_frsize))
        .unwrap_or(0);
    DEFAULT_BUDGET.min(free / 4)
}

impl CacheConfig {
    /// The budget in force: the one given, or [`default_budget`].
    pub fn budget(&self) -> u64 {
        self.budget.unwrap_or_else(|| default_budget(&self.root))
    }
}

impl CacheConfig {
    /// `$XDG_CACHE_HOME/provable`, else `$HOME/.cache/provable`, with the default budget.
    pub fn default_root() -> Option<PathBuf> {
        let base = match std::env::var_os("XDG_CACHE_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => PathBuf::from(std::env::var_os("HOME")?).join(".cache"),
        };
        Some(base.join("provable"))
    }
}

const LOCK: &str = "lock";
const USED: &str = "used";
const TREE: &str = "tree";
const CACHES: &str = "cache";
/// The file naming the checkout a slot belongs to.
const CHECKOUT: &str = "checkout";
/// The file holding a slot's size. Measured since the slot's last use, it is the bytes and,
/// after a space, what `used` held then, so any later use puts it out of date, by whichever
/// version of provable. From a use's start until it is measured, it is the bytes alone, as
/// they were before that use.
const BYTES: &str = "bytes";

/// One check's kept folders, locked for as long as this value lives.
#[derive(Debug)]
pub struct Slot {
    pub dir: PathBuf,
    /// The bytes removed on opening, when the slot was over its limit.
    pub reset: Option<u64>,
    /// Its lock, which the command that uses the slot is given too.
    pub lock: provable_steps::held::Held,
}

impl Slot {
    /// The folder of the slot `check` in `shell` (a store path, or none) for the checkout
    /// `flake`: named by the three, so two checkouts, or two projects that give a slot the
    /// same name, never share a build folder.
    pub fn folder(config: &CacheConfig, check: &str, shell: Option<&str>, flake: &Path) -> PathBuf {
        // The store path's hash part names the shell; a shell-less check has its own slot.
        let shell = shell
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('-').next())
            .unwrap_or("no_shell");
        let checkout = provable_records::digest(&flake.display().to_string());
        config.root.join(format!("{check}-{shell}-{checkout}"))
    }

    /// The slot of `check` in `shell` for the checkout `flake` ([`Slot::folder`]), created
    /// if missing. Waits for another holder to let it go, empties it if it holds more than
    /// the limit, then marks it used now and names its checkout, so that it can be removed
    /// when the checkout is.
    pub fn open(config: &CacheConfig, check: &str, shell: Option<&str>, flake: &Path) -> io::Result<Slot> {
        let dir = Slot::folder(config, check, shell, flake);
        fs::create_dir_all(dir.join(CACHES))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK))?;
        lock.lock()?;
        let held = match recorded(&dir) {
            Some((bytes, true)) => bytes,
            _ => size(&dir),
        };
        let reset = if held > config.slot_limit {
            for folder in [CACHES, TREE] {
                match fs::remove_dir_all(dir.join(folder)) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            fs::create_dir_all(dir.join(CACHES))?;
            Some(held)
        } else {
            None
        };
        // Out of date from here, before anything is written to the slot.
        let before = if reset.is_some() { 0 } else { held };
        fs::write(dir.join(BYTES), before.to_string())?;
        fs::write(dir.join(USED), provable_steps::timestamp(SystemTime::now()))?;
        fs::write(dir.join(CHECKOUT), flake.display().to_string())?;
        Ok(Slot {
            dir,
            reset,
            lock: provable_steps::held::Held::new(lock),
        })
    }

    /// Walk the slot and write down its size, which the rules read until its next use: for
    /// when its command has ended.
    pub fn measure(&self) -> io::Result<u64> {
        measure(&self.dir)
    }

    pub fn tree(&self) -> PathBuf {
        self.dir.join(TREE)
    }

    /// The kept folder for the environment variable `name`, created if missing.
    pub fn cache(&self, name: &str) -> io::Result<PathBuf> {
        let dir = self.dir.join(CACHES).join(name);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

/// What [`sync_tree`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Synced {
    pub kept: u64,
    pub written: u64,
    pub removed: u64,
}

/// Make `to` hold exactly what `from` holds, writable by its owner: files whose bytes and
/// mode already match are left alone, with their times; others are written; what `from`
/// does not hold is removed. Symbolic links are copied as links.
pub fn sync_tree(from: &Path, to: &Path) -> io::Result<Synced> {
    let mut synced = Synced::default();
    sync(from, to, &mut synced)?;
    Ok(synced)
}

fn remove(path: &Path, synced: &mut Synced) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    synced.removed += 1;
    Ok(())
}

fn sync(from: &Path, to: &Path, synced: &mut Synced) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    let existing = fs::symlink_metadata(to).ok();
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(from)?;
        if existing.as_ref().is_some_and(|e| e.file_type().is_symlink()) && fs::read_link(to)? == target {
            synced.kept += 1;
            return Ok(());
        }
        if existing.is_some() {
            remove(to, synced)?;
        }
        std::os::unix::fs::symlink(target, to)?;
        synced.written += 1;
    } else if kind.is_dir() {
        match &existing {
            Some(e) if e.is_dir() => {}
            Some(_) => {
                remove(to, synced)?;
                fs::create_dir(to)?;
            }
            None => fs::create_dir(to)?,
        }
        fs::set_permissions(
            to,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o7777 | 0o700),
        )?;
        let mut wanted = std::collections::BTreeSet::new();
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            sync(&entry.path(), &to.join(entry.file_name()), synced)?;
            wanted.insert(entry.file_name());
        }
        for entry in fs::read_dir(to)? {
            let entry = entry?;
            if !wanted.contains(&entry.file_name()) {
                remove(&entry.path(), synced)?;
            }
        }
    } else {
        let mode = meta.permissions().mode() & 0o7777 | 0o600;
        if let Some(e) = &existing
            && e.is_file()
            && e.len() == meta.len()
            && e.permissions().mode() & 0o7777 == mode
            && fs::read(to)? == fs::read(from)?
        {
            synced.kept += 1;
            return Ok(());
        }
        if existing.is_some() {
            remove(to, synced)?;
            synced.removed -= 1;
        }
        fs::copy(from, to)?;
        fs::set_permissions(to, fs::Permissions::from_mode(mode))?;
        // A copy may keep the source's time (macOS clones the file), and a store path's
        // files are all dated 1970: a tool comparing times would take the new bytes for
        // older than what it built from the old ones.
        File::options().write(true).open(to)?.set_modified(SystemTime::now())?;
        synced.written += 1;
    }
    Ok(())
}

/// A slot removed: unused for [`SLOT_TTL`], or to hold the cache root to its budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Eviction {
    pub slot: String,
    pub bytes: u64,
    pub last_used: String,
    /// `checkout_gone`, `unused` or `budget`.
    pub reason: &'static str,
}

/// The bytes every slot under `config.root` holds, counted toward the budget.
pub fn held(config: &CacheConfig) -> u64 {
    let Ok(entries) = fs::read_dir(&config.root) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.join(LOCK).exists())
        .map(|dir| slot_bytes(&dir))
        .sum()
}

/// What the slot `dir` has written of its size, and whether that was measured since its
/// last use.
fn recorded(dir: &Path) -> Option<(u64, bool)> {
    let written = fs::read_to_string(dir.join(BYTES)).ok()?;
    let (bytes, at) = match written.split_once(' ') {
        Some((bytes, at)) => (bytes, Some(at)),
        None => (written.as_str(), None),
    };
    let current = at.is_some() && at == fs::read_to_string(dir.join(USED)).ok().as_deref();
    Some((bytes.parse().ok()?, current))
}

/// Measure the slot `dir`, whose lock the caller holds, and write down what it holds.
fn measure(dir: &Path) -> io::Result<u64> {
    let bytes = size(dir);
    let used = fs::read_to_string(dir.join(USED))?;
    fs::write(dir.join(BYTES), format!("{bytes} {used}"))?;
    Ok(bytes)
}

/// The bytes the slot `dir` holds, from what it says of itself. One in use counts as it was
/// before that use: it cannot be removed, and its own step counts it when it ends. One whose
/// last use ended without measuring it (a killed run) is measured here, once.
fn slot_bytes(dir: &Path) -> u64 {
    let said = recorded(dir);
    if let Some((bytes, true)) = said {
        return bytes;
    }
    let Ok(lock) = File::options().write(true).open(dir.join(LOCK)) else {
        return 0;
    };
    match lock.try_lock() {
        Ok(()) => measure(dir).unwrap_or_else(|_| size(dir)),
        Err(_) => said.map_or(0, |(bytes, _)| bytes),
    }
}

pub fn size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// Remove whole slots under `config.root`: first those whose checkout is gone, then those
/// unused for [`SLOT_TTL`], then the least recently used until what it holds fits the budget. A slot another run holds is never
/// removed, and nor is `keep`. `beside` is what else counts toward the budget: the outputs
/// checks hold in the Nix store.
pub fn evict(config: &CacheConfig, keep: &Path, beside: u64) -> io::Result<Vec<Eviction>> {
    let budget = config.budget();
    let now = SystemTime::now();
    let mut slots = vec![];
    let mut total = beside;
    for entry in fs::read_dir(&config.root)? {
        let dir = entry?.path();
        if !dir.join(LOCK).exists() {
            continue;
        }
        let bytes = slot_bytes(&dir);
        total += bytes;
        let last_used = fs::read_to_string(dir.join(USED)).unwrap_or_default();
        let unused = fs::metadata(dir.join(USED))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > SLOT_TTL);
        // A slot belongs to one checkout; once that folder is gone nothing will use it.
        let gone = fs::read_to_string(dir.join(CHECKOUT)).is_ok_and(|checkout| !Path::new(&checkout).exists());
        slots.push((last_used, dir, bytes, unused, gone));
    }
    slots.sort();
    let mut evicted = vec![];
    // Those of no checkout first, then unused for too long, whatever the size; then oldest
    // first while over budget.
    for pass in ["checkout_gone", "unused", "budget"] {
        for (last_used, dir, bytes, unused, gone) in &slots {
            let wanted = match pass {
                "checkout_gone" => *gone,
                "unused" => *unused,
                _ => total > budget,
            };
            if !wanted || dir == keep || !dir.exists() {
                continue;
            }
            let lock = File::options().write(true).open(dir.join(LOCK))?;
            if lock.try_lock().is_err() {
                continue;
            }
            fs::remove_dir_all(dir)?;
            total -= bytes;
            evicted.push(Eviction {
                slot: dir.display().to_string(),
                bytes: *bytes,
                last_used: last_used.clone(),
                reason: pass,
            });
        }
    }
    Ok(evicted)
}
