//! `provable prove`: run a flake's declared checks, each as one recorded step, reusing a
//! stored pass when the check's key has one.
//!
//! A check runs its command in a writable copy of its inputs, inside a fresh scratch folder
//! under the system's temporary directory, never inside a source tree. Its environment is its
//! shell's variables (none without a shell) and `HOME` (the scratch folder), `TMPDIR` (inside
//! it). Its
//! standard output and error go to one log file under the run's records. The scratch folder
//! is removed when the check passes and kept, named in its cause, when it fails.
//!
//! A check that declares `outputs` is given an empty folder to fill. When it passes, the
//! folder is added to the Nix store, held by a root of its own, and named in the pass. A
//! later hit holds those outputs again. A check's root holds its latest outputs only: the
//! ones it held before are deleted from the store. When the store no longer has a pass's
//! outputs, the check runs to make them only if they are needed: a check that consumes
//! them may run, or the check was named on the command line.
//!
//! A check that declares `consumes` reads other checks' outputs: it runs after them, each
//! variable set to the store path of the outputs it names, and those paths are part of its
//! key. A producer that ran again and made the same outputs leaves the consumer's pass
//! standing.
//!
//! A check that declares `each` is a family: one step for each item at the top of its
//! producer's outputs, named `<check>.<item>`, given a copy of that item alone and keyed by
//! the item's own manifest, so a member runs again only when its item differs.

use crate::cache::CacheConfig;
use crate::locks;
use crate::nix::Nix;
use crate::passes::Records;
use crate::report::Report;
use crate::roots;
use crate::scratch;
use crate::steps::{Going, Made, Steps};
use provable_judgement::chosen::{Chosen, in_order};
use provable_judgement::declared::Spec;
use provable_judgement::order::producers;
use provable_judgement::{Source, tally};
use provable_steps::runs;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

#[derive(Clone)]
pub struct Options {
    pub flake: PathBuf,
    /// Where passes and runs are kept; `<flake>/.provable` by default.
    pub state: PathBuf,
    /// Only these checks; all when empty.
    pub only: Vec<String>,
    /// Where checks that declare caches keep them.
    pub cache: CacheConfig,
    /// Raised to stop the running check and start no other.
    pub interrupted: Arc<AtomicBool>,
    /// Run each check again though a pass is stored under its key, and record whether it
    /// ends as the pass says: see [`Recheck`].
    pub recheck: bool,
    /// How many steps may run at once (`crate::schedule`); 1 runs them one after another.
    pub jobs: usize,
    /// For a check named here that declares `selectTests`, only these of its tests: they
    /// are written to the file its variable names, and are part of its key.
    pub select: BTreeMap<String, Vec<String>>,
    /// What the run is of (docs/design.md, A run's subject): taken once at its start.
    pub of: crate::subject::Of,
}

/// How many steps run at once when nothing says: the machine's processors, at most four. A
/// step's own command often uses many processors; more steps at once than that rarely ends
/// sooner.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(4)
}

pub fn check(nix: &dyn Nix, options: &Options) -> Result<Report, String> {
    check_ahead(nix, options, Manner::default())
}

/// The time a recheck behind another run has.
#[derive(Clone, Copy)]
pub(crate) struct Within<'a> {
    /// The seconds left before it stops starting checks, asked whenever one would start.
    /// A recheck gives the time on the machine's clock; a test gives the time it means, so
    /// that what it shows does not depend on how busy the machine is.
    pub left: &'a (dyn Fn() -> f64 + Sync),
    /// Whether a check may start that is not expected to end by then: one such check, the
    /// last thing a recheck does, so that a check longer than any recheck's time is still
    /// tried, and never ahead of the ones that fit.
    pub overrun: bool,
}

/// [`check`], and with `until`, as a recheck behind another run does it: only a check that
/// has a pass runs, to try the pass, and none starts once the time is up. `observer` is
/// asked to watch it ([`check_observed`]).
pub(crate) fn check_within(
    nix: &dyn Nix,
    options: &Options,
    until: Option<Within>,
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    // The run says that it is beginning before it evaluates the flake, which is where a
    // run's first seconds go: a reader waiting for it finds it then, and how long each
    // beginning took is recorded. And why it ended, when it ends with no report.
    let manner = Manner {
        until,
        observer,
        ..Default::default()
    };
    check_run(nix, options, manner)
}

/// How a run is made, beside what it is asked for ([`Options`]).
#[derive(Clone, Copy, Default)]
struct Manner<'a> {
    until: Option<Within<'a>>,
    /// Who watches what the run's processes do.
    observer: Option<&'a provable_observation::observer::Asked>,
    /// The checks whose outputs the run is to leave in the store; the checks named, when
    /// nothing says.
    kept: Option<&'a [String]>,
    /// The attempt the run is a part of.
    attempt: Option<&'a runs::OfAttempt>,
    /// What stands in for other checks' outputs (`inputs`).
    given: Option<&'a crate::inputs::Given>,
}

/// [`check`], with an observer of the machine's asked to watch what the run's processes do
/// (see `observe`): each step that runs a command then says what was observed of it, or why
/// nothing was.
pub fn check_observed(
    nix: &dyn Nix,
    options: &Options,
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    let manner = Manner {
        observer,
        ..Default::default()
    };
    check_ahead(nix, options, manner)
}

/// [`check_observed`], of the checks a target requires (`options.only`). A target requires
/// that they passed, so only the outputs its channel offers (`offered`) are made again for
/// being gone; the others' are when a check that may run consumes them. `attempt` is the one
/// to admit a commit to it that the run is a part of.
pub fn check_required(
    nix: &dyn Nix,
    options: &Options,
    offered: &[String],
    observer: Option<&provable_observation::observer::Asked>,
    attempt: Option<&runs::OfAttempt>,
) -> Result<Report, String> {
    let manner = Manner {
        observer,
        kept: Some(offered),
        attempt,
        ..Default::default()
    };
    check_ahead(nix, options, manner)
}

/// [`check_observed`], of checks given what other checks would have made: its records are
/// apart from those of the commit's own runs (`inputs::state`).
pub fn check_given(
    nix: &dyn Nix,
    options: &Options,
    given: &crate::inputs::Given,
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    let options = Options {
        state: crate::inputs::state(&options.state),
        ..options.clone()
    };
    let manner = Manner {
        observer,
        given: Some(given),
        ..Default::default()
    };
    check_ahead(nix, &options, manner)
}

/// A run somebody waits for. A recheck running behind an earlier run of this checkout gives
/// way: it works in the same folders, and what this run is asked for is not to wait on it.
fn check_ahead(nix: &dyn Nix, options: &Options, manner: Manner) -> Result<Report, String> {
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    if let Some(waited) = crate::recheck::give_way(&options.cache.root, &flake) {
        eprintln!("provable prove: a recheck was running behind an earlier run; stopped it ({waited:.1}s)");
    }
    check_run(nix, options, manner)
}

fn check_run(nix: &dyn Nix, options: &Options, manner: Manner) -> Result<Report, String> {
    use provable_observation::sample::{begin_as, made};
    let (state, going) = begin_as(&options.state, &made(), manner.attempt)?;
    let run = going.run.id.clone();
    // The store, held shared from before the flake is evaluated (which writes derivations
    // nothing roots) until every output is held: no collection runs meanwhile.
    let store = held_store(
        nix.store(),
        &options.cache.root,
        &format!("run {run} in {}", locks::named(&options.flake)),
    );
    let mut publishing = None;
    let collected = store.as_ref().and_then(|store| store.waited);
    let report = check_begun(nix, options, manner, (&state, &run), collected, &mut publishing);
    going.end(&report);
    // The machine's status says the run ended, and what it found: after the one that said
    // it began, so that is never the last word.
    if let Some(publishing) = publishing {
        let _ = publishing.join();
    }
    drop(store);
    publish_status(&options.cache.root, &state);
    let_old_runs_go(&state);
    report
}

/// Let go of what old runs printed (`old_runs`), after a run. It fails nothing.
pub(crate) fn let_old_runs_go(state: &Path) {
    match crate::old_runs::bound(state, SystemTime::now()) {
        Ok(went) if went.is_empty() => {}
        Ok(went) => eprintln!(
            "provable: the logs and events of {} old runs were let go; each run's removed.json says why",
            went.len()
        ),
        Err(why) => eprintln!("provable: what old runs printed was not let go: {why}"),
    }
}

/// The store `store` held shared for a run whose cache folder is `cache`
/// (`locks::store`, `collect::lock_folder`), or none when the folder of its lock cannot
/// hold it (one that cannot be made, say): the run goes on, said on standard error, as it
/// would with no lock to keep.
pub(crate) fn held_store(store: &str, cache: &Path, holder: &str) -> Option<locks::Store> {
    let folder = crate::collect::lock_folder(store, cache);
    locks::store(&folder, holder)
        .inspect_err(|error| {
            eprintln!(
                "provable: the store's lock under {} was not taken: {error}",
                folder.display()
            )
        })
        .ok()
}

/// Publish the machine's status (`provable status`, `<cache>/status.json`). It fails
/// nothing: one not written is said on standard error, unless the cache folder is not
/// there to write to.
pub fn publish_status(cache: &Path, state: &Path) {
    if !cache.exists() {
        return;
    }
    if let Err(why) = crate::status::publish(cache, state) {
        eprintln!("provable: the machine's status was not published: {why}");
    }
}

/// What a run is of, taken once as it begins: everything it evaluates is of this commit, so
/// nothing the checkout does from there reaches it (docs/design.md, A run's subject). A
/// folder in no Git repository is evaluated as it is.
pub(crate) struct Taken {
    pub system: String,
    pub subject: Option<runs::Subject>,
    /// Every check the flake declares.
    pub specs: Vec<Spec>,
    /// The flake as it was evaluated.
    pub reference: String,
    /// What the passes are of, from the subject that was evaluated and nothing read since:
    /// evidence for explain, never part of a key. A snapshot is of its parent, changed.
    pub source: Option<Source>,
}

impl Taken {
    fn now(nix: &dyn Nix, options: &Options) -> Result<Taken, String> {
        let system = nix.system()?;
        let subject = nix.subject(&options.flake, &options.of)?;
        let mut specs = match &subject {
            Some(subject) => nix.checks_of(subject, &system)?,
            None => nix.checks(&options.flake, &system)?,
        };
        let reference = match &subject {
            Some(subject) => subject.reference.clone(),
            None => nix.resolve(&options.flake)?.reference,
        };
        // Only some of a check's tests, where asked and the check says how it is told which:
        // by its name or a member's (`tests.<item>`). A check that does not say runs them all.
        for spec in specs.iter_mut().filter(|spec| spec.select_tests.is_some()) {
            let member = format!("{}.", spec.name);
            let mut selected = options.select.iter();
            if let Some((_, tests)) = selected.find(|(name, _)| **name == spec.name || name.starts_with(&member)) {
                spec.selected = tests.clone();
            }
        }
        let source = subject.as_ref().map(|subject| Source {
            revision: match subject.is_commit() {
                true => subject.commit.clone(),
                false => subject.parent.clone().unwrap_or_else(|| subject.commit.clone()),
            },
            dirty: !subject.is_commit(),
        });
        Ok(Taken {
            system,
            subject,
            specs,
            reference,
            source,
        })
    }

    /// The commit the run is at, when it is of one and not of a changed tree.
    fn commit(&self) -> Option<&str> {
        let source = self.source.as_ref().filter(|source| !source.dirty)?;
        Some(&source.revision)
    }
}

/// The machine's observer, started before any step and held to the run's end: `run`'s steps
/// make programs in its scratch, and in the cache with their build folders and outputs. One
/// that cannot watch does not stop the run; each step says why it was not observed.
fn observing(asked: &provable_observation::observer::Asked, run: &str, run_dir: &Path, cache: &Path) -> Observing {
    let under = [scratch::run_folder(run), cache.to_path_buf()];
    let started = provable_observation::observer::Observer::start(asked, run_dir, &under);
    let started = started.map_err(|why| format!("{asked}: {why}"));
    match &started {
        Ok(observer) => eprintln!(
            "provable prove: observed by {} {} (ready in {:.1}s)",
            observer.name, observer.version, observer.ready_seconds
        ),
        Err(why) => eprintln!("provable prove: not observed: {why}"),
    }
    started
}

pub(crate) type Observing = Result<provable_observation::observer::Observer, String>;

/// Hold what the checks of `run` read, to the run's end, whatever collects: it is in the
/// store because the evaluation copied it there, and nothing else holds it. Inputs that a
/// derivation makes are not there yet, and are built as their check starts. A run whose root
/// cannot be made goes on, said, as one whose store lock cannot be taken does.
fn hold_reads(
    nix: &dyn Nix,
    cache: &Path,
    run: &str,
    specs: &[Spec],
    given: &BTreeMap<String, Made>,
) -> Result<roots::RunRoot, String> {
    let there = |inputs: &&String| Path::new(inputs).starts_with(nix.store()) && Path::new(inputs).exists();
    let inputs = specs.iter().map(|spec| &spec.inputs).filter(there);
    let reads: BTreeSet<&String> = inputs.chain(given.values().map(|made| &made.consumed.path)).collect();
    let reads: Vec<String> = reads.into_iter().cloned().collect();
    roots::hold_run(nix, cache, run, &reads)
        .inspect_err(|why| eprintln!("provable: what this run reads is not held from a garbage collection: {why}"))
}

/// The run named by its state folder and name, once it has begun and holds the store.
/// `collected` is how long it waited for a collection to let it.
fn check_begun(
    nix: &dyn Nix,
    options: &Options,
    manner: Manner,
    (state, run): (&Path, &str),
    collected: Option<f64>,
    publishing: &mut Option<std::thread::JoinHandle<()>>,
) -> Result<Report, String> {
    let evaluation = Instant::now();
    let taken = Taken::now(nix, options)?;
    let subject = taken.subject.as_ref();
    let left_out = subject.map(|subject| crate::subject::left_out(&options.flake, subject));
    let provable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("provable's own executable cannot be named: {e}"))?
        .display()
        .to_string();
    let evaluated = evaluation.elapsed().as_secs_f64();
    // Roots are named by the flake's absolute path, so a relative --flake names the same ones.
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());

    let store = Records::new(state, &options.cache.root);
    let nothing = Default::default();
    let given = manner.given.unwrap_or(&nothing);
    let given = crate::inputs::take(nix, &store, &taken.specs, &options.only, given)?;
    let chosen = Chosen::of(&crate::inputs::without_theirs(&taken.specs, &given), &options.only)?;
    // What stands in for a check's outputs is there: the check has its place in the order,
    // and no step.
    let message = taken
        .commit()
        .map(|commit| provable_supervise::git::message(&flake, commit).unwrap_or_default());
    let mut specs = in_order(state, message.as_deref(), &chosen.specs)?;
    specs.retain(|spec| !given.contains_key(&spec.name));
    let run_dir = state.join("runs").join(run);
    // Before anything names the run, so nothing can take the folder before it is held.
    let _folder =
        scratch::RunFolder::hold(run).map_err(|error| format!("{}: {error}", scratch::run_folder(run).display()))?;
    let checks = specs.iter().map(|spec| spec.name.clone()).collect();
    let command = provable_observation::sample::made();
    runs::RunRecord::begin(&store, run, SystemTime::now(), &command, checks, taken.subject.as_ref())?;
    let _reads = hold_reads(nix, &options.cache.root, run, &specs, &given);
    // The machine's status says the run is going on: published beside the run, so that
    // its first step waits for none of it.
    {
        let (cache, state) = (options.cache.root.clone(), state.to_path_buf());
        *publishing = Some(std::thread::spawn(move || publish_status(&cache, &state)));
    }
    let observing = manner
        .observer
        .map(|asked| observing(asked, run, &run_dir, &options.cache.root));

    // A run that makes or reads outputs lets go of the ones a check held before, which
    // another run in this checkout may be reading: one such run at a time, held to the end.
    // One that was given something holds what it makes apart, so that the commit's own
    // outputs stay held, and waits only for another such.
    let outputs = |s: &Spec| s.outputs.is_some() || producers(s).next().is_some();
    let holder = match given.is_empty() {
        true => flake.as_path(),
        false => state,
    };
    let lock = match specs.iter().any(outputs) {
        false => None,
        // A cache that cannot hold the lock cannot hold outputs either: each step says so.
        true => Some(locks::run_lock(&options.cache.root, holder, run).map_err(|e| e.to_string())),
    };
    // A recheck runs one step at a time, since it spends a time it is given check by check.
    // So does a run whose observer follows processes that descend from no step's command:
    // which step one is of is told only by when it ran.
    let in_turn = |observing: &Observing| observing.as_ref().is_ok_and(|observer| !observer.by_descent());
    let alone = manner.until.is_some() || observing.as_ref().is_some_and(in_turn);
    let steps = Steps {
        nix,
        options,
        until: manner.until,
        state,
        run,
        run_dir: &run_dir,
        store: &store,
        flake: &flake,
        holder,
        taken: &taken,
        chosen: &chosen,
        specs: &specs,
        offered: manner.kept.unwrap_or(&chosen.whole),
        provable: &provable,
        confined_only: (taken.reference.clone(), std::sync::OnceLock::new()),
        capacity: if alone { 1 } else { options.jobs.max(1) },
        evaluated,
        collected,
        waited: lock.as_ref().map(|lock| match lock {
            Ok((_, waited)) => Ok(*waited),
            Err(why) => Err(why.clone()),
        }),
    };
    let mut going = Going::beside(given);
    steps.run(&mut going, observing.as_ref())?;
    // The observer's lease ends with the run: it stops watching and says its last.
    if let Some(Ok(observer)) = observing
        && !observer.end()
    {
        eprintln!("provable prove: the observer ended without its last line; what it wrote is kept as it is");
    }
    // A measurement read at a commit may be what its claims waited for.
    let claims = taken
        .commit()
        .and_then(|commit| crate::claims::judge_again(&options.state, &options.flake, commit));
    Ok(Report {
        claims,
        subject: taken.subject,
        run: run.to_owned(),
        run_dir,
        system: taken.system,
        outcomes: going.outcomes,
        left_out: left_out.unwrap_or_default(),
        interrupted: options.interrupted.load(Ordering::SeqCst),
        evaluated: Some(evaluated),
        rechecked: options.recheck.then(|| (going.tally, tally(state))),
    })
}
