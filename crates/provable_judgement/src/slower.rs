//! Whether a check became slower, and at which of its runs that began.
//!
//! A check's runs differ, and a busy machine can make several in a row slow. So it became
//! slower only when every run since some point used clearly more processor time than was
//! usual before it, over enough runs and enough hours that the machine was not just busy.
//! What a command waits for is not counted: that is more often the machine's doing.

use crate::metrics::median;
use serde::Serialize;

/// The fewest runs before the change, and since it, that it is judged from.
pub const RUNS: usize = 5;
/// The most runs that are looked at, the newest.
pub const LOOKED_AT: usize = 30;
/// How many of the runs just before the change say what was usual: enough that three slow
/// ones among them do not.
const USUAL: usize = 7;
/// How much more than usual each run since must have used, and by how many seconds.
const MORE: f64 = 1.1;
const SECONDS: f64 = 1.0;
/// How long the runs since must span. Being busy has slowed runs for an hour.
const SPAN_MS: i64 = 12 * 60 * 60 * 1000;

/// What one run of a check used.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reading {
    pub run: String,
    /// When it ended, in milliseconds since 1970.
    pub at_ms: i64,
    /// The commit it was at, and whether the tree held changes not of it.
    pub commit: Option<String>,
    pub dirty: bool,
    /// The step's key, which names all its command was given.
    pub key: Option<String>,
    /// Its command's processor time.
    pub seconds: f64,
}

/// That a check became slower.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slower {
    /// The first run that was, and the one before it.
    pub since: Reading,
    pub before: Reading,
    /// How many runs there have been since, that one included.
    pub runs: usize,
    /// What a run usually used before (the median), and what the runs since used: the least
    /// and the median.
    pub usual: f64,
    pub least: f64,
    pub now: f64,
}

/// Whether the check whose runs these are, oldest first and made alike, became slower. Of
/// several points where it may have, the one that divides the runs best.
pub fn slower(readings: &[Reading]) -> Option<Slower> {
    let readings = &readings[readings.len().saturating_sub(LOOKED_AT)..];
    let seconds = |of: &[Reading]| of.iter().map(|reading| reading.seconds).collect::<Vec<_>>();
    let from = |at: usize| {
        let (before, since) = (seconds(&readings[..at]), seconds(&readings[at..]));
        let least = since.iter().copied().reduce(f64::min)?;
        let (usual, now) = (
            median(before[at.saturating_sub(USUAL)..].to_vec())?,
            median(since.clone())?,
        );
        let long = readings.last()?.at_ms - readings[at].at_ms >= SPAN_MS;
        // Where the run before was as slow, it began there or earlier.
        if !long || least < usual * MORE || least < usual + SECONDS || before[at - 1] >= least {
            return None;
        }
        // How far the runs on either side stray from what is usual there.
        let strays = |of: &[f64], usual: f64| of.iter().map(|one| (one - usual).abs()).sum::<f64>();
        let found = Slower {
            since: readings[at].clone(),
            before: readings[at - 1].clone(),
            runs: since.len(),
            usual,
            least,
            now,
        };
        Some((strays(&before, usual) + strays(&since, now), found))
    };
    (RUNS..(readings.len() + 1).saturating_sub(RUNS))
        .filter_map(from)
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, found)| found)
}

/// The same, when it is the newest run that shows it: so whoever is told after each run is
/// told once. A second change is told as well, once it stands apart from the first.
pub fn newly_slower(readings: &[Reading]) -> Option<Slower> {
    let found = slower(readings)?;
    let (_, earlier) = readings.split_last()?;
    match slower(earlier) {
        Some(known) if found.since.at_ms <= known.since.at_ms || found.runs + RUNS > known.runs => None,
        _ => Some(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;

    /// A run for each of `seconds`, `apart` milliseconds from one another.
    fn runs(seconds: &[f64], apart: i64) -> Vec<Reading> {
        let of = |(at, seconds): (usize, &f64)| Reading {
            run: format!("run{at}"),
            at_ms: at as i64 * apart,
            commit: Some(format!("commit{at}")),
            dirty: false,
            key: None,
            seconds: *seconds,
        };
        seconds.iter().enumerate().map(of).collect()
    }

    /// Readings about `usual`, up to a twentieth of it to either side.
    fn about(usual: f64, count: usize) -> impl Iterator<Item = f64> {
        let strays = [0.0, 0.04, -0.03, 0.05, -0.05, 0.01, -0.02];
        (0..count).map(move |at| usual * (1.0 + strays[at % strays.len()]))
    }

    /// Wherever a check becomes slower, and by however much more than its runs differ, the
    /// run it began at is named, and it is told once as the runs come in.
    #[test]
    fn the_run_a_check_became_slower_at_is_named_once() {
        for before in [5, 6, 9, 14] {
            for times in [1.25, 1.5, 4.0] {
                let seconds: Vec<f64> = about(20.0, before).chain(about(20.0 * times, 14)).collect();
                let readings = runs(&seconds, 3 * HOUR);
                let told: Vec<Slower> = (1..=readings.len())
                    .filter_map(|count| newly_slower(&readings[..count]))
                    .collect();
                assert_eq!(told.len(), 1, "{before} then {times} times: {told:#?}");
                let (since, last) = (&readings[before], &readings[before - 1]);
                assert_eq!((&told[0].since, &told[0].before), (since, last));
                assert_eq!(slower(&readings).unwrap().since, *since);
                assert!(told[0].runs >= RUNS && told[0].least > told[0].usual);
            }
        }
    }

    /// One that becomes slower a second time is told of each.
    #[test]
    fn a_second_change_is_told_as_well() {
        let seconds: Vec<f64> = about(10.0, 8).chain(about(20.0, 10)).chain(about(80.0, 10)).collect();
        let readings = runs(&seconds, 3 * HOUR);
        let told: Vec<String> = (1..=readings.len())
            .filter_map(|count| newly_slower(&readings[..count]))
            .map(|found| found.since.run)
            .collect();
        assert_eq!(told, ["run8", "run18"]);
    }

    /// Runs that differ, that a busy machine slowed for some hours, that got faster, or that
    /// are too few, say nothing.
    #[test]
    fn what_a_busy_machine_does_is_not_a_check_that_became_slower() {
        let steady: Vec<f64> = about(20.0, 30).collect();
        let with = |at: std::ops::Range<usize>, times: f64| {
            let slowed = steady.iter().enumerate();
            slowed.map(move |(index, one)| if at.contains(&index) { one * times } else { *one })
        };
        // Each while it lasts, too: a run every twenty minutes, twelve of them slowed.
        for busy in [with(0..0, 1.0), with(15..27, 2.5), with(10..11, 9.0)] {
            let readings = runs(&busy.collect::<Vec<_>>(), HOUR / 3);
            for count in 0..=readings.len() {
                assert_eq!(slower(&readings[..count]), None, "{count}");
            }
        }
        let faster: Vec<f64> = about(40.0, 10).chain(about(20.0, 10)).collect();
        assert_eq!(slower(&runs(&faster, 3 * HOUR)), None);
        let few: Vec<f64> = about(20.0, 4).chain(about(90.0, 9)).collect();
        assert_eq!(slower(&runs(&few, 3 * HOUR)), None);
        // Three times as long, and less than a second more.
        let small: Vec<f64> = about(0.2, 10).chain(about(0.6, 10)).collect();
        assert_eq!(slower(&runs(&small, 3 * HOUR)), None);
    }
}
