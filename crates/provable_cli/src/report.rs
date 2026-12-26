//! What a run of checks came to, and what is said of it.

use crate::claims::Judgement;
use provable_judgement::Tally;
use provable_records::Name;
use provable_steps::{State, StepRecord, runs};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// What one check came to.
#[derive(Debug)]
pub struct Outcome {
    pub name: String,
    pub record: StepRecord,
    pub record_name: Name,
    pub seconds: f64,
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
    pub claims: Option<Result<Judgement, String>>,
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
