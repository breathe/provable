//! `provable admit`: a commit taken to its target in one step.
//!
//! What a target requires on this machine's system is made, then judged: its checks run
//! (or their passes are reused), the flake's build entries are built and pushed (or found in
//! the binary cache), and the gate judges the repository's HEAD. Each step is the command of
//! its name, with the same records; the first that does not succeed ends the run. The
//! working tree must be exactly the commit, since the gate judges a commit.
//!
//! What the target requires on another system is not made here: a machine of that system
//! runs its checks and builds, and the gate says what is missing.

use crate::build::{BuildOptions, BuildReport, LockOutcome, build};
use crate::cache::CacheConfig;
use crate::check::{Options, Report, check};
use crate::gate::{GateOptions, GateReport, gate};
use crate::nix::{CacheOverride, Nix};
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
    pub wait: std::time::Duration,
    /// The machines the gate tells to look (see `GateOptions::hints`).
    pub hints: Vec<String>,
    pub interrupted: Arc<AtomicBool>,
    /// How many of the target's checks may run at once (see `check::Options::jobs`).
    pub jobs: usize,
}

/// One step, done: said as it ends, so a long run shows where it is.
pub enum Step<'a> {
    Checked(&'a Report),
    Built(&'a BuildReport),
    Gated(&'a GateReport),
}

/// Where the run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// A check did not pass; nothing was built or judged.
    Checks {
        interrupted: bool,
    },
    /// An entry was not built and read back, or its lock was refused; nothing was judged.
    Builds,
    /// The gate judged the commit and did not admit it.
    Refused,
    /// The gate admitted the commit, and its channel could not be published or the commit
    /// could not be landed: nothing is wrong with the commit.
    NotPublished,
    Admitted,
}

/// This machine's system and the checks `target` requires of it, as the flake is now.
pub fn required_checks(nix: &dyn Nix, flake: &std::path::Path, target: &str) -> Result<(String, Vec<String>), String> {
    let resolved = nix.resolve(flake)?;
    let targets = nix.targets(&resolved.reference)?;
    let Some(declared) = targets.get(target) else {
        let known: Vec<_> = targets.keys().collect();
        return Err(format!("no target named {target:?}; the flake declares {known:?}"));
    };
    let system = nix.system()?;
    let checks = declared.checks.get(&system).cloned().unwrap_or_default();
    Ok((system, checks))
}

pub fn admit(nix: &dyn Nix, options: &AdmitOptions, said: &mut dyn FnMut(Step)) -> Result<Ended, String> {
    let resolved = nix.resolve(&options.flake)?;
    let Some(head) = resolved.head.clone() else {
        return Err(format!(
            "{} is not in a Git repository, so it has no commit to admit",
            options.flake.display()
        ));
    };
    if resolved.dirty {
        return Err(format!(
            "{} has changes that are not committed; the gate judges a commit, so commit them first",
            options.flake.display()
        ));
    }
    let targets = nix.targets(&resolved.reference)?;
    let Some(target) = targets.get(&options.target) else {
        let known: Vec<_> = targets.keys().collect();
        return Err(format!(
            "no target named {:?}; the flake declares {known:?}",
            options.target
        ));
    };
    let system = nix.system()?;

    if let Some(checks) = target.checks.get(&system).filter(|checks| !checks.is_empty()) {
        let report = check(
            nix,
            &Options {
                flake: options.flake.clone(),
                state: options.state.clone(),
                only: checks.clone(),
                cache: options.cache.clone(),
                interrupted: options.interrupted.clone(),
                recheck: false,
                jobs: options.jobs,
            },
        )?;
        said(Step::Checked(&report));
        if report.interrupted || !report.all_passed() {
            return Ok(Ended::Checks {
                interrupted: report.interrupted,
            });
        }
    }
    // Every declared entry, not only the required ones: the lock names them all.
    if target.builds.get(&system).is_some_and(|builds| !builds.is_empty()) {
        let built = build(
            nix,
            &BuildOptions {
                flake: options.flake.clone(),
                state: options.state.clone(),
                only: vec![],
                cache: options.binary_cache.clone(),
                roots: Some(options.cache.root.clone()),
            },
        )?;
        said(Step::Built(&built));
        if !built.report.all_passed() || matches!(built.lock, LockOutcome::Conflict(_)) {
            return Ok(Ended::Builds);
        }
    }
    let report = gate(
        nix,
        &GateOptions {
            flake: options.flake.clone(),
            state: options.state.clone(),
            target: options.target.clone(),
            commit: Some(head),
            cache: options.binary_cache.clone(),
            cache_root: options.cache.root.clone(),
            wait: options.wait,
            hints: options.hints.clone(),
            wait_poll: std::time::Duration::from_secs(5),
            publish: true,
        },
    )?;
    said(Step::Gated(&report));
    let published = !matches!(report.channel, Some(Err(_))) && !matches!(report.landed, Some(Err(_)));
    Ok(match (report.admission.admitted, published) {
        (true, true) => Ended::Admitted,
        (true, false) => Ended::NotPublished,
        (false, _) => Ended::Refused,
    })
}
