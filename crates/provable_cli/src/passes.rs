//! Where a state folder keeps this machine's passes: `passes/`.
//!
//! It was `verdicts/` before 2026-12-22. One state folder is used by more than one provable
//! at a time (the one a session was built with, the one a schedule runs, the one a gate
//! builds), so the old name stays as a link to the new: what an older provable stores is
//! found here, what is stored here is found by it, and a record that names a pass by the
//! old name still names it. No step runs again because of the new name.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const BEFORE: &str = "verdicts";
const NOW: &str = "passes";

/// Have the passes in the state folder `state` be in `passes/`, with `verdicts` a link to
/// it. A folder that has them so, or that never had the old one, is left as it is. An older
/// provable that stores a pass in the moment between the move and the link makes the old
/// folder anew: the next call moves what is in it too.
pub fn settle(state: &Path) -> Result<(), String> {
    settled(state).map_err(|error| format!("moving {}/{BEFORE} to {NOW}: {error}", state.display()))
}

fn settled(state: &Path) -> std::io::Result<()> {
    let (before, now) = (state.join(BEFORE), state.join(NOW));
    match fs::symlink_metadata(&before) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::rename(&before, &now) {
        Ok(()) => {}
        // Another run moved it first.
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        // Both are there: what the old one has goes to the new, where a key's first pass stays.
        Err(error) if matches!(error.kind(), ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists) => {
            for entry in fs::read_dir(&before)? {
                let from = entry?.path();
                // A record being written is not yet one.
                let Some(name) = from
                    .file_name()
                    .filter(|_| from.extension().is_some_and(|e| e == "json"))
                else {
                    continue;
                };
                match fs::hard_link(&from, now.join(name)) {
                    Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
                    _ => fs::remove_file(&from)?,
                }
            }
            match fs::remove_dir(&before) {
                // One came meanwhile: the next call moves it.
                Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => return Ok(()),
                removed => removed?,
            }
        }
        Err(error) => return Err(error),
    }
    match std::os::unix::fs::symlink(NOW, &before) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}
