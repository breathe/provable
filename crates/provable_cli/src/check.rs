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
use crate::nix::{Nix, Spec};
use crate::order::{before, each_source, order_by, predicting, producers, ranks};
use crate::passes::Records;
use crate::roots::{self, check_root, outputs_root};
use crate::scratch;
use crate::step::Step;
use provable_judgement::{
    Consumed, Item, KeyInputs, Pass, Source, Tally, find_pass, read_manifest, rechecked, record_manifest, seen_since,
    tally,
};
use provable_records::{Name, Store, files};
use provable_steps::output::Phase;
use provable_steps::{Cause, State, StepRecord, runs};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The runner contract, part of every check's key. Raise it when something a check can
/// observe changes: its environment, its working directory, how its program is found, where it may write,
/// what it may reach. A
/// pass made under another contract is then not reused.
const RUNNER: u32 = 5;

/// The runner contract of a check on `system`: one number for all, but for a confined check
/// on Linux, which since 6 finds files of provable's in place of the machine's own
/// (`confine::GIVEN`) and runs as one user on a machine of one name.
pub fn runner(system: &str, host: bool) -> u32 {
    let given = system.ends_with("-linux") && !host;
    if given { 6 } else { RUNNER }
}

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

/// What one check came to.
#[derive(Debug)]
pub struct Outcome {
    pub name: String,
    pub record: StepRecord,
    pub record_name: Name,
    pub seconds: f64,
}

/// How long each part of a step took, in the order they ran: so a slow step says where its
/// time went (time-to-explain strategy S4) rather than leaving it to be guessed.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Phases(Vec<Phase>);

/// What the Nix store gained while a step ran, phase by phase: a measurement, read from
/// the store's own numbering of what it registered, and no part of the step's key or its
/// pass. Nix fetched or built those paths for whoever asked while the phase ran: the
/// step, or anything else on the machine then, which this cannot tell apart. A path the
/// store had kept is not among them, so after a garbage collection the same step shows
/// what that cost it.
pub struct StoreWatch {
    /// The newest registration read and what the store held then, or why the store could
    /// not be read.
    last: Result<(u64, crate::nix::Held), String>,
    said: serde_json::Map<String, serde_json::Value>,
}

impl StoreWatch {
    pub fn start(nix: &dyn Nix) -> StoreWatch {
        StoreWatch {
            last: nix.registered(None).map(|read| (read.newest, read.held)),
            said: Default::default(),
        }
    }

    /// What the store gained and lost since the last mark, as `phase`, written to `record`
    /// at once, so that a step that ends early says what it got to.
    pub fn mark(&mut self, nix: &dyn Nix, phase: &str, record: &mut StepRecord) {
        if let Ok((after, before)) = self.last {
            match nix.registered(Some(after)) {
                Ok(read) => {
                    let added = crate::nix::Added::of(&read.after);
                    // What it held, and gained, and holds no more: removed. Which paths
                    // they were is not read, only how many and their bytes.
                    let removed = crate::nix::Held {
                        paths: (before.paths + added.paths as u64).saturating_sub(read.held.paths),
                        bytes: (before.bytes + added.bytes).saturating_sub(read.held.bytes),
                    };
                    let mut said = serde_json::to_value(added).expect("JSON");
                    said["removed"] = serde_json::to_value(removed).expect("JSON");
                    said["held"] = serde_json::to_value(read.held).expect("JSON");
                    self.said.insert(phase.into(), said);
                    self.last = Ok((read.newest, read.held));
                }
                Err(why) => self.last = Err(why),
            }
        }
        let mut said = self.said.clone();
        if let Err(why) = &self.last {
            said.insert("unread".into(), why.clone().into());
        }
        record.observe("store", serde_json::Value::Object(said));
    }
}

impl Phases {
    /// Run `f`, recording how long it took as `phase`.
    pub fn time<T>(&mut self, phase: &'static str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let value = f();
        self.0.push(Phase {
            phase: phase.into(),
            seconds: started.elapsed().as_secs_f64(),
        });
        value
    }

    /// Record that `phase` took from `began` to now.
    pub(crate) fn since(&mut self, phase: &'static str, began: Instant) {
        self.0.push(Phase {
            phase: phase.into(),
            seconds: began.elapsed().as_secs_f64(),
        });
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.iter().map(|p| p.phase.as_str()).collect()
    }
}

#[derive(Debug)]
pub struct Report {
    pub run: String,
    pub run_dir: PathBuf,
    pub system: String,
    pub outcomes: Vec<Outcome>,
    /// Whether the run was interrupted.
    pub interrupted: bool,
    /// How long evaluating the flake took, before any step, when the command measured it.
    pub evaluated: Option<f64>,
    /// The passes this run ran again and how many it contradicted, then the same of every
    /// run recorded in the state folder; none unless the run was asked to recheck.
    pub rechecked: Option<(Tally, Tally)>,
    /// The claims of the commit the run was at, judged again, when a claim judged by
    /// metrics was unobserved (`crate::claims::judge_again`): a measurement read now may
    /// bear it out.
    pub claims: Option<Result<crate::claims::Judgement, String>>,
    /// What the run was of (docs/design.md, A run's subject); none for a folder in no Git
    /// repository.
    pub subject: Option<runs::Subject>,
    /// The files that were in the working tree when the run began and are no part of it
    /// (`crate::subject::left_out`).
    pub left_out: Vec<String>,
}

/// Why a step ran, each part by itself, from the `reuse` of its record: a file that changed
/// wherever its key holds it, and otherwise the part of the key.
fn reasons(reuse: &serde_json::Value) -> BTreeSet<String> {
    let words = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|word| word.as_str().map(str::to_owned))
            .collect()
    };
    match reuse["outcome"].as_str() {
        Some("miss") => {}
        Some("first_run") => return BTreeSet::from(["no earlier pass".to_owned()]),
        Some(other) => return BTreeSet::from([other.replace('_', " ")]),
        None => return BTreeSet::new(),
    }
    let mut found = BTreeSet::new();
    let consumed = reuse["consumed"].as_array().map(Vec::as_slice).unwrap_or_default();
    // The parts of a key that hold files, each with the lists of those that changed.
    let held: [(&str, Vec<&serde_json::Value>); 3] = [
        ("inputs", vec![&reuse["files"]]),
        ("item", vec![&reuse["item"]["files"]]),
        ("consumes", consumed.iter().map(|one| &one["files"]).collect()),
    ];
    for part in words(&reuse["changed"]) {
        let lists = held.iter().find(|(name, _)| *name == part).map(|(_, lists)| lists);
        let files: Vec<String> = lists
            .into_iter()
            .flatten()
            .flat_map(|files| ["added", "removed", "changed"].map(|how| words(&files[how])))
            .flatten()
            // An input that is one file has no name of its own.
            .filter(|file| file != ".")
            .collect();
        let moved = if files.is_empty() { vec![part] } else { files };
        found.extend(moved.into_iter().map(|what| format!("{what} changed")));
    }
    found
}

impl Report {
    /// What most of the checks that ran have in common as the reason, in one line, when at
    /// least half of them share one: one changed file in every key is a different thing to
    /// look at from many changes. None when nothing ran.
    pub fn ran_for(&self) -> Option<String> {
        let ran: Vec<&serde_json::Value> = self
            .outcomes
            .iter()
            .filter(|o| o.record.state != State::Reused)
            .filter_map(|o| o.record.output.get("reuse"))
            .collect();
        let mut shared: BTreeMap<String, usize> = BTreeMap::new();
        for reuse in &ran {
            for reason in reasons(reuse) {
                *shared.entry(reason).or_default() += 1;
            }
        }
        // Of two as common, the first by name, so that the same run says the same.
        let (reason, count) = shared
            .into_iter()
            .max_by(|(a, m), (b, n)| m.cmp(n).then_with(|| b.cmp(a)))?;
        (count * 2 >= ran.len()).then(|| format!("{count} of the {} that ran: {reason}", ran.len()))
    }

    pub fn all_passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.record.state.is_success())
    }

    /// What did not pass, each by its name and how it ended, in one line; none when all did.
    /// A run ends by saying it, since the end is what is read of a long output.
    pub fn short_of(&self) -> Option<String> {
        let short: Vec<String> = self
            .outcomes
            .iter()
            .filter(|o| !o.record.state.is_success())
            .map(|o| format!("{} ({:?})", o.name, o.record.state))
            .collect();
        (!short.is_empty()).then(|| format!("{} of {}: {}", short.len(), self.outcomes.len(), short.join(", ")))
    }

    /// Whether every check that did not pass said it could not observe now (`notNow`), and
    /// one at least did: nothing failed, and something is left for the next look.
    pub fn only_not_now(&self) -> bool {
        let not_now = |o: &Outcome| o.record.cause.as_ref().is_some_and(|c| c.code == "not_now");
        !self.all_passed() && self.outcomes.iter().all(|o| o.record.state.is_success() || not_now(o))
    }
}

/// Say in a step's record which of its inputs the machine's observer saw its command open
/// or ask about (`output.inputs_read`, `by` the observer), and keep them for the check's
/// next run to predict from when the command ended well.
///
/// `within` is every path the step's processes opened or asked about in the folder the
/// command worked in; those that are files of the check's inputs are what it read of them.
/// A check that keeps a cache is kept only from an observer that covers `look`: a build
/// that finds its work done opens none of its sources, and asks about each.
fn observed_reads(
    store: &Records,
    run: &str,
    spec: &Spec,
    record: &mut StepRecord,
    within: BTreeSet<String>,
    covers: &[String],
    passed: bool,
) {
    let Some(key) = record.key.clone() else { return };
    let pass = format!("passes/{key}.json");
    // The inputs' files, from the manifest the pass names: only a pass is compared with.
    let files: Option<BTreeSet<String>> = files::json::<serde_json::Value>(&store.root().join(&pass))
        .and_then(|pass| pass["inputs_manifest"].as_str().map(str::to_owned))
        .and_then(|manifest| read_manifest(store, &manifest).ok())
        .map(|manifest| {
            manifest
                .entries
                .into_iter()
                .filter(|(_, entry)| matches!(entry, provable_judgement::Entry::File { .. }))
                .map(|(path, _)| path)
                .collect()
        });
    let Some(files) = files else { return };
    let looks = covers.iter().any(|kind| kind == "look");
    if !spec.cache.is_empty() && !looks {
        return;
    }
    let seen = provable_observation::reads::Seen {
        files: files.len(),
        read: within.into_iter().filter(|path| files.contains(path)).collect(),
    };
    let read = json!({ "files": seen.files, "read": seen.read.len(), "by": "observer", "looks": looks });
    record.observe("inputs_read", read);
    if passed
        && let Err(error) = provable_observation::reads::keep(
            store.root(),
            &spec.name,
            &pass,
            run,
            &seen,
            provable_observation::reads::OBSERVED,
        )
    {
        record.observe("inputs_read_error", error);
    }
}

/// A check that borrowed a service and did not leave it as it was: its step fails by that,
/// though its command passed. The pass, when there is one, stands: it is true of the commit,
/// and what is wrong is the machine, which the step's cause says and no later run hides.
fn returned(record: &mut StepRecord) {
    let not_returned: Vec<String> = record
        .output
        .get("borrows")
        .and_then(|borrows| borrows["not_returned"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|why| why.as_str().map(str::to_owned))
        .collect();
    if not_returned.is_empty() || !record.state.is_success() {
        return;
    }
    record.state = State::Failed;
    record.cause = Some(Cause {
        code: "service_not_returned".into(),
        summary: format!(
            "{} passed, and a service it borrowed is not as it was: {}",
            record.step,
            not_returned.join("; ")
        ),
        details: json!({ "not_returned": not_returned }),
        see: vec![],
    });
}

pub(crate) fn cause(
    code: &str,
    summary: impl Into<String>,
    details: serde_json::Value,
    see: Vec<String>,
) -> Option<Cause> {
    Some(Cause {
        code: code.into(),
        summary: summary.into(),
        details,
        see,
    })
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
    let (state, run) =
        provable_observation::sample::begin_as(&options.state, &provable_observation::sample::made(), manner.attempt)?;
    // The store, held shared from before the flake is evaluated (which writes derivations
    // nothing roots) until every output is held: no collection runs meanwhile.
    let store = held_store(
        nix.store(),
        &options.cache.root,
        &format!("run {run} in {}", roots::named(&options.flake)),
    );
    let mut publishing = None;
    let collected = store.as_ref().and_then(|store| store.waited);
    let report = check_begun(nix, options, manner, (&state, &run), collected, &mut publishing);
    provable_observation::sample::ended(&state, &run, &report);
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
/// (`roots::store`, `collect::lock_folder`), or none when the folder of its lock cannot
/// hold it (one that cannot be made, say): the run goes on, said on standard error, as it
/// would with no lock to keep.
pub(crate) fn held_store(store: &str, cache: &Path, holder: &str) -> Option<roots::Store> {
    let folder = crate::collect::lock_folder(store, cache);
    roots::store(&folder, holder)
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
struct Taken {
    system: String,
    subject: Option<runs::Subject>,
    /// Every check the flake declares.
    specs: Vec<Spec>,
    /// The flake as it was evaluated.
    reference: String,
    /// What the passes are of, from the subject that was evaluated and nothing read since:
    /// evidence for explain, never part of a key. A snapshot is of its parent, changed.
    source: Option<Source>,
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

/// `wanted`, and every check that one of them follows.
pub(crate) fn with_followed(specs: &[Spec], mut wanted: Vec<String>) -> Vec<String> {
    let mut next = 0;
    while let Some(name) = wanted.get(next).cloned() {
        for producer in specs.iter().filter(|s| s.name == name).flat_map(before) {
            if !wanted.iter().any(|existing| existing == producer) {
                wanted.push(producer.to_owned());
            }
        }
        next += 1;
    }
    wanted
}

/// That every one of `only` is a check of `declared`, or a member of one.
pub(crate) fn known(declared: &[Spec], only: &[String]) -> Result<(), String> {
    let unknown: Vec<_> = only.iter().filter(|n| named(declared, n).is_none()).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let known: Vec<_> = declared.iter().map(|s| s.name.as_str()).collect();
    Err(format!("no check named {unknown:?}; the flake declares {known:?}"))
}

/// The checks a run is asked for, among those declared.
struct Chosen {
    /// Those to look at: the ones asked for, and what they follow, since a check needs the
    /// outputs it consumes.
    specs: Vec<Spec>,
    /// The checks named whole: naming one asks for its outputs, unless the run was told
    /// which to keep.
    whole: Vec<String>,
    /// The members named of each family that is not named whole.
    members: BTreeMap<String, Vec<String>>,
}

impl Chosen {
    fn of(declared: &[Spec], only: &[String]) -> Result<Chosen, String> {
        let mut whole: Vec<String> = vec![];
        let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut wanted: Vec<String> = vec![];
        known(declared, only)?;
        for (spec, item) in only.iter().filter_map(|name| named(declared, name)) {
            match item {
                Some(item) => members.entry(spec.name.clone()).or_default().push(item.to_owned()),
                None => whole.push(spec.name.clone()),
            }
            if !wanted.contains(&spec.name) {
                wanted.push(spec.name.clone());
            }
        }
        members.retain(|family, _| !whole.contains(family));
        if only.is_empty() {
            // A check that runs of itself (`on.every`) runs when it is due or named, and one
            // that runs only when named (`on.named`) when named: neither in a run of every
            // check, unless a check that does run follows it.
            let every = declared.iter().filter(|s| !s.on.apart());
            wanted = every.map(|s| s.name.clone()).collect();
        }
        let wanted = with_followed(declared, wanted);
        let specs = declared.iter().filter(|s| wanted.contains(&s.name)).cloned().collect();
        Ok(Chosen { specs, whole, members })
    }
}

/// Every check after the checks whose outputs it consumes; of the rest, what observes what
/// the claims of `commit` predict first (its named tests, its metrics), then what failed
/// last, then the quickest, by what earlier runs here recorded.
fn in_order(state: &Path, flake: &Path, commit: Option<&str>, specs: &[Spec]) -> Result<Vec<Spec>, String> {
    let names: Vec<String> = specs.iter().map(|spec| spec.name.clone()).collect();
    let mut ranked = ranks(state, &names);
    let claimed: Vec<String> = match commit {
        Some(commit) => {
            let message = crate::git::git(flake, &["log", "-1", "--format=%B", commit]).unwrap_or_default();
            let claims = crate::claims::claims(&message);
            // A test by each of its words (a trailer may name its file too); a metric by its
            // name, its way (`down`, `up`) no part of it.
            let tests = claims.tests.iter().flat_map(|test| test.split_whitespace());
            let metrics = claims.metrics.iter();
            let metrics = metrics.filter_map(|metric| metric.split_whitespace().next());
            tests.chain(metrics).map(str::to_owned).collect()
        }
        None => vec![],
    };
    // And what those follow, so nothing holds them back.
    let predicted = predicting(state, &names, &claimed).into_iter().collect();
    for name in with_followed(specs, predicted) {
        ranked.entry(name).or_default().predicted = true;
    }
    let order = order_by(specs, &ranked)?.into_iter();
    let specs: Vec<Spec> = order.map(|index| specs[index].clone()).collect();
    // A check's name is one record-name segment, so it names files and never a path.
    for spec in &specs {
        if spec.name.contains('/') || Name::new(&spec.name).is_err() || spec.command.is_empty() {
            return Err(format!(
                "check {:?}: a name is ASCII letters, digits, '.', '_' and '-', not starting with '.', \
                 and a command has a program",
                spec.name
            ));
        }
    }
    Ok(specs)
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

type Observing = Result<provable_observation::observer::Observer, String>;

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

    crate::passes::settle(state)?;
    let store = Records::new(state, &options.cache.root);
    let nothing = Default::default();
    let given = manner.given.unwrap_or(&nothing);
    let given = crate::inputs::take(nix, &store, &taken.specs, &options.only, given)?;
    let chosen = Chosen::of(&crate::inputs::without_theirs(&taken.specs, &given), &options.only)?;
    // What stands in for a check's outputs is there: the check has its place in the order,
    // and no step.
    let mut specs = in_order(state, &flake, taken.commit(), &chosen.specs)?;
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
        true => Some(roots::run_lock(&options.cache.root, holder, run).map_err(|e| e.to_string())),
    };
    // A run its observer watches runs one step at a time, since the observer says what a
    // step's processes did by when they did it; so does a recheck, which spends a time it is
    // given check by check.
    let alone = observing.is_some() || manner.until.is_some();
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
    let mut going = Going {
        complete: given.keys().cloned().collect(),
        made: given,
        ..Default::default()
    };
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

/// The steps of a run: what each is made with, the same for all of them.
struct Steps<'a> {
    nix: &'a dyn Nix,
    options: &'a Options,
    until: Option<Within<'a>>,
    state: &'a Path,
    run: &'a str,
    run_dir: &'a Path,
    store: &'a Records,
    flake: &'a Path,
    /// Whose outputs those of the run are held as: the checkout's, or those of the state
    /// folder of the runs that were given something.
    holder: &'a Path,
    taken: &'a Taken,
    chosen: &'a Chosen,
    /// The checks to look at, in the order they run.
    specs: &'a [Spec],
    /// The checks whose outputs are to be here when the run ends, whatever reads them.
    offered: &'a [String],
    provable: &'a str,
    /// Whether the flake asks for provable's own confinement: asked of the run's subject, and
    /// only when a step needs the answer.
    confined_only: (String, std::sync::OnceLock<bool>),
    /// How many run at once.
    capacity: usize,
    /// How long the run took to evaluate the flake, and what it waited for before its first
    /// step: a collection, and another run in this checkout (or why that could not be told).
    evaluated: f64,
    collected: Option<f64>,
    waited: Option<Result<Option<f64>, String>>,
}

/// How far a run has got.
#[derive(Default)]
struct Going {
    /// The steps known so far, in the order they may start: a check's steps are known once
    /// every check it follows has ended, since a family's members are what its producer made.
    queued: Vec<Queued>,
    /// Of each check whose steps are known, how many there are, how many have ended, and
    /// whether all of those passed.
    counted: BTreeMap<String, (usize, usize, bool)>,
    /// The steps that run, by index, how many have started, and those that ended.
    running: Vec<usize>,
    started: u32,
    ended: BTreeSet<String>,
    /// The checks whose steps have all ended, and those of them whose steps all passed.
    complete: BTreeSet<String>,
    passed: BTreeSet<String>,
    /// What each check that passed in this run made, for the checks that consume it.
    made: BTreeMap<String, Made>,
    outcomes: Vec<Outcome>,
    tally: Tally,
}

impl Going {
    /// The steps to start now, in priority order: the order the checks run in, and a family's
    /// members in theirs, whenever each became known. Why each other one waits is kept.
    fn next(&mut self, capacity: usize) -> Vec<usize> {
        let mut ranked: Vec<usize> = (0..self.queued.len()).collect();
        ranked.sort_by_key(|index| self.queued[*index].priority);
        let tasks: Vec<crate::schedule::Task> = ranked.iter().map(|index| self.queued[*index].task.clone()).collect();
        let running: Vec<usize> = self
            .running
            .iter()
            .filter_map(|index| ranked.iter().position(|ranked| ranked == index))
            .collect();
        let (start, waits) = crate::schedule::next(&tasks, &self.ended, &running, capacity);
        for (at, wait) in waits {
            let waited = &mut self.queued[ranked[at]].waited;
            if !waited.contains(&wait) {
                waited.push(wait);
            }
        }
        start.into_iter().map(|at| ranked[at]).collect()
    }

    /// The names of the steps that run.
    fn names(&self) -> Vec<String> {
        let running = self.running.iter();
        running.map(|index| self.queued[*index].task.name.clone()).collect()
    }

    /// Count a step of `family` that ended.
    fn count(&mut self, family: &str, well: bool) {
        let (total, ended, all_passed) = self.counted.get_mut(family).expect("a known check");
        *ended += 1;
        *all_passed &= well;
        if *ended == *total {
            self.complete.insert(family.to_owned());
            if *all_passed {
                self.passed.insert(family.to_owned());
            }
        }
    }
}

/// The threads of the steps that run, by the step's index.
type Threads<'scope> = BTreeMap<usize, std::thread::ScopedJoinHandle<'scope, ()>>;

impl<'a> Steps<'a> {
    /// Run every step, each once all it follows have ended, `capacity` at a time.
    fn run(&self, going: &mut Going, observing: Option<&Observing>) -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel::<Ran>();
        std::thread::scope(|scope| {
            let mut threads = Threads::new();
            loop {
                self.learn(going);
                for index in going.next(self.capacity) {
                    threads.insert(index, self.start(scope, going, index, sender.clone())?);
                }
                if going.running.is_empty() {
                    // Nothing runs and nothing could start: every step has ended.
                    return Ok(());
                }
                let ran = next_ended(&receiver, &mut threads)?;
                threads.remove(&ran.index);
                self.ended(going, ran, observing)?;
            }
        })
    }

    /// Queue the steps of every check whose steps can be known now: each check it follows has
    /// ended.
    fn learn(&self, going: &mut Going) {
        while let Some((rank, family)) = self.specs.iter().enumerate().find(|(_, family)| {
            !going.counted.contains_key(&family.name) && before(family).all(|p| going.complete.contains(p))
        }) {
            let steps = steps_of(
                family,
                &going.made,
                &going.passed,
                self.store,
                &self.taken.specs,
                &self.chosen.members,
            );
            going.counted.insert(family.name.clone(), (steps.len(), 0, true));
            if steps.is_empty() {
                going.complete.insert(family.name.clone());
                going.passed.insert(family.name.clone());
            }
            for (member, (spec, given)) in steps.into_iter().enumerate() {
                going.queued.push(Queued {
                    priority: (rank, member),
                    task: crate::schedule::Task {
                        name: spec.name.clone(),
                        follows: vec![],
                        holds: holds(&spec),
                        // An exclusive check runs with no other step of this run beside it;
                        // the machine's lock keeps every other run's steps out.
                        alone: spec.alone,
                    },
                    family: family.name.clone(),
                    spec,
                    given: Some(given),
                    known: Instant::now(),
                    waited: vec![],
                });
            }
        }
    }

    /// Whether the check `name` is to be tried again though it has a pass. Asked of the checks
    /// named, when any is: one that runs only to give a named check its outputs is not tried
    /// again for that.
    fn rechecks(&self, name: &String) -> bool {
        let Chosen { whole, members, .. } = self.chosen;
        self.options.recheck && (self.options.only.is_empty() || whole.contains(name) || members.contains_key(name))
    }

    /// Start the step at `index` on a thread of its own, which sends what it came to.
    fn start<'scope>(
        &'scope self,
        scope: &'scope std::thread::Scope<'scope, '_>,
        going: &mut Going,
        index: usize,
        sender: std::sync::mpsc::Sender<Ran>,
    ) -> Result<std::thread::ScopedJoinHandle<'scope, ()>, String> {
        let options = self.options;
        let beside = going.names();
        going.running.push(index);
        going.started += 1;
        let position = going.started;
        let queued = &mut going.queued[index];
        let (spec, family) = (queued.spec.clone(), queued.family.clone());
        let given = queued.given.take().expect("a step starts once");
        let scheduled = json!({
            "waited_seconds": queued.known.elapsed().as_secs_f64(),
            "waited_for": queued.waited,
            "beside": beside,
            "capacity": self.capacity,
        });
        let record_name = Name::new(format!("runs/{}/steps/{position:02}_{}.json", self.run, spec.name))
            .map_err(|e| format!("check {:?}: {e}", spec.name))?;
        // The scratch folder an earlier failure of this check kept is of no use once the
        // check is looked at again; and one whose check has not run for its time to live goes
        // too. So a check keeps at most one, its latest failure's.
        let kept = scratch::kept(&options.cache.root, self.flake, &spec.name);
        let mut scratched = serde_json::Map::new();
        if !options.interrupted.load(Ordering::SeqCst) {
            match scratch::forget(&kept) {
                Ok(None) => {}
                Ok(Some(removed)) => drop(scratched.insert("removed".into(), removed.into())),
                Err(error) => drop(scratched.insert("remove_error".into(), error.to_string().into())),
            }
            match scratch::expire(&options.cache.root, SystemTime::now()) {
                Ok(expired) if expired.is_empty() => {}
                Ok(expired) => drop(scratched.insert("expired".into(), json!(expired))),
                Err(error) => drop(scratched.insert("expire_error".into(), error.to_string().into())),
            }
        }
        // Whether it runs although it has a pass, when that pass's outputs are gone. Asked
        // now that what it consumes is known: before that, a check behind one that had to run
        // could not be told from one that must run too. Behind another run none is made
        // again: that is not what the run is for. In a run that was given something every one
        // is, since what the passes say of a check that did not run is not asked.
        let demanded = spec.outputs.is_some()
            && self.until.is_none()
            && (self.holder != self.flake || demanded(self, &going.complete).contains(&spec.name));
        Ok(scope.spawn(move || {
            let started = Instant::now();
            let mut phases = Phases::default();
            let step = Step {
                nix: self.nix,
                store: self.store,
                cache: &options.cache,
                interrupted: &options.interrupted,
                recheck: self.rechecks(&family),
                until: self.until,
                confined_only: &self.confined_only,
                flake: self.flake,
                root: &check_root(&options.cache.root, self.flake, &family),
                outputs_root: &outputs_root(&options.cache.root, self.holder, &spec.name),
                demanded,
                run: self.run,
                run_dir: self.run_dir,
                system: &self.taken.system,
                source: self.taken.source.as_ref(),
                provable: self.provable,
                position,
                spec: &spec,
                record_name: &record_name,
            };
            let record = step.run(given, &mut phases);
            // A step that ended is always said, so the run does not wait for it.
            let _ = sender.send(Ran {
                index,
                record,
                record_name,
                phases,
                scratched,
                scheduled,
                kept,
                started,
            });
        }))
    }

    /// A step that ended: its record says what was seen of it, and is written; and what it
    /// made is there for the checks that follow it.
    fn ended(&self, going: &mut Going, ran: Ran, observing: Option<&Observing>) -> Result<(), String> {
        let Ran {
            index,
            mut record,
            record_name,
            phases,
            mut scratched,
            scheduled,
            kept,
            started,
        } = ran;
        going.running.retain(|running| *running != index);
        let (spec, family) = (going.queued[index].spec.clone(), going.queued[index].family.clone());
        going.ended.insert(spec.name.clone());
        if let Some(observing) = observing {
            self.observed(observing, &spec, &mut record);
        }
        // A pass run again: whether it ended as the pass says is recorded, and a failure
        // under the same key is said as what it is.
        if let Err(error) = rechecked(self.store, self.run, &mut record, &mut going.tally) {
            record.observe("recheck_error", error);
        }
        returned(&mut record);
        if record.state.is_success()
            && let Some(outputs) = record.output.get("outputs")
            && let (Some(path), Some(manifest)) = (outputs["path"].as_str(), outputs["manifest"].as_str())
        {
            let made = Made {
                consumed: Consumed {
                    check: spec.name.clone(),
                    path: path.into(),
                    manifest: manifest.into(),
                },
                from: Origin::Step(record_name.to_string()),
            };
            going.made.insert(spec.name.clone(), made);
        }
        // What the step left of its scratch folder is kept, and named so that it can be
        // removed later.
        let folder = scratch_folder(self.run, &spec.name);
        if folder.exists() {
            scratched.insert("kept".into(), folder.display().to_string().into());
            if let Err(error) = scratch::remember(&kept, &folder) {
                scratched.insert("unnamed".into(), error.to_string().into());
            }
        }
        if !scratched.is_empty() {
            record.observe("scratch", scratched);
        }
        record.observe("phases", json!(&phases));
        // What it waited for before it started, and what ran beside it.
        record.observe("scheduled", scheduled);
        // A check that runs of itself says how often, so when it is next due can be
        // judged from its records alone (`provable status`).
        if let Some(every) = spec.on.every {
            record.observe("on", json!({ "every": every }));
        } else if spec.on.named {
            record.observe("on", json!({ "named": true }));
        }
        self.beginning(&mut record);
        // The step's end, among its events before its record: a reader that sees the
        // record has seen the event. Every step says it, whether or not anything ran.
        let ended = json!({
            "kind": "step",
            "check": spec.name,
            "phase": "ended",
            "state": record.state,
            "seconds": started.elapsed().as_secs_f64(),
        });
        if let Err(error) = crate::events::say(self.run_dir, &spec.name, ended) {
            record.observe("event_error", error.to_string());
        }
        // The numbers its command sent, kept when its events are gone; before its record
        // too, for the same reason.
        if !record.processes.is_empty()
            && let Err(error) = provable_observation::measured::keep(self.state, &record)
        {
            record.observe("measurement_error", error);
        }
        let of_it = |e: &dyn std::fmt::Display| format!("check {}: {e}", spec.name);
        let bytes = record.encode().map_err(|e| of_it(&e))?;
        self.store.create(&record_name, &bytes).map_err(|e| of_it(&e))?;
        going.count(&family, record.state.is_success());
        going.outcomes.push(Outcome {
            name: spec.name.clone(),
            record,
            record_name,
            seconds: started.elapsed().as_secs_f64(),
        });
        Ok(())
    }

    /// What went before the run's first step, once for the run: each step names it, so that a
    /// record read alone shows it.
    fn beginning(&self, record: &mut StepRecord) {
        record.observe("evaluation_seconds", self.evaluated);
        if let Some(seconds) = self.collected {
            record.observe("waited_for_collection_seconds", seconds);
        }
        match &self.waited {
            Some(Ok(Some(seconds))) => record.observe("waited_for_run_seconds", *seconds),
            Some(Err(error)) => record.observe("run_lock_error", error.clone()),
            _ => {}
        }
    }

    /// What the machine's observer saw of the step's command: the files its processes opened
    /// outside the step's own folders and the store. A step whose command did not run was not
    /// there to observe.
    fn observed(&self, observing: &Observing, spec: &Spec, record: &mut StepRecord) {
        let Some(process) = record.processes.first() else {
            return;
        };
        let started = provable_steps::millis(&process.started);
        let seen = observing.as_ref().map_err(String::clone).and_then(|observer| {
            let started = started.ok_or("the step does not say when its command started")?;
            let ended = process.ended.as_deref().and_then(provable_steps::millis);
            let named = |folder: PathBuf| folder.canonicalize().unwrap_or(folder);
            let own = [
                scratch_folder(self.run, &spec.name),
                self.options.cache.root.clone(),
                PathBuf::from(self.nix.store()),
            ]
            .map(named);
            // The folder the command worked in, as the system names it.
            let worked = named(PathBuf::from(&process.directory));
            // What the step's confinement hid: a read there that failed is one it refused.
            // All but what is named.
            let reads = record.output.get("reads").and_then(|reads| reads.as_str());
            let hidden = (reads == Some("named")).then(|| Path::new("/"));
            observer.step(started, ended.unwrap_or(started), &own, Some(&worked), hidden)
        });
        let passed = process.exit_code == Some(0);
        match seen {
            Ok((observed, within)) => {
                let covers = observed.covers.clone();
                record.observe("observed", serde_json::to_value(observed).unwrap_or_default());
                // What the step read of its inputs, as the observer saw it, in place of what
                // access times showed: kept for the check's next run to predict from (`reads`).
                if let Some(within) = within {
                    observed_reads(self.store, self.run, spec, record, within, &covers, passed);
                }
            }
            Err(why) => record.observe("observed", json!({ "not_observed": why })),
        }
    }
}

/// The next step to end. A step's thread that ended without saying so panicked: its panic is
/// the run's, rather than a wait that never ends.
fn next_ended(receiver: &std::sync::mpsc::Receiver<Ran>, threads: &mut Threads) -> Result<Ran, String> {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(ran) => return Ok(ran),
            // One that ended and said so is joined here and read from the channel next.
            Err(RecvTimeoutError::Timeout) => {
                let finished: Vec<usize> = threads
                    .iter()
                    .filter(|(_, thread)| thread.is_finished())
                    .map(|(index, _)| *index)
                    .collect();
                for thread in finished.iter().filter_map(|index| threads.remove(index)) {
                    if let Err(panic) = thread.join() {
                        std::panic::resume_unwind(panic);
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the run's steps stopped saying what became of them".into());
            }
        }
    }
}

/// The scratch folder of the step `name` of `run`, under the system's temporary folder.
pub(crate) fn scratch_folder(run: &str, name: &str) -> PathBuf {
    scratch::run_folder(run).join(name)
}

/// What `spec`'s key binds on `system`, given the outputs it consumes and, for a member of a
/// family (whose `spec` has the member's name), its item.
pub fn key_inputs(spec: &Spec, system: &str, consumes: BTreeMap<String, Consumed>, item: Option<Item>) -> KeyInputs {
    KeyInputs {
        check: spec.name.clone(),
        system: system.into(),
        command: spec.command.clone(),
        inputs: spec.inputs.clone(),
        shell: spec.shell.as_ref().map(|s| s.path.clone()),
        env: spec.env.clone(),
        outputs: spec.outputs.clone(),
        consumes,
        copies: {
            let mut copies = spec.copies.clone();
            copies.sort();
            copies.dedup();
            copies
        },
        item,
        generates: spec.generates.clone(),
        host: spec.host,
        network: spec.network,
        gpu: spec.gpu,
        borrows: spec.borrows.clone(),
        selected: spec.selected.clone(),
        runner: runner(system, spec.host),
    }
}

/// For a confined check whose `pass` is found on a machine with a version of the system it
/// has not passed on: the version the pass was made on, when it says, and the machine's. A
/// host check asks more of the machine than a version says, and says so by being one.
pub(crate) fn system_updated(
    nix: &dyn Nix,
    store: &Records,
    spec: &Spec,
    pass: &Pass,
) -> Option<(Option<String>, String)> {
    if spec.host {
        return None;
    }
    let now = nix.system_version()?;
    if pass.system_version.as_ref() == Some(&now) || store.passed_on(&pass.key.to_string(), &now) {
        return None;
    }
    Some((pass.system_version.clone(), now))
}

/// The checks that have a pass whose outputs the store no longer has and that must make
/// them again: one named on the command line (`asked`), and one whose outputs a check that
/// may run consumes. Read from records and the store, as they are when it is asked. A check
/// may run when it or a member of it has no pass or one that is not taken (its newest run
/// failed, it has not passed on the system's version, or `rechecks` says that it is to be
/// tried again), when a check it consumes from may run (its outputs are then not known yet),
/// or when it is itself to make its outputs again. One of `ended` ran in this run or was
/// reused, and does not run again. `specs` are in an [`order`].
fn demanded(steps: &Steps, ended: &BTreeSet<String>) -> BTreeSet<String> {
    let (nix, store, specs, declared, system, asked) = (
        steps.nix,
        steps.store,
        steps.specs,
        &steps.taken.specs,
        steps.taken.system.as_str(),
        steps.offered,
    );
    let nix_store = nix.store();
    let (mut may_run, mut gone): (BTreeSet<&str>, BTreeSet<&str>) = (BTreeSet::new(), BTreeSet::new());
    for spec in specs {
        let over = ended.contains(&spec.name);
        // The pass under a key, when it is one that would be taken.
        let taken = |key: &provable_judgement::Key| {
            let pass = find_pass(store, key).ok()??;
            let stands = seen_since(store, &key.to_string()).newest_failed.is_none()
                && system_updated(nix, store, spec, &pass).is_none();
            (over || stands).then_some(pass)
        };
        let stands = || -> Option<bool> {
            if !over && (spec.always || steps.rechecks(&spec.name)) {
                return None;
            }
            let consumed = consumed_from_passes(store, nix_store, declared, system, spec).ok()?;
            if spec.each.is_empty() {
                let key = key_inputs(spec, system, consumed, None).key(nix_store).ok()?;
                let outputs = taken(&key)?.outputs;
                return Some(outputs.is_some_and(|outputs| fs::symlink_metadata(outputs.path).is_err()));
            }
            // Nothing consumes a member's outputs, so none is ever needed again.
            for member in members_from_passes(store, nix_store, declared, system, spec).ok()? {
                let unit = member_spec(spec, &member);
                let key = key_inputs(&unit, system, consumed.clone(), Some(member.item))
                    .key(nix_store)
                    .ok()?;
                taken(&key)?;
            }
            Some(false)
        };
        match stands() {
            _ if producers(spec).any(|producer| may_run.contains(producer)) => may_run.insert(&spec.name),
            None => may_run.insert(&spec.name),
            Some(true) => gone.insert(&spec.name),
            Some(false) => false,
        };
    }
    let mut demanded: BTreeSet<String> = asked
        .iter()
        .filter(|name| gone.contains(name.as_str()))
        .cloned()
        .collect();
    loop {
        let before = demanded.len();
        for spec in specs {
            let runs = may_run.contains(spec.name.as_str())
                || demanded.contains(&spec.name)
                || producers(spec).any(|producer| demanded.contains(producer));
            if runs {
                demanded.extend(
                    producers(spec)
                        .filter(|producer| gone.contains(*producer))
                        .map(str::to_owned),
                );
            }
        }
        if demanded.len() == before {
            return demanded;
        }
    }
}

/// Why a check could not be prepared: a cause code, a summary and details.
#[derive(Debug)]
pub struct Refused {
    pub code: &'static str,
    pub summary: String,
    pub details: serde_json::Value,
}

/// What a check that passed made, or what was given in its place, as the checks that consume
/// it take it.
#[derive(Debug, Clone)]
pub(crate) struct Made {
    pub consumed: Consumed,
    pub from: Origin,
}

/// Where a run has a check's outputs from, so a consumer's record leads there.
#[derive(Debug, Clone)]
pub enum Origin {
    /// The step record that made or reused them.
    Step(String),
    /// The folder that was given in their place.
    Given(PathBuf),
}

impl Origin {
    /// Say it in `named`, what a step's record says of what it was given.
    pub(crate) fn say(&self, named: &mut serde_json::Value) {
        match self {
            Origin::Step(step) => named["step"] = json!(step),
            Origin::Given(folder) => named["given"] = json!(folder),
        }
    }
}

/// What a step is given: the outputs it consumes, by variable, and for a member of a family
/// its item; or why it cannot run, and the state that leaves it in.
pub(crate) type Given = Result<(Vec<(String, Made)>, Option<Member>), (State, Refused)>;

/// A step known to the run, started or not.
struct Queued {
    /// Its place among the steps: its check's in the run's order, then its own in the check.
    priority: (usize, usize),
    task: crate::schedule::Task,
    /// The check it is a step of.
    family: String,
    spec: Spec,
    /// Taken when it starts.
    given: Option<Given>,
    /// When it became known, and every reason it was given to wait since.
    known: Instant,
    waited: Vec<crate::schedule::Wait>,
}

/// A step that ended, as its thread hands it back.
struct Ran {
    index: usize,
    record: StepRecord,
    record_name: Name,
    phases: Phases,
    scratched: serde_json::Map<String, serde_json::Value>,
    scheduled: serde_json::Value,
    kept: PathBuf,
    started: Instant,
}

/// What a step holds alone while it runs: each machine-wide lock it names, each service it
/// borrows, and its cache slot, which checks that keep folders share by name.
fn holds(spec: &Spec) -> Vec<String> {
    let mut held: Vec<String> = spec.exclusive.iter().map(|name| format!("exclusive:{name}")).collect();
    held.extend(spec.borrows.keys().map(|name| format!("service:{name}")));
    if !spec.cache.is_empty() {
        held.push(format!("slot:{}", spec.cache_slot.as_deref().unwrap_or(&spec.name)));
    }
    held
}
/// The steps `family` stands for, once every check it follows has ended: itself, or one for
/// each item of the outputs its family is made from. A check that cannot start is one step
/// that says why; so is a family whose items cannot be known.
fn steps_of(
    family: &Spec,
    made: &BTreeMap<String, Made>,
    passed: &BTreeSet<String>,
    store: &dyn Store,
    declared: &[Spec],
    chosen: &BTreeMap<String, Vec<String>>,
) -> Vec<(Spec, Given)> {
    let not_passed = |producer: &str| {
        let summary = format!(
            "{} did not start: {producer}, whose outputs it consumes, did not pass",
            family.name
        );
        let details = json!({ "producer": producer });
        (
            State::NotStarted,
            Refused {
                code: "producer_not_passed",
                summary,
                details,
            },
        )
    };
    // The outputs this check consumes, or the first producer that has none to give.
    let consumed: Result<Vec<(String, Made)>, (State, Refused)> = family
        .consumes
        .iter()
        .map(|(variable, producer)| match made.get(producer) {
            Some(made) => Ok((variable.clone(), made.clone())),
            None => Err(not_passed(producer)),
        })
        .collect();
    // A check it needs that did not pass in this run: it does not start, pass stored or
    // not, since what that check stands for does not hold now.
    let consumed = match family.needs.iter().find(|need| !passed.contains(*need)) {
        None => consumed,
        Some(need) => {
            let summary = format!("{} did not start: {need}, which it needs, did not pass", family.name);
            Err((
                State::NotStarted,
                Refused {
                    code: "needed_not_passed",
                    summary,
                    details: json!({ "needs": need }),
                },
            ))
        }
    };
    let alone = |given: Given| vec![(family.clone(), given)];
    match (family.each.values().next(), consumed) {
        (None, consumed) => alone(consumed.map(|consumed| (consumed, None))),
        (Some(_), Err(refused)) => alone(Err(refused)),
        (Some(source), Ok(consumed)) => match made.get(each_source(source).0) {
            None => alone(Err(not_passed(each_source(source).0))),
            Some(produced) => match members(store, declared, family, &produced.consumed) {
                Err(refused) => alone(Err((State::Failed, refused))),
                Ok(mut found) => {
                    let absent: Vec<&String> = chosen
                        .get(&family.name)
                        .into_iter()
                        .flatten()
                        .filter(|item| !found.iter().any(|m| &&m.item.name == item))
                        .collect();
                    if absent.is_empty() {
                        if let Some(chosen) = chosen.get(&family.name) {
                            found.retain(|m| chosen.contains(&m.item.name));
                        }
                        found
                            .into_iter()
                            .map(|mut member| {
                                member.origin = Some(produced.from.clone());
                                (member_spec(family, &member), Ok((consumed.clone(), Some(member))))
                            })
                            .collect()
                    } else {
                        let items: Vec<&String> = found.iter().map(|m| &m.item.name).collect();
                        let summary = format!(
                            "{} has no item {absent:?}: the outputs of {source} hold {items:?}",
                            family.name
                        );
                        let details = json!({ "absent": absent, "items": items, "outputs": produced.consumed.path });
                        alone(Err((
                            State::Failed,
                            Refused {
                                code: "no_such_item",
                                summary,
                                details,
                            },
                        )))
                    }
                }
            },
        },
    }
}

/// One member of a family: an item of a producer's outputs, and where it is.
#[derive(Debug, Clone)]
pub struct Member {
    pub item: Item,
    /// The item in the store, inside the producer's outputs.
    pub from: String,
    /// Where this run has the producer's outputs from, when a run found the member.
    pub origin: Option<Origin>,
}

/// The check a name given on the command line means, and for `<family>.<item>` the item:
/// a declared check's own name first, else the longest family name the name starts with.
pub fn named<'a, 'b>(specs: &'a [Spec], name: &'b str) -> Option<(&'a Spec, Option<&'b str>)> {
    if let Some(spec) = specs.iter().find(|s| s.name == name) {
        return Some((spec, None));
    }
    specs
        .iter()
        .filter(|s| !s.each.is_empty())
        .filter_map(|s| {
            let item = name.strip_prefix(&s.name)?.strip_prefix('.')?;
            (!item.is_empty()).then_some((s, Some(item)))
        })
        .max_by_key(|(s, _)| s.name.len())
}

/// `family` as the one member `member`: the same check under the member's name,
/// `<family>.<item>`, with the variables declared for that member beside the family's. Every
/// reader of a member (a run, the gate, `provable run`) takes it from here.
pub fn member_spec(family: &Spec, member: &Member) -> Spec {
    let mut spec = Spec {
        name: format!("{}.{}", family.name, member.item.name),
        ..family.clone()
    };
    if let Some(own) = spec.members.remove(&member.item.name) {
        spec.env.extend(own.env);
        spec.realise.extend(own.realise);
    }
    spec.members.clear();
    spec
}

/// The members of `family`, from the manifest of `produced`, the outputs of the check its
/// `each` names: one for each entry at the top of those outputs, in name order. Each item's
/// own manifest is stored, since a member's key names it. Outputs with no entry, an entry
/// whose name cannot name a step, and a member named as a declared check is are refused.
pub fn members(
    store: &dyn Store,
    declared: &[Spec],
    family: &Spec,
    produced: &Consumed,
) -> Result<Vec<Member>, Refused> {
    let (variable, source) = family.each.iter().next().expect("a family has each");
    let (producer, under) = each_source(source);
    let name = &family.name;
    let unreadable = |error: provable_records::Error| Refused {
        code: "passes_unreadable",
        summary: format!(
            "the manifest of the outputs of {producer}, whose items {name} runs on, cannot be read: {error}"
        ),
        details: json!({ "manifest": produced.manifest }),
    };
    let manifest = read_manifest(store, &produced.manifest).map_err(unreadable)?;
    let items = manifest.children(under);
    if items.is_empty() {
        return Err(Refused {
            code: "no_items",
            summary: format!("{name} has no members: the outputs of {source} hold nothing"),
            details: json!({ "outputs": produced.path }),
        });
    }
    // A declaration for no member would be read by nobody: a name misspelt, or an item gone.
    // For `<check>/<folder>`, a shared `members` entry is accepted when a sibling folder
    // projection of the same producer both declares and holds that item.
    let sibling_folders: Vec<(&Spec, Vec<String>)> = if under.is_some() {
        declared
            .iter()
            .filter_map(|other| {
                let (p, u) = each_source(other.each.values().next()?);
                (p == producer && u.is_some()).then(|| (other, manifest.children(u)))
            })
            .collect()
    } else {
        vec![]
    };
    let nobody: Vec<&String> = family
        .members
        .keys()
        .filter(|item| {
            !items.contains(item)
                && !sibling_folders.iter().any(|(other, children)| {
                    other.name != family.name && other.members.contains_key(*item) && children.contains(item)
                })
        })
        .collect();
    if !nobody.is_empty() {
        let held: Vec<String> = if under.is_some() {
            sibling_folders
                .into_iter()
                .flat_map(|(_, children)| children)
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect()
        } else {
            items.clone()
        };
        return Err(Refused {
            code: "no_such_item",
            summary: format!(
                "{name} declares `members` {nobody:?}, which are no items of the outputs of {source}; they hold {held:?}"
            ),
            details: json!({ "absent": nobody, "items": held, "outputs": produced.path }),
        });
    }
    for (item, own) in &family.members {
        if !items.contains(item) {
            continue;
        }
        if let Some(variable) = own.env.keys().find(|variable| family.env.contains_key(*variable)) {
            return Err(Refused {
                code: "env_refused",
                summary: format!(
                    "{name}: {variable:?} is declared for the whole family and for its member {item:?}; declare it once"
                ),
                details: json!({ "variable": variable, "item": item }),
            });
        }
    }
    let mut found = vec![];
    for item in items {
        let member = format!("{name}.{item}");
        let item_refused = |why: &str| Refused {
            code: "item_refused",
            summary: format!(
                "{name}: the item {item:?} of the outputs of {source} cannot be the step {member:?}; {why}"
            ),
            details: json!({ "item": item, "outputs": produced.path }),
        };
        if Name::new(&item).is_err() {
            return Err(item_refused(
                "an item's name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
            ));
        }
        if declared.iter().any(|s| s.name == member) {
            return Err(item_refused("a check of that name is declared"));
        }
        let target_path = match under {
            Some(dir) => manifest
                .resolve_internal(&format!("{dir}/{item}"))
                .map_err(|why| item_refused(&why))?,
            None => item.clone(),
        };
        let own = manifest.under(&target_path).expect("an entry in the manifest");
        found.push(Member {
            item: Item {
                variable: variable.clone(),
                check: producer.to_owned(),
                manifest: record_manifest(store, &own).map_err(unreadable)?.to_string(),
                name: item.clone(),
            },
            from: format!("{}/{target_path}", produced.path),
            origin: None,
        });
    }
    Ok(found)
}

/// The outputs `spec` consumes, read from its producers' stored passes: each producer's key
/// as the flake now gives it, the pass under that key, and the outputs that pass names.
/// Nothing runs. The error says which producer has no such pass. `specs` must be in an
/// [`order`], so no check consumes its own outputs.
pub fn consumed_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<BTreeMap<String, Consumed>, String> {
    let mut consumed = BTreeMap::new();
    for (variable, producer) in &spec.consumes {
        let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
        consumed.insert(variable.clone(), produced);
    }
    Ok(consumed)
}

/// The outputs of `producer`, which `consumer` reads, from its stored pass as the flake now
/// gives it. A family has no one pass, so it is never a producer ([`order`] refuses it).
fn produced_from_pass(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    consumer: &str,
    producer: &str,
) -> Result<Consumed, String> {
    let whose = format!("{producer}, whose outputs {consumer} consumes,");
    let declared = specs
        .iter()
        .find(|s| s.name == producer)
        .ok_or(format!("{whose} is not declared"))?;
    let theirs = consumed_from_passes(store, nix_store, specs, system, declared)?;
    let key = key_inputs(declared, system, theirs, None)
        .key(nix_store)
        .map_err(|error| format!("{whose} cannot be keyed: {error}"))?;
    let outputs = find_pass(store, &key)
        .map_err(|error| format!("the pass of {whose} cannot be read: {error}"))?
        .ok_or(format!("{whose} has no pass as it is now"))?
        .outputs
        .ok_or(format!("{whose} has a pass that names no outputs"))?;
    Ok(Consumed {
        check: producer.into(),
        path: outputs.path,
        manifest: outputs.manifest,
    })
}

/// The members of the family `spec`, read from its producer's stored pass: the pass names
/// the outputs, whose manifest lists the items. Nothing runs.
pub fn members_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<Vec<Member>, String> {
    let producer = spec
        .each
        .values()
        .next()
        .map(|source| each_source(source).0)
        .ok_or(format!("{} is not a family", spec.name))?;
    let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
    members(store, specs, spec, &produced).map_err(|refused| refused.summary)
}
