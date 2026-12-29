//! Secrets opened for a child to read: each in a private file, for as long as it is used.
//!
//! The tools that need a secret are told a path, and some read it more than once. So an
//! opened secret is a file that only this user can read, in a folder only they can enter,
//! and the folder goes when the value here does. A process that is killed removes nothing.
//! So whoever has a folder holds a lock in it, which ends with the process however that
//! ends, and the next secret opened on the machine first removes the folders nobody holds.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How the name of each folder begins.
const PREFIX: &str = "provable-authority-";
/// The file in a folder that whoever uses it has locked.
const LOCK: &str = "lock";
/// How old a folder is before it can be one that was left: a new one is made before it is
/// locked.
const SETTLED: Duration = Duration::from_secs(60);
/// The same for one with no lock in it, as an earlier provable made them, which may still be
/// running.
const UNLOCKED: Duration = Duration::from_secs(24 * 60 * 60);

/// A secret in a private file; its folder goes when this does.
#[derive(Debug)]
pub struct Opened {
    folder: PathBuf,
    _held: File,
}

/// Two are the same when they are one folder.
impl PartialEq for Opened {
    fn eq(&self, other: &Opened) -> bool {
        self.folder == other.folder
    }
}

impl Eq for Opened {}

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl Opened {
    /// `secret` in a file of a new folder in `within`, whose left folders are removed first.
    pub fn new(within: &Path, secret: &[u8]) -> Result<Opened, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        remove_left(within, SETTLED, UNLOCKED);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = within.join(format!("{PREFIX}{}-{number}", std::process::id()));
        let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
        DirBuilder::new().mode(0o700).create(&folder).map_err(failed)?;
        let made = private(&folder.join(LOCK)).and_then(|held| {
            held.lock()?;
            private(&folder.join("secret"))?.write_all(secret)?;
            Ok(held)
        });
        match made {
            Ok(held) => Ok(Opened { folder, _held: held }),
            Err(error) => {
                let error = failed(error);
                let _ = fs::remove_dir_all(&folder);
                Err(error)
            }
        }
    }

    /// The file that holds the secret.
    pub fn file(&self) -> PathBuf {
        self.folder.join("secret")
    }
}

/// A new file that only this user can read.
fn private(file: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)
}

/// Remove the folders in `within` that a process which has ended left: those nobody has
/// locked that are older than `settled`, and those with no lock older than `unlocked`. One
/// that cannot be removed, another user's for one, is no reason not to open a secret.
fn remove_left(within: &Path, settled: Duration, unlocked: Duration) {
    for entry in fs::read_dir(within).into_iter().flatten().flatten() {
        if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
            continue;
        }
        let folder = entry.path();
        // Of the folder itself: a link of that name is not one of these.
        let Ok(about) = fs::symlink_metadata(&folder) else {
            continue;
        };
        let age = about
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .unwrap_or_default();
        let left = match File::open(folder.join(LOCK)) {
            Ok(lock) => age >= settled && lock.try_lock().is_ok(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound && age >= unlocked,
        };
        if about.is_dir() && left {
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process that was killed while it used a secret leaves it on the disk. The next one
    /// opened removes it, and none that is in use, too new to tell, or not one of these.
    #[test]
    fn a_secret_whose_reader_was_killed_goes_when_the_next_is_opened() {
        let within = tempfile::tempdir().unwrap();
        let used = Opened::new(within.path(), b"in use").unwrap();
        let folder = |name: &str, lock: bool| {
            let folder = within.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("secret"), "left").unwrap();
            if lock {
                fs::write(folder.join(LOCK), "").unwrap();
            }
            folder
        };
        let killed = folder("provable-authority-1-0", true);
        let earlier = folder("provable-authority-2-0", false);
        let other = folder("somebody-elses", true);
        let there = || [&killed, &earlier, &other].map(|folder| folder.exists());

        // All of them are new.
        remove_left(within.path(), SETTLED, UNLOCKED);
        assert_eq!(there(), [true; 3]);
        // Old enough to have been locked, and not for one that never was.
        remove_left(within.path(), Duration::ZERO, UNLOCKED);
        assert_eq!(there(), [false, true, true]);
        remove_left(within.path(), Duration::ZERO, Duration::ZERO);
        assert_eq!(there(), [false, false, true]);
        assert_eq!(fs::read(used.file()).unwrap(), b"in use");

        // As a gate meets them: a day later, by their own age.
        let killed = folder("provable-authority-3-0", true);
        let day = std::time::SystemTime::now() - UNLOCKED;
        File::open(&killed).unwrap().set_modified(day).unwrap();
        let next = Opened::new(within.path(), b"next").unwrap();
        assert!(!killed.exists() && used.file().exists());
        let gone = next.file();
        drop(next);
        assert!(!gone.parent().unwrap().exists());
    }
}
