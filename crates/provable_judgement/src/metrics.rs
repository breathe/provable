//! What the readings of a metric come to: whether it moved between a commit's parent and
//! the commit, and by how much.
//!
//! A caller reads the measurements that steps on either's inputs made. Which of them may be
//! compared, and what they say when they are, is decided here.

use provable_steps::measurement::{self, Conditions, Projection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The fewest readings of a metric, at the parent and at the commit each, that it is
/// judged to have moved from: with fewer, how far it strays from run to run is not known.
pub const READINGS: usize = 3;

/// One metric that one check sends, as the runs of the check on the parent's inputs and on
/// the commit's read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricSeen {
    pub check: String,
    #[serde(alias = "measure")]
    pub metric: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// How each of the readings was made; none in a judgement before `v5`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<How>,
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
    /// What the readings could not see; none said in a judgement before `v6`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen: Vec<Unseen>,
}

/// One thing that some of the runs could not see, and how many of them on either side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Unseen {
    pub what: String,
    pub at_parent: usize,
    pub at_commit: usize,
}

impl MetricSeen {
    /// In words, what some of the runs could not see and others could; none when each saw
    /// as much as any other. It is no reason to refuse to compare them, and a reason to
    /// doubt what they come to.
    pub(crate) fn seen_unequally(&self) -> Option<String> {
        let (parent, commit) = (self.at_parent.n, self.at_commit.n);
        let said: Vec<String> = self
            .unseen
            .iter()
            .filter(|one| (one.at_parent, one.at_commit) != (parent, commit))
            .map(|one| {
                format!(
                    "{} ({} of {parent} at the parent, {} of {commit} here)",
                    one.what, one.at_parent, one.at_commit
                )
            })
            .collect();
        (!said.is_empty()).then(|| format!("only some of the runs could not see {}", said.join(", nor ")))
    }
}

/// How much a metric moved, each as a fraction of the parent's reading (`-0.46` is 46%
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
    pub(crate) fn said(&self) -> String {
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

/// The reading of each run, how many there are, and the lowest and highest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Readings {
    pub n: usize,
    /// By the run's id; none in a judgement before `v5`, whose `n` counted each time a run
    /// read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runs: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<f64>,
    /// The middle reading, or the mean of the middle two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median: Option<f64>,
}

impl Readings {
    fn of(runs: &BTreeMap<String, f64>) -> Readings {
        let of = |by: fn(f64, f64) -> f64| runs.values().copied().reduce(by);
        Readings {
            n: runs.len(),
            low: of(f64::min),
            high: of(f64::max),
            median: median(runs.values().copied().collect()),
            runs: runs.clone(),
        }
    }

    pub(crate) fn said(&self, unit: Option<&str>) -> String {
        let unit = unit.unwrap_or("");
        match (self.low, self.high) {
            (Some(low), Some(high)) if low == high => format!("{low}{unit} ({})", self.n),
            (Some(low), Some(high)) => format!("{low}–{high}{unit} ({})", self.n),
            _ => "no reading".into(),
        }
    }
}

/// The middle of `values`, or the mean of the middle two; none of none.
pub fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[middle]),
        _ => Some((values[middle - 1] + values[middle]) / 2.0),
    }
}

/// What the runs read of each metric, on the parent's inputs and on the commit's.
#[derive(Debug, Clone, Default)]
pub struct Measured {
    pub read: Vec<Read>,
    /// The checks that ran on either's inputs, whether or not they sent a reading.
    pub checks: BTreeSet<String>,
    /// Those of them that read the same inputs at both.
    pub same_inputs: BTreeSet<String>,
    /// Why a step's measurement could not be read, for each that could not.
    pub unread: Vec<String>,
}

/// What one step read of one metric.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub run: String,
    pub check: String,
    pub metric: String,
    pub how: How,
    /// Whether the step's inputs are the parent's, and whether they are the commit's.
    pub on_parent: bool,
    pub on_commit: bool,
    /// Each time it read it. Their middle is the run's one reading: runs differ more than
    /// readings within one do, so ten in one run say no more of the spread than one.
    pub readings: Vec<f64>,
    /// What the measurement it is from could not see, as that says it.
    pub unseen: Vec<String>,
}

/// How a reading was made: two are compared only when it is the same for both. What was
/// read in another unit, under other conditions or by another computation is another
/// number, whatever its name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct How {
    pub conditions: Conditions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub projection: Projection,
    /// Counted, sampled or estimated; none when whoever read it did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<measurement::How>,
}

impl How {
    /// Whether they were read alike. That makes them one series; whether anything in it is
    /// compared is [`Conditions::unmatched`]'s to say.
    fn alike(&self, other: &How) -> bool {
        self.conditions.agree(&other.conditions)
            && (&self.unit, &self.projection, self.way) == (&other.unit, &other.projection, other.way)
    }

    /// In words, what sets it apart from `others`; none when nothing does.
    fn apart(&self, others: &[How]) -> Option<String> {
        let mut said = vec![];
        let machine = |how: &How| (how.conditions.system.clone(), how.conditions.processor.clone());
        if others.iter().any(|other| machine(self) != machine(other)) {
            said.push(self.conditions.machine());
        }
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
        if others.iter().any(|other| self.way != other.way) {
            said.push(match self.way {
                Some(measurement::How::Counted) => "counted".into(),
                Some(measurement::How::Sampled) => "sampled".into(),
                Some(measurement::How::Estimated) => "estimated".into(),
                None => "in a way it does not say".into(),
            });
        }
        (!said.is_empty()).then(|| said.join(", "))
    }
}

/// The readings of one metric that were read alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub seen: MetricSeen,
    /// How they were, when others of the metric were read otherwise.
    pub alike: Option<String>,
}

/// What `measured` comes to, for each metric of each check: one series for each way it was
/// read. Where some way was read on both sides, those read on one side alone have nothing
/// to be compared with, and are left out.
pub fn series(measured: &Measured) -> Vec<Series> {
    let mut read: BTreeMap<(&str, &str), Vec<(&How, Sides)>> = BTreeMap::new();
    for one in &measured.read {
        let Some(reading) = median(one.readings.clone()) else {
            continue;
        };
        let ways = read.entry((&one.check, &one.metric)).or_default();
        let at = match ways.iter().position(|(known, _)| known.alike(&one.how)) {
            Some(at) => at,
            None => {
                ways.push((&one.how, Sides::default()));
                ways.len() - 1
            }
        };
        let sides = &mut ways[at].1;
        for (on, side) in [(one.on_parent, &mut sides.parent), (one.on_commit, &mut sides.commit)] {
            if on {
                side.runs.insert(one.run.clone(), reading);
                for line in &one.unseen {
                    let what = line.split_once(": ").map_or(line.as_str(), |(what, _)| what);
                    let runs = side.unseen.entry(what.to_owned()).or_default();
                    runs.insert(one.run.clone());
                }
            }
        }
    }
    let mut series = vec![];
    for ((check, metric), ways) in read {
        let how: Vec<How> = ways.iter().map(|(how, _)| (*how).clone()).collect();
        let compared = |(how, sides): &(&How, Sides)| {
            how.conditions.unmatched.is_none() && !sides.parent.runs.is_empty() && !sides.commit.runs.is_empty()
        };
        let any = ways.iter().any(compared);
        for way in ways.iter().filter(|way| !any || compared(way)) {
            let same_inputs = measured.same_inputs.contains(check);
            series.push(Series {
                seen: moved(check, metric, way.0, &way.1, same_inputs),
                alike: way.0.apart(&how),
            });
        }
    }
    series
}

/// The runs on the parent's inputs, and those on the commit's.
#[derive(Default)]
struct Sides {
    parent: Side,
    commit: Side,
}

/// The reading of each run, and the runs that could not see each thing some could not.
#[derive(Default)]
struct Side {
    runs: BTreeMap<String, f64>,
    unseen: BTreeMap<String, BTreeSet<String>>,
}

impl Sides {
    fn unseen(&self) -> Vec<Unseen> {
        let what: BTreeSet<&String> = self.parent.unseen.keys().chain(self.commit.unseen.keys()).collect();
        let runs = |side: &Side, what: &String| side.unseen.get(what).map_or(0, BTreeSet::len);
        what.into_iter()
            .map(|what| Unseen {
                what: what.clone(),
                at_parent: runs(&self.parent, what),
                at_commit: runs(&self.commit, what),
            })
            .collect()
    }
}

/// Whether the metric moved from the parent's readings to the commit's: it did when every
/// one of the commit's is beyond every one of the parent's, with enough of each. What is
/// compared with nothing never did.
fn moved(check: &str, metric: &str, how: &How, sides: &Sides, same_inputs: bool) -> MetricSeen {
    let (at_parent, at_commit) = (Readings::of(&sides.parent.runs), Readings::of(&sides.commit.runs));
    let enough =
        at_parent.n >= READINGS && at_commit.n >= READINGS && !same_inputs && how.conditions.unmatched.is_none();
    let moved = match (at_parent.low, at_parent.high, at_commit.low, at_commit.high) {
        (Some(_), Some(high), Some(low), _) if enough && low > high => Some("up".to_owned()),
        (Some(low), _, _, Some(high)) if enough && high < low => Some("down".to_owned()),
        _ => None,
    };
    let change = moved.as_ref().and_then(|_| Moved::of(&at_parent, &at_commit));
    MetricSeen {
        check: check.to_owned(),
        metric: metric.to_owned(),
        unit: how.unit.clone(),
        how: Some(How {
            conditions: Conditions {
                // It differs from run to run.
                beside: vec![],
                ..how.conditions.clone()
            },
            ..how.clone()
        }),
        at_parent,
        at_commit,
        same_inputs,
        moved,
        change,
        unseen: sides.unseen(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way of reading that differs in one of what sets readings apart, two of them in
    /// a condition that sets nothing apart (what ran beside the step).
    fn ways() -> Vec<How> {
        let mut ways = vec![How {
            conditions: Conditions {
                system: "s".into(),
                processor: None,
                alone: None,
                borrowed: vec![],
                selected: vec![],
                watched: None,
                unmatched: None,
                beside: vec![],
            },
            unit: None,
            projection: Projection {
                name: "p".into(),
                version: 1,
            },
            way: None,
        }];
        let mut also = |change: &dyn Fn(&mut How)| {
            let changed = ways.clone().into_iter().map(|mut how| {
                change(&mut how);
                how
            });
            ways.extend(changed.collect::<Vec<_>>());
        };
        also(&|how| how.conditions.processor = Some("q".into()));
        also(&|how| how.conditions.alone = Some(true));
        also(&|how| how.conditions.borrowed = vec!["db stopped".into()]);
        also(&|how| how.conditions.selected = vec!["a".into()]);
        also(&|how| how.conditions.watched = Some(true));
        also(&|how| how.unit = Some("ms".into()));
        also(&|how| how.projection.version = 2);
        also(&|how| how.way = Some(measurement::How::Counted));
        also(&|how| how.conditions.beside = vec!["lint".into()]);
        ways
    }

    /// One run for each of `readings`.
    fn read(how: &How, on_commit: bool, readings: &[f64]) -> Vec<Read> {
        let of = |(run, reading): (usize, &f64)| Read {
            run: format!("{on_commit}{run}"),
            check: "bench".into(),
            metric: "took".into(),
            how: how.clone(),
            on_parent: !on_commit,
            on_commit,
            readings: vec![*reading],
            unseen: vec![],
        };
        readings.iter().enumerate().map(of).collect()
    }

    /// Of a metric read one way at the parent and any other at the commit, a movement is
    /// said only when nothing but what ran beside the step differs: another unit, another
    /// condition or another version of the computation is never compared. The parent's is
    /// the first way, from which each other differs in some part, and the last, from which
    /// it differs in the rest.
    #[test]
    fn only_readings_made_alike_are_ever_said_to_have_moved() {
        let ways = ways();
        let (mut moved, mut apart) = (0, 0);
        for parent in [&ways[0], &ways[ways.len() - 1]] {
            for commit in &ways {
                let measured = Measured {
                    read: [
                        read(parent, false, &[1.0, 2.0, 3.0]),
                        read(commit, true, &[7.0, 8.0, 9.0]),
                    ]
                    .concat(),
                    ..Measured::default()
                };
                let found = series(&measured);
                // Stated apart from `How::alike`, field by field.
                let mut beside = parent.clone();
                beside.conditions.beside = commit.conditions.beside.clone();
                if beside == *commit {
                    moved += 1;
                    assert_eq!(found.len(), 1, "{found:?}");
                    assert_eq!(found[0].seen.moved.as_deref(), Some("up"));
                    assert_eq!(found[0].alike, None);
                } else {
                    apart += 1;
                    assert_eq!(found.len(), 2, "{found:?}");
                    for one in &found {
                        assert_eq!((&one.seen.moved, &one.seen.change), (&None, &None));
                        assert!(one.alike.is_some(), "what sets it apart is said: {one:?}");
                    }
                }
            }
        }
        // Each of the two moves against those that differ in nothing or in what ran beside.
        assert_eq!((moved, apart), (2 * 2, 2 * (ways.len() - 2)));
    }

    /// What compares with nothing never moved, however alike it was read, and is shown.
    #[test]
    fn what_compares_with_nothing_never_moved() {
        let mut how = ways().remove(0);
        how.conditions.unmatched = Some("it found part of its work done".into());
        let measured = Measured {
            read: [read(&how, false, &[1.0, 2.0, 3.0]), read(&how, true, &[7.0, 8.0, 9.0])].concat(),
            ..Measured::default()
        };
        let found = series(&measured);
        assert_eq!((found.len(), &found[0].seen.moved), (1, &None));
        assert_eq!((found[0].seen.at_parent.n, found[0].seen.at_commit.n), (3, 3));
    }

    /// However often each of two runs reads, it is two readings, too few to compare; three
    /// runs that read as often are enough, and each counts by its middle one.
    #[test]
    fn one_run_is_one_reading() {
        let how = &ways()[0];
        let judged = |runs: usize| {
            let often = |on_commit, values: [f64; 3]| {
                let mut read = read(how, on_commit, &vec![0.0; runs]);
                read.iter_mut().for_each(|read| read.readings = values.into());
                read
            };
            // One of each run's is among the other side's; the middle ones are not.
            let measured = Measured {
                read: [often(false, [1.0, 9.0, 2.0]), often(true, [8.0, 1.0, 9.0])].concat(),
                ..Measured::default()
            };
            series(&measured).remove(0).seen
        };
        assert_eq!((judged(2).at_parent.n, judged(2).moved), (2, None));
        let enough = judged(3);
        assert_eq!(enough.moved.as_deref(), Some("up"));
        assert_eq!(
            (enough.at_parent.median, enough.at_commit.median),
            (Some(2.0), Some(8.0))
        );
        assert_eq!(enough.at_commit.runs.len(), 3);
    }

    /// Every list of up to four readings, each 1, 2 or 3.
    fn lists() -> Vec<Vec<f64>> {
        let mut lists: Vec<Vec<f64>> = vec![vec![]];
        let mut last = lists.clone();
        for _ in 0..4 {
            last = last
                .iter()
                .flat_map(|list| {
                    [1.0, 2.0, 3.0].map(|value| {
                        let mut longer = list.clone();
                        longer.push(value);
                        longer
                    })
                })
                .collect();
            lists.extend(last.clone());
        }
        lists
    }

    /// Over every pair of short lists of readings: a metric moved exactly when each side
    /// has enough of them and every pair, one from each side, is ordered one way; and the
    /// other way round it moved the other way. A check that read the same inputs at both
    /// never moved.
    #[test]
    fn a_measure_moved_only_when_every_reading_is_beyond_every_other() {
        let how = &ways()[0];
        let judged = |parent: &[f64], commit: &[f64], same: bool| {
            let measured = Measured {
                read: [read(how, false, parent), read(how, true, commit)].concat(),
                same_inputs: same.then(|| "bench".to_owned()).into_iter().collect(),
                ..Measured::default()
            };
            let mut found = series(&measured);
            assert_eq!(found.len(), 1);
            found.remove(0).seen
        };
        let lists = lists();
        for parent in &lists {
            for commit in lists.iter().filter(|commit| parent.len() + commit.len() > 0) {
                let every = |holds: fn(f64, f64) -> bool| {
                    parent.len() >= 3
                        && commit.len() >= 3
                        && parent.iter().all(|p| commit.iter().all(|c| holds(*p, *c)))
                };
                let expected = match (every(|p, c| c > p), every(|p, c| c < p)) {
                    (true, _) => Some("up"),
                    (_, true) => Some("down"),
                    _ => None,
                };
                let seen = judged(parent, commit, false);
                assert_eq!(seen.moved.as_deref(), expected, "{parent:?} then {commit:?}");
                assert_eq!(seen.change.is_some(), expected.is_some());
                if let Some(Moved { about, least, most }) = seen.change {
                    let up = expected == Some("up");
                    assert!([about, least, most].iter().all(|by| (*by > 0.0) == up));
                    assert!(least.abs() <= about.abs() && about.abs() <= most.abs());
                }
                assert_eq!(judged(parent, commit, true).moved, None);
            }
        }
    }
}
