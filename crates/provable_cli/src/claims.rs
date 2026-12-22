//! What a change says it is: a claim, read from its commit's trailers (docs/design.md, A
//! change says what it is).
//!
//! A commit's message may end with trailers that say what kind of change it is and what
//! should be observed because of it: `Change: fix` with the `Rule:` that was broken and the
//! `Test:` that states it, `Change: performance` with the `Measure:` that moves, and so on.
//! A claim is a prediction, written with the change and carried by Git; what tests it is the
//! step records provable already keeps. Here a claim is only read, and a span of commits
//! (what a take brings) is read with the claims of each.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// The kinds of change a claim may name, each one provable can test.
pub const KINDS: &[&str] = &["fix", "feature", "refactor", "performance", "dependency", "declaration"];

/// The most commits of a span that are read; the rest are counted.
pub const SPAN_COMMITS: usize = 100;

/// What a commit's trailers claim of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// The kinds of change it says it is (`Change:`), of [`KINDS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    /// The rules it says were broken and now hold (`Rule:`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// The tests that state what it claims (`Test:`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    /// The measures it says move (`Measure:`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<String>,
    /// Kinds named with `Change:` that are not of [`KINDS`]: said, so a misspelling shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
}

impl Claims {
    pub fn is_empty(&self) -> bool {
        self == &Claims::default()
    }

    /// In a few words: the kinds, and what each names.
    pub fn said(&self) -> String {
        let mut words: Vec<String> = self.changes.clone();
        words.extend(self.unknown.iter().map(|kind| format!("{kind} (not a kind)")));
        let named = |what: &str, items: &[String]| (!items.is_empty()).then(|| format!("{what} {}", items.join(", ")));
        let names: Vec<String> = [
            named("rule", &self.rules),
            named("test", &self.tests),
            named("measure", &self.measures),
        ]
        .into_iter()
        .flatten()
        .collect();
        match names.is_empty() {
            true => words.join(", "),
            false => format!("{} ({})", words.join(", "), names.join("; ")),
        }
    }
}

/// The trailers of `message`: its last paragraph, when every line of it is `Key: value`.
pub fn trailers(message: &str) -> Vec<(String, String)> {
    let Some(last) = message
        .trim_end()
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .last()
    else {
        return vec![];
    };
    let parsed: Option<Vec<(String, String)>> = last
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(':')?;
            let keyed = key.starts_with(|c: char| c.is_ascii_alphabetic())
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            let value = value.trim();
            (keyed && !value.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect();
    // A message of one paragraph is its subject, never trailers.
    match message.trim().contains("\n\n") {
        true => parsed.unwrap_or_default(),
        false => vec![],
    }
}

/// The line of `message` that says a kind of change and is not read as a claim: a `Change:`
/// outside the last paragraph (a blank line before a later trailer puts it there), or in a
/// last paragraph that has a line which is not `Name: value`. Only a line that says kinds
/// and nothing else, so prose is not taken for one; none when a claim is read.
pub fn unread(message: &str) -> Option<&str> {
    if !claims(message).changes.is_empty() {
        return None;
    }
    message.trim().lines().skip(1).map(str::trim).find(|line| {
        line.split_once(':').is_some_and(|(key, value)| {
            key.eq_ignore_ascii_case("change")
                && value
                    .split(',')
                    .all(|kind| KINDS.iter().any(|known| kind.trim().eq_ignore_ascii_case(known)))
        })
    })
}

/// `unread` of a commit's message, in words for a person.
pub fn unread_of(repository: &Path, commit: &str) -> Result<Option<String>, String> {
    let message = git(repository, &["log", "-1", "--format=%B", commit])?;
    Ok(unread(&message).map(|line| {
        format!(
            "\"{line}\" is not read as a claim: trailers are the message's last paragraph, every line of it `Name: value`, with no blank line between them"
        )
    }))
}

/// The names a `Test:` trailer lists: one, or several separated by commas. A comma inside
/// brackets is part of a name, as in a test's parameters (`test_sum[1, 2]`).
fn listed(value: &str) -> Vec<String> {
    let (mut names, mut name, mut depth) = (vec![], String::new(), 0usize);
    for c in value.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                names.push(std::mem::take(&mut name));
                continue;
            }
            _ => {}
        }
        name.push(c);
    }
    names.push(name);
    names
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// What `message` claims, from its trailers. Keys are read whatever their case. A `Test:`
/// names one test or several, separated by commas.
pub fn claims(message: &str) -> Claims {
    let mut claims = Claims::default();
    for (key, value) in trailers(message) {
        match key.to_ascii_lowercase().as_str() {
            "change" => {
                for kind in value.split(',').map(|kind| kind.trim().to_ascii_lowercase()) {
                    match KINDS.contains(&kind.as_str()) {
                        true => claims.changes.push(kind),
                        false => claims.unknown.push(kind),
                    }
                }
            }
            "rule" => claims.rules.push(value),
            "test" => claims.tests.extend(listed(&value)),
            "measure" => claims.measures.push(value),
            _ => {}
        }
    }
    claims
}

/// One commit of a span: its subject and what it claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub commit: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Claims::is_empty")]
    pub claims: Claims,
}

/// The commits of `to` that `from` has not, oldest first: what moving from one to the
/// other brings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub from: String,
    pub to: String,
    /// The newest [`SPAN_COMMITS`] of them.
    pub commits: Vec<Change>,
    /// How many older ones there are beyond those.
    #[serde(default)]
    pub more: usize,
}

impl Span {
    /// One line for each commit that claims something, and how many claim nothing.
    pub fn said(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .commits
            .iter()
            .filter(|change| !change.claims.is_empty())
            .map(|change| {
                format!(
                    "{} {}: {}",
                    &change.commit[..change.commit.len().min(12)],
                    change.claims.said(),
                    change.subject
                )
            })
            .collect();
        let unclaimed = self.commits.iter().filter(|change| change.claims.is_empty()).count() + self.more;
        if unclaimed > 0 {
            lines.push(format!("{unclaimed} more that claim nothing"));
        }
        lines
    }

    /// In one line: how many commits, and the kinds they claim.
    pub fn summary(&self) -> String {
        let count = self.commits.len() + self.more;
        let mut kinds: Vec<String> = vec![];
        for change in &self.commits {
            for kind in &change.claims.changes {
                if !kinds.contains(kind) {
                    kinds.push(kind.clone());
                }
            }
        }
        let commits = match count {
            1 => "1 commit".to_owned(),
            count => format!("{count} commits"),
        };
        match kinds.is_empty() {
            true => commits,
            false => format!("{commits}, claiming {}", kinds.join(", ")),
        }
    }
}

/// The span from `from` to `to` in the repository at `repository`, which holds both.
pub fn span(repository: &Path, from: &str, to: &str) -> Result<Span, String> {
    let range = format!("{from}..{to}");
    let count: usize = git(repository, &["rev-list", "--count", &range])?
        .trim()
        .parse()
        .map_err(|e| format!("git rev-list --count {range}: {e}"))?;
    let limit = SPAN_COMMITS.to_string();
    // Each commit as its hash, a NUL and its message, ended by a record separator.
    let log = git(
        repository,
        &["log", "--reverse", "-n", &limit, "--format=%H%x00%B%x1e", &range],
    )?;
    let commits: Vec<Change> = log
        .split('\u{1e}')
        .filter_map(|entry| {
            let (commit, message) = entry.trim_start_matches('\n').split_once('\0')?;
            Some(Change {
                commit: commit.to_owned(),
                subject: message.lines().next().unwrap_or_default().to_owned(),
                claims: claims(message),
            })
        })
        .collect();
    Ok(Span {
        from: from.into(),
        to: to.into(),
        more: count.saturating_sub(commits.len()),
        commits,
    })
}

/// The schema of a judgement of a commit's claims.
/// `v1` had no `measures`, and `v2` no `median` of a measure's readings or `change`; both
/// are read as this.
pub const JUDGEMENT_SCHEMA: &str = "provable.claims.v3";

/// What the records say of each claim of an admitted commit: written beside its admission
/// (`claims/<commit>/<run>.json`) by the gate that admitted it. Like the gate's, it is a
/// judgement over records, made again the same from them; nothing is run for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judgement {
    pub target: String,
    pub commit: String,
    /// Its first parent, which the claims are judged against; none for a first commit.
    pub parent: Option<String>,
    pub claims: Claims,
    /// The admissions whose passes were read: the commit's, and its parent's when the
    /// parent was admitted here.
    pub admission: String,
    pub parent_admission: Option<String>,
    pub verdicts: Vec<Verdict>,
}

impl provable_records::Schema for Judgement {
    const SCHEMA: &'static str = JUDGEMENT_SCHEMA;
    const BEFORE: &'static [&'static str] = &["provable.claims.v1", "provable.claims.v2"];
}

pub use provable_judgement::Bearing;

/// The verdict on one kind a commit claims.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub kind: String,
    pub bearing: Bearing,
    /// Why, in a line.
    pub said: String,
    /// Each test the claim names, as the commit's and its parent's passes saw it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<TestSeen>,
    /// Each measure the claim names, as the commit's and its parent's runs read it, when it
    /// is judged by them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<MeasureSeen>,
}

/// The fewest readings of a measure, at the parent and at the commit each, that it is
/// judged to have moved from: with fewer, how far it strays from run to run is not known.
pub const READINGS: usize = 3;

/// One measure that one check sends, as the runs of the check on the parent's inputs and on
/// the commit's read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasureSeen {
    pub check: String,
    pub measure: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub at_parent: Readings,
    pub at_commit: Readings,
    /// The check read the same inputs at both (a step key they share), so the commit
    /// changed nothing it measures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_inputs: bool,
    /// `down` or `up`: every reading at the commit is beyond every reading at the parent,
    /// with at least [`READINGS`] on each side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<String>,
    /// By about how much, when it moved and the parent's readings are above zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<Moved>,
}

/// How much a measure moved, each as a fraction of the parent's reading (`-0.46` is 46%
/// lower): `about`, from the median at the parent to the median at the commit; `least` and
/// `most`, the nearest and farthest any reading at the commit is from any at the parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub about: f64,
    pub least: f64,
    pub most: f64,
}

impl Moved {
    /// From the readings on either side, when the parent's are all above zero.
    fn of(parent: &Readings, commit: &Readings) -> Option<Moved> {
        let (Some(p_low), Some(p_high), Some(p_median)) = (parent.low, parent.high, parent.median) else {
            return None;
        };
        let (Some(c_low), Some(c_high), Some(c_median)) = (commit.low, commit.high, commit.median) else {
            return None;
        };
        if p_low <= 0.0 {
            return None;
        }
        let ratios = [
            (c_low - p_low) / p_low,
            (c_low - p_high) / p_high,
            (c_high - p_low) / p_low,
            (c_high - p_high) / p_high,
        ];
        let by_size = |a: &f64, b: &f64| a.abs().total_cmp(&b.abs());
        Some(Moved {
            about: (c_median - p_median) / p_median,
            least: *ratios.iter().min_by(|a, b| by_size(a, b))?,
            most: *ratios.iter().max_by(|a, b| by_size(a, b))?,
        })
    }

    /// `by about 46% (36–58%)`; with no range when its ends are said the same.
    fn said(&self) -> String {
        let percent = |fraction: f64| {
            let percent = fraction.abs() * 100.0;
            match percent < 1.0 {
                true => format!("{percent:.1}"),
                false => format!("{percent:.0}"),
            }
        };
        let (least, most) = (percent(self.least), percent(self.most));
        match least == most {
            true => format!("by about {}%", percent(self.about)),
            false => format!("by about {}% ({least}–{most}%)", percent(self.about)),
        }
    }
}

/// How many readings, and the lowest and highest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Readings {
    pub n: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<f64>,
    /// The middle reading, or the mean of the middle two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median: Option<f64>,
}

impl Readings {
    fn of(values: &[f64]) -> Readings {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        let middle = sorted.len() / 2;
        Readings {
            n: values.len(),
            low: sorted.first().copied(),
            high: sorted.last().copied(),
            median: match sorted.len() {
                0 => None,
                n if n % 2 == 1 => Some(sorted[middle]),
                _ => Some((sorted[middle - 1] + sorted[middle]) / 2.0),
            },
        }
    }

    fn said(&self, unit: Option<&str>) -> String {
        let unit = unit.unwrap_or("");
        match (self.low, self.high) {
            (Some(low), Some(high)) if low == high => format!("{low}{unit} ({})", self.n),
            (Some(low), Some(high)) => format!("{low}–{high}{unit} ({})", self.n),
            _ => "no reading".into(),
        }
    }
}

/// What the runs here read of each measure, on the parent's inputs and on the commit's.
struct Found {
    series: Vec<Series>,
    /// The checks that ran on either, whether or not they sent a reading.
    checks: std::collections::BTreeSet<String>,
    /// Why a step's measurement could not be read, for each that could not.
    unread: Vec<String>,
}

/// The readings of one measure that were read alike.
struct Series {
    seen: MeasureSeen,
    /// How they were, when others of the measure were read otherwise.
    alike: Option<String>,
}

/// How a reading was made: two are compared only when it is the same for both. What was
/// read in another unit, under other conditions or by another computation is another
/// number, whatever its name.
struct Alike {
    conditions: provable_steps::measurement::Conditions,
    unit: Option<String>,
    projection: provable_steps::measurement::Projection,
}

impl Alike {
    fn compares(&self, other: &Alike) -> bool {
        self.conditions.agree(&other.conditions) && self.unit == other.unit && self.projection == other.projection
    }

    /// In words, what sets it apart from `others`; none when nothing does.
    fn apart(&self, others: &[Alike]) -> Option<String> {
        let mut said = vec![];
        if others.iter().any(|other| !self.conditions.agree(&other.conditions)) {
            said.push(self.conditions.said());
        }
        if others.iter().any(|other| self.unit != other.unit) {
            said.push(match &self.unit {
                Some(unit) => format!("in {unit}"),
                None => "in a unit it does not say".into(),
            });
        }
        if others.iter().any(|other| self.projection != other.projection) {
            said.push(format!(
                "by version {} of {}",
                self.projection.version, self.projection.name
            ));
        }
        (!said.is_empty()).then(|| said.join(", "))
    }
}

/// The readings of every measure a check sent in a run on `commit`'s inputs or `parent`'s.
/// A check's inputs at a commit are the keys of its steps whose run was at that commit with
/// nothing changed in the tree; every step under one of those keys, at whatever commit or
/// none, read the same inputs, and its readings count. A step reused or not started read
/// nothing. Readings are compared only where they were read alike ([`Alike`]).
fn found(state: &Path, parent: Option<&str>, commit: &str) -> Found {
    use std::collections::{BTreeMap, BTreeSet};
    struct Step<'a> {
        state: &'a Path,
        record: serde_json::Value,
        check: String,
        key: String,
        revision: Option<String>,
        dirty: bool,
    }
    let mut steps = vec![];
    // The branch's runs, and those `provable prove --due` made on a parent's code for its readings
    // (`crate::due::parent_readings`).
    let of_parent = crate::due::parent_state(state);
    for (state, run) in [state, &of_parent].into_iter().flat_map(|state| {
        let runs = std::fs::read_dir(state.join("runs"));
        runs.into_iter().flatten().flatten().map(move |run| (state, run))
    }) {
        for file in std::fs::read_dir(run.path().join("steps"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(bytes) = std::fs::read(file.path()) else {
                continue;
            };
            let Ok(record) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            if matches!(record["state"].as_str(), Some("Reused" | "NotStarted") | None) {
                continue;
            }
            let (Some(check), Some(key)) = (record["step"].as_str(), record["key"].as_str()) else {
                continue;
            };
            steps.push(Step {
                state,
                check: check.to_owned(),
                key: key.to_owned(),
                revision: record["output"]["source"]["revision"].as_str().map(str::to_owned),
                dirty: record["output"]["source"]["dirty"] != false,
                record,
            });
        }
    }
    let keys_at = |at: Option<&str>| -> BTreeSet<(String, String)> {
        steps
            .iter()
            .filter(|step| at.is_some() && step.revision.as_deref() == at && !step.dirty)
            .map(|step| (step.check.clone(), step.key.clone()))
            .collect()
    };
    let (at_commit, at_parent) = (keys_at(Some(commit)), keys_at(parent));
    let mut checks = BTreeSet::new();
    let mut unread = vec![];
    // By check and measure, for each way it was read: the readings on the parent's inputs,
    // and on the commit's.
    type Sides = (Vec<f64>, Vec<f64>);
    let mut read: BTreeMap<(String, String), Vec<(Alike, Sides)>> = BTreeMap::new();
    for step in &steps {
        let id = (step.check.clone(), step.key.clone());
        let (on_parent, on_commit) = (at_parent.contains(&id), at_commit.contains(&id));
        if !on_parent && !on_commit {
            continue;
        }
        checks.insert(step.check.clone());
        let measurement = match crate::measured::of(step.state, &step.record) {
            Ok(Some(measurement)) => measurement,
            Ok(None) => continue,
            Err(why) => {
                unread.push(why);
                continue;
            }
        };
        for value in measurement.values {
            let alike = Alike {
                conditions: measurement.conditions.clone(),
                unit: value.unit,
                projection: measurement.projection.clone(),
            };
            let ways = read.entry((step.check.clone(), value.name)).or_default();
            let at = match ways.iter().position(|(known, _)| known.compares(&alike)) {
                Some(at) => at,
                None => {
                    ways.push((alike, Sides::default()));
                    ways.len() - 1
                }
            };
            let (parent, commit) = &mut ways[at].1;
            if on_parent {
                parent.extend(&value.readings);
            }
            if on_commit {
                commit.extend(&value.readings);
            }
        }
    }
    let shared: BTreeSet<&String> = at_commit.intersection(&at_parent).map(|(check, _)| check).collect();
    let series = read
        .into_iter()
        .flat_map(|(named, ways)| {
            let (alike, sides): (Vec<Alike>, Vec<Sides>) = ways.into_iter().unzip();
            let apart: Vec<Option<String>> = alike.iter().map(|one| one.apart(&alike)).collect();
            // Read alike on both sides in some way, those on one side alone have nothing to
            // be compared with, and say nothing.
            let compared = |(parent, commit): &Sides| !parent.is_empty() && !commit.is_empty();
            let any = sides.iter().any(compared);
            alike
                .into_iter()
                .zip(apart)
                .zip(sides)
                .filter(|(_, sides)| !any || compared(sides))
                .map(|((alike, apart), sides)| (named.clone(), alike.unit, apart, sides))
                .collect::<Vec<_>>()
        })
        .map(|((check, measure), unit, alike, (parent, commit))| {
            let (at_parent, at_commit) = (Readings::of(&parent), Readings::of(&commit));
            let same_inputs = shared.contains(&check);
            let enough = at_parent.n >= READINGS && at_commit.n >= READINGS && !same_inputs;
            let moved = match (at_parent.low, at_parent.high, at_commit.low, at_commit.high) {
                (Some(_), Some(high), Some(low), _) if enough && low > high => Some("up".to_owned()),
                (Some(low), _, _, Some(high)) if enough && high < low => Some("down".to_owned()),
                _ => None,
            };
            let change = moved.as_ref().and_then(|_| Moved::of(&at_parent, &at_commit));
            let seen = MeasureSeen {
                check,
                measure,
                unit,
                at_parent,
                at_commit,
                same_inputs,
                moved,
                change,
            };
            Series { seen, alike }
        })
        .collect();
    Found { series, checks, unread }
}

/// Which way a claimed measure is said to move, from the last word of `Measure:`: `down`
/// (or `lower`, `less`, `fewer`), `up` (or `higher`, `more`); none, and either way is the
/// claim. The name is what comes before it: a measure, the check that sends it, or both
/// as `<check>.<measure>`.
fn measure_claimed(said: &str) -> (String, Option<&'static str>) {
    let words: Vec<&str> = said.split_whitespace().collect();
    let way = match words.last().map(|w| w.to_ascii_lowercase()).as_deref() {
        Some("down" | "lower" | "less" | "fewer") => Some("down"),
        Some("up" | "higher" | "more") => Some("up"),
        _ => None,
    };
    let name = match (way, words.split_last()) {
        (Some(_), Some((_, rest))) if !rest.is_empty() => rest.join(" "),
        _ => words.join(" "),
    };
    (name, way)
}

/// The verdict on a claim judged by the measures it names (`Measure:`): borne out when one
/// of them moved beyond the parent's readings (the way the claim says, when it says one),
/// not borne out when one moved the other way, or when every one was read enough and none
/// moved; unobserved otherwise, saying what is missing.
fn by_measures(kind: &str, named: &[String], found: &Found) -> Verdict {
    let mut seen: Vec<MeasureSeen> = vec![];
    let mut said: Vec<String> = vec![];
    let (mut moved, mut against, mut short) = (false, false, false);
    for claimed in named {
        let (name, way) = measure_claimed(claimed);
        let matching: Vec<&Series> = found
            .series
            .iter()
            .filter(|Series { seen: s, .. }| {
                s.measure == name || s.check == name || format!("{}.{}", s.check, s.measure) == name
            })
            .collect();
        if matching.is_empty() {
            short = true;
            said.push(match found.checks.contains(&name) {
                true => format!(
                    "{name} sent no reading: a check sends each number it measures as an event (`provable-event measure name=… value=…`)"
                ),
                false => format!("no check here read {name} on the parent's or the commit's inputs"),
            });
        }
        for Series { seen: series, alike } in matching {
            let unit = series.unit.as_deref();
            let how = alike.as_ref().map(|how| format!(" ({how})")).unwrap_or_default();
            let both = format!(
                "{}.{}{how} {} at the parent, {} here",
                series.check,
                series.measure,
                series.at_parent.said(unit),
                series.at_commit.said(unit)
            );
            let outcome = if series.same_inputs {
                "the check read the same inputs at both, so the commit changed nothing it measures".to_owned()
            } else if alike.is_some() && (series.at_parent.n == 0 || series.at_commit.n == 0) {
                short = true;
                "on the other side it was read otherwise, and only readings made alike are compared".to_owned()
            } else if series.at_parent.n < READINGS || series.at_commit.n < READINGS {
                short = true;
                format!("too few readings, {READINGS} on each side are compared")
            } else {
                match (series.moved.as_deref(), way) {
                    (Some(went), Some(claimed)) if went != claimed => {
                        against = true;
                        match &series.change {
                            Some(change) => format!("{went} {}, not {claimed}", change.said()),
                            None => format!("{went}, not {claimed}"),
                        }
                    }
                    (Some(went), _) => {
                        moved = true;
                        match &series.change {
                            Some(change) => format!("{went} {}", change.said()),
                            None => went.to_owned(),
                        }
                    }
                    (None, _) => "within the parent's spread".to_owned(),
                }
            };
            said.push(format!("{both}: {outcome}"));
            seen.push(series.clone());
        }
    }
    // What could not be read might have been a reading of any of them.
    if let Some(why) = found.unread.first() {
        short = true;
        said.push(format!(
            "{} of the measurements could not be read, the first: {why}",
            found.unread.len()
        ));
    }
    let bearing = if against {
        Bearing::NotBorneOut
    } else if moved {
        Bearing::BorneOut
    } else if !short && !seen.is_empty() {
        Bearing::NotBorneOut
    } else {
        Bearing::Unobserved
    };
    Verdict {
        kind: kind.to_owned(),
        bearing,
        said: said.join("; "),
        tests: vec![],
        measures: seen,
    }
}

/// The newest judgement recorded here of `commit`'s claims, of any schema version.
pub fn newest(state: &Path, commit: &str) -> Option<Judgement> {
    let mut files: Vec<_> = std::fs::read_dir(state.join("claims").join(commit))
        .ok()?
        .flatten()
        .map(|f| f.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .rev()
        .find_map(|file| serde_json::from_slice(&std::fs::read(file).ok()?).ok())
}

/// Write `judgement` beside the commit's others (`claims/<commit>/<run>.json`).
pub fn record(state: &Path, judgement: &Judgement) -> Result<(), String> {
    let run = crate::check::run_id(std::time::SystemTime::now());
    let name =
        provable_records::Name::new(format!("claims/{}/{run}.json", judgement.commit)).map_err(|e| e.to_string())?;
    provable_records::create(&provable_records::DirectoryStore::new(state), &name, judgement)
        .map(drop)
        .map_err(|e| format!("{name}: {e}"))
}

/// Judge `commit`'s claims again, when its newest judgement here has a claim judged by
/// measures that was unobserved: a measuring check runs of itself, after the gate, so its
/// readings come later. The judgement is recorded when a verdict changed. None when there
/// is nothing to judge again.
pub fn judge_again(state: &Path, repository: &Path, commit: &str) -> Option<Result<Judgement, String>> {
    let before = newest(state, commit)?;
    let claims = &before.claims;
    let waiting = before.verdicts.iter().any(|verdict| {
        verdict.bearing == Bearing::Unobserved
            && !claims.measures.is_empty()
            && (verdict.kind == "performance" || (verdict.kind == "fix" && claims.tests.is_empty()))
    });
    if !waiting {
        return None;
    }
    Some(judge(state, repository, &before.target, commit).and_then(|judged| {
        if judged.verdicts != before.verdicts {
            record(state, &judged)?;
        }
        Ok(judged)
    }))
}

/// A named test's outcome at the commit and at its parent: `passed`, or what it was
/// instead; none where no pass read saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSeen {
    pub test: String,
    pub at_commit: Option<String>,
    pub at_parent: Option<String>,
    /// As the commit has it, run against the parent's code (`crate::red`), when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against_parent: Option<String>,
}

/// The tests an admission's passes saw.
#[derive(Debug, Default)]
struct Seen {
    /// Each test by its full name, and its outcome (a test seen twice keeps one not passed).
    tests: std::collections::BTreeMap<String, String>,
    /// The checks it met, as `<system>/<check>`.
    checks: std::collections::BTreeSet<String>,
    /// The check (as the admission names it, a family's member by its own name) that ran
    /// each test.
    holders: std::collections::BTreeMap<String, String>,
    /// Whether every pass said its tests: one made before passes did, by a run that is not
    /// here, does not.
    complete: bool,
}

/// The tests of `commit`'s admission for `target` whose names are or end with one of
/// `named`, each with the check that ran it: what a red run asks of which check.
///
/// The newest answer of a gate for the commit is read, whether or not it admitted: which
/// check ran a test here is said by this system's part, which may be met while another
/// system's is still awaited.
pub fn holders(state: &Path, target: &str, commit: &str, named: &[String]) -> Vec<(String, String)> {
    let folder = state.join("admissions").join(target).join(commit);
    let mut files: Vec<_> = std::fs::read_dir(&folder)
        .map(|files| files.flatten().map(|f| f.path()).collect())
        .unwrap_or_default();
    files.sort();
    let Some(record) = files
        .iter()
        .rev()
        .find_map(|file| serde_json::from_slice::<serde_json::Value>(&std::fs::read(file).ok()?).ok())
    else {
        return vec![];
    };
    let seen = seen(state, &record);
    seen.holders
        .into_iter()
        .filter(|(name, _)| named.iter().any(|test| matches(name, test)))
        .collect()
}

/// Whether the test named `name` (in full, as its check reported it) is the one `test`
/// names: it, or a name ending with `::` or `$` and it.
fn matches(name: &str, test: &str) -> bool {
    name == test || name.ends_with(&format!("::{test}")) || name.ends_with(&format!("${test}"))
}

impl Seen {
    /// A named test's outcome: the test whose name is it or ends with it (`…::name`).
    fn outcome(&self, test: &str) -> Option<String> {
        let found: Vec<&String> = self
            .tests
            .iter()
            .filter(|(name, _)| matches(name, test))
            .map(|(_, outcome)| outcome)
            .collect();
        match found.iter().find(|outcome| outcome.as_str() != "passed") {
            Some(outcome) => Some((*outcome).clone()),
            None => found.first().map(|outcome| (*outcome).clone()),
        }
    }
}

/// The newest admission here that admitted `commit` for `target`: its record name and
/// content.
fn admission(state: &Path, target: &str, commit: &str) -> Option<(String, serde_json::Value)> {
    let folder = state.join("admissions").join(target).join(commit);
    let mut files: Vec<_> = std::fs::read_dir(&folder).ok()?.flatten().map(|f| f.path()).collect();
    files.sort();
    files.iter().rev().find_map(|file| {
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        (record["admitted"] == true).then(|| {
            let name = file.strip_prefix(state).unwrap_or(file).display().to_string();
            (name, record)
        })
    })
}

/// What the passes an admission stands on saw: for each check it met, its pass, made here or
/// taken from another machine (`crate::shared::held`), says each test's end. A pass made
/// before passes said has it in the events of the run that made it, while that run is here.
fn seen(state: &Path, admission: &serde_json::Value) -> Seen {
    let mut seen = Seen {
        complete: true,
        ..Seen::default()
    };
    let requirements = admission["requirements"].as_array().cloned().unwrap_or_default();
    for requirement in requirements.iter().filter(|r| r["kind"] == "check" && r["met"] == true) {
        let (Some(system), Some(check)) = (requirement["system"].as_str(), requirement["name"].as_str()) else {
            continue;
        };
        seen.checks.insert(format!("{system}/{check}"));
        let tests = requirement["pass"]
            .as_str()
            .and_then(|key| crate::shared::held(state, key).ok().flatten())
            .and_then(|pass| {
                pass.tests.or_else(|| {
                    let events = crate::events::file(&state.join("runs").join(&pass.run), check);
                    Some(crate::events::outcomes(&std::fs::read_to_string(events).ok()?))
                })
            });
        let Some(tests) = tests else {
            seen.complete = false;
            continue;
        };
        for (name, outcome) in tests {
            seen.holders.insert(name.clone(), check.to_owned());
            let kept = seen.tests.entry(name).or_insert_with(|| outcome.clone());
            if outcome != "passed" {
                *kept = outcome;
            }
        }
    }
    seen
}

/// Judge what `commit` of the repository at `repository` claims, from the passes its
/// admission for `target` in `state` stands on and those of its parent's. Nothing is run:
/// - `fix`: its named tests passed at the commit (green). Red, the test failing against the
///   parent's code, is observed only where the parent's passes saw the test fail; a test
///   new with the fix has not been run against the parent's code, so red is unobserved, and
///   a test that passed on the parent too does not show what was broken.
/// - `feature`: its named tests passed at the commit and are new since the parent.
/// - `refactor`: every check the parent met the commit met, and every test the parent's
///   passes saw ran at the commit and passed: none removed, none that ends differently.
/// - `dependency`: what changed from the parent is lock files only (`*.lock`).
/// - `performance`, and a `fix` that names a measure and no test: a measure it names moved
///   beyond the parent's readings, the way it says (`by_measures`).
/// - `declaration`: not judged yet.
pub fn judge(state: &Path, repository: &Path, target: &str, commit: &str) -> Result<Judgement, String> {
    judge_with(state, repository, target, commit, None)
}

/// As [`judge`], from `given`, an admission not yet recorded (its record's name and what it
/// will hold), in place of the newest one recorded: what a gate does when the claims are
/// one of the commit's requirements.
pub fn judge_with(
    state: &Path,
    repository: &Path,
    target: &str,
    commit: &str,
    given: Option<(String, serde_json::Value)>,
) -> Result<Judgement, String> {
    let message = git(repository, &["log", "-1", "--format=%B", commit])?;
    let claims = claims(&message);
    let parent = git(repository, &["rev-parse", "--verify", "--quiet", &format!("{commit}^")])
        .ok()
        .map(|parent| parent.trim().to_owned())
        .filter(|parent| !parent.is_empty());
    let (admitted, record) = match given {
        Some(given) => given,
        None => {
            admission(state, target, commit).ok_or_else(|| format!("{commit} is not admitted for {target} here"))?
        }
    };
    let at_commit = seen(state, &record);
    let parent_admitted = parent.as_deref().and_then(|parent| admission(state, target, parent));
    let at_parent = parent_admitted.as_ref().map(|(_, record)| seen(state, record));
    let red = crate::red::newest(state, commit);
    let named = |tests: &[String]| -> Vec<TestSeen> {
        tests
            .iter()
            .map(|test| TestSeen {
                test: test.clone(),
                at_commit: at_commit.outcome(test),
                at_parent: at_parent.as_ref().and_then(|seen| seen.outcome(test)),
                against_parent: red
                    .as_ref()
                    .and_then(|red| red.tests.iter().find(|t| &t.test == test))
                    .and_then(|t| t.outcome.clone()),
            })
            .collect()
    };
    let verdict = |kind: &str, bearing: Bearing, said: String, tests: Vec<TestSeen>| Verdict {
        kind: kind.to_owned(),
        bearing,
        said,
        tests,
        measures: vec![],
    };
    // What the runs read of each measure, only when a measure is claimed: it reads every
    // step record here.
    let found = (!claims.measures.is_empty()).then(|| found(state, parent.as_deref(), commit));
    // The named tests at the commit: all passed, or the verdict that they did not.
    let green = |kind: &str, tests: &[TestSeen]| -> Option<Verdict> {
        if tests.is_empty() {
            return Some(verdict(
                kind,
                Bearing::Unobserved,
                "it names no test (Test:)".into(),
                vec![],
            ));
        }
        let not: Vec<&TestSeen> = tests
            .iter()
            .filter(|t| t.at_commit.as_deref() != Some("passed"))
            .collect();
        let first = not.first()?;
        let unseen = not.iter().all(|t| t.at_commit.is_none());
        Some(match (unseen, at_commit.complete) {
            (true, false) => verdict(
                kind,
                Bearing::Unobserved,
                format!(
                    "{} was not seen: some passes were made before a pass said its tests, by runs that are not here",
                    first.test
                ),
                tests.to_vec(),
            ),
            (true, true) => verdict(
                kind,
                Bearing::NotBorneOut,
                format!("{} did not run at this commit", first.test),
                tests.to_vec(),
            ),
            (false, _) => verdict(
                kind,
                Bearing::NotBorneOut,
                format!("{} did not pass at this commit", first.test),
                tests.to_vec(),
            ),
        })
    };
    let mut verdicts = vec![];
    for kind in &claims.changes {
        let judged = match kind.as_str() {
            // A fix proven by a measure, not a test: judged as a performance claim is.
            "fix" if claims.tests.is_empty() && !claims.measures.is_empty() => by_measures(
                kind,
                &claims.measures,
                found.as_ref().expect("read when a measure is claimed"),
            ),
            "performance" => match &found {
                Some(found) => by_measures(kind, &claims.measures, found),
                None => verdict(
                    kind,
                    Bearing::Unobserved,
                    "it names no measure (Measure:)".into(),
                    vec![],
                ),
            },
            "fix" => {
                let tests = named(&claims.tests);
                green(kind, &tests).unwrap_or_else(|| {
                    let names = tests.iter().map(|t| t.test.as_str()).collect::<Vec<_>>().join(", ");
                    if let Some(red) = tests.iter().find(|t| t.at_parent.as_deref().is_some_and(|o| o != "passed")) {
                        verdict(
                            kind,
                            Bearing::BorneOut,
                            format!("{} did not pass on the parent and passes here (red, then green)", red.test),
                            tests.clone(),
                        )
                    } else if let Some(ran) = &red {
                        // The commit's tests run against the parent's code (`crate::red`).
                        let failed: Vec<&str> = tests
                            .iter()
                            .filter(|t| t.against_parent.as_deref().is_some_and(|o| o != "passed"))
                            .map(|t| t.test.as_str())
                            .collect();
                        let passed = tests.iter().any(|t| t.against_parent.as_deref() == Some("passed"));
                        let bearing = match (failed.is_empty(), passed) {
                            (false, _) => Bearing::BorneOut,
                            (true, true) => Bearing::NotBorneOut,
                            (true, false) => Bearing::Unobserved,
                        };
                        let said = match bearing {
                            Bearing::BorneOut => format!(
                                "{} failed against the parent's code and passes here (red, then green)",
                                failed.join(", ")
                            ),
                            Bearing::NotBorneOut => format!(
                                "green: {names} passed; red: it passes against the parent's code too, so it does not show what was broken"
                            ),
                            Bearing::Unobserved => format!("green: {names} passed; red: not observed: {}", ran.said),
                        };
                        verdict(kind, bearing, said, tests.clone())
                    } else if at_parent.is_some() && tests.iter().all(|t| t.at_parent.is_some()) {
                        // The commit may have changed the test as well as the code, so its
                        // passing on the parent says nothing of this commit's test there.
                        verdict(
                            kind,
                            Bearing::Unobserved,
                            format!(
                                "green: {names} passed; red: not observed, it passed on the parent as the parent had it, and has not run as this commit has it against the parent's code"
                            ),
                            tests.clone(),
                        )
                    } else if at_parent.is_none() {
                        verdict(
                            kind,
                            Bearing::Unobserved,
                            format!("green: {names} passed; red: the parent was not admitted here"),
                            tests.clone(),
                        )
                    } else {
                        verdict(
                            kind,
                            Bearing::Unobserved,
                            format!("green: {names} passed; red: not observed, the test is new and has not run against the parent's code"),
                            tests.clone(),
                        )
                    }
                })
            }
            "feature" => {
                let tests = named(&claims.tests);
                green(kind, &tests).unwrap_or_else(|| {
                    let names = tests.iter().map(|t| t.test.as_str()).collect::<Vec<_>>().join(", ");
                    let new: Vec<&str> = tests
                        .iter()
                        .filter(|t| t.at_parent.as_deref() != Some("passed"))
                        .map(|t| t.test.as_str())
                        .collect();
                    match (&at_parent, new.is_empty()) {
                        (None, _) => verdict(
                            kind,
                            Bearing::Unobserved,
                            format!("{names} passed; whether new: the parent was not admitted here"),
                            tests.clone(),
                        ),
                        (Some(_), false) => verdict(
                            kind,
                            Bearing::BorneOut,
                            format!("{} new and passing", new.join(", ")),
                            tests.clone(),
                        ),
                        // Each passed on the parent: the commit may have made it say more,
                        // which the records do not show.
                        (Some(_), true) => verdict(
                            kind,
                            Bearing::Unobserved,
                            format!(
                                "{names} passed, and passed on the parent too: whether this commit made it state more is not in the records"
                            ),
                            tests.clone(),
                        ),
                    }
                })
            }
            "refactor" => match &at_parent {
                None => verdict(
                    kind,
                    Bearing::Unobserved,
                    "the parent was not admitted here".into(),
                    vec![],
                ),
                Some(before) => {
                    let dropped: Vec<&String> = before.checks.difference(&at_commit.checks).collect();
                    let changed: Vec<&String> = before
                        .tests
                        .iter()
                        .filter(|(name, outcome)| at_commit.tests.get(*name) != Some(*outcome))
                        .map(|(name, _)| name)
                        .collect();
                    if let Some(check) = dropped.first() {
                        verdict(
                            kind,
                            Bearing::NotBorneOut,
                            format!("the parent met {check}, and the commit does not"),
                            vec![],
                        )
                    } else if !(before.complete && at_commit.complete) {
                        verdict(
                            kind,
                            Bearing::Unobserved,
                            "some passes were made before a pass said its tests, by runs that are not here".into(),
                            vec![],
                        )
                    } else if let Some(test) = changed.first() {
                        verdict(
                            kind,
                            Bearing::NotBorneOut,
                            format!(
                                "{} of the parent's tests did not end the same here, the first {test}",
                                changed.len()
                            ),
                            vec![],
                        )
                    } else {
                        verdict(
                            kind,
                            Bearing::BorneOut,
                            format!(
                                "the {} checks and {} tests of the parent ended the same here",
                                before.checks.len(),
                                before.tests.len()
                            ),
                            vec![],
                        )
                    }
                }
            },
            "dependency" => match &parent {
                None => verdict(kind, Bearing::Unobserved, "it has no parent".into(), vec![]),
                Some(parent) => {
                    let changed = git(repository, &["diff", "--name-only", parent, commit])?;
                    let (locks, others): (Vec<&str>, Vec<&str>) = changed
                        .lines()
                        .filter(|f| !f.is_empty())
                        .partition(|f| f.ends_with(".lock"));
                    // Outside the locks, an input may be pinned by its commit (a manifest's
                    // `rev = "…"`): a line that changed only in the commit it names moved
                    // the input, and anything else is a change of the tree's own.
                    let mut unpinned = vec![];
                    for file in &others {
                        let diff = git(repository, &["diff", "-U0", parent, commit, "--", file])?;
                        if !only_pins_moved(&diff) {
                            unpinned.push(*file);
                        }
                    }
                    let pinned: Vec<&str> = others.iter().filter(|f| !unpinned.contains(f)).copied().collect();
                    match (unpinned.is_empty(), locks.is_empty() && pinned.is_empty()) {
                        (true, false) => verdict(
                            kind,
                            Bearing::BorneOut,
                            match pinned.is_empty() {
                                true => format!("only {} changed", locks.join(", ")),
                                false => format!(
                                    "only {} changed, and the commits {} pins",
                                    locks.join(", "),
                                    pinned.join(", ")
                                ),
                            },
                            vec![],
                        ),
                        (true, true) => verdict(kind, Bearing::NotBorneOut, "no lock changed".into(), vec![]),
                        (false, _) => verdict(
                            kind,
                            Bearing::NotBorneOut,
                            format!("files other than locks changed: {}", unpinned.join(", ")),
                            vec![],
                        ),
                    }
                }
            },
            _ => verdict(kind, Bearing::Unobserved, "not judged yet".into(), vec![]),
        };
        verdicts.push(judged);
    }
    Ok(Judgement {
        target: target.to_owned(),
        commit: commit.to_owned(),
        parent,
        claims,
        admission: admitted,
        parent_admission: parent_admitted.map(|(name, _)| name),
        verdicts,
    })
}

/// Whether a diff (`git diff -U0`) changes nothing but the commits its lines name: its
/// removed and added lines are the same once each 40-digit hex name is set aside.
fn only_pins_moved(diff: &str) -> bool {
    let unnamed = |line: &str| {
        let mut out = String::new();
        let mut run = String::new();
        for c in line.chars().chain(std::iter::once(' ')) {
            if c.is_ascii_hexdigit() {
                run.push(c);
                continue;
            }
            out.push_str(if run.len() == 40 { "<commit>" } else { &run });
            run.clear();
            out.push(c);
        }
        out
    };
    let (mut removed, mut added) = (vec![], vec![]);
    for line in diff.lines() {
        if line.starts_with("---") || line.starts_with("+++") {
            continue;
        }
        if let Some(line) = line.strip_prefix('-') {
            removed.push(unnamed(line));
        } else if let Some(line) = line.strip_prefix('+') {
            added.push(unnamed(line));
        }
    }
    removed.sort();
    added.sort();
    !removed.is_empty() && removed == added
}

impl Verdict {
    /// For a person: the kind, how it bore out, and why.
    pub fn line(&self) -> String {
        let bearing = match self.bearing {
            Bearing::BorneOut => "borne out",
            Bearing::NotBorneOut => "not borne out",
            Bearing::Unobserved => "unobserved",
        };
        format!("{}: {bearing}: {}", self.kind, self.said)
    }
}

fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(format!(
            "git {} ended with {}: {}",
            arguments.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A claim is read from the message's last paragraph only when every line of it is a
    /// trailer; a kind that is not one is kept apart, so a misspelling shows.
    #[test]
    fn claims_are_read_from_a_messages_trailers() {
        let message = "Fix the lock\n\nThe body: it says why.\n\nChange: fix, Feature\nRule: a lock is held once\n\
                       Test: a_lock_is_held_once\nChange: refactr\nCo-Authored-By: someone <a@example.invalid>\n";
        let read = claims(message);
        assert_eq!(read.changes, ["fix", "feature"]);
        assert_eq!(read.rules, ["a lock is held once"]);
        assert_eq!(read.tests, ["a_lock_is_held_once"]);
        assert_eq!(read.unknown, ["refactr"]);
        assert_eq!(
            read.said(),
            "fix, feature, refactr (not a kind) (rule a lock is held once; test a_lock_is_held_once)"
        );
        // One `Test:` may name several tests, and a comma inside brackets is part of a name.
        let several = claims("Fix\n\nChange: fix\nTest: one_holds, two_holds ,test_sum[1, 2]\nTest: three_holds\n");
        assert_eq!(
            several.tests,
            ["one_holds", "two_holds", "test_sum[1, 2]", "three_holds"]
        );
        // A last paragraph that is prose is no trailers, nor is a subject alone.
        assert!(claims("Subject\n\nChange: fix\nand then prose").is_empty());
        assert!(claims("Change: fix").is_empty());
        assert!(claims("Subject\n\nbody\n").is_empty());
        // Keys are read whatever their case, values trimmed.
        assert_eq!(
            claims("S\n\nchange:  Performance\nmeasure: idle cpu").said(),
            "performance (measure idle cpu)"
        );
    }
}
