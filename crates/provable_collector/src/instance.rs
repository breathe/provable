//! One collector at a time, which the collector itself holds to: it takes a lock on a file
//! beside its socket and keeps it for as long as it lives. A second one finds the lock taken
//! and says so. The system lets go of the lock when the process that holds it is gone,
//! however it went, so none is left by a collector that died.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

/// The lock, held until this is dropped.
pub struct Only {
    _held: File,
}

/// Take the lock at `lock`, or say that another collector holds it.
pub fn only(lock: &Path) -> Result<Only, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .map_err(|error| format!("{}: {error}", lock.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Only { _held: file }),
        Err(TryLockError::WouldBlock) => Err(format!("another collector runs: it holds {}", lock.display())),
        Err(TryLockError::Error(error)) => Err(format!("{}: {error}", lock.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_is_refused_while_the_first_lives_and_not_after() {
        let folder = tempfile::tempdir().unwrap();
        let lock = folder.path().join("lock");
        let first = only(&lock).unwrap();
        let refused = only(&lock).err().unwrap();
        assert!(refused.contains("another collector runs"), "{refused}");
        drop(first);
        only(&lock).unwrap();
    }
}
