//! How right each check's key has been, read from a repository's records (`provable show keys`).
//!
//! A pass under a key is reused without running anything, so a key can be wrong two ways.
//! Too narrow: the command read something the key does not hold, and a reused pass may be
//! wrong. Too wide: the key holds a file the command never reads, and the check runs again
//! for nothing. Records provable already keeps say how often each has been seen:
//!
//! - a pass run again (`rechecks/`), and whether it ended as the pass did;
//! - a run the machine's observer watched (`output.observed`), and what its processes
//!   opened that is in none of the step's own folders, the Nix store or the devices;
//! - a run predicted to end as its last pass did, since only files that pass never read had
//!   changed (`output.predicted`), and how it ended.
//!
//! Nothing is run and nothing is measured anew: this reads and adds up.

use provable_steps::State;
use provable_steps::runs::{self, Unread};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// How many of the newest runs are read when none is said.
pub const RUNS: usize = 500;
/// How many folders outside a key the lines for a person name, for a check and in all.
pub const SAID_FOLDERS: usize = 5;

pub const SCHEMA: &str = "provable.keys.v1";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Keys {
    pub schema: &'static str,
    /// The runs read: the newest, at most as many as were asked for.
    pub runs: usize,
    /// Every check's counts, added up.
    pub all: Seen,
    /// Each check the records say something of, by name.
    pub checks: Vec<CheckKeys>,
    /// The records of those runs that could not be read, and are in no count here.
    #[serde(skip_serializing_if = "Unread::is_none")]
    pub unread: Unread,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckKeys {
    pub check: String,
    #[serde(flatten)]
    pub seen: Seen,
}

/// What the records say of a key, or of all of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Seen {
    /// In the runs read: the steps whose command ran, and those a pass stood in for.
    pub ran: usize,
    pub reused: usize,
    /// Too narrow, by running again: every run of a pass again this state folder keeps,
    /// and how many did not end as the pass did.
    pub again: usize,
    pub ended_otherwise: usize,
    /// Too narrow, by watching, in the runs read: the steps an observer watched; of those,
    /// the ones that opened or asked about a file outside what the key holds; how many
    /// such opens, by the folder the file is in; and, apart, the opens of files the
    /// operating system shipped.
    pub watched: usize,
    pub reached_outside: usize,
    pub outside_opens: usize,
    pub outside: BTreeMap<String, usize>,
    pub system_opens: usize,
    /// And the reads their confinement refused, in the folder it hid from them: no key
    /// need hold those, since the answer is the same whatever is there.
    pub refused: usize,
    /// Too wide, in the runs read: the steps that ran predicted to end as their last pass
    /// did, how many did not, and the seconds their commands took.
    pub predicted: usize,
    pub predicted_otherwise: usize,
    pub predicted_seconds: f64,
}

impl Seen {
    fn add(&mut self, other: &Seen) {
        self.ran += other.ran;
        self.reused += other.reused;
        self.again += other.again;
        self.ended_otherwise += other.ended_otherwise;
        self.watched += other.watched;
        self.reached_outside += other.reached_outside;
        self.outside_opens += other.outside_opens;
        for (folder, opens) in &other.outside {
            *self.outside.entry(folder.clone()).or_default() += opens;
        }
        self.system_opens += other.system_opens;
        self.refused += other.refused;
        self.predicted += other.predicted;
        self.predicted_otherwise += other.predicted_otherwise;
        self.predicted_seconds += other.predicted_seconds;
    }

    fn says_something(&self) -> bool {
        self.ran + self.reused + self.again + self.watched + self.predicted > 0
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn json(file: &Path) -> Option<serde_json::Value> {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// What the records of `state` say of each check's key: its newest `runs` runs, and every
/// run of a pass again it keeps.
pub fn keys(state: &Path, runs: usize) -> Keys {
    let mut checks: BTreeMap<String, Seen> = BTreeMap::new();
    let mut unread = Unread::default();
    let mut newest = unread.or_count(state, runs::newest(state)).unwrap_or_default();
    newest.truncate(runs);
    for run in &newest {
        for record in unread.steps(run) {
            let seen = checks.entry(record.step.clone()).or_default();
            match record.state {
                State::Reused => seen.reused += 1,
                State::Succeeded | State::Failed => seen.ran += 1,
                _ => {}
            }
            let observed = record.observed("observed");
            // A step the observer wrote no process of says so, and was not watched.
            if observed["observer"].is_string() && observed.get("not_observed").is_none() {
                seen.watched += 1;
                let mut opens = 0;
                for (folder, count) in observed["outside"].as_object().into_iter().flatten() {
                    let count = count.as_u64().unwrap_or(0) as usize;
                    opens += count;
                    *seen.outside.entry(folder.clone()).or_default() += count;
                }
                seen.outside_opens += opens;
                seen.reached_outside += usize::from(opens > 0);
                seen.system_opens += observed["system"]["opens"].as_u64().unwrap_or(0) as usize;
                seen.refused += observed["refused"].as_u64().unwrap_or(0) as usize;
            }
            if let Some(one) = crate::reads::of_step(&record) {
                seen.predicted += one.predicted;
                seen.predicted_otherwise += one.ended_otherwise;
                seen.predicted_seconds += one.seconds;
            }
        }
    }
    let rechecks = state.join("rechecks");
    for key in names(&rechecks) {
        for run in names(&rechecks.join(&key)) {
            let Some(record) = json(&rechecks.join(&key).join(run)) else {
                continue;
            };
            let Some(check) = record["check"].as_str() else {
                continue;
            };
            let seen = checks.entry(check.to_owned()).or_default();
            seen.again += 1;
            seen.ended_otherwise += usize::from(record["agreed"] != true);
        }
    }
    let mut all = Seen::default();
    let checks: Vec<CheckKeys> = checks
        .into_iter()
        .filter(|(_, seen)| seen.says_something())
        .map(|(check, seen)| {
            all.add(&seen);
            CheckKeys { check, seen }
        })
        .collect();
    Keys {
        schema: SCHEMA,
        runs: newest.len(),
        all,
        checks,
        unread,
    }
}

/// The folders with the most opens, the most first, as `folder count`.
fn folders(outside: &BTreeMap<String, usize>) -> String {
    let mut by_opens: Vec<(&String, &usize)> = outside.iter().collect();
    by_opens.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let more = by_opens.len().saturating_sub(SAID_FOLDERS);
    let mut said: Vec<String> = by_opens
        .iter()
        .take(SAID_FOLDERS)
        .map(|(folder, opens)| format!("{folder} {opens}"))
        .collect();
    if more > 0 {
        said.push(format!("{more} more"));
    }
    said.join(", ")
}

fn narrow_by_running(seen: &Seen) -> String {
    match seen.again {
        0 => "no pass was run again".into(),
        again => format!("{again} passes run again, {} ended otherwise", seen.ended_otherwise),
    }
}

fn narrow_by_watching(seen: &Seen) -> String {
    match (seen.watched, seen.outside_opens) {
        (0, _) => "no run was watched by an observer".into(),
        (watched, 0) => format!("{watched} runs watched, none opened a file outside its key"),
        (watched, opens) => format!(
            "{watched} runs watched, {} opened files outside their key ({opens} opens: {})",
            seen.reached_outside,
            folders(&seen.outside)
        ),
    }
}

fn wide(seen: &Seen) -> String {
    match seen.predicted {
        0 => "no run was predicted to end as its last pass did".into(),
        predicted => format!(
            "{predicted} runs predicted to end as their last pass did ({:.0}s), {} ended otherwise",
            seen.predicted_seconds, seen.predicted_otherwise
        ),
    }
}

/// The lines for a person.
pub fn said(keys: &Keys, state: &Path) -> Vec<String> {
    let mut lines = vec![format!(
        "keys: how right each check's key has been, from the newest {} runs in {} and every pass it ran again",
        keys.runs,
        state.display()
    )];
    lines.extend(keys.unread.said());
    if keys.checks.is_empty() {
        lines.push("  the records say nothing of any check".into());
        return lines;
    }
    let all = &keys.all;
    lines.push(format!(
        "  steps: {} ran their command, {} reused a pass",
        all.ran, all.reused
    ));
    lines.push("too narrow (a reused pass could be wrong):".into());
    lines.push(format!("  {}", narrow_by_running(all)));
    lines.push(format!("  {}", narrow_by_watching(all)));
    if all.system_opens > 0 {
        lines.push(format!(
            "  and {} opens of files the operating system shipped, which no key holds",
            all.system_opens
        ));
    }
    if all.refused > 0 {
        lines.push(format!(
            "  and {} reads of the home folder that confinement refused, whatever is there",
            all.refused
        ));
    }
    lines.push("too wide (a check run again for nothing):".into());
    lines.push(format!("  {}", wide(all)));
    // One line a check, each count under its heading: a pair is how many, then how many
    // of those went the way a wrong key would make them go.
    lines.push(
        "by check: steps that ran and reused; passes run again and ended otherwise; runs watched and \
         reaching outside the key, with their opens there; runs predicted and ended otherwise"
            .into(),
    );
    let width = keys.checks.iter().map(|c| c.check.len()).max().unwrap_or(0).max(5);
    lines.push(format!(
        "  {:width$}  {:>5} {:>6}  {:>5} {:>9}  {:>7} {:>7} {:>6}  {:>9} {:>9}",
        "check", "ran", "reused", "again", "otherwise", "watched", "outside", "opens", "predicted", "otherwise"
    ));
    for check in &keys.checks {
        let seen = &check.seen;
        lines.push(format!(
            "  {:width$}  {:>5} {:>6}  {:>5} {:>9}  {:>7} {:>7} {:>6}  {:>9} {:>9}",
            check.check,
            seen.ran,
            seen.reused,
            seen.again,
            seen.ended_otherwise,
            seen.watched,
            seen.reached_outside,
            seen.outside_opens,
            seen.predicted,
            seen.predicted_otherwise
        ));
    }
    lines
}
