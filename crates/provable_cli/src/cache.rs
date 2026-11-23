//! Kept folders that make a check's next miss faster and never change its result.
//!
//! A check that declares `cache` variables gets a [`Slot`] under the cache root, split by the
//! check's name and its shell's store path. The slot holds one kept folder per variable and
//! a kept source tree, which [`sync_tree`] brings to the current inputs by writing only what
//! differs, so tools that compare file times rebuild only what changed. A slot is locked
//! while in use; [`evict`] holds the root to a size budget, least recently used first.

use serde::Serialize;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Where slots are kept and how much they may hold in all.
#[derive(Debug, Clone)]
pub struct CacheConfig {
    pub root: PathBuf,
    pub budget: u64,
}

/// 20 GiB.
pub const DEFAULT_BUDGET: u64 = 20 << 30;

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

/// One check's kept folders, locked for as long as this value lives.
#[derive(Debug)]
pub struct Slot {
    pub dir: PathBuf,
    _lock: File,
}

impl Slot {
    /// The slot of `check` in `shell` (a store path, or none), created if missing. Waits for
    /// another holder to let it go, then marks it used now.
    pub fn open(config: &CacheConfig, check: &str, shell: Option<&str>) -> io::Result<Slot> {
        // The store path's hash part names the shell; a shell-less check has its own slot.
        let shell = shell
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('-').next())
            .unwrap_or("no_shell");
        let dir = config.root.join(format!("{check}-{shell}"));
        fs::create_dir_all(dir.join(CACHES))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK))?;
        lock.lock()?;
        fs::write(dir.join(USED), provable_steps::timestamp(SystemTime::now()))?;
        Ok(Slot { dir, _lock: lock })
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

/// A slot removed to hold the cache root to its budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Eviction {
    pub slot: String,
    pub bytes: u64,
    pub last_used: String,
}

fn size(path: &Path) -> u64 {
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

/// Remove whole slots under `config.root`, least recently used first, until what it holds
/// fits the budget. A slot another run holds is never removed, and nor is `keep`.
pub fn evict(config: &CacheConfig, keep: &Path) -> io::Result<Vec<Eviction>> {
    let mut slots = vec![];
    let mut total = 0;
    for entry in fs::read_dir(&config.root)? {
        let dir = entry?.path();
        if !dir.join(LOCK).exists() {
            continue;
        }
        let bytes = size(&dir);
        total += bytes;
        let last_used = fs::read_to_string(dir.join(USED)).unwrap_or_default();
        slots.push((last_used, dir, bytes));
    }
    slots.sort();
    let mut evicted = vec![];
    for (last_used, dir, bytes) in slots {
        if total <= config.budget {
            break;
        }
        if dir == keep {
            continue;
        }
        let lock = File::options().write(true).open(dir.join(LOCK))?;
        if lock.try_lock().is_err() {
            continue;
        }
        fs::remove_dir_all(&dir)?;
        total -= bytes;
        evicted.push(Eviction {
            slot: dir.display().to_string(),
            bytes,
            last_used,
        });
    }
    Ok(evicted)
}
