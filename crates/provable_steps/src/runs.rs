//! The runs a state folder keeps, for whatever reads them: the one place that knows how
//! `runs/<run>/` is laid out, and that opens a record there.
//!
//! A read has one of three ends, and a reader is given which: the record, that there is none,
//! or why it could not be read ([`Error::Schema`] for one a later provable wrote). What to
//! make of that is the reader's: a view says how many it could not read ([`Unread`]), a
//! decision takes one for no evidence.
//!
//! A listing reads names only. So whoever follows a run that is going on lists its steps
//! again and reads the ones it had not seen. A record is written once, and gets its name
//! when all of it is written: one that cannot be decoded is damaged, never still arriving.

use crate::StepRecord;
use provable_records::{Error, Schema, decode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What was asked for, as a run's record says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// The tracked files of the working tree.
    WorkingTree,
    /// The index.
    Index,
    /// A commit, by a name.
    Commit,
}

/// Which kind of thing a subject is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A commit of the repository's history: one a lock and an admission may be of.
    Commit,
    /// A snapshot provable made of the working tree or of the index, on its parent.
    Snapshot,
}

/// What a run is of (docs/design.md, A run's subject).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub asked: Asked,
    pub kind: Kind,
    /// The commit Nix evaluates: the subject's own for a commit, the snapshot's otherwise.
    pub commit: String,
    /// The tree the commit holds.
    pub tree: String,
    /// The commit a snapshot was taken on (`HEAD`), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The flake, pinned to the commit: `git+file:///repo?rev=…`, with `dir=` for a flake
    /// in a folder of the repository. The run's own to use: its record says the rest.
    #[serde(skip)]
    pub reference: String,
}

impl Subject {
    /// Whether this is a commit of the repository's history, which a lock, an admission and
    /// a publication may be of. A snapshot never is.
    pub fn is_commit(&self) -> bool {
        self.kind == Kind::Commit
    }

    /// What the subject is, in a few words, for the first line of a run.
    pub fn said(&self) -> String {
        let short = |commit: &str| commit.chars().take(12).collect::<String>();
        let on = self
            .parent
            .as_deref()
            .map_or(String::new(), |parent| format!(" on {}", short(parent)));
        let commit = short(&self.commit);
        match (self.asked, self.kind) {
            (Asked::WorkingTree | Asked::Commit, Kind::Commit) => format!("commit {commit}"),
            (Asked::Index, Kind::Commit) => format!("the index, which is commit {commit}"),
            (Asked::WorkingTree, Kind::Snapshot) => format!("the working tree, as snapshot {commit}{on}"),
            (Asked::Index, Kind::Snapshot) => format!("the index, as snapshot {commit}{on}"),
            (Asked::Commit, Kind::Snapshot) => format!("snapshot {commit}{on}"),
        }
    }
}

/// What a run says the moment its process starts on it (`runs/<run>/beginning.json`), before
/// it evaluates the flake and so before it can say which checks it means to run: that it is
/// beginning, and which process it is. A reader waiting for the run finds it by this, tells
/// a run that is beginning from one that never started, and learns from the two records how
/// long beginnings take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBeginning {
    pub run: String,
    pub pid: u32,
    pub started: String,
    pub command: String,
}

impl Schema for RunBeginning {
    const SCHEMA: &'static str = "provable.run_beginning.v1";
}

/// What a run says of itself when it starts (`runs/<run>/run.json`): which process runs it,
/// for which provable command, and which checks it means to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run: String,
    pub pid: u32,
    pub started: String,
    /// The provable command that made the run: `check`, `admit`, `recheck`, ...
    pub command: String,
    /// The checks the run means to run, by declared name (a family by its own name).
    pub checks: Vec<String>,
    /// What the run is of: what was asked for, and the commit or snapshot it came to.
    /// None for a run of no Git repository's source, and in the first version, which did
    /// not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
}

impl RunRecord {
    /// Whether the run means to run `check`: by its name, or as a member of a family it
    /// names.
    pub fn plans(&self, check: &str) -> bool {
        self.checks.iter().any(|name| is_of(check, name))
    }
}

impl Schema for RunRecord {
    const SCHEMA: &'static str = "provable.run.v2";
    const BEFORE: &'static [&'static str] = &["provable.run.v1"];
}

/// Why a run ended without a report (`runs/<run>/stopped.json`): what it said as it failed,
/// which until then only whoever started it read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStopped {
    pub run: String,
    pub at: String,
    pub why: String,
}

impl Schema for RunStopped {
    const SCHEMA: &'static str = "provable.run_stopped.v1";
}

/// Which of the two rules let go what a run printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// It was older than any is kept.
    Age,
    /// It was among the oldest while all of it was over its budget.
    Budget,
}

/// That what a run's commands printed is gone, and why (`runs/<run>/removed.json`): written
/// before it goes, so that what is missing is always explained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// Which of the run's parts, by their names in its folder.
    pub parts: Vec<String>,
    pub bytes: u64,
    pub rule: Rule,
    pub at: String,
}

impl Schema for Removed {
    const SCHEMA: &'static str = "provable.run_removed.v1";
}

/// Whether the step `step` is of the check or family `name`: that name, or a member's
/// (`<family>.<item>`).
pub fn is_of(step: &str, name: &str) -> bool {
    step.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Whether the process `pid` exists (one that may not be signalled still counts).
pub fn alive(pid: u32) -> bool {
    // A record may name any number: one no process can have names none.
    let Some(pid) = i32::try_from(pid).ok().and_then(rustix::process::Pid::from_raw) else {
        return false;
    };
    !matches!(rustix::process::test_kill_process(pid), Err(rustix::io::Errno::SRCH))
}

/// The record in the file at `path`, or none when there is no such file.
fn read<T: DeserializeOwned + Schema>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => decode(&bytes).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            op: "read",
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The names in `folder`, in their order; none when it is not there.
fn names(folder: &Path) -> Result<Vec<String>, Error> {
    let io = |source| Error::Io {
        op: "list",
        path: folder.to_path_buf(),
        source,
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(io(error)),
    };
    let mut names = vec![];
    for entry in entries {
        names.extend(entry.map_err(io)?.file_name().into_string().ok());
    }
    names.sort();
    Ok(names)
}

/// Where the log of `step` is in the run kept in `folder`: what its command printed.
pub fn log(folder: &Path, step: &str) -> PathBuf {
    folder.join("logs").join(format!("{step}.log"))
}

/// Where the events of `step` are there: what changed while it ran, a line for each.
pub fn events(folder: &Path, step: &str) -> PathBuf {
    folder.join("events").join(format!("{step}.jsonl"))
}

/// Where the history of what `step` used of the machine is there, a line for each reading.
pub fn usage(folder: &Path, step: &str) -> PathBuf {
    folder.join("usage").join(format!("{step}.jsonl"))
}

/// The runs of the state folder `state`, the newest first: a run's id starts with its time.
/// None when none has begun there.
pub fn newest(state: &Path) -> Result<Vec<Run>, Error> {
    let names = names(&state.join("runs"))?;
    Ok(names.iter().rev().map(|name| Run::of(state, name)).collect())
}

/// One run of a state folder, by its id. That it is named says nothing of whether it is
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    /// `<state>/runs/<run>`.
    pub folder: PathBuf,
}

/// How a run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Its process is there, and it has not said that it stopped. An `admit` goes on after
    /// its last step ended.
    GoingOn,
    /// Each check it meant to run has a step's record: what it came to is in those.
    Ended,
    /// It ended with no report, and said why.
    Stopped(RunStopped),
    /// Its process is gone, it did not say why, and a check it meant to run has no record.
    CutShort,
}

impl Run {
    pub fn of(state: &Path, id: &str) -> Run {
        Run {
            id: id.to_owned(),
            folder: state.join("runs").join(id),
        }
    }

    pub fn beginning(&self) -> Result<Option<RunBeginning>, Error> {
        read(&self.folder.join("beginning.json"))
    }

    pub fn record(&self) -> Result<Option<RunRecord>, Error> {
        read(&self.folder.join("run.json"))
    }

    pub fn stopped(&self) -> Result<Option<RunStopped>, Error> {
        read(&self.folder.join("stopped.json"))
    }

    pub fn removed(&self) -> Result<Option<Removed>, Error> {
        read(&self.folder.join("removed.json"))
    }

    pub fn log(&self, step: &str) -> PathBuf {
        log(&self.folder, step)
    }

    pub fn events(&self, step: &str) -> PathBuf {
        events(&self.folder, step)
    }

    pub fn usage(&self, step: &str) -> PathBuf {
        usage(&self.folder, step)
    }

    /// The steps that have begun, those that ended since among them, by name: each has its
    /// events from when it began. None for a run whose events were let go ([`Removed`]).
    pub fn begun(&self) -> Result<Vec<String>, Error> {
        let files = names(&self.folder.join("events"))?;
        let step = |file: &String| Some(file.strip_suffix(".jsonl")?.to_owned());
        Ok(files.iter().filter_map(step).collect())
    }

    /// The steps that have ended, by their records' names (`steps/NN_<step>.json`), in their
    /// order.
    pub fn steps(&self) -> Result<Vec<Step>, Error> {
        let folder = self.folder.join("steps");
        // A record being written has a name of another form, and is not there yet.
        let step = |file: String| {
            let (position, step) = file.strip_suffix(".json")?.split_once('_')?;
            Some(Step {
                position: position.parse().ok()?,
                step: step.to_owned(),
                path: folder.join(&file),
            })
        };
        let mut steps: Vec<Step> = names(&folder)?.into_iter().filter_map(step).collect();
        // A run of a hundred steps has names of three digits beside those of two.
        steps.sort_by_key(|step| step.position);
        Ok(steps)
    }

    /// The step named `step`, when it has ended.
    pub fn step(&self, step: &str) -> Result<Option<Step>, Error> {
        Ok(self.steps()?.into_iter().find(|ended| ended.step == step))
    }

    /// How the run stands, or none when it has said nothing of itself.
    ///
    /// Two things it cannot tell, since a run does not record that it ended. A run killed
    /// between two members of a family looks ended. A run cut short whose process id another
    /// process has now looks as if it goes on, which only a recent one can be taken for.
    pub fn standing(&self) -> Result<Option<Standing>, Error> {
        if let Some(stopped) = self.stopped()? {
            return Ok(Some(Standing::Stopped(stopped)));
        }
        let (pid, planned) = match self.record()? {
            Some(record) => (record.pid, Some(record.checks)),
            None => match self.beginning()? {
                Some(beginning) => (beginning.pid, None),
                None => return Ok(None),
            },
        };
        // Asked before the steps are listed: a run that ended has written them by then.
        if alive(pid) {
            return Ok(Some(Standing::GoingOn));
        }
        let steps = self.steps()?;
        let ended = match planned {
            Some(checks) => checks
                .iter()
                .all(|check| steps.iter().any(|step| is_of(&step.step, check))),
            // One that never said what it runs, as a collection of the store does not.
            None => !steps.is_empty(),
        };
        Ok(Some(match ended {
            true => Standing::Ended,
            false => Standing::CutShort,
        }))
    }
}

/// A step of a run that has ended, by its record's name: nothing of it is read yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub position: u32,
    /// The check, `<family>.<item>`, or build entry.
    pub step: String,
    pub path: PathBuf,
}

impl Step {
    pub fn read(&self) -> Result<StepRecord, Error> {
        let bytes = fs::read(&self.path).map_err(|source| Error::Io {
            op: "read",
            path: self.path.clone(),
            source,
        })?;
        decode(&bytes)
    }
}

/// What a reading of many records could not read, for it to say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Unread {
    /// How many.
    pub records: usize,
    /// Why, of the first.
    pub first: Option<String>,
}

impl Unread {
    /// What was read, or nothing, counted.
    pub fn or_count<T, E: std::fmt::Display>(&mut self, of: &Path, read: Result<T, E>) -> Option<T> {
        match read {
            Ok(read) => Some(read),
            Err(error) => {
                self.records += 1;
                self.first.get_or_insert_with(|| format!("{}: {error}", of.display()));
                None
            }
        }
    }

    /// The steps of `run` and what each recorded, leaving out and counting what cannot be
    /// read.
    pub fn steps(&mut self, run: &Run) -> Vec<StepRecord> {
        let steps = self.or_count(&run.folder, run.steps()).unwrap_or_default();
        steps
            .iter()
            .filter_map(|step| self.or_count(&step.path, step.read()))
            .collect()
    }

    pub fn is_none(&self) -> bool {
        self.records == 0
    }

    /// For a person, when there is anything to say.
    pub fn said(&self) -> Option<String> {
        let first = self.first.as_ref()?;
        Some(match self.records {
            1 => format!("1 record could not be read, and nothing here counts it: {first}"),
            many => format!("{many} records could not be read, and nothing here counts them; the first: {first}"),
        })
    }
}

#[cfg(test)]
mod tests;
