//! The admissions a state folder holds: what each gate here answered of a commit
//! (`admissions/<target>/<commit>/<run>.json`).

use provable_judgement::Admission;
use provable_records::{Error, files};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn folder(state: &Path, target: &str, commit: &str) -> PathBuf {
    state.join("admissions").join(target).join(commit)
}

/// Whether a gate here has answered of `commit` for `target`.
pub fn any(state: &Path, target: &str, commit: &str) -> bool {
    folder(state, target, commit).is_dir()
}

/// The admissions of `commit` for `target`, oldest first, each by its record's name; or why
/// one cannot be read.
pub fn read(state: &Path, target: &str, commit: &str) -> Vec<(String, Result<Admission, Error>)> {
    let folder = folder(state, target, commit);
    files::names(&folder)
        .into_iter()
        .filter_map(|file| {
            let read = files::read(&folder.join(&file)).transpose()?;
            Some((format!("admissions/{target}/{commit}/{file}"), read))
        })
        .collect()
}

/// Those that can be read.
pub fn of(state: &Path, target: &str, commit: &str) -> Vec<(String, Admission)> {
    let all = read(state, target, commit).into_iter();
    all.filter_map(|(name, read)| Some((name, read.ok()?))).collect()
}

/// The newest that admitted it.
pub fn newest_admitted(state: &Path, target: &str, commit: &str) -> Option<(String, Admission)> {
    let mut all = of(state, target, commit).into_iter();
    all.rfind(|(_, admission)| admission.admitted)
}

/// The targets a gate here has answered for, by name.
pub fn targets(state: &Path) -> Vec<String> {
    files::names(&state.join("admissions"))
}

/// How many of a target's commits are looked at for one that was admitted.
const COMMITS: usize = 20;

/// The newest admission that admitted any commit for `target`: the commits' folders are read
/// newest first, by when each last changed.
pub fn newest_of(state: &Path, target: &str) -> Option<Admission> {
    let commits = std::fs::read_dir(state.join("admissions").join(target)).ok()?;
    let mut commits: Vec<(SystemTime, String)> = commits
        .flatten()
        .filter_map(|commit| {
            let changed = commit.metadata().ok()?.modified().ok()?;
            Some((changed, commit.file_name().into_string().ok()?))
        })
        .collect();
    commits.sort_by_key(|commit| std::cmp::Reverse(commit.0));
    let mut newest = commits.iter().take(COMMITS);
    newest.find_map(|(_, commit)| Some(newest_admitted(state, target, commit)?.1))
}
