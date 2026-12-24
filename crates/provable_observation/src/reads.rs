//! Which of its inputs a check's command read, and what that predicts of its next run.
//!
//! A check's key holds every file of its inputs, so the check runs again when any of them
//! changes, whether or not its command ever opens that file. How often that happens is how
//! far a key is from the narrowest one that would do, and nothing recorded it.
//!
//! So a run looks, with what any file system gives and no privilege: a file's time of last
//! access. Before the command starts, each file of the inputs in the folder the command
//! works in is given an access time long past; after it ends, a file whose access time
//! moved was read. A file system may be mounted not to keep access times, so the run does
//! not take it on trust: it reads a file of its own first and looks for the move
//! ([`Watch::begin`]), and where there is none the step says its reads were not observed
//! and why.
//!
//! What it sees is less than what the command asked. Reading a file's contents moves the
//! time; asking whether it exists, or how large it is, does not. So a file not read is a
//! prediction and not a proof: when a check's key moves by files its last pass never read,
//! the step says before it runs that it is predicted to end as that pass did
//! ([`predicted`]), and how it then ends is the observation. A run that ends otherwise
//! contradicts the prediction, and says the command depends on a file in a way reading
//! does not show.
//!
//! Kept: one file for each check (`<state>/reads/<check>.json`), the files its newest
//! observed run read, replaced by the next. It is a list of paths of the check's inputs,
//! so it is bounded by them.

use provable_judgement::{Entry, Manifest, Reuse};
use provable_records::files;
use provable_steps::{State, StepRecord, runs};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The access time a watched file is given: the first moment there is. A file system that
/// keeps access times may move one only when it is older than the file's time of last
/// change (APFS and Linux both, as they are usually mounted), and a file copied from the
/// Nix store was last changed one second after this: a later mark, though long past, is
/// newer than that, and a read would leave it.
fn long_past() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

/// Mark the file, and say whether a read of it would show: not when it was last changed at
/// the mark or before it.
fn mark(path: &Path) -> std::io::Result<bool> {
    let file = fs::File::open(path)?;
    let changed = file.metadata()?.modified()?;
    file.set_times(fs::FileTimes::new().set_accessed(long_past()))?;
    Ok(changed > long_past())
}

/// Whether the file's access time is no longer the one [`mark`] gave it; a file that is
/// gone, or cannot be asked, counts as read.
fn moved(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|meta| meta.accessed())
        .map_or(true, |accessed| accessed != long_past())
}

/// The files of a check's inputs, watched in the folder its command works in.
pub struct Watch {
    directory: PathBuf,
    /// Each file, and whether a read of it would show.
    files: Vec<(String, bool)>,
}

impl Watch {
    /// Begin watching the regular files `manifest` lists, as they are under `directory`.
    /// The error is why reads cannot be observed there: the file system does not move a
    /// file's access time when it is read, or a file could not be marked.
    pub fn begin(directory: &Path, manifest: &Manifest) -> Result<Watch, String> {
        // Proven before it is believed: a file of provable's own, beside the folder and so
        // on its file system, marked, read, and looked at.
        let probe = directory.with_file_name(format!(".provable-read-probe-{}", std::process::id()));
        let proven = (|| -> std::io::Result<bool> {
            fs::write(&probe, b"read\n")?;
            // Last changed when a file of the Nix store was: the hardest file to watch.
            fs::File::options()
                .write(true)
                .open(&probe)?
                .set_modified(long_past() + Duration::from_secs(1))?;
            mark(&probe)?;
            fs::File::open(&probe)?.read_to_end(&mut vec![])?;
            Ok(moved(&probe))
        })();
        let _ = fs::remove_file(&probe);
        match proven {
            Ok(true) => {}
            Ok(false) => {
                return Err(format!(
                    "the file system of {} does not move a file's access time when it is read (mounted `noatime`, say)",
                    directory.display()
                ));
            }
            Err(error) => return Err(format!("{}: {error}", probe.display())),
        }
        let mut files = vec![];
        for (file, entry) in &manifest.entries {
            if !matches!(entry, Entry::File { .. }) {
                continue;
            }
            let path = directory.join(file);
            let shows = mark(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            files.push((file.clone(), shows));
        }
        Ok(Watch {
            directory: directory.to_path_buf(),
            files,
        })
    }

    /// What was read since: to be asked as soon as the command has ended, before anything
    /// of provable's reads the folder. A file whose read would not show counts as read.
    pub fn end(self) -> Seen {
        let read = self
            .files
            .iter()
            .filter(|(file, shows)| !shows || moved(&self.directory.join(file)))
            .map(|(file, _)| file.clone())
            .collect();
        Seen {
            files: self.files.len(),
            read,
        }
    }
}

/// What a command read of its inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// How many regular files the inputs hold.
    pub files: usize,
    /// Those read, by path in the inputs, in order.
    pub read: Vec<String>,
}

/// What a check's newest observed run read (`<state>/reads/<check>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reads {
    pub schema: String,
    pub check: String,
    /// The pass the run made or tried, by its name among the passes.
    pub pass: String,
    pub run: String,
    pub files: usize,
    pub read: Vec<String>,
    /// How they were seen: [`BASIS`], by access times, or [`OBSERVED`], by the machine's
    /// observer.
    pub basis: String,
}

const SCHEMA: &str = "provable.reads.v2";
/// What a prediction made from kept reads rests on: the reads of a run that kept no cache,
/// seen by access times.
pub const BASIS: &str = "reads_without_a_cache";
/// Or what the machine's observer saw the run's processes open or ask about in the folder
/// its command worked in: an open that read nothing (a copy by cloning) is among them, and
/// where the observer covers `look`, so is a file asked about and not opened, which is all
/// a build that is up to date does with its sources.
pub const OBSERVED: &str = "observed";
/// Why the reads of a check that keeps a cache are not observed.
pub const KEEPS_A_CACHE: &str = "the check keeps a cache between runs (`cache`): a command that finds its work done there reads less than it depends on, so what it read says nothing of what it needs";

fn file(state: &Path, check: &str) -> PathBuf {
    state.join("reads").join(format!("{check}.json"))
}

/// Keep what the run `run` of `check` read, under the pass named `pass`, in place of what
/// was kept of it before.
pub fn keep(state: &Path, check: &str, pass: &str, run: &str, seen: &Seen, basis: &str) -> Result<(), String> {
    let path = file(state, check);
    let reads = Reads {
        schema: SCHEMA.into(),
        check: check.into(),
        pass: pass.into(),
        run: run.into(),
        files: seen.files,
        read: seen.read.clone(),
        basis: basis.into(),
    };
    files::replace_json(&path, &reads)
}

/// What is kept of `check`'s reads; none when none is, or it is not this schema's.
pub fn kept(state: &Path, check: &str) -> Option<Reads> {
    let reads: Reads = files::json(&file(state, check))?;
    (reads.schema == SCHEMA).then_some(reads)
}

/// A step predicted, before it runs, to end as the pass it is compared with did
/// (`output.predicted`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Predicted {
    /// `same`: as that pass, which passed.
    pub ends: String,
    /// What the prediction rests on: how the reads kept of that run were seen ([`BASIS`]
    /// or [`OBSERVED`]).
    pub basis: String,
    /// The pass, and the run of it whose reads say so.
    pub pass: String,
    pub run: String,
    /// The files that moved the key, none of which that run read.
    pub unread: Vec<String>,
}

/// Whether a check whose key moved is predicted to end as its last pass did: its key moved
/// by its inputs alone, every file that differs was there before and is there now, the
/// reads kept are of the very pass it is compared with, and that run read none of them.
///
/// A file added or removed is no such case: a command that lists a folder is changed by it
/// and read no file to be so.
pub fn predicted(state: &Path, check: &str, reuse: &Reuse) -> Option<Predicted> {
    let Reuse::Miss {
        compared_with,
        changed,
        files: Some(files),
        ..
    } = reuse
    else {
        return None;
    };
    if changed != &["inputs"]
        || files.omitted > 0
        || !files.added.is_empty()
        || !files.removed.is_empty()
        || files.changed.is_empty()
    {
        return None;
    }
    let reads = kept(state, check).filter(|reads| reads.pass == *compared_with)?;
    let read: std::collections::BTreeSet<&String> = reads.read.iter().collect();
    files
        .changed
        .iter()
        .all(|file| !read.contains(file))
        .then(|| Predicted {
            ends: "same".into(),
            basis: reads.basis.clone(),
            pass: reads.pass.clone(),
            run: reads.run.clone(),
            unread: files.changed.clone(),
        })
}

/// How the predictions recorded in a state folder's runs came out.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tally {
    /// Steps that ran predicted to end as their last pass did.
    pub predicted: usize,
    /// Of those, the ones that did not pass.
    pub ended_otherwise: usize,
    /// The seconds those steps took.
    pub seconds: f64,
}

/// How many of the newest runs a tally reads.
pub const TALLY_RUNS: usize = 500;

/// The tally of one step's record, when it holds a prediction.
pub fn of_step(record: &StepRecord) -> Option<Tally> {
    // Only a prediction that says what it rests on, and rests on this, is counted.
    let basis = record.observed("predicted")["basis"].as_str()?;
    if basis != BASIS && basis != OBSERVED {
        return None;
    }
    Some(Tally {
        predicted: 1,
        ended_otherwise: usize::from(record.state != State::Succeeded),
        seconds: record.command_seconds().unwrap_or_default(),
    })
}

/// The tally over the newest [`TALLY_RUNS`] runs of `state`.
pub fn tally(state: &Path) -> Tally {
    let runs = runs::newest(state).unwrap_or_default();
    let mut all = Tally::default();
    for run in runs.iter().take(TALLY_RUNS) {
        let steps = run.steps().unwrap_or_default();
        for one in steps.iter().filter_map(|step| of_step(&step.read().ok()?)) {
            all.predicted += one.predicted;
            all.ended_otherwise += one.ended_otherwise;
            all.seconds += one.seconds;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that is replaced as what it says changes is whole whenever it is read, and each
    /// writer's words take, however many write at once: two runs of one check keep what each
    /// read in one file.
    #[test]
    fn a_file_replaced_by_many_at_once_is_always_whole() {
        let state = tempfile::tempdir().unwrap();
        let write = |files: usize| {
            let read = (0..files).map(|n| format!("source/{n}.rs")).collect();
            keep(state.path(), "unit", "pass", "run", &Seen { files, read }, BASIS)
        };
        write(1).unwrap();
        let whole = || kept(state.path(), "unit").is_some_and(|reads| reads.read.len() == reads.files);
        std::thread::scope(|scope| {
            for writer in 0..4 {
                scope.spawn(move || (0..200).for_each(|n| write(1 + (writer * 977 + n * 131) % 3000).unwrap()));
            }
            (0..400).for_each(|_| assert!(whole()));
        });
        // Nothing is left beside it.
        assert_eq!(fs::read_dir(state.path().join("reads")).unwrap().count(), 1);
    }
}
