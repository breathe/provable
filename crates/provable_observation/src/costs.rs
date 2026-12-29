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
//!
//! Of one check it says instead what each run cost, from the run's measurements
//! ([`crate::measured`]).

use provable_steps::State;
use provable_steps::events;
use provable_steps::measurement::Measurement;
use provable_steps::output::{Observed, Said, Usage};
use provable_steps::runs::{self, Run, Unread};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How many of the newest runs are read when none is said.
pub const RUNS: usize = 50;
/// How many of the slowest tests the lines for a person list.
const SAID_TESTS: usize = 20;
/// The mean seconds of a check's command from which the lines say where its tests' time is.
const SAID_FROM: f64 = 1.0;

const SCHEMA: &str = "provable.costs.v2";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Costs {
    pub schema: &'static str,
    /// The runs read: the newest, at most as many as were asked for.
    pub runs: usize,
    /// Each check that ran its command in them, the one that took most in all first.
    pub checks: Vec<CheckCost>,
    /// Each test a check's command said the end of, the slowest first, by its mean.
    pub tests: Vec<TestCost>,
    /// Those of the checks that became slower. They are judged from more runs than are read
    /// for the rest ([`crate::slowed`]).
    pub slower: Vec<crate::slowed::Slowed>,
    /// The records of those runs that could not be read, and are in no figure here.
    #[serde(skip_serializing_if = "Unread::is_none")]
    pub unread: Unread,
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

/// The newest `count` runs recorded in `state`, the newest first.
fn newest(state: &Path, count: usize, unread: &mut Unread) -> Vec<Run> {
    let mut newest = unread.or_count(state, runs::newest(state)).unwrap_or_default();
    newest.truncate(count);
    newest
}

/// The costs over the newest `runs` runs recorded in `state`.
pub fn costs(state: &Path, runs: usize) -> Costs {
    let mut unread = Unread::default();
    let newest = newest(state, runs, &mut unread);
    let mut sums: BTreeMap<String, Sums> = BTreeMap::new();
    let mut tests: BTreeMap<(String, String), Sum> = BTreeMap::new();
    for run in &newest {
        for record in unread.steps(run) {
            let check = &record.step;
            let sums = sums.entry(check.to_owned()).or_default();
            if record.state == State::Reused {
                sums.reused += 1;
                continue;
            }
            let Some(seconds) = record.command_seconds() else {
                continue;
            };
            sums.ran.add(seconds);
            sums.used(
                unread.or_count(&run.folder, record.usage()).and_then(Said::seen),
                unread.or_count(&run.folder, record.seen()).and_then(Said::seen),
            );
            let mut suite = Sum::default();
            for (name, seconds) in tests_of(&events::read(&run.events(check)).unwrap_or_default()) {
                suite.add(seconds);
                tests.entry((check.to_owned(), name)).or_default().add(seconds);
            }
            if suite.count > 0 {
                sums.tests_seconds.add(suite.seconds);
                sums.tests_count.add(suite.count as f64);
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
    let mut checks: Vec<CheckCost> = sums
        .into_iter()
        .filter(|(_, sums)| sums.ran.count > 0)
        // Sorted slowest first, so the first of the check's tests is its longest.
        .map(|(check, sums)| sums.cost(tests.iter().find(|test| test.check == check), check))
        .collect();
    checks.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then(a.check.cmp(&b.check)));
    let ran = checks.iter().map(|check| check.check.clone()).collect();
    Costs {
        schema: SCHEMA,
        runs: newest.len(),
        slower: crate::slowed::slowed(state, &ran),
        checks,
        tests,
        unread,
    }
}

/// What the runs of one check took, summed: its commands, and of those that say so what
/// they used, and their tests in all with how many there were.
#[derive(Default)]
struct Sums {
    ran: Sum,
    reused: usize,
    processor: Sum,
    memory_peak: u64,
    energy: Sum,
    received: Sum,
    sent: Sum,
    tests_seconds: Sum,
    tests_count: Sum,
}

impl Sums {
    /// Add what one run used, as its own step counted it and as an observer did.
    fn used(&mut self, usage: Option<Usage>, watched: Option<Observed>) {
        if let Some(usage) = &usage {
            self.processor.add(usage.user_seconds + usage.system_seconds);
            self.memory_peak = usage.memory_peak_bytes.max(self.memory_peak);
        }
        // The observer's is a part when it was not counted to the step's end.
        let reckoned = watched.and_then(|seen| seen.used).filter(|used| used.whole);
        let counted = usage.and_then(|usage| usage.energy_joules);
        if let Some(joules) = counted.or(reckoned.as_ref().and_then(|used| used.energy_joules)) {
            self.energy.add(joules);
        }
        if let Some((received, sent)) = reckoned.and_then(|used| used.received_bytes.zip(used.sent_bytes)) {
            self.received.add(received as f64);
            self.sent.add(sent as f64);
        }
    }

    fn cost(self, longest: Option<&TestCost>, check: String) -> CheckCost {
        let mean = |sum: &Sum| (sum.count > 0).then(|| sum.mean());
        CheckCost {
            ran: self.ran.count,
            reused: self.reused,
            seconds: self.ran.seconds,
            mean_seconds: self.ran.mean(),
            max_seconds: self.ran.max,
            processor_seconds: mean(&self.processor),
            memory_peak_bytes: (self.processor.count > 0).then_some(self.memory_peak),
            energy_joules: mean(&self.energy),
            received_bytes: mean(&self.received).map(|bytes| bytes as u64),
            sent_bytes: mean(&self.sent).map(|bytes| bytes as u64),
            tests: longest.map(|longest| TestsCost {
                count: self.tests_count.mean(),
                seconds: self.tests_seconds.mean(),
                longest: longest.test.clone(),
                longest_seconds: longest.mean_seconds,
            }),
            check,
        }
    }
}

/// Each test that a step's `events` say ended, and how long it took.
fn tests_of(events: &[events::Entry]) -> impl Iterator<Item = (String, f64)> {
    let tests = events.iter().filter(|entry| entry.kind() == Some("test"));
    tests.filter_map(|entry| {
        let event = entry.event.as_ref()?;
        Some((event["name"].as_str()?.to_owned(), event["seconds"].as_f64()?))
    })
}

/// For a person: the checks by what they took in all, then the slowest tests.
pub fn said(costs: &Costs, state: &Path) -> Vec<String> {
    let mut lines = vec![format!(
        "provable show costs: the newest {} runs in {}",
        costs.runs,
        state.display()
    )];
    lines.extend(costs.unread.said());
    if costs.checks.is_empty() {
        lines.push("  no check ran its command in them".into());
        return lines;
    }
    lines.extend(costs.slower.iter().map(|slowed| format!("slower: {}", slowed.said())));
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
                    provable_steps::output::size(received),
                    provable_steps::output::size(sent)
                ),
                _ => String::new(),
            };
            lines.push(format!(
                "            {processor:.1}s of processor time{energy}{network} a run, {} of memory at most",
                provable_steps::output::size(memory)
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

const CHECK_SCHEMA: &str = "provable.check_costs.v1";

/// What each run of one check cost. It says no more than that: whether the check's cost
/// moved is a claim's to ask (`Metric:`), of runs made alike.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckCosts {
    pub schema: &'static str,
    pub check: String,
    /// The runs read, as in [`Costs`].
    pub runs: usize,
    /// Those of them that ran its command, the newest first.
    pub ran: Vec<RunCost>,
    /// When none did: every check of the runs read that ran one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    /// As in [`Costs`].
    #[serde(skip_serializing_if = "Unread::is_none")]
    pub unread: Unread,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunCost {
    pub run: String,
    /// The commit the run was at, and whether the tree held changes not of it.
    pub commit: Option<String>,
    pub dirty: bool,
    pub state: String,
    pub started: Option<String>,
    /// How long its command took.
    pub seconds: f64,
    /// Why no pass stood in for it: what had moved in its key.
    pub why: Option<String>,
    /// All that was measured of it.
    pub measurements: Vec<Measurement>,
    /// Why that could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<String>,
}

/// What each of the newest `runs` runs recorded in `state` that ran `check` cost.
pub fn of_check(state: &Path, runs: usize, check: &str) -> CheckCosts {
    let mut unread = Unread::default();
    let newest = newest(state, runs, &mut unread);
    let (mut ran, mut others) = (vec![], BTreeSet::new());
    for run in &newest {
        for record in unread.steps(run) {
            let Some(seconds) = record.command_seconds() else {
                continue;
            };
            if record.step != check {
                others.insert(record.step);
                continue;
            }
            let (measurements, unread) = match crate::measured::of(state, &record) {
                Ok(measurements) => (measurements, None),
                Err(why) => (vec![], Some(why)),
            };
            let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
            let source = record.observed("source");
            ran.push(RunCost {
                run: run.id.clone(),
                commit: text(&source["revision"]),
                dirty: source["dirty"] != false,
                state: format!("{:?}", record.state),
                started: record.started.clone(),
                seconds,
                why: text(record.observed("reuse_summary")),
                measurements,
                unread,
            });
        }
    }
    CheckCosts {
        schema: CHECK_SCHEMA,
        check: check.to_owned(),
        runs: newest.len(),
        others: match ran.is_empty() {
            true => others.into_iter().collect(),
            false => vec![],
        },
        ran,
        unread,
    }
}

impl RunCost {
    /// The one reading `projection` made of `value`.
    fn read(&self, projection: &str, value: &str) -> Option<f64> {
        let made = self
            .measurements
            .iter()
            .find(|made| made.projection.name == projection)?;
        let value = made.values.iter().find(|one| one.name == value)?;
        value.readings.first().copied()
    }

    /// What it cost, in words: only what was read.
    fn said(&self) -> String {
        let mut said = vec![format!("{:.1}s", self.seconds)];
        let used = |value: &str| self.read("used", value);
        let size = |bytes: f64| provable_steps::output::size(bytes as u64);
        said.extend(used("processor_seconds").map(|seconds| format!("{seconds:.1}s of processor time")));
        said.extend(used("memory_peak_bytes").map(|bytes| format!("{} of memory at most", size(bytes))));
        said.extend(used("energy_joules").map(|joules| format!("{joules:.0} J")));
        if let (Some(received), Some(sent)) = (used("received_bytes"), used("sent_bytes"))
            && received + sent > 0.0
        {
            said.push(format!("{} received and {} sent", size(received), size(sent)));
        }
        if let (Some(count), Some(seconds)) = (self.read("tests", "count"), self.read("tests", "seconds")) {
            said.push(format!("{count:.0} tests of {seconds:.1}s in all"));
        }
        said.join(", ")
    }

    /// Under what conditions it ran, where that was read.
    fn conditions(&self) -> Option<String> {
        let made = self.measurements.iter().find(|made| made.projection.name == "used");
        let conditions = &made.or(self.measurements.first())?.conditions;
        Some(format!("{}, {}", conditions.machine(), conditions.said()))
    }
}

/// For a person: each run in two or three lines, the newest first. The conditions are said
/// once where they are the same for all.
pub fn check_said(costs: &CheckCosts, state: &Path) -> Vec<String> {
    let mut lines = vec![format!(
        "provable show costs: {} in the newest {} runs in {}",
        costs.check,
        costs.runs,
        state.display()
    )];
    lines.extend(costs.unread.said());
    if costs.ran.is_empty() {
        lines.push("  its command ran in none of them".into());
        if !costs.others.is_empty() {
            lines.push(format!("  the checks whose commands did: {}", costs.others.join(", ")));
        }
        return lines;
    }
    let conditions: BTreeSet<Option<String>> = costs.ran.iter().map(RunCost::conditions).collect();
    if let (1, Some(Some(all))) = (conditions.len(), conditions.first()) {
        lines.push(format!("  each {all}"));
    }
    for run in &costs.ran {
        let commit = match (&run.commit, run.dirty) {
            (Some(commit), dirty) => format!(
                "{}{}",
                commit.get(..9).unwrap_or(commit),
                if dirty { " with changes" } else { "" }
            ),
            (None, _) => "no commit".into(),
        };
        let state = match run.state.as_str() {
            "Succeeded" => String::new(),
            other => format!(" ({other})"),
        };
        let started = run.started.as_deref().unwrap_or(&run.run);
        let started = started.get(..16).unwrap_or(started).replace('T', " ");
        lines.push(format!("{started}  {commit}{state}: {}", run.said()));
        if conditions.len() > 1 {
            let how = run.conditions();
            lines.push(format!(
                "    {}",
                how.as_deref().unwrap_or("its conditions are not recorded")
            ));
        }
        lines.extend(run.why.as_ref().map(|why| format!("    {why}")));
        lines.extend(
            run.unread
                .as_ref()
                .map(|why| format!("    what was measured could not be read: {why}")),
        );
    }
    lines
}
