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
use crate::attempt::{self, Effect, Ended, NotBegun, Place, Work};
use crate::held::Held;
use provable_records::files::{listed, read};
use provable_records::{Error, Name, Schema, Store, decode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A run's id: its start to the millisecond and the process id, `20261123T101500123Z-4242`.
/// Two runs in one process within one millisecond would share it, so the second waits for
/// the next millisecond.
pub fn run_id(now: SystemTime) -> String {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut now = now;
    loop {
        let id = format!("{}-{}", crate::stamp(now), std::process::id());
        if id > *last {
            last.clone_from(&id);
            return id;
        }
        std::thread::sleep(Duration::from_millis(1));
        now = SystemTime::now();
    }
}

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

/// The attempt that a run is ([`crate::attempt`]), in the run's own folder: it begins before
/// the flake is evaluated, so before the run can say which checks it means to run. A reader
/// waiting for the run finds it by this, and tells a run that is beginning from one that
/// never started. It is on the provable command that made the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Making {
    /// The attempt to admit a commit that the run is a part of. It is said here, as the run
    /// begins, so there is no run of an attempt that does not name it. None for a run made
    /// for itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<OfAttempt>,
}

impl Work for Making {
    const KIND: &'static str = "run";
    type Found = Found;
}

pub type Began = attempt::Began<Making>;

/// What became of making a run. What it found is in its steps, which are all written by then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub came: Came,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Came {
    /// It ended with a report.
    Reported,
    /// It ended with none: `said` is why.
    Stopped,
}

/// A run this process is making. Dropped without an end, it was cut short.
#[derive(Debug)]
pub struct Going {
    pub run: Run,
    open: attempt::Open<Making>,
    /// Held for as long as it goes on.
    lock: Held,
}

impl Going {
    /// Begin a run in the state folder `state`, for the provable command `command`.
    pub fn begin(state: &Path, command: &str, attempt: Option<&OfAttempt>) -> Result<Going, String> {
        let now = SystemTime::now();
        let run = Run::of(state, &run_id(now));
        let work = Making {
            attempt: attempt.cloned(),
        };
        match run.place().begin_locked(command, &run.id, now, work) {
            Ok((open, lock)) => Ok(Going {
                run,
                open,
                lock: Held::new(lock),
            }),
            Err(NotBegun::Failed(why)) => Err(why),
            Err(NotBegun::Beginning) => Err(format!("run {} is another process's", run.id)),
        }
    }

    /// Say how it ended: with a report, or with none and why. That it could not be said
    /// changes nothing but what a reader makes of it: the run looks cut short.
    pub fn end<T>(self, came: &Result<T, String>) {
        match came {
            Ok(_) => self.ended(None, Came::Reported, String::new()),
            Err(why) => self.ended(None, Came::Stopped, why.clone()),
        }
    }

    /// As [`Going::end`], for a run that is to change something: what became of that.
    pub fn ended(self, effect: Option<Effect>, came: Came, said: String) {
        let _ = self.open.end(&Ended {
            effect,
            said,
            ended: crate::timestamp(SystemTime::now()),
            settled_by: None,
            found: Found { came },
        });
    }

    /// Its lock, to lend to a command it starts: the run goes on until that has ended too,
    /// were this process killed.
    pub fn lent(&self) -> std::io::Result<OwnedFd> {
        self.lock.lent()
    }
}

/// An attempt, as a run that is a part of it names it ([`crate::attempt`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfAttempt {
    pub target: String,
    pub name: String,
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
    /// Say in `store`, before any step of `run`, what it is: a reader that started it can then
    /// find it while it runs, before any step has a log.
    pub fn begin(
        store: &dyn Store,
        run: &str,
        started: SystemTime,
        command: &str,
        checks: Vec<String>,
        subject: Option<&Subject>,
    ) -> Result<(), String> {
        let name = Name::new(format!("runs/{run}/run.json")).map_err(|e| e.to_string())?;
        let begun = RunRecord {
            run: run.to_owned(),
            pid: std::process::id(),
            started: crate::timestamp(started),
            command: command.to_owned(),
            checks,
            subject: subject.cloned(),
        };
        provable_records::create(store, &name, &begun)
            .map(drop)
            .map_err(|e| format!("{name}: {e}"))
    }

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

/// Which of the two rules let go what a run printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    /// It was older than any is kept.
    Age,
    /// It was among the oldest while all of it was over its budget.
    Budget,
}

/// How long what a run printed is kept before removal by age: 30 days.
pub const REMOVED_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);
/// How much of what runs printed one state folder keeps: 1 GiB.
pub const REMOVED_BUDGET: u64 = 1 << 30;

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

impl Removed {
    /// What was removed, by which rule and when, for a person.
    pub fn said(&self) -> String {
        let rule = match self.rule {
            Rule::Age => format!("kept for {} days", REMOVED_TTL.as_secs() / (24 * 60 * 60)),
            Rule::Budget => format!("the oldest go when all runs' are over {} MiB", REMOVED_BUDGET >> 20),
        };
        format!("{} removed at {}: {rule}", self.parts.join(", "), self.at)
    }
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
    let names = listed(&state.join("runs"))?;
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
    /// Its lock is held, and it has not said how it ended.
    GoingOn,
    /// It ended with a report: what it came to is in its steps' records.
    Ended,
    /// It ended with no report, and said why.
    Stopped(String),
    /// Nobody holds its lock, and it said neither.
    CutShort,
}

impl Run {
    pub fn of(state: &Path, id: &str) -> Run {
        Run {
            id: id.to_owned(),
            folder: state.join("runs").join(id),
        }
    }

    /// Where its attempt is: `began.json`, `ended.json` and `lock`.
    pub fn place(&self) -> Place<Making> {
        Place::new(&self.folder, String::new())
    }

    /// How it began. None for one that a provable from before this record made.
    pub fn began(&self) -> Result<Option<Began>, Error> {
        self.place().began()
    }

    pub fn record(&self) -> Result<Option<RunRecord>, Error> {
        read(&self.folder.join("run.json"))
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
        let files = listed(&self.folder.join("events"))?;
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
        let mut steps: Vec<Step> = listed(&folder)?.into_iter().filter_map(step).collect();
        // A run of a hundred steps has names of three digits beside those of two.
        steps.sort_by_key(|step| step.position);
        Ok(steps)
    }

    /// The step named `step`, when it has ended.
    pub fn step(&self, step: &str) -> Result<Option<Step>, Error> {
        Ok(self.steps()?.into_iter().find(|ended| ended.step == step))
    }

    /// How the run stands, or none when it has not said that it began.
    pub fn standing(&self) -> Result<Option<Standing>, Error> {
        let Some(attempt) = self.place().read()? else {
            return Ok(None);
        };
        Ok(Some(match attempt.ended {
            Some(ended) if ended.found.came == Came::Stopped => Standing::Stopped(ended.said),
            Some(_) => Standing::Ended,
            None if attempt.running? => Standing::GoingOn,
            None => Standing::CutShort,
        }))
    }

    /// Whether it is known to go on.
    pub fn goes_on(&self) -> bool {
        matches!(self.standing(), Ok(Some(Standing::GoingOn)))
    }

    /// Whether it is known to be over, however it ended.
    pub fn is_over(&self) -> bool {
        !matches!(self.standing(), Ok(Some(Standing::GoingOn)) | Ok(None) | Err(_))
    }

    /// Say of a run that was cut short, and whose effect is not known, that `by` has seen to
    /// it. Whoever says so has the turn on what the run changed.
    pub fn settle(&self, by: &str) -> Result<(), Error> {
        let Some(began) = self.began()? else { return Ok(()) };
        self.place().opened(began).end(&Ended {
            effect: Some(Effect::Uncertain),
            said: "it was cut short".into(),
            ended: crate::timestamp(SystemTime::now()),
            settled_by: Some(by.to_owned()),
            found: Found { came: Came::Stopped },
        })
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
