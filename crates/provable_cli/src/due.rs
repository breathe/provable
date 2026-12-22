//! What is due: the checks that run of themselves (`on.every`), each when its newest run
//! here is older than that, or has never run. When a check last ran is read from the step
//! records the state folder already keeps, so whether a check is due is a judgement over
//! records, made again the same from them, and a run that is due leaves records as any
//! check does (docs/design.md, Every action a step).

use crate::check::{Options, Report, check};
use crate::nix::{Nix, Spec};
use std::fs;
use std::path::Path;

/// When a step of `check` (the check, or a member of it when it is a family) last passed
/// in a run recorded in `state`, in milliseconds since 1970: the newest run in which it
/// succeeded or was reused. A run in which it failed, or did not start, does not hold the
/// schedule: what it was to do is not done, so it is due again at the next look.
pub fn last_ran(state: &Path, check: &str) -> Option<i64> {
    let runs = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&runs)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names.iter().rev().find_map(|run| {
        let steps = fs::read_dir(runs.join(run).join("steps")).ok()?;
        steps
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let file = entry.file_name().into_string().ok()?;
                // `NN_<check>.json` or `NN_<check>.<item>.json`.
                let step = file.split_once('_')?.1.strip_suffix(".json")?;
                if step != check && !step.starts_with(&format!("{check}.")) {
                    return None;
                }
                let record: serde_json::Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
                if record["state"] != "Succeeded" && record["state"] != "Reused" {
                    return None;
                }
                crate::sample::millis(record["ended"].as_str()?)
            })
            .max()
    })
}

/// Of `specs`, each check that runs of itself, and the seconds until it is due: zero or
/// less when it is due now, and none when it has never run here (due now).
pub fn schedule(state: &Path, specs: &[Spec], now: i64) -> Vec<(String, u64, Option<i64>)> {
    specs
        .iter()
        .filter_map(|spec| {
            let every = spec.on.every?;
            let until = last_ran(state, &spec.name).map(|last| (last + every as i64 * 1000 - now) / 1000);
            Some((spec.name.clone(), every, until))
        })
        .collect()
}

/// The state folder of the runs `provable prove --due` makes on a parent's code for a claim's
/// readings ([`parent_readings`]): apart from the branch's, so none is read as how the
/// branch's checks ended, and read by the claims for their readings.
pub fn parent_state(state: &Path) -> std::path::PathBuf {
    state.join("parent").join("state")
}

/// The most runs made on one parent's code for one check's readings, counting every one
/// that started: past it, a check that fails or reads nothing there is not run again.
pub const PARENT_RUNS: usize = 2 * crate::claims::READINGS;

/// One run on a parent's code for a claim's readings, and what it came to.
pub struct ParentRun {
    pub check: String,
    pub parent: String,
    pub ran: Result<Report, String>,
}

/// For HEAD's newest judgement of its claims, when a claim judged by metrics is
/// unobserved because its parent has fewer than [`crate::claims::READINGS`] readings of a
/// metric (and the commit changed what that check measures): run that check once on the
/// parent's code, checked out apart, in [`parent_state`], so the parent's side gains a
/// reading; then judge the claims again. One run per check per look, as the commit's own
/// side gains one per run of the check, and at most [`PARENT_RUNS`] on one parent. Nothing
/// when the checkout has changes, or nothing is short.
pub fn parent_readings(nix: &dyn Nix, options: &Options) -> Vec<ParentRun> {
    let Ok(resolved) = nix.resolve(&options.flake) else {
        return vec![];
    };
    let (Some(head), false) = (resolved.head, resolved.dirty) else {
        return vec![];
    };
    let Some(judged) = crate::claims::newest(&options.state, &head) else {
        return vec![];
    };
    let Some(parent) = judged.parent.clone() else {
        return vec![];
    };
    let mut short: Vec<String> = judged
        .judged
        .iter()
        .filter(|claim| claim.bearing == crate::claims::Bearing::Unobserved)
        .flat_map(|claim| &claim.metrics)
        .filter(|seen| seen.at_parent.n < crate::claims::READINGS && !seen.same_inputs)
        // More of what compares with nothing would decide nothing.
        .filter(|seen| !seen.how.as_ref().is_some_and(|how| how.conditions.unmatched.is_some()))
        .map(|seen| seen.check.clone())
        .collect();
    short.sort();
    short.dedup();
    short.retain(|check| started_on(&parent_state(&options.state), check, &parent) < PARENT_RUNS);
    let mut runs = vec![];
    for check_name in short {
        let ran = on_parent(nix, options, &parent, &check_name);
        runs.push(ParentRun {
            check: check_name,
            parent: parent.clone(),
            ran,
        });
    }
    if !runs.is_empty()
        && let Some(Err(error)) = crate::claims::judge_again(&options.state, &options.flake, &head)
    {
        eprintln!("provable prove --due: the claims of {head} were not judged again: {error}");
    }
    runs
}

/// How many steps of `check` in the runs under `state` started on `parent`'s code.
fn started_on(state: &Path, check: &str, parent: &str) -> usize {
    let runs = state.join("runs");
    fs::read_dir(&runs)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|run| fs::read_dir(run.path().join("steps")).into_iter().flatten().flatten())
        .filter_map(|file| serde_json::from_slice::<serde_json::Value>(&fs::read(file.path()).ok()?).ok())
        .filter(|record| {
            record["step"] == check
                && record["output"]["source"]["revision"] == parent
                && !matches!(record["state"].as_str(), Some("NotStarted" | "Reused"))
        })
        .count()
}

/// Run `check` once on `parent`'s code: a checkout of it apart (`<state>/parent/checkout`,
/// removed after), its pass there run again if it has one, so that it reads.
fn on_parent(nix: &dyn Nix, options: &Options, parent: &str, check_name: &str) -> Result<Report, String> {
    use crate::red::git;
    let repository = &options.flake;
    let checkout = options.state.join("parent").join("checkout");
    let _ = fs::remove_dir_all(&checkout);
    let _ = git(repository, &[], &["worktree", "prune"]);
    git(
        repository,
        &[],
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            "--force",
            &checkout.display().to_string(),
            parent,
        ],
    )?;
    let ran = check(
        nix,
        &Options {
            flake: checkout.clone(),
            state: parent_state(&options.state),
            only: vec![check_name.to_owned()],
            cache: options.cache.clone(),
            interrupted: options.interrupted.clone(),
            recheck: true,
            jobs: options.jobs,
            select: Default::default(),
            of: Default::default(),
        },
    );
    let _ = fs::remove_dir_all(&checkout);
    let _ = git(repository, &[], &["worktree", "prune"]);
    ran
}

/// What one `provable prove --due` look came to: its checks, the runs on a parent's code for a
/// claim's readings, and the store's collection, when each got to run.
pub struct Looked {
    pub checks: Result<Due, String>,
    pub readings: Vec<ParentRun>,
    pub collection: Option<Result<crate::collect::Looked, String>>,
}

/// One look, as three steps of the scheduler (`crate::schedule`): the checks that are due,
/// then the readings a claim lacks on a parent's code, then the store's collection, which
/// holds the store alone and follows both, since what they make is rooted when they end.
/// The collection is a step of a run in the state folder when it does something
/// (`crate::collect::step`). Nothing more starts once the look is interrupted.
pub fn look(nix: &dyn Nix, options: &Options) -> Looked {
    use crate::schedule::Task;
    let task = |name: &str, follows: &[&str], holds: &[&str]| Task {
        name: name.into(),
        follows: follows.iter().map(|name| name.to_string()).collect(),
        holds: holds.iter().map(|name| name.to_string()).collect(),
        alone: false,
    };
    let tasks = [
        task("checks", &[], &[]),
        task("readings", &["checks"], &[]),
        task("collection", &["checks", "readings"], &["store"]),
    ];
    enum Done {
        Checks(Result<Due, String>),
        Readings(Vec<ParentRun>),
        Collection(Result<crate::collect::Looked, String>),
    }
    let act = |index: usize| match tasks[index].name.as_str() {
        "checks" => Done::Checks(due(nix, options)),
        "readings" => Done::Readings(parent_readings(nix, options)),
        _ => Done::Collection(crate::collect::step(nix, &options.cache.root, &options.state, false)),
    };
    let mut looked = Looked {
        checks: Err("the look was interrupted before its checks".into()),
        readings: vec![],
        collection: None,
    };
    crate::schedule::run(&tasks, 1, &act, &mut |_, done| {
        match done {
            Done::Checks(checks) => looked.checks = checks,
            Done::Readings(readings) => looked.readings = readings,
            Done::Collection(collection) => looked.collection = Some(collection),
        }
        !options.interrupted.load(std::sync::atomic::Ordering::SeqCst)
    });
    looked
}

/// What `provable prove --due` came to.
pub enum Due {
    /// Nothing was due: each check that runs of itself, with the seconds until it is.
    Nothing(Vec<(String, i64)>),
    /// What was due ran.
    Ran(Box<Report>),
}

/// Run the checks of `options.flake` that are due, as `provable prove` runs named checks.
pub fn due(nix: &dyn Nix, options: &Options) -> Result<Due, String> {
    let system = nix.system()?;
    let specs = nix.checks(&options.flake, &system)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis() as i64;
    let scheduled = schedule(&options.state, &specs, now);
    let due: Vec<String> = scheduled
        .iter()
        .filter(|(_, _, until)| until.is_none_or(|until| until <= 0))
        .map(|(name, _, _)| name.clone())
        .collect();
    if due.is_empty() {
        return Ok(Due::Nothing(
            scheduled
                .into_iter()
                .map(|(name, _, until)| (name, until.unwrap_or(0)))
                .collect(),
        ));
    }
    let named = Options {
        flake: options.flake.clone(),
        state: options.state.clone(),
        only: due,
        cache: options.cache.clone(),
        interrupted: options.interrupted.clone(),
        recheck: false,
        jobs: options.jobs,
        select: Default::default(),
        of: Default::default(),
    };
    check(nix, &named).map(|report| Due::Ran(Box::new(report)))
}
