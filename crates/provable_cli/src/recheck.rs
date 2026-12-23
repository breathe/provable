//! Rechecks behind a run: passes tried again where nothing waits on them.
//!
//! Reuse claims that a check with a pass under its key would pass if it ran. Trying the
//! claim costs the time of the check, so it is done after a run has reported, by a process
//! of its own that the run starts and does not wait for: what was asked for (a result, a
//! build, a gate) is never later for it. It works in the checkout's own folders, so the
//! next run in the checkout stops it first; what it had not finished is not recorded.
//!
//! It is given a length of time, a share of what the run took, and spends it where an
//! answer is worth most: on checks whose pass has failed a recheck before, then on checks
//! never tried again, then on the ones tried least. What it finds is read by the next run
//! and the next gate (`provable_judgement::since`): the newest run under a key decides.

use crate::check::{Options, Report, Within, check_within};
use crate::nix::Nix;
use provable_judgement::{Recheck, Tally};
use provable_observation::observer::Asked;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The share of a run's time its recheck is given: one part in this many.
pub const SHARE: u32 = 10;
/// And never less than this.
pub const AT_LEAST: Duration = Duration::from_secs(30);
/// How long a run waits for a recheck it told to stop.
const GIVES_WAY_WITHIN: Duration = Duration::from_secs(30);

/// The time a recheck is given behind a run that took `ran`.
pub fn budget(ran: Duration) -> Duration {
    (ran / SHARE).max(AT_LEAST)
}

/// The lock a recheck of the checkout `flake` holds while it runs, which names its process.
pub(crate) fn lock_file(cache: &Path, flake: &Path) -> PathBuf {
    cache.join("locks").join(format!(
        "recheck-{}",
        provable_records::digest(&flake.display().to_string())
    ))
}

/// Stop the recheck running in the checkout `flake`, if one is: it is told to end, as an
/// interrupt tells any run, and waited for. The seconds that took, or none when no recheck
/// ran. A process is signalled only while it holds the lock that names it.
pub fn give_way(cache: &Path, flake: &Path) -> Option<f64> {
    let mut lock = fs::File::options()
        .read(true)
        .write(true)
        .open(lock_file(cache, flake))
        .ok()?;
    let held = |lock: &fs::File| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock));
    if !held(&lock) {
        return None;
    }
    let mut named = String::new();
    lock.read_to_string(&mut named).ok()?;
    let pid = rustix::process::Pid::from_raw(named.trim().parse().ok()?)?;
    let started = Instant::now();
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    while held(&lock) && started.elapsed() < GIVES_WAY_WITHIN {
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(started.elapsed().as_secs_f64())
}

/// Start a recheck behind the run `options` describes, given `budget`: this program again,
/// in a process group of its own, saying what it does in `<state>/recheck.log`, which each
/// recheck writes anew. Its process id.
pub fn start(options: &Options, budget: Duration) -> Result<u32, String> {
    use std::os::unix::process::CommandExt;
    let program = std::env::current_exe().map_err(|e| format!("provable's own executable cannot be named: {e}"))?;
    let log = options.state.join("recheck.log");
    let said = fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let also = said.try_clone().map_err(|e| format!("{}: {e}", log.display()))?;
    std::process::Command::new(program)
        .args(["prove", "--recheck"])
        .arg("--flake")
        .arg(&options.flake)
        .arg("--state")
        .arg(&options.state)
        .arg("--cache")
        .arg(&options.cache.root)
        .args(["--budget", &budget.as_secs().to_string()])
        // Watched, on a machine that has a collector: watching costs time, and nobody waits
        // for this.
        .args(Asked::collector_here().map(|_| "--observe"))
        // The very commit its run was of, a snapshot's included: what the checkout became
        // since is not what is rechecked.
        .args(match &options.of {
            crate::subject::Of::Rev(rev) => vec!["--rev".to_owned(), rev.clone()],
            crate::subject::Of::Taken(subject) => vec!["--rev".to_owned(), subject.commit.clone()],
            crate::subject::Of::Staged => vec!["--staged".to_owned()],
            crate::subject::Of::WorkingTree => vec![],
        })
        .stdin(std::process::Stdio::null())
        .stdout(said)
        .stderr(also)
        .process_group(0)
        .spawn()
        .map(|child| child.id())
        .map_err(|e| format!("the recheck could not be started: {e}"))
}

/// What a recheck did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rechecked {
    /// The runs it made, one for each group of checks it reached, in order.
    pub runs: Vec<String>,
    pub tally: Tally,
    /// Whether another recheck of this checkout was running, so this one did nothing.
    pub another: bool,
}

/// Each check's name with how often its passes were tried again and how often that failed,
/// from every recheck the state folder records.
fn seen(state: &Path) -> BTreeMap<String, (usize, usize)> {
    let mut seen: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let Ok(keys) = fs::read_dir(state.join("rechecks")) else {
        return seen;
    };
    for key in keys.flatten() {
        let Ok(runs) = fs::read_dir(key.path()) else { continue };
        for run in runs.flatten() {
            let read = fs::read(run.path())
                .ok()
                .and_then(|bytes| provable_records::decode::<Recheck>(&bytes).ok());
            if let Some(recheck) = read {
                let counted = seen.entry(recheck.check).or_default();
                counted.0 += 1;
                counted.1 += usize::from(!recheck.agreed);
            }
        }
    }
    seen
}

/// The checks of `names` in the order a recheck tries them, in groups: those with a pass
/// that failed a recheck, those never tried again, then the rest, the least tried first. A
/// family counts what its members were.
pub fn order(names: &[String], seen: &BTreeMap<String, (usize, usize)>) -> Vec<Vec<String>> {
    let of = |name: &String| {
        let member = format!("{name}.");
        seen.iter()
            .filter(|(check, _)| *check == name || check.starts_with(&member))
            .fold((0, 0), |sum, (_, counted)| (sum.0 + counted.0, sum.1 + counted.1))
    };
    let mut failed = vec![];
    let mut never = vec![];
    let mut rest = vec![];
    for name in names {
        match of(name) {
            (_, failures) if failures > 0 => failed.push(name.clone()),
            (0, _) => never.push(name.clone()),
            (tried, _) => rest.push((tried, name.clone())),
        }
    }
    rest.sort();
    let rest: Vec<String> = rest.into_iter().map(|(_, name)| name).collect();
    [failed, never, rest]
        .into_iter()
        .filter(|group| !group.is_empty())
        .collect()
}

/// Try again the passes of the checkout `options` names, for `budget` at most, watched by
/// `observer` when one is given.
pub fn run(
    nix: &dyn Nix,
    options: &Options,
    budget: Duration,
    observer: Option<&Asked>,
    said: &mut dyn FnMut(&crate::check::Report),
) -> Result<Rechecked, String> {
    let until = Instant::now() + budget;
    run_while(
        nix,
        options,
        &|| until.saturating_duration_since(Instant::now()).as_secs_f64(),
        observer,
        said,
    )
}

/// [`run`], with the seconds it has left given by `left` each time it is asked: the
/// machine's clock for a recheck, and whatever a test means to show.
pub(crate) fn run_while(
    nix: &dyn Nix,
    options: &Options,
    left: &(dyn Fn() -> f64 + Sync),
    observer: Option<&Asked>,
    said: &mut dyn FnMut(&crate::check::Report),
) -> Result<Rechecked, String> {
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    let path = lock_file(&options.cache.root, &flake);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let mut lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut done = Rechecked::default();
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            done.another = true;
            return Ok(done);
        }
        Err(fs::TryLockError::Error(error)) => return Err(format!("{}: {error}", path.display())),
    }
    lock.set_len(0)
        .and_then(|()| lock.rewind())
        .and_then(|()| writeln!(lock, "{}", std::process::id()))
        .map_err(|e| format!("{}: {e}", path.display()))?;

    // The names of the checks of what the run was of: the same commit each run of the
    // recheck below evaluates.
    let system = nix.system()?;
    let names: Vec<String> = match nix.subject(&options.flake, &options.of)? {
        Some(subject) => nix.checks_of(&subject, &system)?,
        None => nix.checks(&options.flake, &system)?,
    }
    .into_iter()
    .map(|spec| spec.name)
    .collect();
    let mut tried = |only: Vec<String>, overrun: bool, done: &mut Rechecked| -> Result<Report, String> {
        let report = check_within(
            nix,
            &Options {
                flake: options.flake.clone(),
                state: options.state.clone(),
                only,
                cache: options.cache.clone(),
                interrupted: options.interrupted.clone(),
                recheck: true,
                // One at a time: a recheck spends a time it is given, check by check.
                jobs: 1,
                select: Default::default(),
                of: options.of.clone(),
            },
            Some(Within { left, overrun }),
            observer,
        )?;
        said(&report);
        if let Some((now, _)) = report.rechecked {
            done.tally.rechecked += now.rechecked;
            done.tally.contradicted += now.contradicted;
            done.tally.outputs_differed += now.outputs_differed;
        }
        done.runs.push(report.run.clone());
        Ok(report)
    };
    let over = || left() <= 0.0 || options.interrupted.load(Ordering::SeqCst);
    // The checks that would not end in the time left, in the order they were reached.
    let mut longer: Vec<String> = vec![];
    for group in order(&names, &seen(&options.state)) {
        if over() {
            break;
        }
        let report = tried(group, false, &mut done)?;
        longer.extend(report.outcomes.iter().filter_map(|outcome| {
            let cause = outcome.record.cause.as_ref()?;
            (cause.code == "not_rechecked" && cause.details.get("expected_seconds").is_some())
                .then(|| outcome.name.clone())
        }));
    }
    // With time still left, one of those, the first reached: a check that takes longer than
    // a recheck is ever given would otherwise never be tried.
    if let Some(name) = longer.into_iter().next()
        && !over()
    {
        tried(vec![name], true, &mut done)?;
    }
    Ok(done)
}
