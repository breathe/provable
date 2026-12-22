//! Where the time of a repository's checks goes, read from its records (`provable show costs`).
//!
//! Feedback is as slow as the slowest thing a change makes run. Which check that is, how
//! often it runs when a pass could have stood, and which of its tests the time is in, are
//! all in records provable already keeps: a step says how long its command took, and a
//! check whose command sends its tests' ends says how long each test took. Nothing is run
//! and nothing is measured anew: this reads the newest runs and adds up.
//!
//! Two figures are kept apart for a check's tests, since tests run beside one another: what
//! they take in all, which is the work, and the one that takes longest by its mean. A check
//! whose command takes little more than its longest test is made faster by that test alone,
//! and by nothing done to the others.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// What `provable show costs --help` says (`crate::help`).
pub const HELP: &str = "\
Ranks a repository's checks by the time their commands took in all over its newest runs,
then its slowest tests. It reads the records on this machine and runs nothing. A check
that was reused in every one of those runs is left out.

  --state DIR   The state folder whose runs are read. Default: .provable
  --runs N      How many of the newest runs are read. Default: 50
  --json        Print one JSON document (provable.costs.v1). It has every test; the lines
                for a person have the 20 slowest, and say nothing of the tests and the
                machine use of a check whose command takes less than a second

Tests run beside one another, so a check's tests can take longer in all than its command
does. Tests are ranked by their mean. What a check used of the machine is a mean over the
runs that recorded it, except memory, which is the most any of them held. Energy is an
estimate on Linux.

Where the time of the newest run went:
  provable show costs --runs 1 --json

Exit status: 0; 2 when the options are wrong.";

/// How many of the newest runs are read when none is said.
pub const RUNS: usize = 50;
/// How many of the slowest tests the lines for a person list.
pub const SAID_TESTS: usize = 20;
/// The mean seconds of a check's command from which the lines say where its tests' time is.
pub const SAID_FROM: f64 = 1.0;

pub const SCHEMA: &str = "provable.costs.v1";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Costs {
    pub schema: &'static str,
    /// The runs read: the newest, at most as many as were asked for.
    pub runs: usize,
    /// Each check that ran its command in them, the one that took most in all first.
    pub checks: Vec<CheckCost>,
    /// Each test a check's command said the end of, the slowest first, by its mean.
    pub tests: Vec<TestCost>,
}

/// What a check's command cost over the runs read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckCost {
    pub check: String,
    /// The runs its command ran in, and those a pass stood in for it.
    pub ran: usize,
    pub reused: usize,
    /// Its command's seconds: in all, and for one run the mean and the most.
    pub seconds: f64,
    pub mean_seconds: f64,
    pub max_seconds: f64,
    /// What its command used of the machine, over the runs that say: the processor time of
    /// one, as a mean, and the most memory any held.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processor_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_peak_bytes: Option<u64>,
    /// The processor's energy for one run, as a mean over the runs that say it: as the
    /// system said it, or as the machine's observer reckoned it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub energy_joules: Option<f64>,
    /// The bytes one run had from other machines, and gave them, as a mean over the runs
    /// whose observer counted them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_bytes: Option<u64>,
    /// Its tests, when its command said how each ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestsCost>,
}

/// A check's tests over the runs that said them: means of one run's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestsCost {
    /// How many tests a run of it runs.
    pub count: f64,
    /// What they take in all, each counted whole though they run beside one another.
    pub seconds: f64,
    /// The test that takes longest, by its mean, and that mean.
    pub longest: String,
    pub longest_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestCost {
    pub test: String,
    pub check: String,
    /// The runs that ran it, and over them its mean and its most.
    pub ran: usize,
    pub mean_seconds: f64,
    pub max_seconds: f64,
}

#[derive(Default)]
struct Sum {
    count: usize,
    seconds: f64,
    max: f64,
}

impl Sum {
    fn add(&mut self, seconds: f64) {
        self.count += 1;
        self.seconds += seconds;
        self.max = self.max.max(seconds);
    }

    fn mean(&self) -> f64 {
        match self.count {
            0 => 0.0,
            count => self.seconds / count as f64,
        }
    }
}

/// The costs over the newest `runs` runs recorded in `state`.
pub fn costs(state: &Path, runs: usize) -> Costs {
    let folder = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&folder)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    // A run's id begins with its time.
    names.sort();
    let newest: Vec<&String> = names.iter().rev().take(runs).collect();
    let mut commands: BTreeMap<String, (Sum, usize)> = BTreeMap::new();
    // By check: each run's tests in all, and how many there were.
    let mut suites: BTreeMap<String, (Sum, Sum)> = BTreeMap::new();
    let mut tests: BTreeMap<(String, String), Sum> = BTreeMap::new();
    let mut used: BTreeMap<String, (Sum, u64)> = BTreeMap::new();
    let mut energy: BTreeMap<String, Sum> = BTreeMap::new();
    // By check: what a run received, and what it sent.
    let mut network: BTreeMap<String, (Sum, Sum)> = BTreeMap::new();
    for run in &newest {
        let run_dir = folder.join(run);
        let Ok(steps) = fs::read_dir(run_dir.join("steps")) else {
            continue;
        };
        for step in steps.flatten() {
            let Some(record) = fs::read(step.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            else {
                continue;
            };
            let Some(check) = record["step"].as_str() else { continue };
            if record["state"] == "Reused" {
                commands.entry(check.to_owned()).or_default().1 += 1;
                continue;
            }
            // Only a step whose command ran has a time for it.
            let Some(seconds) = record["output"]["phases"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|phase| phase["phase"] == "command")
                .and_then(|phase| phase["seconds"].as_f64())
            else {
                continue;
            };
            commands.entry(check.to_owned()).or_default().0.add(seconds);
            if let Ok(usage) = serde_json::from_value::<provable_supervise::Usage>(record["output"]["usage"].clone()) {
                let (processor, memory) = used.entry(check.to_owned()).or_default();
                processor.add(usage.user_seconds + usage.system_seconds);
                *memory = usage.memory_peak_bytes.max(*memory);
            }
            // The observer's is a part when it was not counted to the step's end.
            let reckoned = &record["output"]["observed"]["used"];
            if let Some(joules) = record["output"]["usage"]["energy_joules"]
                .as_f64()
                .or_else(|| reckoned["energy_joules"].as_f64().filter(|_| reckoned["whole"] == true))
            {
                energy.entry(check.to_owned()).or_default().add(joules);
            }
            if let (Some(received), Some(sent), true) = (
                reckoned["received_bytes"].as_f64(),
                reckoned["sent_bytes"].as_f64(),
                reckoned["whole"] == true,
            ) {
                let sums = network.entry(check.to_owned()).or_default();
                sums.0.add(received);
                sums.1.add(sent);
            }
            let Ok(events) = fs::read_to_string(crate::events::file(&run_dir, check)) else {
                continue;
            };
            let mut suite = Sum::default();
            for line in events.lines() {
                let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                    continue;
                };
                let event = &event["event"];
                let (Some("test"), Some(name), Some(seconds)) = (
                    event["kind"].as_str(),
                    event["name"].as_str(),
                    event["seconds"].as_f64(),
                ) else {
                    continue;
                };
                suite.add(seconds);
                tests
                    .entry((check.to_owned(), name.to_owned()))
                    .or_default()
                    .add(seconds);
            }
            if suite.count > 0 {
                let (all, count) = suites.entry(check.to_owned()).or_default();
                all.add(suite.seconds);
                count.add(suite.count as f64);
            }
        }
    }
    let mut tests: Vec<TestCost> = tests
        .into_iter()
        .map(|((check, test), sum)| TestCost {
            test,
            check,
            ran: sum.count,
            mean_seconds: sum.mean(),
            max_seconds: sum.max,
        })
        .collect();
    tests.sort_by(|a, b| b.mean_seconds.total_cmp(&a.mean_seconds).then(a.test.cmp(&b.test)));
    let mut checks: Vec<CheckCost> = commands
        .into_iter()
        .filter(|(_, (ran, _))| ran.count > 0)
        .map(|(check, (ran, reused))| {
            // Sorted slowest first, so the first of the check's is its longest.
            let longest = tests.iter().find(|test| test.check == check);
            let tests = suites
                .get(&check)
                .zip(longest)
                .map(|((all, count), longest)| TestsCost {
                    count: count.mean(),
                    seconds: all.mean(),
                    longest: longest.test.clone(),
                    longest_seconds: longest.mean_seconds,
                });
            CheckCost {
                ran: ran.count,
                reused,
                seconds: ran.seconds,
                mean_seconds: ran.mean(),
                max_seconds: ran.max,
                processor_seconds: used.get(&check).map(|(processor, _)| processor.mean()),
                memory_peak_bytes: used.get(&check).map(|(_, memory)| *memory),
                energy_joules: energy.get(&check).map(Sum::mean),
                received_bytes: network.get(&check).map(|(received, _)| received.mean() as u64),
                sent_bytes: network.get(&check).map(|(_, sent)| sent.mean() as u64),
                tests,
                check,
            }
        })
        .collect();
    checks.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then(a.check.cmp(&b.check)));
    Costs {
        schema: SCHEMA,
        runs: newest.len(),
        checks,
        tests,
    }
}

/// For a person: the checks by what they took in all, then the slowest tests.
pub fn said(costs: &Costs, state: &Path) -> Vec<String> {
    let mut lines = vec![format!(
        "provable show costs: the newest {} runs in {}",
        costs.runs,
        state.display()
    )];
    if costs.checks.is_empty() {
        lines.push("  no check ran its command in them".into());
        return lines;
    }
    lines.push("checks, by what their commands took in all:".into());
    for check in &costs.checks {
        lines.push(format!(
            "  {:>7.0}s  {}: ran {} (reused {}), mean {:.1}s, most {:.1}s",
            check.seconds, check.check, check.ran, check.reused, check.mean_seconds, check.max_seconds
        ));
        if let (Some(processor), Some(memory)) = (check.processor_seconds, check.memory_peak_bytes)
            && check.mean_seconds >= SAID_FROM
        {
            let energy = check
                .energy_joules
                .map(|joules| format!(" and {joules:.0} J"))
                .unwrap_or_default();
            // Most checks have no network, and nothing is said of it.
            let network = match (check.received_bytes, check.sent_bytes) {
                (Some(received), Some(sent)) if received + sent > 0 => format!(
                    ", {} received and {} sent",
                    crate::usage::size(received),
                    crate::usage::size(sent)
                ),
                _ => String::new(),
            };
            lines.push(format!(
                "            {processor:.1}s of processor time{energy}{network} a run, {} of memory at most",
                crate::usage::size(memory)
            ));
        }
        // Said of a check worth looking into: one whose command takes a second or more.
        if let Some(tests) = check.tests.as_ref().filter(|_| check.mean_seconds >= SAID_FROM) {
            let all = match tests.count.round() as u64 {
                1 => "its 1 test takes".to_owned(),
                count => format!("its {count} tests take"),
            };
            lines.push(format!(
                "            {all} {:.0}s in all; the longest, {}, takes {:.1}s on average",
                tests.seconds, tests.longest, tests.longest_seconds
            ));
        }
    }
    if !costs.tests.is_empty() {
        lines.push(format!(
            "tests, the slowest {} of {}:",
            SAID_TESTS.min(costs.tests.len()),
            costs.tests.len()
        ));
        for test in costs.tests.iter().take(SAID_TESTS) {
            lines.push(format!(
                "  {:>7.1}s  most {:.1}s, ran {}: {} ({})",
                test.mean_seconds, test.max_seconds, test.ran, test.test, test.check
            ));
        }
    }
    lines
}
