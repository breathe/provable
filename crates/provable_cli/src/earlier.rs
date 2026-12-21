//! Whether a commit's tree was proven before it was a commit (docs/design.md, A run's
//! subject): the run, among this state folder's newest, that was of the same tree under
//! another commit, and how much of what a target requires it saw pass.
//!
//! Said beside a judgement and no part of it: the gate has judged the commit from its own
//! keys by then. A run is an earlier proof of the commit only when every check required on
//! this machine's system passed in it under the key the gate judged: a run of some checks
//! is not a proof, and a check that reads the revision has another key in the commit.

use crate::sample::RunRecord;
use crate::subject::Subject;
use provable_judgement::Requirement;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// How many runs are looked at, the newest first: one small record is read of each.
pub const RUNS: usize = 50;
/// And how many of the same tree have their steps read.
const OF_THE_TREE: usize = 5;

/// A run of a commit's tree, made before that tree was the commit's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    pub run: String,
    pub subject: Subject,
    pub system: String,
    /// How many checks the target requires on `system`.
    pub required: usize,
    /// How many of them passed in the run, under the key the gate judged.
    pub passed: usize,
    /// Those that passed in it under another key than the commit's.
    pub other_key: Vec<String>,
}

impl Earlier {
    /// Whether the run was a proof of the commit: all that is required, not some.
    pub fn whole(&self) -> bool {
        self.passed == self.required
    }

    /// What there is to say of it, for `target`.
    pub fn said(&self, target: &str) -> String {
        let of = format!("run {}, of {}", self.run, self.subject.said());
        if self.whole() {
            return format!(
                "this commit's tree was proven before, by {of}: each of the {} checks {target} requires on {} passed there under the commit's own key",
                self.required, self.system
            );
        }
        let other = match self.other_key.as_slice() {
            [] => String::new(),
            names => format!(
                "; {} passed there under another key, as a check that reads the revision does ({})",
                names.len(),
                names.join(", ")
            ),
        };
        format!(
            "this commit's tree was run before and not proven, by {of}: {} of the {} checks {target} requires on {} passed there under the commit's own key{other}",
            self.passed, self.required, self.system
        )
    }
}

/// The run of `state` that says most of `tree` before it was `commit`'s, of what
/// `requirements` ask on `system`: the newest that is a whole proof, else the one with the
/// most required checks passed. None when no run looked at was of the tree under another
/// commit, or none of them passed a required check.
pub fn earlier(state: &Path, commit: &str, tree: &str, system: &str, requirements: &[Requirement]) -> Option<Earlier> {
    let required: Vec<&Requirement> = requirements
        .iter()
        .filter(|requirement| requirement.kind == "check" && requirement.system == system)
        .collect();
    if required.is_empty() {
        return None;
    }
    // A run's name begins with its time.
    let mut runs: Vec<PathBuf> = fs::read_dir(state.join("runs"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    runs.sort();
    let of_the_tree = runs.iter().rev().take(RUNS).filter_map(|run| {
        let record: RunRecord = provable_records::decode(&fs::read(run.join("run.json")).ok()?).ok()?;
        let subject = record.subject?;
        (subject.tree == tree && subject.commit != commit).then_some((run, record.run, subject))
    });
    let mut most: Option<Earlier> = None;
    for (folder, run, subject) in of_the_tree.take(OF_THE_TREE) {
        let passes = passes(folder);
        let (mut passed, mut other_key) = (0, vec![]);
        for requirement in &required {
            match (passes.get(&requirement.name), &requirement.pass) {
                (Some(there), Some(judged)) if there == judged => passed += 1,
                (Some(_), Some(_)) => other_key.push(requirement.name.clone()),
                // It did not pass there, or the commit has no pass to compare.
                _ => {}
            }
        }
        let found = Earlier {
            run,
            subject,
            system: system.to_owned(),
            required: required.len(),
            passed,
            other_key,
        };
        if found.whole() {
            return Some(found);
        }
        if found.passed > most.as_ref().map_or(0, |most| most.passed) {
            most = Some(found);
        }
    }
    most
}

/// Each step of the run in `folder` that passed, or had a pass, with its key.
fn passes(folder: &Path) -> BTreeMap<String, String> {
    fs::read_dir(folder.join("steps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|step| {
            let record: serde_json::Value = serde_json::from_slice(&fs::read(step.path()).ok()?).ok()?;
            matches!(record["state"].as_str(), Some("Succeeded" | "Reused"))
                .then(|| Some((record["step"].as_str()?.to_owned(), record["key"].as_str()?.to_owned())))?
        })
        .collect()
}
