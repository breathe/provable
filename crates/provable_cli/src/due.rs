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

/// What `provable due` came to.
pub enum Due {
    /// Nothing was due: each check that runs of itself, with the seconds until it is.
    Nothing(Vec<(String, i64)>),
    /// What was due ran.
    Ran(Box<Report>),
}

/// Run the checks of `options.flake` that are due, as `provable check` runs named checks.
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
    };
    check(nix, &named).map(|report| Due::Ran(Box::new(report)))
}
