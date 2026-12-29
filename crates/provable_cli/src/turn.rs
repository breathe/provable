//! `provable machine turn`: whether one of a machine's jobs may start now, as the machine's
//! one schedule says (docs/design.md, Executors: What it took runs in the machine's one
//! schedule).
//!
//! A machine keeps several jobs, each started by its service manager on an interval of its
//! own: one that builds what a gate elsewhere asked for, one for each input a repository
//! here takes, one for what is due. They are separate processes, so no one of them holds
//! the schedule. Each asks here before its work, and the answer is [`provable_judgement::schedule::next`]
//! over what the folder says: every job that wants a turn, those running, and the machine's
//! capacity. A job that may not start is told why, leaves that it wants a turn, and asks
//! again at its next interval. One whose interval is longer than a minute waits in its
//! process and asks each minute ([`turn_soon`]).
//!
//! The order is who waits: a job that does what another machine was told is taken (`asked`)
//! goes before one nobody waits for, and among each the one that has wanted longest goes
//! first. A job that wants a turn counts toward the capacity of those after it, so a place
//! that comes free is kept for the first in that order and not taken by whichever asks next.
//!
//! The folder holds one small file for each job that wants a turn or has one
//! (`<name>.json`, replaced as it changes and removed when the job ends) and a lock file
//! for each (`<name>.lock`, held while the job runs, so a job whose process is gone is not
//! running whatever its file says). Beside them, `took/<name>.json` holds the longest turn a
//! job had of late, by which a wait is told how long it may be ([`at_most`]). They are the
//! machine's state, not records.

use provable_judgement::schedule::{Task, Wait, next};
use provable_records::files;
use provable_steps::held::lock_file;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const SCHEMA: &str = "provable.turn.v2";
pub const TOOK_SCHEMA: &str = "provable.turn_took.v1";

/// One job asking for its turn.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The machine's folder of turns ([`default_root`]).
    pub root: PathBuf,
    pub name: String,
    /// It does what another machine was told is taken.
    pub asked: bool,
    /// What it holds alone while it runs, beside its own name.
    pub holds: Vec<String>,
    /// How many jobs the machine runs at a time.
    pub capacity: usize,
    /// Seconds until it asks again: a job that wants a turn and has not asked for twice
    /// that long no longer wants one.
    pub interval: u64,
    /// Seconds since 1970.
    pub now: u64,
}

/// What a job's file says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub schema: String,
    pub name: String,
    pub asked: bool,
    pub holds: Vec<String>,
    /// When it first wanted this turn, and until when that stands if it does not ask again.
    pub since: u64,
    pub until: u64,
    /// When its turn began; none while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub began: Option<u64>,
    /// Why it could not start when it last asked; none once it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<Wait>,
}

/// A turn: held until dropped or [`Turn::end`], which removes the job's file.
#[derive(Debug)]
pub struct Turn {
    _lock: File,
    file: PathBuf,
    took: PathBuf,
    /// When it began, as whoever asked told the time, and by this process's clock.
    began: (u64, Instant),
}

impl Turn {
    /// The job ended: it wants no turn until it asks again.
    pub fn end(self) {
        let seconds = self.began.1.elapsed().as_secs();
        self.end_after(seconds);
    }

    /// The same, of one that took so many `seconds`.
    pub(crate) fn end_after(self, seconds: u64) {
        let at = self.began.0 + seconds;
        let longer = |before: &Took| before.seconds > seconds && at <= before.at + OF_LATE;
        if !files::json::<Took>(&self.took).is_some_and(|before| longer(&before)) {
            let schema = TOOK_SCHEMA.into();
            // Not kept, a wait for this job is told no length.
            let _ = files::replace_json(&self.took, &Took { schema, seconds, at });
        }
        let _ = fs::remove_file(&self.file);
    }
}

/// The longest turn a job had of late, and when that ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Took {
    pub schema: String,
    pub seconds: u64,
    pub at: u64,
}

/// How long a job's longest turn stands for how long its next may be: two weeks, in seconds.
const OF_LATE: u64 = 14 * 24 * 60 * 60;

fn took(root: &Path, name: &str) -> PathBuf {
    root.join("took").join(format!("{name}.json"))
}

fn running(root: &Path, name: &str) -> bool {
    match File::options().write(true).open(root.join(format!("{name}.lock"))) {
        // Held by the job's own process: the lock is let go when that ends, however it ends.
        Ok(lock) => lock.try_lock().is_err(),
        Err(_) => false,
    }
}

/// Every job the folder names that wants a turn or has one at `now`.
pub fn wanted(root: &Path, now: u64) -> Vec<(Wanted, bool)> {
    files::within(root)
        .into_iter()
        .filter(|file| file.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|file| {
            let wanted: Wanted = files::json(&file)?;
            let runs = running(root, &wanted.name);
            (runs || wanted.until >= now).then_some((wanted, runs))
        })
        .collect()
}

/// Remove the files of every job under `root` that no longer wants a turn at `now` and does
/// not run: its file, once it lapsed, and its lock. A job the machine no longer keeps then
/// leaves nothing, and one that asks again makes both anew. Only called by whoever decides,
/// under the folder's `deciding` lock, which is also when a job takes its own lock, so
/// none is removed between a job's being given its turn and its holding it.
fn forget(root: &Path, now: u64) {
    for file in files::within(&root.join("took")) {
        if files::json::<Took>(&file).is_none_or(|took| took.at + OF_LATE < now) {
            let _ = fs::remove_file(file);
        }
    }
    // A job that only ever waited has a file and no lock; one that ended has a lock alone.
    let names: BTreeSet<String> = files::names(root)
        .iter()
        .filter_map(|name| name.strip_suffix(".json").or_else(|| name.strip_suffix(".lock")))
        .map(str::to_owned)
        .collect();
    for name in names {
        let file = root.join(format!("{name}.json"));
        let wants = files::json::<Wanted>(&file).is_some_and(|wanted| wanted.until >= now);
        if wants || running(root, &name) {
            continue;
        }
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(root.join(format!("{name}.lock")));
    }
}

/// Who waits decides the order: what another machine was told is taken, then what has
/// wanted longest.
fn in_turn(a: &Wanted, b: &Wanted) -> std::cmp::Ordering {
    (!a.asked, a.since, &a.name).cmp(&(!b.asked, b.since, &b.name))
}

/// Ask for `asked`'s turn: the turn, or why it waits. Its file says which, either way.
pub fn turn(asked: &Asked) -> Result<Result<Turn, Wait>, String> {
    let failed = |what: &str, error: std::io::Error| format!("{}: {what}: {error}", asked.root.display());
    fs::create_dir_all(&asked.root).map_err(|error| failed("could not be made", error))?;
    // One job decides at a time, so two that ask at once do not both take the last place.
    let deciding = lock_file(&asked.root.join("deciding")).map_err(|error| failed("deciding", error))?;
    deciding.lock().map_err(|error| failed("deciding", error))?;
    forget(&asked.root, asked.now);

    let file = asked.root.join(format!("{}.json", asked.name));
    let mut all = wanted(&asked.root, asked.now);
    let before = all.iter().position(|(wanted, _)| wanted.name == asked.name);
    let mut mine = Wanted {
        schema: SCHEMA.into(),
        name: asked.name.clone(),
        asked: asked.asked,
        holds: asked.holds.clone(),
        since: before.map_or(asked.now, |at| all[at].0.since),
        until: asked.now + 2 * asked.interval.max(1),
        began: None,
        waits: None,
    };
    let write = |wanted: &Wanted| files::replace_json(&file, wanted);
    // It runs already (an earlier start of this job has not ended): no second one beside it.
    if before.is_some_and(|at| all[at].1) {
        return Ok(Err(Wait::Resource {
            resource: asked.name.clone(),
            held_by: asked.name.clone(),
        }));
    }
    match before {
        Some(at) => all[at].0 = mine.clone(),
        None => all.push((mine.clone(), false)),
    }
    all.sort_by(|(a, _), (b, _)| in_turn(a, b));
    let tasks: Vec<Task> = all
        .iter()
        .map(|(wanted, _)| Task {
            name: wanted.name.clone(),
            follows: vec![],
            holds: wanted.holds.clone(),
            alone: false,
        })
        .collect();
    let runs: Vec<usize> = (0..all.len()).filter(|at| all[*at].1).collect();
    let (start, waits) = next(&tasks, &BTreeSet::new(), &runs, asked.capacity);
    let me = all
        .iter()
        .position(|(wanted, _)| wanted.name == asked.name)
        .expect("it was put there");
    if !start.contains(&me) {
        let wait = waits
            .into_iter()
            .find(|(at, _)| *at == me)
            .map(|(_, wait)| wait)
            .expect("a job that does not start waits");
        mine.waits = Some(wait.clone());
        write(&mine)?;
        return Ok(Err(wait));
    }
    let lock =
        lock_file(&asked.root.join(format!("{}.lock", asked.name))).map_err(|error| failed(&asked.name, error))?;
    lock.try_lock()
        .map_err(|error| format!("{}: its lock is held though it does not run: {error}", asked.name))?;
    mine.began = Some(asked.now);
    write(&mine)?;
    Ok(Ok(Turn {
        _lock: lock,
        file,
        took: took(&asked.root, &asked.name),
        began: (asked.now, Instant::now()),
    }))
}

/// The longest a place may stand empty for the job it is kept for, in seconds.
pub const AGAIN: u64 = 60;

/// Ask for `asked`'s turn, and go on asking every [`AGAIN`] seconds where the job itself
/// comes back later than that: a place is kept for the first that waits, so one that came
/// back in an hour would hold it empty for as long. `waits` is told each new reason, and
/// `pause` waits so many seconds and says what time it is then.
pub fn turn_soon(
    asked: &Asked,
    mut waits: impl FnMut(&Asked, &Wait),
    mut pause: impl FnMut(u64) -> u64,
) -> Result<Result<Turn, Wait>, String> {
    let returns = asked.interval <= AGAIN;
    let mut asked = Asked {
        interval: asked.interval.min(AGAIN),
        ..asked.clone()
    };
    let mut told: Option<Wait> = None;
    loop {
        let wait = match turn(&asked)? {
            Ok(turn) => return Ok(Ok(turn)),
            Err(wait) => wait,
        };
        if told.as_ref() != Some(&wait) {
            waits(&asked, &wait);
        }
        // One that runs already has its turn: this start of it is one too many.
        let runs = matches!(&wait, Wait::Resource { held_by, .. } if *held_by == asked.name);
        if returns || runs {
            return Ok(Err(wait));
        }
        told = Some(wait);
        asked.now = pause(AGAIN);
    }
}

/// Why a request waits behind another that the same job is at.
pub const ANOTHER: &str = "that machine is at another commit of this repository";

/// Why `asked` waits, or a request behind the one it is at, for whoever asked for it from
/// another machine: how many jobs, and not which, since a job's name may be another
/// project's. `ahead`: how many requests this job takes first. And for how long at most, when
/// every turn before it has a length to go by.
pub fn told(asked: &Asked, ahead: usize) -> String {
    let mut all = wanted(&asked.root, asked.now);
    all.sort_by(|(a, _), (b, _)| in_turn(a, b));
    let runs = |name: &str| all.iter().any(|(job, runs)| *runs && job.name == name);
    let why = match runs(&asked.name) {
        true => ANOTHER.to_owned(),
        false => {
            let running = all.iter().filter(|(_, runs)| *runs).count();
            let jobs = before(&all, &asked.name).len();
            let runs = match running {
                1 => "1 job runs there".to_owned(),
                jobs => format!("{jobs} jobs run there"),
            };
            match jobs {
                0 => format!("{runs} and it is next"),
                1 => format!("{runs} and 1 goes before it"),
                jobs => format!("{runs} and {jobs} go before it"),
            }
        }
    };
    match at_most(asked, &all, ahead) {
        Some(seconds) => format!(
            "{why}: for {} min at most, if none takes longer than it has of late",
            seconds.div_ceil(60).max(1)
        ),
        None => why,
    }
}

/// Those of `all`, in their order, that wait and go before the job `name`.
fn before<'a>(all: &'a [(Wanted, bool)], name: &str) -> Vec<&'a Wanted> {
    all.iter()
        .take_while(|(job, _)| job.name != name)
        .filter(|(_, runs)| !runs)
        .map(|(job, _)| job)
        .collect()
}

/// How many seconds pass at most until `asked` takes the request that `ahead` others of its
/// own go before, if no turn takes longer than that job's longest of late: until the last of
/// those running has ended, or this job's own where it runs, and then each turn before it, as
/// if none ran beside another. None where one has no such length, or is past it.
fn at_most(asked: &Asked, all: &[(Wanted, bool)], ahead: usize) -> Option<u64> {
    let longest = |name: &str| Some(files::json::<Took>(&took(&asked.root, name))?.seconds);
    let left = |job: &Wanted| longest(&job.name)?.checked_sub(asked.now.saturating_sub(job.began?));
    let mut running = all.iter().filter(|(_, runs)| *runs).map(|(job, _)| job);
    let mut seconds = match running.clone().find(|job| job.name == asked.name) {
        Some(own) => left(own)?,
        None => {
            let first = running.try_fold(0, |most, job| Some(left(job)?.max(most)))?;
            let waiting = before(all, &asked.name);
            let turns: Option<Vec<u64>> = waiting.iter().map(|job| longest(&job.name)).collect();
            first + turns?.iter().sum::<u64>()
        }
    };
    if ahead > 0 {
        seconds += ahead as u64 * longest(&asked.name)?;
    }
    Some(seconds)
}

/// Why `asked` waits, in a line. For want of a place it names the jobs that have one or go
/// first, as they are when this is asked.
pub fn said(asked: &Asked, wait: &Wait) -> String {
    match wait {
        Wait::Capacity { .. } => {
            let mut all = wanted(&asked.root, asked.now);
            all.sort_by(|(a, _), (b, _)| in_turn(a, b));
            let runs = all.iter().filter(|(_, runs)| *runs).map(|(job, _)| job.name.as_str());
            let runs: Vec<&str> = runs.collect();
            let first: Vec<&str> = all
                .iter()
                .take_while(|(job, _)| job.name != asked.name)
                .filter(|(_, runs)| !runs)
                .map(|(job, _)| job.name.as_str())
                .collect();
            let listed = |names: &[&str]| match names {
                [] => "none".to_owned(),
                names => names.join(", "),
            };
            format!(
                "this machine runs {} jobs at a time; running: {}; first in line: {}",
                asked.capacity,
                listed(&runs),
                listed(&first)
            )
        }
        Wait::Resource { resource, held_by } if resource == held_by => format!("{held_by} is still running"),
        Wait::Resource { resource, held_by } => format!("{held_by} holds {resource}"),
        Wait::Step { step } => format!("{step} has not ended"),
        Wait::Alone { beside } => format!("{beside} runs alone"),
    }
}
