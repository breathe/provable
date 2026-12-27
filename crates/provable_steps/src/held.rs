//! A lock that a command holds together with the provable that runs it.
//!
//! A process that is killed leaves what it started running. So whatever a command must have
//! to itself (the machine, a named lock, a service's turn) is locked through a file the
//! command has open too: the system frees such a lock only once every process that has the
//! file open has ended, however each of them ends. A second command then never starts
//! beside the first, whoever was killed.
//!
//! That is for when provable cannot say that the command has ended. When it can, dropping a
//! [`Held`] frees the lock at once, whatever else still has the file open: a server the
//! command started and meant to leave running does not keep the machine.

use std::fs::{File, TryLockError};
use std::io::{self, Seek as _, Write as _};
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

/// The lowest number a file lent to a command has. A shell script uses the low ones for its
/// own files (`exec 3> log`), which would close the lock.
const LOWEST: i32 = 64;

/// A lock on an open file, freed when this is dropped.
#[derive(Debug)]
pub struct Held(Option<File>);

impl Held {
    /// `file`, which this process has locked.
    pub fn new(file: File) -> Held {
        Held(Some(file))
    }

    /// The same open file, to give to a process that shares the lock.
    pub fn lent(&self) -> io::Result<OwnedFd> {
        lent(self.0.as_ref().expect("held until it is dropped"))
    }

    /// Leave the lock to the processes it was lent to: it is free once they have ended.
    pub fn leave(mut self) {
        self.0 = None;
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            let _ = file.unlock();
        }
    }
}

/// The file at `path`, made when there is none, to lock and to say in who holds it. What it
/// says already stays until whoever takes the lock says otherwise ([`say`]).
pub fn lock_file(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

/// Whether an attempt at a lock (`try_lock`) took it: no when another holds it, and an error
/// when that could not be asked.
pub fn taken(tried: Result<(), TryLockError>) -> io::Result<bool> {
    match tried {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Have the locked file `lock` say `said`, and nothing it said before.
pub fn say(lock: &mut File, said: impl AsRef<[u8]>) -> io::Result<()> {
    lock.set_len(0)?;
    lock.rewind()?;
    lock.write_all(said.as_ref())
}

/// Another descriptor of the open file `file`, to give to a process.
pub fn lent(file: &impl AsFd) -> io::Result<OwnedFd> {
    Ok(rustix::io::fcntl_dupfd_cloexec(file, LOWEST)?)
}

/// Whether the process `pid` exists (one that may not be signalled still counts).
fn alive(pid: u32) -> bool {
    // A record may name any number: one no process can have names none.
    let Some(pid) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else {
        return false;
    };
    !matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH))
}

/// What to add to the name of a holder whose provable was process `pid`: nothing while that
/// runs, and otherwise why the lock is held all the same.
pub fn since_left(pid: u32) -> &'static str {
    match alive(pid) {
        true => "",
        false => " (its provable has ended, and something it started still runs)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A holder may have written any number.
    #[test]
    fn a_number_no_process_can_have_names_none() {
        assert!(alive(std::process::id()));
        for pid in [0, 1 << 31, u32::MAX] {
            assert!(!alive(pid), "{pid}");
        }
    }

    /// A lock lent to another process is free as soon as its holder says so, though that
    /// process still has the file; left to it, only once it has closed the file.
    #[test]
    fn a_lent_lock_is_freed_by_its_holder_or_by_the_last_to_have_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lock");
        let take = || {
            let file = File::create(&path).unwrap();
            file.try_lock().map(|()| Held::new(file))
        };
        let held = take().unwrap();
        let borrower = held.lent().unwrap();
        assert!(matches!(take(), Err(TryLockError::WouldBlock)));
        drop(held);
        let held = take().unwrap();
        drop(borrower);

        let borrower = held.lent().unwrap();
        held.leave();
        assert!(matches!(take(), Err(TryLockError::WouldBlock)));
        drop(borrower);
        take().unwrap();
    }
}
