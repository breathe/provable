//! A run whose steps are watched: its observer, held from before the first step to the run's
//! end, and what it saw of each step.

use provable_observation::observer::{Asked, Commanded, Observer};
use provable_steps::output::Observed;
use provable_steps::{Process, millis};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The observer of a run, or why there is none: one that cannot watch does not stop the run,
/// and each step says why it was not observed.
pub struct Observing(Result<Observer, String>);

/// What is told of a step whose command ran, for its part of what the observer wrote.
pub struct Ended<'a> {
    /// Where the observer wrote as the step started ([`Observing::place`]).
    pub place: u64,
    pub process: &'a Process,
    /// The command's process group, which is named for the command's own process: none for
    /// one that the machine's service manager started.
    pub group: Option<i64>,
    /// The folders whose files are not listed: the step's own, and the store.
    pub own: Vec<PathBuf>,
    /// Whether what the command reads in the folder it works in is asked for: its inputs.
    pub reads: bool,
    /// The folder the step's confinement hid.
    pub hidden: Option<&'a Path>,
}

/// A folder as the system names it.
fn named(folder: impl Into<PathBuf>) -> PathBuf {
    let folder = folder.into();
    folder.canonicalize().unwrap_or(folder)
}

impl Observing {
    /// Ask for the observer of the run kept in `run_dir`, whose steps make programs in the
    /// folders `under`.
    pub fn begin(asked: &Asked, run_dir: &Path, under: &[PathBuf]) -> Observing {
        Observing(Observer::start(asked, run_dir, under).map_err(|why| format!("{asked}: {why}")))
    }

    /// What there is to say of it once it has begun, and whether it watches.
    pub fn said(&self) -> String {
        match &self.0 {
            Ok(observer) => format!(
                "observed by {} {} (ready in {:.1}s)",
                observer.name, observer.version, observer.ready_seconds
            ),
            Err(why) => format!("not observed: {why}"),
        }
    }

    pub fn watches(&self) -> bool {
        self.0.is_ok()
    }

    /// Whether the run's steps go one at a time: so they do when the observer follows
    /// processes that descend from no step's command, since which step one is of is then told
    /// only by when it ran.
    pub fn in_turn(&self) -> bool {
        self.0.as_ref().is_ok_and(|observer| !observer.by_descent())
    }

    /// Where the observer writes now, for a step about to start.
    pub fn place(&self) -> u64 {
        self.0.as_ref().map_or(0, Observer::place)
    }

    /// What was seen of a step, and what it read of its inputs where that was asked for and
    /// all of it was seen. The error is why nothing was seen.
    pub fn of(&self, step: &Ended) -> Result<(Observed, Option<BTreeSet<String>>), String> {
        let observer = self.0.as_ref().map_err(String::clone)?;
        let started_ms = millis(&step.process.started).ok_or("the step does not say when its command started")?;
        // Where steps run beside one another, the step is what descends from its command.
        let leader = match observer.by_descent() {
            true => Some(
                step.group
                    .filter(|group| *group > 0)
                    .ok_or("the step does not say which process its command was")?,
            ),
            false => None,
        };
        let ran = Commanded {
            place: step.place,
            leader,
            started_ms,
            ended_ms: step.process.ended.as_deref().and_then(millis).unwrap_or(started_ms),
        };
        let own: Vec<PathBuf> = step.own.iter().map(named).collect();
        let worked = step.reads.then(|| named(&step.process.directory));
        observer.step(&ran, &own, worked.as_deref(), step.hidden)
    }

    /// Let the observer go with the run: it stops watching and says its last.
    pub fn end(self) {
        if let Ok(observer) = self.0
            && !observer.end()
        {
            eprintln!("provable: the observer ended without its last line; what it wrote is kept as it is");
        }
    }
}
