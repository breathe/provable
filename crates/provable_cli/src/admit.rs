//! `provable admit`: a commit taken to its target in one step.
//!
//! What a target requires on this machine's system is made, then judged: its checks run
//! (or their passes are reused), the flake's build entries are built and pushed (or found in
//! the binary cache), and the gate judges. All three are of one commit, named once at the
//! start, whatever the checkout does meanwhile. Each step is the command of its name, with
//! the same records; the first that does not succeed ends the run.
//!
//! What the target requires on another system is not made here: a machine of that system
//! runs its checks and builds. It is asked at the start, so that it works while this one
//! does, and the gate says what is missing.

use crate::binary_cache::CacheOverride;
use crate::build::{BuildOptions, BuildReport, LockOutcome, build_for};
use crate::cache::CacheConfig;
use crate::check::{Options, check_required};
use crate::gate::{Caller, GateOptions, GateReport};
use crate::nix::Nix;
use crate::phases::Phases;
use crate::report::Report;
use crate::step::cause;
use crate::subject::Of;
use provable_effect::channel::Published;
use provable_effect::refs::Turn;
use provable_judgement::declared::{Offered, Target};
use provable_judgement::schedule::Task;
use provable_observation::observer::Asked;
use provable_steps::admission::{Admission, Came};
use provable_steps::attempt::Place;
use provable_steps::runs::{OfAttempt, Subject};
use provable_steps::{Kind, State, StepRecord, timestamp};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Clone)]
pub struct AdmitOptions {
    pub flake: PathBuf,
    pub state: PathBuf,
    pub target: String,
    pub cache: CacheConfig,
    pub binary_cache: CacheOverride,
    /// How long the gate waits for another system's builds (see `GateOptions::wait`).
    pub wait: Option<std::time::Duration>,
    /// The machines the gate tells to look (see `GateOptions::hints`).
    pub hints: Vec<String>,
    pub interrupted: Arc<AtomicBool>,
    /// How many of the target's checks may run at once (see `check::Options::jobs`).
    pub jobs: usize,
    /// Who watches the checks' runs, those of a fix's test without the fix included (see
    /// `check::Options::observer`).
    pub observer: Option<Asked>,
    /// What is admitted (docs/design.md, A run's subject): a commit, `HEAD` unless one is
    /// named. The checks, the builds and the judgement are all of it.
    pub of: crate::subject::Of,
}

/// One step, done: said as it ends, so a long run shows where it is.
pub enum Step<'a> {
    /// The commit is off the line of what it is to move, found before anything ran, and
    /// whether that ends the run.
    OffLine {
        off: &'a provable_effect::channel::OffLine,
        ends: bool,
    },
    Checked(&'a Report),
    Built(&'a BuildReport),
    Gated(&'a GateReport),
}

/// What a target requires of one system's checks.
pub struct Required {
    pub system: String,
    /// The checks that must have passed.
    pub checks: Vec<String>,
    /// Those of them whose outputs the target's channel offers, so must be in the store.
    pub offered: Vec<String>,
}

impl Required {
    fn of(target: &Target, system: &str) -> Required {
        let offers = target
            .channel
            .iter()
            .filter_map(|channel| channel.offers.get(system))
            .flat_map(|offers| offers.values());
        Required {
            system: system.to_owned(),
            checks: target.checks.get(system).cloned().unwrap_or_default(),
            offered: offers
                .filter_map(|offered| match offered {
                    Offered::Check(check) => Some(check.clone()),
                    Offered::Build { .. } => None,
                })
                .collect(),
        }
    }
}

/// The checks `target` requires of this machine's system, in the flake at `reference`.
pub fn required_checks(nix: &dyn Nix, reference: &str, target: &str) -> Result<Required, String> {
    let declared = Target::named(nix.targets(reference)?, target)?;
    Ok(Required::of(&declared, &nix.system()?))
}

/// Run red for `commit` (`crate::red`): what it found is recorded, for whoever judges next.
fn red(nix: &dyn Nix, options: &AdmitOptions, commit: &str) -> Result<(), String> {
    let of = crate::red::RedOptions {
        flake: options.flake.clone(),
        state: options.state.clone(),
        target: options.target.clone(),
        cache: options.cache.clone(),
        interrupted: options.interrupted.clone(),
        jobs: options.jobs,
        observer: options.observer.clone(),
    };
    crate::red::red(nix, &of, commit).map(drop)
}

/// Run red for `commit`, then judge its claims again and record that judgement beside the
/// gate's (`claims/<commit>/<run>.json`).
fn red_then_judged(nix: &dyn Nix, options: &AdmitOptions, commit: &str) -> Result<crate::claims::Judgement, String> {
    red(nix, options, commit)?;
    let judgement = crate::claims::judge(&options.state, &options.flake, &options.target, commit)?;
    crate::claims::record(&options.state, &judgement)?;
    Ok(judgement)
}

/// Whether red has something to say of what `report` admits: a fix whose test passes at the
/// commit and was not seen to fail without it.
fn red_wanted(report: &GateReport) -> bool {
    let unseen = |claim: &crate::claims::JudgedClaim| {
        claim.kind == "fix"
            && claim.bearing == crate::claims::Bearing::Unobserved
            && claim.tests.iter().all(|t| t.at_commit.as_deref() == Some("passed"))
    };
    report.admission.admitted && matches!(&report.claims, Some(Ok(judgement)) if judgement.judged.iter().any(unseen))
}

/// Whether the gate that only looked leaves red something to do. That gate may not have
/// admitted: it does not wait, and another system's part is often not there until a machine of
/// that system has been asked. Its claims are then not judged, and red would never run. What
/// red needs is this system's part: the checks here passed, so the commit's tests ran here.
fn red_first_wanted(report: &GateReport, system: &str) -> bool {
    let mut here = report
        .admission
        .requirements
        .iter()
        .filter(|r| r.kind == "check" && r.system == system)
        .peekable();
    red_wanted(report) || !report.admission.admitted && here.peek().is_some() && here.all(|r| r.met)
}

/// Called once what is to be admitted is known, and before anything is done for it: the
/// target, the branch it lands on and the commit. What was begun, when the caller keeps an
/// attempt; an error ends it there.
pub type Begin<'a> =
    dyn FnMut(&Target, Option<&provable_judgement::declared::Land>, &str) -> Result<Option<Begun>, String> + 'a;

/// An attempt that has begun: the turn its pushes are made in, what each of its runs calls it,
/// and where the records of its own steps are kept.
pub struct Begun {
    pub turn: Turn,
    pub attempt: OfAttempt,
    pub place: Place<Admission>,
}

/// The commit asked for, taken once: the checks, the builds and the judgement are all of
/// it, whatever the checkout does meanwhile, edits not committed included (docs/design.md,
/// A run's subject). It is the one `HEAD` names now unless another is named.
fn commit_asked(nix: &dyn Nix, options: &AdmitOptions) -> Result<Subject, String> {
    let asked = match &options.of {
        Of::Rev(rev) => Of::Rev(rev.clone()),
        Of::WorkingTree => Of::Rev("HEAD".into()),
        Of::Staged => return Err("the gate judges a commit, not the index: commit it, then admit".into()),
        Of::Taken(subject) if subject.is_commit() => Of::Taken(subject.clone()),
        Of::Taken(_) => return Err("the gate judges a commit, not a snapshot: commit it, then admit".into()),
    };
    crate::subject::judged(&options.flake, nix.subject(&options.flake, &asked)?)
}

/// One stage of an admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Other machines are asked for their part. Nothing here waits for what they make of it.
    Ask,
    Checks,
    Builds,
    /// The gate judges and publishes nothing, for red to read what it found.
    Look,
    /// The commit's tests run without its fix, and the gate then decides on what that found.
    RedFirst,
    Gate,
    Publish,
    /// The same, after what is published: it is said, and decides nothing.
    Red,
}

impl Stage {
    /// What its step is called.
    fn name(self) -> &'static str {
        match self {
            Stage::Ask => "ask",
            Stage::Checks => "checks",
            Stage::Builds => "builds",
            Stage::Look => "look",
            Stage::Gate => "gate",
            Stage::Publish => "publish",
            // One admission has one of the two.
            Stage::RedFirst | Stage::Red => "red",
        }
    }

    /// What it is to the world, whatever the steps of its own run are.
    fn kind(self) -> Kind {
        match self {
            Stage::Ask | Stage::Builds | Stage::Publish => Kind::Effect,
            Stage::Look | Stage::Gate => Kind::Observation,
            Stage::Checks | Stage::RedFirst | Stage::Red => Kind::Computation,
        }
    }
}

/// The stages of an admission, in an order that can be followed one at a time, each with
/// those it follows. Asking other machines, the checks and the builds need nothing of each
/// other, the gate follows all three, and what an admitted commit moves follows the gate.
/// With more than one job those three run at once; a build begun beside checks that fail runs
/// to its end, and what it made stays in the binary cache, which holds a path by its content
/// and so names nothing it should not.
///
/// A commit that claims a `fix` and names its test has that test run without the fix (red).
/// Where the target requires something of the claims (`claims_count`), what red finds is part
/// of what the gate decides on: the gate first looks, since red reads that admission; red
/// runs, and then the gate decides.
fn stages(asks: bool, checks: bool, builds: bool, fix: bool, claims_count: bool) -> Vec<(Stage, Vec<Stage>)> {
    let first = [(asks, Stage::Ask), (checks, Stage::Checks), (builds, Stage::Builds)];
    let mut before: Vec<Stage> = first.iter().filter(|(due, _)| *due).map(|(_, stage)| *stage).collect();
    let mut stages: Vec<(Stage, Vec<Stage>)> = before.iter().map(|stage| (*stage, vec![])).collect();
    let red_first = fix && claims_count;
    let then = [
        (red_first, Stage::Look),
        (red_first, Stage::RedFirst),
        (true, Stage::Gate),
        (true, Stage::Publish),
        (fix && !red_first, Stage::Red),
    ];
    for (_, stage) in then.into_iter().filter(|(due, _)| *due) {
        stages.push((stage, std::mem::replace(&mut before, vec![stage])));
    }
    stages
}

/// An admission under way: what each of its stages is carried out with.
struct Admitting<'a> {
    nix: &'a dyn Nix,
    options: &'a AdmitOptions,
    commit: &'a str,
    required: Required,
    caller: Caller<'a>,
    attempt: Option<&'a OfAttempt>,
    place: Option<&'a Place<Admission>>,
    /// Whether this admission made the request that stands for the commit.
    asked: AtomicBool,
    /// Whether its gate has begun, which waits for the answer.
    awaited: AtomicBool,
    /// What the gate last said, for the stages after it.
    judged: Mutex<Option<Box<GateReport>>>,
}

impl Admitting<'_> {
    fn gate_options(&self, publish: bool) -> GateOptions {
        let options = self.options;
        GateOptions {
            flake: options.flake.clone(),
            state: options.state.clone(),
            target: options.target.clone(),
            commit: Some(self.commit.to_owned()),
            cache: options.binary_cache.clone(),
            cache_root: options.cache.root.clone(),
            wait: options.wait,
            hints: options.hints.clone(),
            wait_poll: std::time::Duration::from_secs(5),
            publish,
        }
    }

    fn checked(&self) -> Result<Report, String> {
        let options = Options {
            flake: self.options.flake.clone(),
            state: self.options.state.clone(),
            only: self.required.checks.clone(),
            cache: self.options.cache.clone(),
            interrupted: self.options.interrupted.clone(),
            recheck: false,
            jobs: self.options.jobs,
            observer: self.options.observer.clone(),
            select: Default::default(),
            of: Of::Rev(self.commit.to_owned()),
        };
        check_required(self.nix, &options, &self.required.offered, self.attempt)
    }

    /// Every declared entry, not only the required ones: the lock names them all.
    fn built(&self) -> Result<BuildReport, String> {
        let options = BuildOptions {
            flake: self.options.flake.clone(),
            state: self.options.state.clone(),
            only: vec![],
            cache: self.options.binary_cache.clone(),
            roots: Some(self.options.cache.root.clone()),
            of: Of::Rev(self.commit.to_owned()),
        };
        build_for(self.nix, &options, self.attempt)
    }

    /// The gate judges, to publish what it admits unless it only looks. A look that admits
    /// nothing has seen what it was to see.
    fn judges(&self, stage: Stage, record: &mut StepRecord) -> Result<(), String> {
        let options = self.gate_options(stage == Stage::Gate);
        let report = crate::gate::judge(self.nix, &options, None, self.caller).inspect_err(|why| {
            let code = match self.options.interrupted.load(Ordering::Relaxed) {
                true => "interrupted",
                false => "not_judged",
            };
            fell_short(record, code, why.as_str());
        })?;
        record.observe("admission", report.record.to_string());
        let waited = report.waited.iter();
        let waited: Vec<_> = waited
            .map(|wait| json!({ "system": wait.system, "seconds": wait.seconds, "passes": wait.passes }))
            .collect();
        if !waited.is_empty() {
            record.observe("waited_for_systems", waited);
        }
        if let Some(unmet) = report.unmet().filter(|_| stage == Stage::Gate) {
            fell_short(record, "not_admitted", unmet);
        }
        *self.judged.lock().expect("no stage panicked") = Some(Box::new(report));
        Ok(())
    }

    /// Ask for what other systems lack, and whether that made a request. That one cannot be
    /// asked ends nothing: the gate asks again, and what it then lacks is its answer.
    fn asks(&self) -> Result<bool, String> {
        let made = crate::gate::ask_ahead(self.nix, &self.gate_options(true))?;
        self.asked.store(made, Ordering::Relaxed);
        Ok(made)
    }

    /// Withdraw a request this admission made when nobody is to read its answer: it ended
    /// before its gate, or its gate was `overtaken` as it waited.
    fn withdraws(&self, overtaken: bool) {
        if self.asked.load(Ordering::Relaxed) && (overtaken || !self.awaited.load(Ordering::Relaxed)) {
            match crate::ask::withdraw(self.nix, &self.gate_options(true), &[]) {
                Ok(_) => eprintln!("provable admit: what was asked of other machines is withdrawn"),
                Err(why) => eprintln!("provable admit: what was asked of other machines still stands: {why}"),
            }
        }
    }

    /// Carry out `stage`, the one at `position` from 1, as a step on record: kept with the
    /// attempt, when the caller keeps one.
    fn step(&self, position: usize, stage: Stage) -> Done {
        let mut record = self.starting(position, stage);
        let done = self.act(stage, &mut record);
        record.ended = Some(timestamp(SystemTime::now()));
        self.keeps(&record);
        done
    }

    fn starting(&self, position: usize, stage: Stage) -> StepRecord {
        let attempt = self.attempt.map_or("", |attempt| &attempt.name);
        StepRecord::starting(attempt, position as u32, stage.name(), stage.kind())
    }

    /// That `stage` never started, since `before` did not succeed.
    fn blocked(&self, position: usize, stage: Stage, before: Stage) {
        let mut record = self.starting(position, stage);
        record.started = None;
        blocked_by(&mut record, before);
        self.keeps(&record);
    }

    /// The step's record says what was done and decides nothing, so one that cannot be kept
    /// is said and ends nothing.
    fn keeps(&self, record: &StepRecord) {
        if let Some(Err(why)) = self.place.map(|place| place.keep(record)) {
            eprintln!(
                "provable admit: how the step {:?} ended is not recorded: {why}",
                record.step
            );
        }
    }

    /// Carry out `stage`, and say in `record` what came of it.
    fn act(&self, stage: Stage, record: &mut StepRecord) -> Done {
        match stage {
            Stage::Ask => {
                match self.asks() {
                    Ok(made) => record.observe("asked", made),
                    Err(why) => {
                        eprintln!("provable admit: no other machine is asked yet: {why}");
                        fell_short(record, "not_asked", why);
                    }
                }
                return Done::Then(Ok(()));
            }
            Stage::Checks => {
                let checked = self.checked();
                match &checked {
                    Ok(report) => {
                        record.observe("run", report.run.as_str());
                        if let Some(short) = report.short_of() {
                            let code = match report.interrupted {
                                true => "interrupted",
                                false => "checks_failed",
                            };
                            fell_short(record, code, short);
                        }
                    }
                    Err(why) => fell_short(record, "not_run", why.as_str()),
                }
                return Done::Checked(checked);
            }
            Stage::Builds => {
                let built = self.built();
                match &built {
                    Ok(BuildReport { report, lock, .. }) => {
                        record.observe("run", report.run.as_str());
                        if let Some(short) = report.short_of() {
                            fell_short(record, "builds_failed", short);
                        } else if let LockOutcome::Conflict(why) = lock {
                            fell_short(record, "lock_differs", why.to_string());
                        }
                    }
                    Err(why) => fell_short(record, "not_run", why.as_str()),
                }
                return Done::Built(built);
            }
            Stage::Look | Stage::Gate => {
                self.awaited.fetch_or(stage == Stage::Gate, Ordering::Relaxed);
                return Done::Then(self.judges(stage, record));
            }
            Stage::RedFirst | Stage::Publish | Stage::Red => {}
        }
        let mut judged = self.judged.lock().expect("no stage panicked");
        let report = judged.as_mut().expect("it follows the gate");
        match stage {
            Stage::Publish => self.publishes(report, record),
            Stage::RedFirst if red_first_wanted(report, &self.required.system) => {
                // One that cannot run is said, and the gate decides without it.
                if let Err(why) = red(self.nix, self.options, self.commit) {
                    eprintln!("provable admit: red did not run: {why}");
                    fell_short(record, "not_run", why);
                }
            }
            Stage::Red if red_wanted(report) => {
                let judged = red_then_judged(self.nix, self.options, self.commit);
                if let Err(why) = &judged {
                    fell_short(record, "not_run", why.as_str());
                }
                report.claims = Some(judged);
            }
            _ => {
                record.state = State::NotStarted;
                let why = "what the gate found left it nothing to find out";
                record.cause = cause("not_needed", why, json!(null), vec![]);
            }
        }
        Done::Then(Ok(()))
    }

    /// Publish what the gate admitted, and say what moved and how long each part took.
    fn publishes(&self, report: &mut GateReport, record: &mut StepRecord) {
        if !report.admission.admitted {
            return blocked_by(record, Stage::Gate);
        }
        let mut phases = Phases::default();
        crate::publish::publish(self.nix, &self.gate_options(true), self.caller, report, &mut phases);
        record.observe("phases", json!(phases));
        match &report.channel {
            Some(Ok(Published::Moved {
                reference, at, before, ..
            })) => {
                record.observe("channel", json!({ "reference": reference, "at": at, "before": before }));
            }
            Some(Ok(Published::Unchanged { reference, at, .. })) => {
                record.observe("channel", json!({ "reference": reference, "at": at, "before": at }));
            }
            _ => {}
        }
        if let Some(Ok(landed)) = &report.landed {
            record.observe("landed", landed.as_str());
        }
        if let Some(why) = report.unpublished() {
            fell_short(record, "not_published", why);
        }
    }
}

fn fell_short(record: &mut StepRecord, code: &str, why: impl Into<String>) {
    record.state = State::Failed;
    record.cause = cause(code, why, json!(null), vec![]);
}

fn blocked_by(record: &mut StepRecord, before: Stage) {
    record.state = State::Blocked;
    let why = format!("{} did not succeed", before.name());
    record.cause = cause("blocked", why, json!({ "blocked_by": before.name() }), vec![]);
}

/// Admit, for a caller that says when it begins, and may push the admitted commit to `onto`
/// itself (`gate::Caller`): what it came to.
pub fn admit(
    nix: &dyn Nix,
    options: &AdmitOptions,
    onto: Option<&provable_judgement::declared::Land>,
    begin: &mut Begin,
    said: &mut dyn FnMut(Step),
) -> Result<Came, String> {
    let subject = commit_asked(nix, options)?;
    let commit = subject.commit.as_str();
    let target = &Target::named(nix.targets(&subject.reference)?, &options.target)?;
    let system = nix.system()?;

    // Before anything runs: a commit off the line of its channel or its branch cannot be
    // published however its checks end (docs/design.md, The gate). Where it is to land, that
    // is the answer; where it lands nowhere, the judgement is still worth having.
    let lands = target.lands();
    let onto = onto.or(lands.as_ref());
    let begun = begin(target, onto, commit)?;
    let off_line = || provable_effect::channel::off_line(&options.flake, &options.target, target, onto, commit);
    if let Some(off) = off_line() {
        let ends = onto.is_some();
        said(Step::OffLine { off: &off, ends });
        if ends {
            return Ok(Came::OffLine);
        }
    }
    // And while the gate waits for another machine, since the channel and the branch may move
    // meanwhile. One that asks for a commit its channel was past at the start wants it judged.
    let gone_past = || provable_effect::channel::gone_past(&options.flake, &options.target, commit);
    let earlier = gone_past().is_some();
    let overtaken = Mutex::new(None);
    let is_overtaken = || {
        let off = off_line().filter(|_| onto.is_some());
        let off = off.or_else(|| gone_past().filter(|_| !earlier));
        let ends = off.is_some();
        *overtaken.lock().expect("no stage panicked") = off;
        ends
    };

    let admitting = Admitting {
        nix,
        options,
        commit,
        required: Required::of(target, &system),
        caller: Caller {
            onto,
            turn: begun.as_ref().map(|begun| &begun.turn),
            stop: Some(&options.interrupted),
            overtaken: Some(&is_overtaken),
        },
        attempt: begun.as_ref().map(|begun| &begun.attempt),
        place: begun.as_ref().map(|begun| &begun.place),
        asked: AtomicBool::new(false),
        awaited: AtomicBool::new(false),
        judged: Mutex::new(None),
    };
    let message = provable_supervise::git::message(&options.flake, commit).unwrap_or_default();
    let claims = provable_steps::claims::claims(&message);
    let stages = stages(
        crate::gate::may_ask(&admitting.gate_options(true), target, &system),
        !admitting.required.checks.is_empty(),
        target.builds.get(&system).is_some_and(|builds| !builds.is_empty()),
        claims.changes.iter().any(|kind| kind == "fix") && !claims.tests.is_empty(),
        target.claims.is_some(),
    );
    let tasks: Vec<Task> = stages
        .iter()
        .map(|(stage, follows)| Task {
            name: format!("{stage:?}"),
            follows: follows.iter().map(|stage| format!("{stage:?}")).collect(),
            holds: vec![],
            alone: false,
        })
        .collect();
    let mut ended: Option<Result<Came, String>> = None;
    // Which stages ran, and the first that did not succeed.
    let (mut ran, mut ended_by) = (vec![], None);
    crate::schedule::run(
        &tasks,
        options.jobs,
        &|index| admitting.step(index + 1, stages[index].0),
        &mut |index, done| {
            // The first that does not succeed ends it: nothing more starts, and what ends after
            // it is said and does not change what it came to.
            let came = done.came(said);
            ran.push(index);
            if came.is_some() {
                ended_by.get_or_insert(stages[index].0);
            }
            ended = match (ended.take(), came) {
                // An error is told before what a stage beside it came to.
                (Some(Ok(_)) | None, Some(Err(why))) => Some(Err(why)),
                // And checks before builds, whichever ended first.
                (Some(Ok(Came::BuildsFailed)), Some(Ok(came))) => Some(Ok(came)),
                (Some(before), _) => Some(before),
                (None, came) => came,
            };
            ended.is_none()
        },
    );
    if let Some(before) = ended_by {
        for index in (0..stages.len()).filter(|index| !ran.contains(index)) {
            admitting.blocked(index + 1, stages[index].0, before);
        }
    }
    let overtaken = overtaken.lock().expect("no stage panicked").take();
    admitting.withdraws(overtaken.is_some());
    if let Some(off) = overtaken {
        said(Step::OffLine { off: &off, ends: true });
        return Ok(Came::OffLine);
    }
    match ended {
        // The gate says so when it was stopped as it waited.
        Some(Err(why)) if options.interrupted.load(Ordering::Relaxed) => {
            eprintln!("provable admit: {why}");
            return Ok(Came::Interrupted);
        }
        Some(ended) => return ended,
        None => {}
    }
    let judged = admitting.judged.into_inner().expect("no stage panicked");
    let report = judged.expect("the gate judged when nothing before it failed");
    said(Step::Gated(&report));
    let published = !matches!(report.channel, Some(Err(_))) && !matches!(report.landed, Some(Err(_)));
    Ok(match (report.admission.admitted, published) {
        (true, true) => Came::Admitted,
        (true, false) => Came::NotPublished,
        (false, _) => Came::Refused,
    })
}

/// What carrying out a stage gave.
enum Done {
    Checked(Result<Report, String>),
    Built(Result<BuildReport, String>),
    /// One after those: what it found is in what the gate said.
    Then(Result<(), String>),
}

impl Done {
    /// Say it, and what the admission comes to by it when it is not to go on.
    fn came(self, said: &mut dyn FnMut(Step)) -> Option<Result<Came, String>> {
        match self {
            Done::Checked(Ok(report)) => {
                said(Step::Checked(&report));
                match report.interrupted {
                    true => Some(Ok(Came::Interrupted)),
                    false => (!report.all_passed()).then_some(Ok(Came::ChecksFailed)),
                }
            }
            Done::Built(Ok(report)) => {
                said(Step::Built(&report));
                let held = report.report.all_passed() && !matches!(report.lock, LockOutcome::Conflict(_));
                (!held).then_some(Ok(Came::BuildsFailed))
            }
            Done::Then(Ok(())) => None,
            Done::Checked(Err(why)) | Done::Built(Err(why)) | Done::Then(Err(why)) => Some(Err(why)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever a target requires and a commit claims: a stage follows only stages before
    /// it, nothing is published but after the gate, the gate follows every check and build
    /// and the asking, which follows nothing, and red comes before the gate exactly where the
    /// target decides on claims.
    #[test]
    fn a_gate_follows_all_it_judges_and_only_it_publishes() {
        for bits in 0..32 {
            let is = |bit: usize| bits >> bit & 1 == 1;
            let (checks, builds, fix, claims_count, asks) = (is(0), is(1), is(2), is(3), is(4));
            let stages = stages(asks, checks, builds, fix, claims_count);
            let at = |stage: Stage| stages.iter().position(|(this, _)| *this == stage);
            for (index, (stage, follows)) in stages.iter().enumerate() {
                assert!(follows.iter().all(|before| at(*before) < Some(index)), "{stage:?}");
            }
            // All that must have ended before `stage` starts.
            let behind = |stage: Stage| {
                let mut behind = stages[at(stage).unwrap()].1.clone();
                let mut next = 0;
                while next < behind.len() {
                    behind.extend(stages[at(behind[next]).unwrap()].1.clone());
                    next += 1;
                }
                behind
            };
            let gate = behind(Stage::Gate);
            assert_eq!(gate.contains(&Stage::Ask), asks);
            assert_eq!(at(Stage::Ask), asks.then_some(0));
            assert_eq!(gate.contains(&Stage::Checks), checks);
            assert_eq!(gate.contains(&Stage::Builds), builds);
            assert_eq!(gate.contains(&Stage::RedFirst), fix && claims_count);
            assert_eq!(gate.contains(&Stage::Look), fix && claims_count);
            assert!(behind(Stage::Publish).contains(&Stage::Gate));
            assert_eq!(at(Stage::Red).is_some(), fix && !claims_count);
            if at(Stage::Red).is_some() {
                assert!(behind(Stage::Red).contains(&Stage::Publish));
            }
        }
    }
}
