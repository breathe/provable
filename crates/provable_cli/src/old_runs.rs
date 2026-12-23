//! What an old run keeps. A run's records say how each step ended and are kept: they are
//! small, and evidence. What its commands printed, and what was seen of them as they ran, is
//! for explaining a run while somebody still asks, and grows with each run: it goes once it
//! is old, and sooner, the oldest first, when all of it together is over a budget
//! (docs/design.md, Resources and cleanup). Each run it goes from says so.

use provable_records::{DirectoryStore, Name};
use provable_steps::runs::{self, Removed, Rule, Run};
use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long it is kept: 30 days.
pub const TTL: Duration = Duration::from_secs(30 * DAY.as_secs());
/// How much of it one state folder keeps: 1 GiB.
pub const BUDGET: u64 = 1 << 30;
/// Nothing younger goes, whatever the budget: a day.
pub const KEPT: Duration = DAY;

/// What goes, of `runs/<run>/`.
const PARTS: [&str; 4] = ["logs", "events", "usage", "observed.jsonl"];

/// What was removed, by which rule and when, for a person.
pub fn said(removed: &Removed) -> String {
    let rule = match removed.rule {
        Rule::Age => format!("kept for {} days", TTL.as_secs() / DAY.as_secs()),
        Rule::Budget => format!("the oldest go when all runs' are over {} MiB", BUDGET >> 20),
    };
    format!("{} removed at {}: {rule}", removed.parts.join(", "), removed.at)
}

/// The time a run's id starts with, in the form it has there.
fn id_of(time: SystemTime) -> String {
    provable_steps::timestamp(time)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    match meta.is_dir() {
        false => meta.len(),
        true => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| bytes(&entry.path()))
            .sum(),
    }
}

/// Let go of what is old in `state`, at most once a day: the runs it went from. The day is
/// kept as the modification time of `<state>/old_runs`.
pub fn bound(state: &Path, now: SystemTime) -> Result<Vec<String>, String> {
    let looked = state.join("old_runs");
    let recent = fs::metadata(&looked)
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age < DAY));
    if recent {
        return Ok(vec![]);
    }
    fs::File::create(&looked)
        .and_then(|file| file.set_modified(now))
        .map_err(|error| format!("{}: {error}", looked.display()))?;
    bound_to(state, now, BUDGET)
}

/// [`bound`], whenever it was last done, to `budget` bytes.
pub fn bound_to(state: &Path, now: SystemTime, budget: u64) -> Result<Vec<String>, String> {
    let runs = runs::newest(state).map_err(|error| error.to_string())?;
    let (old, kept) = (id_of(now - TTL), id_of(now - KEPT));
    // The oldest first.
    let sized: Vec<(Run, Vec<String>, u64)> = runs
        .into_iter()
        .rev()
        .filter_map(|run| {
            let parts: Vec<String> = PARTS
                .iter()
                .filter(|part| run.folder.join(part).exists())
                .map(|part| (*part).to_owned())
                .collect();
            let held = parts.iter().map(|part| bytes(&run.folder.join(part))).sum();
            (!parts.is_empty()).then_some((run, parts, held))
        })
        .collect();
    let mut all: u64 = sized.iter().map(|(_, _, held)| held).sum();
    let mut went = vec![];
    for (Run { id: run, folder }, parts, held) in sized {
        let rule = match (run < old, run < kept && all > budget) {
            (true, _) => Rule::Age,
            (false, true) => Rule::Budget,
            (false, false) => break,
        };
        let name = Name::new(format!("runs/{run}/removed.json")).map_err(|error| error.to_string())?;
        let record = Removed {
            parts: parts.clone(),
            bytes: held,
            rule,
            at: provable_steps::timestamp(now),
        };
        match provable_records::create(&DirectoryStore::new(state), &name, &record) {
            // Said before by one that was cut short, or that does the same now.
            Ok(_) | Err(provable_records::Error::Conflict { .. }) => {}
            Err(error) => return Err(format!("{name}: {error}")),
        }
        for part in &parts {
            let path = folder.join(part);
            let gone = match path.is_dir() {
                true => fs::remove_dir_all(&path),
                false => fs::remove_file(&path),
            };
            match gone {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(format!("{}: {error}", path.display()));
                }
                _ => {}
            }
        }
        all = all.saturating_sub(held);
        went.push(run);
    }
    Ok(went)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run that began `days` ago, with `printed` bytes of log, one event and its step.
    fn run(state: &Path, now: SystemTime, days: f64, printed: usize) -> String {
        let run = format!("{}-1", id_of(now - Duration::from_secs_f64(days * DAY.as_secs_f64())));
        let folder = state.join("runs").join(&run);
        for part in ["logs", "events", "steps"] {
            fs::create_dir_all(folder.join(part)).unwrap();
        }
        fs::write(folder.join("logs/unit.log"), "x".repeat(printed)).unwrap();
        fs::write(folder.join("events/unit.jsonl"), "").unwrap();
        fs::write(folder.join("steps/01_unit.json"), "{}").unwrap();
        run
    }

    #[test]
    fn what_an_old_run_printed_goes_by_age_and_budget_and_its_records_stay() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path();
        let now = SystemTime::now();
        let [ancient, older, newer, young] =
            [(31.0, 5), (20.0, 600), (3.0, 600), (0.5, 5000)].map(|(days, printed)| run(state, now, days, printed));
        let has = |run: &str, part: &str| state.join("runs").join(run).join(part).exists();
        let removed = |state: &Path, run: &str| Run::of(state, run).removed().unwrap();

        // Within the budget only what is too old goes, and what it says of itself stays.
        assert_eq!(bound_to(state, now, 1 << 20).unwrap(), [&*ancient]);
        assert!(!has(&ancient, "logs") && !has(&ancient, "events") && has(&ancient, "steps/01_unit.json"));
        let said = removed(state, &ancient).unwrap();
        assert_eq!(
            (said.rule, said.bytes, said.parts.join(" ")),
            (Rule::Age, 5, "logs events".into())
        );
        assert!(removed(state, &older).is_none());

        // Over it, the oldest first and no more than it takes; nothing of today, though that
        // alone is over the budget.
        assert_eq!(bound_to(state, now, 5700).unwrap(), [&*older]);
        assert_eq!(removed(state, &older).unwrap().rule, Rule::Budget);
        assert_eq!(bound_to(state, now, 100).unwrap(), [newer]);
        assert!(has(&young, "logs/unit.log"));

        // One that was cut short after it said so is finished, and says what it said.
        fs::create_dir_all(state.join("runs").join(&older).join("usage")).unwrap();
        assert_eq!(bound_to(state, now, 0).unwrap(), [&*older]);
        assert!(!has(&older, "usage"));
        assert_eq!(removed(state, &older).unwrap().parts, ["logs", "events"]);

        // And it is looked at once a day.
        let another = run(state, now, 40.0, 1);
        assert_eq!(bound(state, now).unwrap(), [another]);
        let last = run(state, now, 41.0, 1);
        assert!(bound(state, now).unwrap().is_empty());
        assert_eq!(bound(state, now + DAY + DAY).unwrap(), [last]);
    }
}
