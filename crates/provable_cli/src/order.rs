//! The order a run's checks are tried in (docs/design.md, Every action a step): each after
//! those it follows, and of those that may run next, the one that is likely to say most
//! soonest, as the runs recorded here have it. `schedule` then starts them in that order as
//! what they hold allows.

use crate::nix::Spec;
use provable_steps::{State, runs};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// The producer check name and optional folder inside its outputs named by an `each`
/// value: `"compile"` is `("compile", None)` and `"compile/tests-slow"` is
/// `("compile", Some("tests-slow"))`.
pub(crate) fn each_source(value: &str) -> (&str, Option<&str>) {
    match value.split_once('/') {
        Some((producer, under)) => (producer, Some(under)),
        None => (value, None),
    }
}

/// Whether the folder part of an `each` source names a clean relative path inside the
/// producer's outputs (no empty segments, `.` or `..`).
pub(crate) fn valid_each_under(under: &str) -> bool {
    !under.is_empty()
        && under
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The checks whose outputs `spec` reads, whole or by item.
pub(crate) fn producers(spec: &Spec) -> impl Iterator<Item = &str> {
    spec.consumes
        .values()
        .map(String::as_str)
        .chain(spec.each.values().map(|value| each_source(value).0))
}

/// The checks that run before `spec`: those whose outputs it reads and those it needs.
pub(crate) fn before(spec: &Spec) -> impl Iterator<Item = &str> {
    producers(spec).chain(spec.needs.iter().map(String::as_str))
}

/// What a check's recorded runs say, for choosing which of the checks that may run next runs
/// first: whether it failed in the newest run that ran it, and how long its command (all its
/// members' commands, for a family) took there; none where no run here ran it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rank {
    /// It observes what the commit's claims predict (`predicting`), or a check that does
    /// follows it: it goes first, so a claim that misses is said first.
    pub predicted: bool,
    pub failed: bool,
    pub seconds: Option<f64>,
}

/// Of the checks named in `names` (a family by its own name), those whose newest
/// [`RANK_RUNS`] runs in `state` observed one of what is `claimed`: a test of that name (its
/// full name, or one that ends `::name` or `$name`), or a metric of that name; and a check
/// named itself, as a metric's claim may name the check that sends it.
pub fn predicting(state: &Path, names: &[String], claimed: &[String]) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = names
        .iter()
        .filter(|name| claimed.iter().any(|o| runs::is_of(o, name)))
        .cloned()
        .collect();
    if claimed.is_empty() {
        return found;
    }
    let matches = |seen: &str| {
        claimed.iter().any(|o| {
            // A metric's claim may be `<check>.<metric>`: its metric's part is the name.
            let o = o.rsplit('.').next().unwrap_or(o);
            seen == o || seen.ends_with(&format!("::{o}")) || seen.ends_with(&format!("${o}"))
        })
    };
    for run in runs::newest(state).unwrap_or_default().iter().take(RANK_RUNS) {
        for step in run.begun().unwrap_or_default() {
            let Some(name) = names
                .iter()
                .filter(|name| runs::is_of(&step, name))
                .max_by_key(|name| name.len())
            else {
                continue;
            };
            if found.contains(name) {
                continue;
            }
            let observed = fs::read_to_string(run.events(&step))
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    serde_json::from_str::<serde_json::Value>(line).is_ok_and(|sent| {
                        let event = &sent["event"];
                        let kind = event["kind"].as_str();
                        (kind == Some("test") || crate::measured::is_reading(kind))
                            && event["name"].as_str().is_some_and(matches)
                    })
                });
            if observed {
                found.insert(name.clone());
            }
        }
    }
    found
}

/// How many of the newest runs `ranks` reads.
pub const RANK_RUNS: usize = 20;

/// Seconds under which a check, or the work after it, counts as quick when checks are
/// ordered: none of them goes before another for it.
pub const QUICK: f64 = 10.0;

/// The rank of each check named in `names` (a family by its own name), from the newest
/// `RANK_RUNS` runs in `state` that ran it. A run that reused it says nothing of it.
pub fn ranks(state: &Path, names: &[String]) -> BTreeMap<String, Rank> {
    // The check a step is of: its own name, or the longest family it is a member of.
    let of = |step: &str| {
        names
            .iter()
            .filter(|name| runs::is_of(step, name))
            .max_by_key(|name| name.len())
            .cloned()
    };
    let mut found: BTreeMap<String, Rank> = BTreeMap::new();
    for run in runs::newest(state).unwrap_or_default().iter().take(RANK_RUNS) {
        let mut here: BTreeMap<String, Rank> = BTreeMap::new();
        for step in run.steps().unwrap_or_default() {
            let Some(name) = of(&step.step) else { continue };
            let Ok(step) = step.read() else { continue };
            let command = step.command_seconds();
            if command.is_none() && step.state != State::Failed {
                continue;
            }
            let rank = here.entry(name).or_default();
            rank.failed |= step.state == State::Failed;
            if let Some(seconds) = command {
                rank.seconds = Some(rank.seconds.unwrap_or(0.0) + seconds);
            }
        }
        for (name, rank) in here {
            found.entry(name).or_insert(rank);
        }
        if found.len() == names.len() {
            break;
        }
    }
    found
}

/// The order `specs` run in: every check after the checks whose outputs it consumes, and by
/// name otherwise. An error names a check that consumes from no declared check, from a
/// check that declares no outputs, from a family, or from itself through any number of
/// others; or a check whose `each` names more than one variable.
pub fn order(specs: &[Spec]) -> Result<Vec<usize>, String> {
    order_by(specs, &BTreeMap::new())
}

/// The order `specs` run in, as `order`, but of the checks that may run next, the one
/// `ranks` says failed in its newest run first, so that what failed is known again soonest;
/// then the one with the most work behind it, by the longest chain of checks that follow it
/// as their runs here took, so that what waits on it starts sooner; then the quickest, so
/// that most is known soonest; then by name. All by whole seconds. A check no run here ran
/// is taken as quick: nothing says it is not.
pub fn order_by(specs: &[Spec], ranks: &BTreeMap<String, Rank>) -> Result<Vec<usize>, String> {
    for spec in specs {
        if spec.each.len() > 1 {
            return Err(format!(
                "check {:?} names {} variables in `each`; a family is made from one check's outputs",
                spec.name,
                spec.each.len()
            ));
        }
        for value in spec.each.values() {
            if let (_, Some(under)) = each_source(value)
                && !valid_each_under(under)
            {
                return Err(format!(
                    "check {:?} names {value:?} in `each`; the folder inside a producer's outputs must be a clean \
                     relative path",
                    spec.name
                ));
            }
        }
        if spec.each.is_empty() && !spec.members.is_empty() {
            return Err(format!(
                "check {:?} declares `members` and is no family; a family declares `each`",
                spec.name
            ));
        }
        if let Some(need) = spec.needs.iter().find(|need| !specs.iter().any(|s| &&s.name == need)) {
            let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
            return Err(format!(
                "check {:?} needs {need:?}, which is not declared; the flake declares {known:?}",
                spec.name
            ));
        }
        for producer in producers(spec) {
            match specs.iter().find(|s| s.name == producer) {
                None => {
                    let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which is not declared; the flake \
                         declares {known:?}",
                        spec.name
                    ));
                }
                Some(found) if found.outputs.is_none() => {
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which declares no outputs",
                        spec.name
                    ));
                }
                Some(found) if !found.each.is_empty() => {
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which is a family: each member has \
                         outputs of its own, and consuming them is not supported",
                        spec.name
                    ));
                }
                Some(_) => {}
            }
        }
    }
    let rank = |index: usize| ranks.get(&specs[index].name).copied().unwrap_or_default();
    let seconds = |index: usize| rank(index).seconds.unwrap_or(0.0);
    // By whole seconds, and under `QUICK` as none: checks that quick keep their order by
    // name, so the order does not turn on how a machine's timing happened to fall, and the
    // order of checks that long makes little difference to when anything is known.
    let whole = |seconds: f64| if seconds < QUICK { 0.0 } else { seconds.floor() };
    // First by name alone, which finds a circle; then, read from the last check back, how
    // long the longest chain of checks that follow each one took when they last ran.
    let by_name = place(specs, &|a, b| a.cmp(&b))?;
    let mut behind = vec![0.0_f64; specs.len()];
    for index in by_name.iter().rev() {
        behind[*index] = (0..specs.len())
            .filter(|follower| before(&specs[*follower]).any(|name| name == specs[*index].name))
            .map(|follower| seconds(follower) + behind[follower])
            .fold(0.0, f64::max);
    }
    place(specs, &|a, b| {
        let (ra, rb) = (rank(a), rank(b));
        rb.predicted
            .cmp(&ra.predicted)
            .then_with(|| rb.failed.cmp(&ra.failed))
            .then_with(|| whole(behind[b]).total_cmp(&whole(behind[a])))
            .then_with(|| whole(seconds(a)).total_cmp(&whole(seconds(b))))
            .then_with(|| a.cmp(&b))
    })
}

/// `specs` in order, each after the checks it follows, taking next of those that may run
/// the least by `first`.
fn place(specs: &[Spec], first: &dyn Fn(usize, usize) -> std::cmp::Ordering) -> Result<Vec<usize>, String> {
    let mut placed: Vec<usize> = vec![];
    while placed.len() < specs.len() {
        let ready = (0..specs.len())
            .filter(|index| {
                !placed.contains(index)
                    && before(&specs[*index]).all(|producer| placed.iter().any(|p| specs[*p].name == producer))
            })
            .min_by(|a, b| first(*a, *b));
        match ready {
            Some(index) => placed.push(index),
            None => {
                let stuck: Vec<_> = (0..specs.len())
                    .filter(|index| !placed.contains(index))
                    .map(|index| specs[index].name.as_str())
                    .collect();
                return Err(format!(
                    "checks {stuck:?} consume each other's outputs in a circle, so none can run first"
                ));
            }
        }
    }
    Ok(placed)
}
