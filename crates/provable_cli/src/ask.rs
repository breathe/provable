//! `provable ask`: ask the machines of other systems for evidence of a commit, and go on
//! (docs/design.md, Evidence gathered later).
//!
//! It makes the request an admission makes ([`provable_effect::request::ask`]) and does not wait for
//! what comes of it. A request may name checks, so that a costly one is asked for when it is
//! worth asking and the others are not. The answer is each check's pass under its key, which
//! serves every later commit whose key is the same.

use crate::gate::{GateOptions, target_at};
use crate::nix::Nix;
use crate::shared::{Answer, place_of};
use provable_effect::signing::signers;
use provable_judgement::declared::Target;
use provable_observation::request;
use std::collections::BTreeMap;

/// What was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub commit: String,
    /// The request's own commit.
    pub at: String,
    /// The checks each other system is asked for; empty where it is asked for builds alone.
    pub of: BTreeMap<String, Vec<String>>,
}

/// What `target` requires of each system that is not `local`, of the checks `named`; of all,
/// and the builds, when none is.
fn elsewhere(target: &Target, local: &str, named: &[String]) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (system, checks) in target.checks.iter().filter(|(system, _)| *system != local) {
        let checks: Vec<String> = checks
            .iter()
            .filter(|check| named.is_empty() || named.contains(check))
            .cloned()
            .collect();
        if !checks.is_empty() {
            of.insert(system.clone(), checks);
        }
    }
    if named.is_empty() {
        for system in target.builds.keys().filter(|system| *system != local) {
            of.entry(system.clone()).or_default();
        }
        return match of.is_empty() {
            true => Err("the target requires nothing of another system".into()),
            false => Ok(of),
        };
    }
    for name in named {
        if of.values().flatten().any(|check| check == name) {
            continue;
        }
        return Err(match target.checks.get(local).is_some_and(|own| own.contains(name)) {
            true => format!("{name} is of this machine's system: provable prove {name}"),
            false => format!("the target requires no check named {name:?}"),
        });
    }
    Ok(of)
}

/// Ask for `checks` of the commit `options` names, or for all its target requires of other
/// systems when none is named. One asked for already is not asked for again, unless a
/// machine refused it: then this asks anew.
pub fn ask(nix: &dyn Nix, options: &GateOptions, checks: &[String]) -> Result<Asked, String> {
    let (commit, at, target) = target_at(nix, options)?;
    let of = elsewhere(&target, &nix.system()?, checks)?;
    let mut after = vec![];
    if let Some(standing) = request::standing(&options.flake, &options.target, &commit, checks)
        && let Ok((place, _)) = place_of(nix, &options.cache, &at, &target)
    {
        let about = if checks.is_empty() { &commit } else { &standing };
        for system in of.keys() {
            let answers = place.answers(&options.target, about, system)?;
            after.extend(
                answers
                    .last()
                    .filter(|answer| !answer.unmet.is_empty())
                    .map(Answer::refused),
            );
        }
    }
    let signers = signers(&options.cache.routes, &target)?;
    let to = signers.publication(&target);
    let at = provable_effect::request::ask(&options.flake, &options.target, &commit, checks, &after, &to)?;
    Ok(Asked { commit, at, of })
}

/// Withdraw what [`ask`] asked for: the commit, and whether anything was.
pub fn withdraw(nix: &dyn Nix, options: &GateOptions, checks: &[String]) -> Result<(String, bool), String> {
    let (commit, _, target) = target_at(nix, options)?;
    let remote = target
        .channel_remote
        .as_deref()
        .ok_or("the target names no channelRemote, so nothing is asked for")?;
    let was = provable_effect::request::unask(&options.flake, &options.target, &commit, checks, remote)?;
    Ok((commit, was))
}
