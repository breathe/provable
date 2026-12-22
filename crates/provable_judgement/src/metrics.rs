//! What the readings of a metric come to: whether it moved between a commit's parent and
//! the commit, and by how much.
//!
//! A caller reads the measurements that steps on either's inputs made. Which of them may be
//! compared, and what they say when they are, is decided here.

use provable_steps::measurement::{Conditions, Projection};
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

    pub(crate) fn said(&self, unit: Option<&str>) -> String {
        let unit = unit.unwrap_or("");
        match (self.low, self.high) {
            (Some(low), Some(high)) if low == high => format!("{low}{unit} ({})", self.n),
            (Some(low), Some(high)) => format!("{low}–{high}{unit} ({})", self.n),
            _ => "no reading".into(),
        }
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
    pub check: String,
    pub metric: String,
    pub how: How,
    /// Whether the step's inputs are the parent's, and whether they are the commit's.
    pub on_parent: bool,
    pub on_commit: bool,
    pub readings: Vec<f64>,
}

/// How a reading was made: two are compared only when it is the same for both. What was
/// read in another unit, under other conditions or by another computation is another
/// number, whatever its name.
#[derive(Debug, Clone, PartialEq)]
pub struct How {
    pub conditions: Conditions,
    pub unit: Option<String>,
    pub projection: Projection,
}

impl How {
    fn compares(&self, other: &How) -> bool {
        self.conditions.agree(&other.conditions) && self.unit == other.unit && self.projection == other.projection
    }

    /// In words, what sets it apart from `others`; none when nothing does.
    fn apart(&self, others: &[How]) -> Option<String> {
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
    // The readings on the parent's inputs, and on the commit's.
    type Sides = (Vec<f64>, Vec<f64>);
    let mut read: BTreeMap<(&str, &str), Vec<(&How, Sides)>> = BTreeMap::new();
    for one in &measured.read {
        let ways = read.entry((&one.check, &one.metric)).or_default();
        let at = match ways.iter().position(|(known, _)| known.compares(&one.how)) {
            Some(at) => at,
            None => {
                ways.push((&one.how, Sides::default()));
                ways.len() - 1
            }
        };
        let (parent, commit) = &mut ways[at].1;
        if one.on_parent {
            parent.extend(&one.readings);
        }
        if one.on_commit {
            commit.extend(&one.readings);
        }
    }
    let mut series = vec![];
    for ((check, metric), ways) in read {
        let how: Vec<How> = ways.iter().map(|(how, _)| (*how).clone()).collect();
        let compared = |(parent, commit): &Sides| !parent.is_empty() && !commit.is_empty();
        let any = ways.iter().any(|(_, sides)| compared(sides));
        for (one, sides) in ways.iter().filter(|(_, sides)| !any || compared(sides)) {
            let same_inputs = measured.same_inputs.contains(check);
            series.push(Series {
                seen: moved(check, metric, one.unit.clone(), sides, same_inputs),
                alike: one.apart(&how),
            });
        }
    }
    series
}

/// Whether the metric moved from the parent's readings to the commit's: it did when every
/// one of the commit's is beyond every one of the parent's, with enough of each.
fn moved(
    check: &str,
    metric: &str,
    unit: Option<String>,
    (parent, commit): &(Vec<f64>, Vec<f64>),
    same_inputs: bool,
) -> MetricSeen {
    let (at_parent, at_commit) = (Readings::of(parent), Readings::of(commit));
    let enough = at_parent.n >= READINGS && at_commit.n >= READINGS && !same_inputs;
    let moved = match (at_parent.low, at_parent.high, at_commit.low, at_commit.high) {
        (Some(_), Some(high), Some(low), _) if enough && low > high => Some("up".to_owned()),
        (Some(low), _, _, Some(high)) if enough && high < low => Some("down".to_owned()),
        _ => None,
    };
    let change = moved.as_ref().and_then(|_| Moved::of(&at_parent, &at_commit));
    MetricSeen {
        check: check.to_owned(),
        metric: metric.to_owned(),
        unit,
        at_parent,
        at_commit,
        same_inputs,
        moved,
        change,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way of reading that differs in one of what sets readings apart, two of them in
    /// a condition that sets nothing apart (what ran beside the step).
    fn ways() -> Vec<How> {
        let mut ways = vec![];
        for alone in [None, Some(true), Some(false)] {
            for borrowed in [vec![], vec!["db stopped".to_owned()]] {
                for unit in [None, Some("ms".to_owned()), Some("s".to_owned())] {
                    for version in [1, 2] {
                        for beside in [vec![], vec!["lint".to_owned()]] {
                            ways.push(How {
                                conditions: Conditions {
                                    system: "s".into(),
                                    alone,
                                    borrowed: borrowed.clone(),
                                    beside,
                                },
                                unit: unit.clone(),
                                projection: Projection {
                                    name: "p".into(),
                                    version,
                                },
                            });
                        }
                    }
                }
            }
        }
        ways
    }

    fn read(how: &How, on_commit: bool, readings: &[f64]) -> Read {
        Read {
            check: "bench".into(),
            metric: "took".into(),
            how: how.clone(),
            on_parent: !on_commit,
            on_commit,
            readings: readings.to_vec(),
        }
    }

    /// Of every two ways to read a metric, one at the parent and one at the commit, a
    /// movement is said only when nothing but what ran beside the step differs: another
    /// unit, another condition or another version of the computation is never compared.
    #[test]
    fn only_readings_made_alike_are_ever_said_to_have_moved() {
        let ways = ways();
        let (mut moved, mut apart) = (0, 0);
        for parent in &ways {
            for commit in &ways {
                let measured = Measured {
                    read: vec![
                        read(parent, false, &[1.0, 2.0, 3.0]),
                        read(commit, true, &[7.0, 8.0, 9.0]),
                    ],
                    ..Measured::default()
                };
                let found = series(&measured);
                // Stated apart from `How::compares`, field by field.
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
        // Each way against the two that differ in nothing or in what ran beside it.
        assert_eq!((moved, apart), (ways.len() * 2, ways.len() * (ways.len() - 2)));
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
                read: vec![read(how, false, parent), read(how, true, commit)],
                same_inputs: same.then(|| "bench".to_owned()).into_iter().collect(),
                ..Measured::default()
            };
            let mut found = series(&measured);
            assert_eq!(found.len(), 1);
            found.remove(0).seen
        };
        let lists = lists();
        for parent in &lists {
            for commit in &lists {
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
