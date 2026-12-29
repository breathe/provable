//! Which checks became slower, by what their runs here used, and at which commit that began
//! ([`provable_judgement::slower`] says when one did).

use provable_judgement::slower::{LOOKED_AT, Reading, Slower, newly_slower, slower};
use provable_steps::StepRecord;
use provable_steps::measurement::Conditions;
use provable_steps::runs::{self, Run};
use provable_steps::short;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most runs whose steps are listed: a check that seldom runs is judged from those of
/// its runs that are among them.
const LISTED: usize = 400;

/// A check that became slower.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slowed {
    pub check: String,
    #[serde(flatten)]
    pub slower: Slower,
    /// The run it began at was given what the one before it was, so no commit did it.
    pub same_inputs: bool,
    /// How many tests it had before, and at the run it began at, where both say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests: Option<(u64, u64)>,
}

/// Those of `checks` that are slower than they were, by the runs recorded in `state`. A
/// record that cannot be read is left out: this only ever says what the others show.
pub fn slowed(state: &Path, checks: &BTreeSet<String>) -> Vec<Slowed> {
    found(state, checks, slower)
}

/// Those of `checks` that `run`, the newest there, shows to be slower, and none before it did.
pub fn newly_slowed(state: &Path, run: &str, checks: &BTreeSet<String>) -> Vec<Slowed> {
    found(state, checks, |readings| {
        newly_slower(readings).filter(|_| readings.last().is_some_and(|newest| newest.run == run))
    })
}

fn found(state: &Path, checks: &BTreeSet<String>, judge: impl Fn(&[Reading]) -> Option<Slower>) -> Vec<Slowed> {
    let readings = readings(state, checks).into_iter();
    readings
        .filter_map(|(check, readings)| {
            let slower = judge(&readings)?;
            let (since, before) = (&slower.since, &slower.before);
            let tests = |run: &str| {
                let record = Run::of(state, run).step(&check).ok()??.read().ok()?;
                let made = crate::measured::of(state, &record).ok()?;
                let tests = made.iter().find(|made| made.projection.name == "tests")?;
                let count = tests.values.iter().find(|value| value.name == "count")?;
                Some(*count.readings.first()? as u64)
            };
            Some(Slowed {
                same_inputs: since.key.is_some() && since.key == before.key,
                tests: tests(&before.run).zip(tests(&since.run)),
                slower,
                check,
            })
        })
        .collect()
}

/// The newest runs of each of `checks` that were made as its newest one was, oldest first.
fn readings(state: &Path, checks: &BTreeSet<String>) -> BTreeMap<String, Vec<Reading>> {
    let mut found: BTreeMap<String, (Conditions, Vec<Reading>)> = BTreeMap::new();
    let mut wanted: BTreeSet<&String> = checks.iter().collect();
    let newest = runs::newest(state).unwrap_or_default();
    for run in newest.iter().take(LISTED) {
        if wanted.is_empty() {
            break;
        }
        for step in run.steps().unwrap_or_default() {
            if !wanted.contains(&step.step) {
                continue;
            }
            let Some((conditions, reading)) = step.read().ok().as_ref().and_then(reading) else {
                continue;
            };
            let (as_newest, readings) = found
                .entry(step.step.clone())
                .or_insert_with(|| (conditions.clone(), vec![]));
            if as_newest.agree(&conditions) {
                readings.push(reading);
            }
            if readings.len() == LOOKED_AT {
                wanted.remove(&step.step);
            }
        }
    }
    let oldest_first = found.into_iter().map(|(check, (_, mut readings))| {
        readings.reverse();
        (check, readings)
    });
    oldest_first.collect()
}

/// What the step that `record` is of used, and under what conditions; none when its command
/// did not run, or when what it used compares with nothing.
fn reading(record: &StepRecord) -> Option<(Conditions, Reading)> {
    let used = crate::measured::used(record)?;
    if used.conditions.unmatched.is_some() {
        return None;
    }
    let seconds = used.values.iter().find(|value| value.name == "processor_seconds")?;
    let source = record.observed("source");
    let reading = Reading {
        run: record.run.clone(),
        at_ms: provable_steps::millis(record.ended.as_deref()?)?,
        commit: source["revision"].as_str().map(str::to_owned),
        dirty: source["dirty"] != false,
        key: record.key.clone(),
        seconds: *seconds.readings.first()?,
    };
    Some((used.conditions, reading))
}

impl Slowed {
    /// In one line, for a person.
    pub fn said(&self) -> String {
        let Slower {
            since,
            before,
            runs,
            usual,
            least,
            now,
        } = &self.slower;
        let at = |reading: &Reading| match (&reading.commit, reading.dirty) {
            (Some(commit), true) => format!("{} with changes", short(commit)),
            (Some(commit), false) => short(commit).to_owned(),
            (None, _) => format!("the run {}", reading.run),
        };
        let mut said = format!(
            "{} became slower at {} ({}): a run uses {now:.1}s of processor time, and used {usual:.1}s up to {}. Each of the {runs} runs since used at least {least:.1}s",
            self.check,
            at(since),
            &provable_steps::timestamp_of(since.at_ms)[..10],
            at(before),
        );
        match self.tests {
            Some((before, since)) if before != since => {
                said.push_str(&format!(". Its tests went from {before} to {since} there"));
            }
            _ => {}
        }
        if self.same_inputs {
            said.push_str(". It was given the same as before, so no commit did that");
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use provable_records::{DirectoryStore, Name};
    use provable_steps::output::Usage;
    use provable_steps::{Kind, State};
    use serde_json::json;

    /// Record a run of `unit`, the `at`th, six hours after the one before it.
    fn ran(state: &Path, at: i64, seconds: f64, change: &dyn Fn(&mut StepRecord)) -> String {
        let ended = provable_steps::timestamp_of(at * 6 * 60 * 60 * 1000);
        let run = format!("run{at:03}");
        let usage = Usage {
            user_seconds: seconds,
            whole: true,
            ..Usage::default()
        };
        let mut record = StepRecord {
            key: Some(format!("key{at}")),
            ended: Some(ended),
            ..StepRecord::starting(&run, 1, "unit", Kind::Computation)
        };
        record.observe("usage", serde_json::to_value(usage).unwrap());
        record.observe("source", json!({ "revision": format!("commit{at}"), "dirty": false }));
        change(&mut record);
        let name = Name::new(format!("runs/{run}/steps/01_unit.json")).unwrap();
        provable_records::create(&DirectoryStore::new(state), &name, &record).unwrap();
        run
    }

    /// The run that first shows a check to be slower says so, and no later one does; it is
    /// shown for as long as it holds. Runs made otherwise, that failed, or that may have
    /// found part of their work done are not among those compared.
    #[test]
    fn a_check_that_became_slower_is_said_with_the_commit_it_began_at() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        let unit = BTreeSet::from(["unit".to_owned()]);
        for at in 0..8 {
            ran(state, at, 10.0, &|_| {});
        }
        ran(state, 8, 90.0, &|record| record.observe("selected", json!(["one"])));
        ran(state, 9, 1.0, &|record| {
            record.state = State::Failed;
            record.cause = Some(provable_steps::Cause {
                code: "failed".into(),
                summary: "it failed".into(),
                details: json!(null),
                see: vec![],
            });
        });
        let mut told = vec![];
        for at in 10..18 {
            // The first of them was given what the last quick one was.
            let run = ran(state, at, 20.0, &|record| {
                if at == 10 {
                    record.key = Some("key7".into());
                }
            });
            told.extend(newly_slowed(state, &run, &unit));
        }
        assert_eq!(told.len(), 1, "{told:#?}");
        let said = told[0].said();
        assert!(
            said.starts_with("unit became slower at commit10 (1970-01-03): a run uses 20.0s of processor time, and used 10.0s up to commit7."),
            "{said}"
        );
        assert!(said.contains("no commit did that"), "{said}");
        let stands = slowed(state, &unit);
        assert_eq!((stands.len(), stands[0].slower.runs), (1, 8));

        // The newest was made another way, and there is nothing to compare it with.
        ran(state, 18, 90.0, &|record| record.observe("selected", json!(["one"])));
        assert_eq!(slowed(state, &unit), []);
        let kept = ran(state, 19, 20.0, &|record| {
            record.observe("cache", json!({ "slot": "/a" }))
        });
        assert_eq!(newly_slowed(state, &kept, &unit), []);
    }
}
