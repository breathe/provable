//! A failed check's scratch folder, kept so the failure can be looked at, and bounded: one
//! per check and flake. The folder is named in a small file under `<cache>/scratch/`; the
//! check's next step removes it, whatever that step comes to, and one whose check has not
//! run for [`TTL`] is removed by any check's step. A passing check keeps none. `provable
//! run` keeps the one it made, by the same rule: its next run of that check removes it.

use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a failed check's scratch folder is kept when the check does not run again: 7 days.
pub const TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const SCRATCH: &str = "scratch";
/// The system's temporary folder, with its symbolic links resolved: a sandbox compares
/// resolved paths, and a tool that sets aside a temporary folder by its unresolved name (Nix
/// leaves `/var/folders/...` for `/tmp` on macOS) keeps to the one it is given.
pub fn temporary() -> PathBuf {
    let folder = std::env::temp_dir();
    folder.canonicalize().unwrap_or(folder)
}

/// What starts the name of the folder, under the temporary folder, that holds a run's
/// scratch folders. Only a folder inside one of these is ever removed.
pub const RUN_PREFIX: &str = "provable-";

/// The folder that holds the scratch folders of `run`.
pub fn run_folder(run: &str) -> PathBuf {
    temporary().join(format!("{RUN_PREFIX}{run}"))
}

/// The scratch folder of the step `step` of `run`.
pub fn step_folder(run: &str, step: &str) -> PathBuf {
    run_folder(run).join(step)
}

/// A run's folder while the run lasts. A file of the run's own is in it, so it is never
/// empty: whoever removes a scratch folder tries the run's folder after it (`forget`), and
/// one removed between two steps, or as a step makes its folder there, is one the step
/// cannot use. Once dropped, it is gone unless a step's scratch folder is kept in it.
pub struct RunFolder(PathBuf);

/// The file that keeps it. No check has its name, which would not start with a dot.
const HELD: &str = ".run";

impl RunFolder {
    pub fn hold(run: &str) -> io::Result<RunFolder> {
        let folder = run_folder(run);
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(HELD), "")?;
        Ok(RunFolder(folder))
    }
}

impl Drop for RunFolder {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join(HELD));
        let _ = fs::remove_dir(&self.0);
    }
}

/// The file naming the kept scratch folder of `check` of `flake`.
pub fn kept(cache: &Path, flake: &Path, check: &str) -> PathBuf {
    cache.join(SCRATCH).join(format!(
        "{check}-{}",
        provable_records::digest(&flake.display().to_string())
    ))
}

/// The file naming the scratch folder `provable run` last kept for `check` of `flake`. A
/// check's name holds no `+`, so it is no check's own file.
pub fn kept_by_run(cache: &Path, flake: &Path, check: &str) -> PathBuf {
    kept(cache, flake, &format!("{check}+run"))
}

/// Record that `scratch` is kept, in the file `kept`.
pub fn remember(kept: &Path, scratch: &Path) -> io::Result<()> {
    fs::create_dir_all(kept.parent().expect("a file in the scratch folder"))?;
    fs::write(kept, scratch.display().to_string())
}

/// Remove the scratch folder the file `kept` names, and the file. The folder removed, if
/// there was one. A name that is not a folder inside a run's folder is not touched.
pub fn forget(kept: &Path) -> io::Result<Option<String>> {
    let named = match fs::read_to_string(kept) {
        Ok(named) => named,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let scratch = Path::new(&named);
    let run = scratch.parent().filter(|run| {
        run.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(RUN_PREFIX))
    });
    let mut removed = None;
    if let Some(run) = run {
        match fs::remove_dir_all(scratch) {
            Ok(()) => removed = Some(named.clone()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // The run's folder, once no check's scratch folder is left in it.
        let _ = fs::remove_dir(run);
    }
    fs::remove_file(kept)?;
    Ok(removed)
}

/// A scratch folder removed because its check did not run again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Expired {
    pub scratch: String,
    /// The time to live it outlasted, in days.
    pub unused_days: u64,
}

/// Remove the kept scratch folders under `cache` whose checks have not run for [`TTL`] at
/// `now`.
pub fn expire(cache: &Path, now: SystemTime) -> io::Result<Vec<Expired>> {
    let entries = match fs::read_dir(cache.join(SCRATCH)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    // In name order, so what a step records does not depend on how the folder lists.
    let mut files = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    files.sort();
    let mut expired = vec![];
    for kept in files {
        let old = fs::metadata(&kept)
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age > TTL));
        if old && let Some(scratch) = forget(&kept)? {
            expired.push(Expired {
                scratch,
                unused_days: TTL.as_secs() / (24 * 60 * 60),
            });
        }
    }
    Ok(expired)
}
