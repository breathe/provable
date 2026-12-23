//! `provable admit`: a commit taken to its target in one step.
//!
//! What a target requires on this machine's system is made, then judged: its checks run
//! (or their passes are reused), the flake's build entries are built and pushed (or found in
//! the binary cache), and the gate judges. All three are of one commit, named once at the
//! start, whatever the checkout does meanwhile. Each step is the command of its name, with
//! the same records; the first that does not succeed ends the run.
//!
//! What the target requires on another system is not made here: a machine of that system
//! runs its checks and builds, and the gate says what is missing.

use crate::build::{BuildOptions, BuildReport, LockOutcome, build};
use crate::cache::CacheConfig;
use crate::check::{Options, Report, check_required};
use crate::gate::{Caller, GateOptions, GateReport, gate_for};
use crate::nix::{CacheOverride, Nix, Offered, Target, Turn};
use crate::schedule::Task;
use crate::subject::Of;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
    /// What is admitted (docs/design.md, A run's subject): a commit, `HEAD` unless one is
    /// named. The checks, the builds and the judgement are all of it.
    pub of: crate::subject::Of,
}

/// One step, done: said as it ends, so a long run shows where it is.
pub enum Step<'a> {
    /// The commit is off the line of what it is to move, found before anything ran, and
    /// whether that ends the run.
    OffLine {
        off: &'a crate::channel::OffLine,
        ends: bool,
    },
    Checked(&'a Report),
    Built(&'a BuildReport),
    Gated(&'a GateReport),
}

/// Where the run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The commit is to land and is off the line of its channel or its branch: nothing ran.
    OffLine,
    /// A check did not pass; nothing was built or judged.
    Checks,
    /// It was told to stop, while checks ran or the gate waited: nothing was published.
    Interrupted,
    /// An entry was not built and read back, or its lock was refused; nothing was judged.
    Builds,
    /// The gate judged the commit and did not admit it.
    Refused,
    /// The gate admitted the commit, and its channel could not be published or the commit
    /// could not be landed: nothing is wrong with the commit.
    NotPublished,
    Admitted,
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
            .get(system)
            .into_iter()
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
    let targets = nix.targets(reference)?;
    let Some(declared) = targets.get(target) else {
        let known: Vec<_> = targets.keys().collect();
        return Err(format!("no target named {target:?}; the flake declares {known:?}"));
    };
    Ok(Required::of(declared, &nix.system()?))
}

/// Run red for `commit` (`crate::red`), then judge its claims again and record that
/// judgement beside the gate's (`claims/<commit>/<run>.json`).
fn red_then_judged(nix: &dyn Nix, options: &AdmitOptions, commit: &str) -> Result<crate::claims::Judgement, String> {
    crate::red::red(
        nix,
        &crate::red::RedOptions {
            flake: options.flake.clone(),
            state: options.state.clone(),
            target: options.target.clone(),
            cache: options.cache.clone(),
            interrupted: options.interrupted.clone(),
            jobs: options.jobs,
        },
        commit,
    )?;
    let judgement = crate::claims::judge(&options.state, &options.flake, &options.target, commit)?;
    crate::claims::record(&options.state, &judgement)?;
    Ok(judgement)
}

/// Run red for `commit` before the gate that decides on its claims (`red_first`): what it
/// found is recorded, and that gate reads it. One that cannot run is said, and the gate
/// decides without it.
fn red_first_run(nix: &dyn Nix, options: &AdmitOptions, commit: &str) {
    let ran = crate::red::red(
        nix,
        &crate::red::RedOptions {
            flake: options.flake.clone(),
            state: options.state.clone(),
            target: options.target.clone(),
            cache: options.cache.clone(),
            interrupted: options.interrupted.clone(),
            jobs: options.jobs,
        },
        commit,
    );
    if let Err(why) = ran {
        eprintln!("provable admit: red did not run: {why}");
    }
}

pub fn admit(nix: &dyn Nix, options: &AdmitOptions, said: &mut dyn FnMut(Step)) -> Result<Ended, String> {
    admit_for(nix, options, None, &mut |_, _, _| Ok(None), said)
}

/// Called once what is to be admitted is known, and before anything is done for it: the
/// target, the branch it lands on and the commit. The turn its pushes are made in, when the
/// caller has one; an error ends it there.
pub type Begin<'a> = dyn FnMut(&Target, Option<&crate::nix::Land>, &str) -> Result<Option<Turn>, String> + 'a;

/// `admit`, for a caller that says when it begins, and may push the admitted commit to `onto`
/// itself (`gate::Caller`).
pub fn admit_for(
    nix: &dyn Nix,
    options: &AdmitOptions,
    onto: Option<&crate::nix::Land>,
    begin: &mut Begin,
    said: &mut dyn FnMut(Step),
) -> Result<Ended, String> {
    // The commit `HEAD` names now, taken once: the checks, the builds and the judgement are
    // all of it, whatever the checkout does meanwhile, edits not committed included
    // (docs/design.md, A run's subject).
    let asked = match &options.of {
        Of::Rev(rev) => Of::Rev(rev.clone()),
        Of::WorkingTree => Of::Rev("HEAD".into()),
        Of::Staged => return Err("the gate judges a commit, not the index: commit it, then admit".into()),
        Of::Taken(subject) if subject.is_commit() => Of::Taken(subject.clone()),
        Of::Taken(_) => return Err("the gate judges a commit, not a snapshot: commit it, then admit".into()),
    };
    let Some(subject) = nix.subject(&options.flake, &asked)? else {
        return Err(format!(
            "{} is not in a Git repository, so it has no commit to admit",
            options.flake.display()
        ));
    };
    if !subject.is_commit() {
        return Err(format!(
            "the gate judges a commit, and this is {}: commit it, then admit",
            subject.said()
        ));
    }
    let head = subject.commit.clone();
    let targets = nix.targets(&subject.reference)?;
    let Some(target) = targets.get(&options.target) else {
        let known: Vec<_> = targets.keys().collect();
        return Err(format!(
            "no target named {:?}; the flake declares {known:?}",
            options.target
        ));
    };
    let system = nix.system()?;

    // Before anything runs: a commit off the line of its channel or its branch cannot be
    // published however its checks end (docs/design.md, The gate). Where it is to land, that
    // is the answer; where it lands nowhere, the judgement is still worth having.
    let onto = onto.or(target.land.as_ref());
    let turn = begin(target, onto, &head)?;
    let caller = Caller {
        onto,
        turn: turn.as_ref(),
        stop: Some(&options.interrupted),
    };
    if let Some(off) = crate::channel::off_line(&options.flake, &options.target, target, onto, &head) {
        let ends = onto.is_some();
        said(Step::OffLine { off: &off, ends });
        if ends {
            return Ok(Ended::OffLine);
        }
    }

    // Three steps, as the scheduler runs them: the checks and the builds need nothing of each
    // other, and the gate follows both. With more than one job they run at once; a build
    // begun beside checks that fail runs to its end, and what it made stays in the binary
    // cache, which holds a path by its content and so names nothing it should not.
    let required = Required::of(target, &system);
    // Every declared entry, not only the required ones: the lock names them all.
    let builds = target.builds.get(&system).is_some_and(|builds| !builds.is_empty());
    let mut tasks: Vec<Task> = vec![];
    let task = |name: &str, follows: Vec<String>| Task {
        name: name.into(),
        follows,
        holds: vec![],
        alone: false,
    };
    if !required.checks.is_empty() {
        tasks.push(task("checks", vec![]));
    }
    if builds {
        tasks.push(task("builds", vec![]));
    }
    let before: Vec<String> = tasks.iter().map(|task| task.name.clone()).collect();
    tasks.push(task("gate", before));
    // A target that requires something of the claims, and a commit that claims a fix and
    // names its test: red is part of what the gate decides on, so the gate first judges
    // without publishing (red reads that admission), red runs, and the gate then judges
    // again, with red, and publishes.
    let red_first = target.claims.is_some() && {
        let message = crate::git::git(&options.flake, &["log", "-1", "--format=%B", &head]).unwrap_or_default();
        let claims = crate::claims::claims(&message);
        claims.changes.iter().any(|kind| kind == "fix") && !claims.tests.is_empty()
    };
    let gate_options = |publish: bool| GateOptions {
        flake: options.flake.clone(),
        state: options.state.clone(),
        target: options.target.clone(),
        commit: Some(head.clone()),
        cache: options.binary_cache.clone(),
        cache_root: options.cache.root.clone(),
        wait: options.wait,
        hints: options.hints.clone(),
        wait_poll: std::time::Duration::from_secs(5),
        publish,
    };
    let act = |index: usize| -> Done {
        match tasks[index].name.as_str() {
            "checks" => Done::Checked(check_required(
                nix,
                &Options {
                    flake: options.flake.clone(),
                    state: options.state.clone(),
                    only: required.checks.clone(),
                    cache: options.cache.clone(),
                    interrupted: options.interrupted.clone(),
                    recheck: false,
                    jobs: options.jobs,
                    select: Default::default(),
                    of: Of::Rev(head.clone()),
                },
                &required.offered,
                None,
            )),
            "builds" => Done::Built(build(
                nix,
                &BuildOptions {
                    flake: options.flake.clone(),
                    state: options.state.clone(),
                    only: vec![],
                    cache: options.binary_cache.clone(),
                    roots: Some(options.cache.root.clone()),
                    of: Of::Rev(head.clone()),
                },
            )),
            _ => Done::Gated(gate_for(nix, &gate_options(!red_first), caller).map(Box::new)),
        }
    };
    let (mut checked, mut built, mut error): (Option<Ended>, Option<Ended>, Option<String>) = (None, None, None);
    let mut gated: Option<Ended> = None;
    crate::schedule::run(&tasks, options.jobs, &act, &mut |_, done| {
        match done {
            Done::Checked(Ok(report)) => {
                said(Step::Checked(&report));
                if report.interrupted {
                    checked = Some(Ended::Interrupted);
                } else if !report.all_passed() {
                    checked = Some(Ended::Checks);
                }
            }
            Done::Built(Ok(report)) => {
                said(Step::Built(&report));
                if !report.report.all_passed() || matches!(report.lock, LockOutcome::Conflict(_)) {
                    built = Some(Ended::Builds);
                }
            }
            Done::Gated(Ok(mut report)) => {
                // A fix the gate could see green and not red: its test, as the commit has it,
                // is run against the parent's code, and the claim judged again with that.
                let red_wanted = report.admission.admitted
                    && matches!(&report.claims, Some(Ok(judgement)) if judgement.judged.iter().any(|v| {
                        v.kind == "fix" && v.bearing == crate::claims::Bearing::Unobserved
                            && v.tests.iter().all(|t| t.at_commit.as_deref() == Some("passed"))
                    }));
                match (red_wanted, red_first) {
                    (true, false) => report.claims = Some(red_then_judged(nix, options, &head)),
                    (wanted, true) => {
                        // The gate that only looked may not have admitted: it does not
                        // wait, and another system's part is often not there until a
                        // machine of that system has been asked. Its claims are then not
                        // judged, and red would never run. What red needs is this system's
                        // part: the checks here passed, so the commit's tests ran here.
                        let here: Vec<_> = report
                            .admission
                            .requirements
                            .iter()
                            .filter(|r| r.kind == "check" && r.system == system)
                            .collect();
                        let passed_here = !report.admission.admitted && !here.is_empty() && here.iter().all(|r| r.met);
                        if wanted || passed_here {
                            red_first_run(nix, options, &head);
                        }
                        // The gate that decides on the claims, red's among them, and publishes.
                        match gate_for(nix, &gate_options(true), caller) {
                            Ok(decided) => *report = decided,
                            Err(why) => {
                                error.get_or_insert(why);
                                return false;
                            }
                        }
                    }
                    (false, false) => {}
                }
                said(Step::Gated(&report));
                let published = !matches!(report.channel, Some(Err(_))) && !matches!(report.landed, Some(Err(_)));
                gated = Some(match (report.admission.admitted, published) {
                    (true, true) => Ended::Admitted,
                    (true, false) => Ended::NotPublished,
                    (false, _) => Ended::Refused,
                });
            }
            Done::Checked(Err(why)) | Done::Built(Err(why)) | Done::Gated(Err(why)) => {
                error.get_or_insert(why);
            }
        }
        // The first step that does not succeed ends it: nothing more starts.
        checked.is_none() && built.is_none() && error.is_none()
    });
    if let Some(why) = error {
        // The gate says so when it was stopped as it waited.
        if options.interrupted.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("provable admit: {why}");
            return Ok(Ended::Interrupted);
        }
        return Err(why);
    }
    Ok(checked
        .or(built)
        .or(gated)
        .expect("the gate judged when nothing before it failed"))
}

/// What one of `admit`'s steps came to.
enum Done {
    Checked(Result<Report, String>),
    Built(Result<BuildReport, String>),
    Gated(Result<Box<GateReport>, String>),
}
