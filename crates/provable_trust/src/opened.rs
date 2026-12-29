//! Secrets opened for a child to read: each in a private file, for as long as it is used.
//!
//! The tools that need a secret are told a path, and some read it more than once. So an
//! opened secret is a file that only this user can read, in a folder only they can enter,
//! and the folder goes when the value here does. A process that is killed removes nothing.
//! So whoever has a folder holds a lock in it, which ends with the process however that
//! ends, and the next secret opened on the machine first removes the folders nobody holds.
//!
//! On Linux the folder is in memory, or the secret is not opened: what is on a disk can be
//! had from it after it was removed, and a disk need not be encrypted. The system may still
//! move memory to its swap space.

use rustix::fs::{Mode, OFlags};
use rustix::process::geteuid;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How the name of each folder begins.
const PREFIX: &str = "provable-authority-";
/// The file in a folder that whoever uses it has locked.
const LOCK: &str = "lock";
/// The file in a folder that holds the secret.
const SECRET: &str = "secret";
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
            private(&folder.join(SECRET))?.write_all(secret)?;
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
        self.folder.join(SECRET)
    }
}

/// Where secrets are opened on this machine: on Linux the folder in memory that a session
/// has for its user, or with no session the one every program has. The error is that neither
/// is in memory.
#[cfg(target_os = "linux")]
pub fn place() -> Result<PathBuf, String> {
    let session = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    in_memory(session.into_iter().chain([PathBuf::from("/dev/shm")]))
}

/// Where secrets are opened on this machine: the user's own folder for temporary files.
#[cfg(not(target_os = "linux"))]
pub fn place() -> Result<PathBuf, String> {
    Ok(std::env::temp_dir())
}

/// The first of `places` that is a folder of a file system the kernel keeps in memory.
#[cfg(target_os = "linux")]
fn in_memory(places: impl IntoIterator<Item = PathBuf>) -> Result<PathBuf, String> {
    // `TMPFS_MAGIC` and `RAMFS_MAGIC` of `<linux/magic.h>`.
    const KEPT_IN_MEMORY: [u64; 2] = [0x0102_1994, 0x8584_58f6];
    let kept = |place: &PathBuf| {
        let system = rustix::fs::statfs(place)
            .ok()
            .and_then(|on| u64::try_from(on.f_type).ok());
        place.is_absolute() && place.is_dir() && system.is_some_and(|system| KEPT_IN_MEMORY.contains(&system))
    };
    places.into_iter().find(kept).ok_or_else(|| {
        "a secret is opened only in memory, and neither XDG_RUNTIME_DIR nor /dev/shm is a folder there (tmpfs)".into()
    })
}

/// A new file that only this user can read.
fn private(file: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)
}

/// Remove the folders in `within` that a process which has ended left: those nobody has
/// locked that are older than `settled`, and those with no lock older than `unlocked`. One
/// that cannot be removed is no reason not to open a secret.
fn remove_left(within: &Path, settled: Duration, unlocked: Duration) {
    for entry in fs::read_dir(within).into_iter().flatten().flatten() {
        let folder = entry.path();
        if !is_name(&entry.file_name().to_string_lossy()) || !is_ours(&folder) {
            continue;
        }
        let age = fs::symlink_metadata(&folder)
            .and_then(|about| about.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .unwrap_or_default();
        // Held until the folder is gone.
        let lock = folder.join(LOCK);
        let _held = match fs::symlink_metadata(&lock) {
            Ok(_) if age >= settled => match unfollowed(&lock) {
                Ok(held) if held.try_lock().is_ok() => Some(held),
                _ => continue,
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && age >= unlocked => None,
            _ => continue,
        };
        // By name, and then the folder only if it is empty: nothing else in it is ever removed.
        for name in [SECRET, LOCK] {
            let _ = fs::remove_file(folder.join(name));
        }
        let _ = fs::remove_dir(&folder);
    }
}

/// Whether `name` is one that [`Opened::new`] gives a folder: two numbers after the prefix.
fn is_name(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(process, count)| number(process) && number(count))
}

/// Whether `folder` is a folder of this user's, and no link to one, that holds nothing but
/// the regular files [`Opened::new`] makes.
fn is_ours(folder: &Path) -> bool {
    let its_own = |about: &fs::Metadata| about.uid() == geteuid().as_raw();
    if !fs::symlink_metadata(folder).is_ok_and(|about| about.is_dir() && its_own(&about)) {
        return false;
    }
    let Ok(mut entries) = fs::read_dir(folder) else {
        return false;
    };
    entries.all(|entry| {
        entry.is_ok_and(|entry| {
            let name = entry.file_name();
            (name == SECRET || name == LOCK) && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
    })
}

/// `file` opened as it is: a link is refused, and nothing is waited for if it has been made
/// a pipe since it was looked at.
fn unfollowed(file: &Path) -> std::io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(File::from(rustix::fs::open(file, flags, Mode::empty())?))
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

    /// Whatever is named nearly as one of these, or holds anything one of these does not, is
    /// somebody's: it is left whole, however old it is.
    #[test]
    fn a_folder_that_is_not_exactly_an_opened_secrets_is_left_whole() {
        let within = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let folder = within.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("secret"), "kept").unwrap();
            folder
        };
        let names = ["backup", "1", "1-", "-1", "1-0-old", "1-0.bak", "a-0", "1-b"];
        let mut kept: Vec<PathBuf> = names.iter().map(|name| folder(&format!("{PREFIX}{name}"))).collect();
        let more = folder("provable-authority-1-1");
        fs::write(more.join("notes"), "kept").unwrap();
        let deeper = folder("provable-authority-1-2");
        fs::create_dir(deeper.join(LOCK)).unwrap();
        let linked = folder("provable-authority-1-3");
        std::os::unix::fs::symlink(more.join("notes"), linked.join(LOCK)).unwrap();
        kept.extend([more.clone(), deeper, linked]);
        let link = within.path().join("provable-authority-1-5");
        std::os::unix::fs::symlink(&kept[0], &link).unwrap();
        let file = within.path().join("provable-authority-1-6");
        fs::write(&file, "kept").unwrap();

        remove_left(within.path(), Duration::ZERO, Duration::ZERO);
        for folder in &kept {
            assert_eq!(
                fs::read(folder.join("secret")).unwrap(),
                b"kept",
                "{}",
                folder.display()
            );
        }
        assert_eq!(fs::read(more.join("notes")).unwrap(), b"kept");
        assert!(fs::symlink_metadata(link).is_ok() && file.exists());
    }

    /// A pipe that nobody writes to is where a lock would be: opening it to read would wait
    /// for ever, and no secret would be opened on the machine again.
    #[test]
    fn a_pipe_in_place_of_a_lock_is_waited_for_by_nobody() {
        let within = tempfile::tempdir().unwrap();
        let folder = within.path().join("provable-authority-1-0");
        fs::create_dir(&folder).unwrap();
        let made = std::process::Command::new("mkfifo").arg(folder.join(LOCK)).status();
        assert!(made.unwrap().success());
        let (say, said) = std::sync::mpsc::channel();
        let place = within.path().to_owned();
        std::thread::spawn(move || {
            remove_left(&place, Duration::ZERO, Duration::ZERO);
            say.send(()).unwrap();
        });
        said.recv_timeout(Duration::from_secs(20))
            .expect("it looked and went on");
        assert!(folder.join(LOCK).exists());
    }

    /// A secret is opened in memory or not at all: the first place that is there is taken, and
    /// a folder on a disk, one that is not there or a relative one is none, whatever the
    /// session says of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_secret_is_opened_in_memory_or_not_at_all() {
        let shared = PathBuf::from("/dev/shm");
        // This program's own folder is in a store or a checkout, and those are on a disk.
        let program = std::env::current_exe().unwrap();
        let disk = program.parent().unwrap().to_path_buf();
        let nowhere = PathBuf::from("/nowhere/at/all");
        let relative = PathBuf::from("../../../../../../../../dev/shm");
        let not = [disk, nowhere, relative, PathBuf::from("/dev/null"), PathBuf::new()];
        for place in &not {
            assert!(in_memory([place.clone()]).is_err(), "{}", place.display());
        }
        assert!(in_memory(not.clone()).unwrap_err().contains("only in memory"));
        assert_eq!(in_memory(not.into_iter().chain([shared.clone()])), Ok(shared.clone()));

        // As a run opens one.
        let opened = Opened::new(&place().unwrap(), b"a secret").unwrap();
        let on = rustix::fs::statfs(opened.file().as_path()).unwrap();
        assert_eq!(on.f_type, rustix::fs::statfs(&shared).unwrap().f_type);
    }
}
