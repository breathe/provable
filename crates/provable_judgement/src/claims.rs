//! Whether what was observed bears out what a commit claims of itself.
//!
//! A caller reads the claim from the commit's message, and finds the passes of the commit
//! and of its parent, the run of the commit's tests against its parent's code, the readings
//! of its measures and the files it changed. What they come to is decided here.

use crate::{Bearing, MeasureSeen, Measured, READINGS, Series, series};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

impl Verdict {
    fn new(kind: &str, bearing: Bearing, said: impl Into<String>, tests: Vec<TestSeen>) -> Verdict {
        Verdict {
            kind: kind.to_owned(),
            bearing,
            said: said.into(),
            tests,
            measures: vec![],
        }
    }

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

/// A named test's outcome at the commit and at its parent: `passed`, or what it was
/// instead; none where no pass read saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSeen {
    pub test: String,
    pub at_commit: Option<String>,
    pub at_parent: Option<String>,
    /// As the commit has it, run against the parent's code, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against_parent: Option<String>,
}

/// The tests an admission's passes saw.
#[derive(Debug, Clone, Default)]
pub struct TestsSeen {
    /// Each test by its full name, and its outcome (a test seen twice keeps one not passed).
    pub tests: BTreeMap<String, String>,
    /// The checks it met, as `<system>/<check>`.
    pub checks: BTreeSet<String>,
    /// The check (as the admission names it, a family's member by its own name) that ran
    /// each test.
    pub holders: BTreeMap<String, String>,
    /// Whether every pass said its tests: one made before passes did, by a run that is not
    /// here, does not.
    pub complete: bool,
}

impl TestsSeen {
    /// A named test's outcome: the test whose name is it or ends with it (`…::name`).
    fn outcome(&self, test: &str) -> Option<String> {
        let found: Vec<&String> = self
            .tests
            .iter()
            .filter(|(name, _)| names_test(name, test))
            .map(|(_, outcome)| outcome)
            .collect();
        match found.iter().find(|outcome| outcome.as_str() != "passed") {
            Some(outcome) => Some((*outcome).clone()),
            None => found.first().map(|outcome| (*outcome).clone()),
        }
    }
}

/// Whether the test named `name` (in full, as its check reported it) is the one `test`
/// names: it, or a name ending with `::` or `$` and it.
pub fn names_test(name: &str, test: &str) -> bool {
    name == test || name.ends_with(&format!("::{test}")) || name.ends_with(&format!("${test}"))
}

/// The commit's tests, run against its parent's code.
#[derive(Debug, Clone, Default)]
pub struct AgainstParent {
    /// How each named test that ran ended.
    pub tests: BTreeMap<String, String>,
    /// What became of the run, in a line.
    pub said: String,
}

/// The files a commit changed from its parent.
#[derive(Debug, Clone, Default)]
pub struct Changed {
    /// Lock files.
    pub locks: Vec<String>,
    /// Those that changed only in the commits their lines name.
    pub pinned: Vec<String>,
    /// Every other.
    pub others: Vec<String>,
}

/// What a commit claims, and what was found of it. What is none was not found, or was not
/// looked for because nothing the commit claims asks it.
#[derive(Debug, Clone, Copy)]
pub struct Observed<'a> {
    /// The tests and the measures the commit names.
    pub tests: &'a [String],
    pub measures: &'a [String],
    pub at_commit: &'a TestsSeen,
    /// None when the parent was not admitted here.
    pub at_parent: Option<&'a TestsSeen>,
    pub against_parent: Option<&'a AgainstParent>,
    pub measured: Option<&'a Measured>,
    /// None for a commit with no parent.
    pub changed: Option<&'a Changed>,
}

/// How the claim that a commit is of `kind` bears out:
/// - `fix`: its named tests passed at the commit (green). Red, the test failing against the
///   parent's code, is observed only where the parent's passes saw the test fail or the
///   commit's test was run there; a test that passed on the parent too does not show what
///   was broken.
/// - `feature`: its named tests passed at the commit and are new since the parent.
/// - `refactor`: every check the parent met the commit met, and every test the parent's
///   passes saw ran at the commit and passed: none removed, none that ends differently.
/// - `dependency`: what changed from the parent is lock files and pinned commits only.
/// - `performance`, and a `fix` that names a measure and no test: a measure it names moved
///   beyond the parent's readings, the way it says.
/// - any other: not judged yet.
pub fn judge_claim(kind: &str, observed: &Observed) -> Verdict {
    match kind {
        "fix" if observed.tests.is_empty() && !observed.measures.is_empty() => by_measures(kind, observed),
        "performance" if observed.measures.is_empty() => {
            Verdict::new(kind, Bearing::Unobserved, "it names no measure (Measure:)", vec![])
        }
        "performance" => by_measures(kind, observed),
        "fix" => fix(kind, observed),
        "feature" => feature(kind, observed),
        "refactor" => refactor(kind, observed),
        "dependency" => dependency(kind, observed.changed),
        _ => Verdict::new(kind, Bearing::Unobserved, "not judged yet", vec![]),
    }
}

/// Each named test, as it was seen.
fn named(observed: &Observed) -> Vec<TestSeen> {
    observed
        .tests
        .iter()
        .map(|test| TestSeen {
            test: test.clone(),
            at_commit: observed.at_commit.outcome(test),
            at_parent: observed.at_parent.and_then(|seen| seen.outcome(test)),
            against_parent: observed.against_parent.and_then(|ran| ran.tests.get(test).cloned()),
        })
        .collect()
}

/// The verdict that the named tests did not all pass at the commit; none when they did.
fn not_green(kind: &str, tests: &[TestSeen], at_commit: &TestsSeen) -> Option<Verdict> {
    if tests.is_empty() {
        return Some(Verdict::new(
            kind,
            Bearing::Unobserved,
            "it names no test (Test:)",
            vec![],
        ));
    }
    let not: Vec<&TestSeen> = tests
        .iter()
        .filter(|t| t.at_commit.as_deref() != Some("passed"))
        .collect();
    let first = &not.first()?.test;
    let unseen = not.iter().all(|t| t.at_commit.is_none());
    let (bearing, said) = match (unseen, at_commit.complete) {
        (true, false) => (
            Bearing::Unobserved,
            format!(
                "{first} was not seen: some passes were made before a pass said its tests, by runs that are not here"
            ),
        ),
        (true, true) => (Bearing::NotBorneOut, format!("{first} did not run at this commit")),
        (false, _) => (Bearing::NotBorneOut, format!("{first} did not pass at this commit")),
    };
    Some(Verdict::new(kind, bearing, said, tests.to_vec()))
}

/// The names of `tests`, in a line.
fn names<'a>(tests: impl IntoIterator<Item = &'a TestSeen>) -> String {
    let names: Vec<&str> = tests.into_iter().map(|t| t.test.as_str()).collect();
    names.join(", ")
}

fn fix(kind: &str, observed: &Observed) -> Verdict {
    let tests = named(observed);
    if let Some(not) = not_green(kind, &tests, observed.at_commit) {
        return not;
    }
    let all = names(&tests);
    let failed = |outcome: &Option<String>| outcome.as_deref().is_some_and(|o| o != "passed");
    let (bearing, said) = if let Some(red) = tests.iter().find(|t| failed(&t.at_parent)) {
        (
            Bearing::BorneOut,
            format!(
                "{} did not pass on the parent and passes here (red, then green)",
                red.test
            ),
        )
    } else if let Some(ran) = observed.against_parent {
        let red: Vec<&TestSeen> = tests.iter().filter(|t| failed(&t.against_parent)).collect();
        if !red.is_empty() {
            (
                Bearing::BorneOut,
                format!(
                    "{} failed against the parent's code and passes here (red, then green)",
                    names(red)
                ),
            )
        } else if tests.iter().any(|t| t.against_parent.is_some()) {
            (
                Bearing::NotBorneOut,
                format!(
                    "green: {all} passed; red: it passes against the parent's code too, so it does not show what was broken"
                ),
            )
        } else {
            (
                Bearing::Unobserved,
                format!("green: {all} passed; red: not observed: {}", ran.said),
            )
        }
    } else if observed.at_parent.is_none() {
        (
            Bearing::Unobserved,
            format!("green: {all} passed; red: the parent was not admitted here"),
        )
    } else if tests.iter().all(|t| t.at_parent.is_some()) {
        // The commit may have changed the test as well as the code, so its passing on the
        // parent says nothing of this commit's test there.
        (
            Bearing::Unobserved,
            format!(
                "green: {all} passed; red: not observed, it passed on the parent as the parent had it, and has not run as this commit has it against the parent's code"
            ),
        )
    } else {
        (
            Bearing::Unobserved,
            format!(
                "green: {all} passed; red: not observed, the test is new and has not run against the parent's code"
            ),
        )
    };
    Verdict::new(kind, bearing, said, tests)
}

fn feature(kind: &str, observed: &Observed) -> Verdict {
    let tests = named(observed);
    if let Some(not) = not_green(kind, &tests, observed.at_commit) {
        return not;
    }
    let all = names(&tests);
    let new = names(tests.iter().filter(|t| t.at_parent.as_deref() != Some("passed")));
    let (bearing, said) = if observed.at_parent.is_none() {
        (
            Bearing::Unobserved,
            format!("{all} passed; whether new: the parent was not admitted here"),
        )
    } else if !new.is_empty() {
        (Bearing::BorneOut, format!("{new} new and passing"))
    } else {
        // Each passed on the parent: the commit may have made it say more, which the
        // records do not show.
        (
            Bearing::Unobserved,
            format!(
                "{all} passed, and passed on the parent too: whether this commit made it state more is not in the records"
            ),
        )
    };
    Verdict::new(kind, bearing, said, tests)
}

fn refactor(kind: &str, observed: &Observed) -> Verdict {
    let Some(before) = observed.at_parent else {
        return Verdict::new(kind, Bearing::Unobserved, "the parent was not admitted here", vec![]);
    };
    let here = observed.at_commit;
    let mut changed = before
        .tests
        .iter()
        .filter(|(name, outcome)| here.tests.get(*name) != Some(*outcome))
        .map(|(name, _)| name);
    let (bearing, said) = if let Some(check) = before.checks.difference(&here.checks).next() {
        (
            Bearing::NotBorneOut,
            format!("the parent met {check}, and the commit does not"),
        )
    } else if !(before.complete && here.complete) {
        (
            Bearing::Unobserved,
            "some passes were made before a pass said its tests, by runs that are not here".into(),
        )
    } else if let Some(first) = changed.next() {
        (
            Bearing::NotBorneOut,
            format!(
                "{} of the parent's tests did not end the same here, the first {first}",
                1 + changed.count()
            ),
        )
    } else {
        (
            Bearing::BorneOut,
            format!(
                "the {} checks and {} tests of the parent ended the same here",
                before.checks.len(),
                before.tests.len()
            ),
        )
    };
    Verdict::new(kind, bearing, said, vec![])
}

fn dependency(kind: &str, changed: Option<&Changed>) -> Verdict {
    let Some(Changed { locks, pinned, others }) = changed else {
        return Verdict::new(kind, Bearing::Unobserved, "it has no parent", vec![]);
    };
    let (bearing, said) = if !others.is_empty() {
        (
            Bearing::NotBorneOut,
            format!("files other than locks changed: {}", others.join(", ")),
        )
    } else if locks.is_empty() && pinned.is_empty() {
        (Bearing::NotBorneOut, "no lock changed".into())
    } else if pinned.is_empty() {
        (Bearing::BorneOut, format!("only {} changed", locks.join(", ")))
    } else {
        (
            Bearing::BorneOut,
            format!(
                "only {} changed, and the commits {} pins",
                locks.join(", "),
                pinned.join(", ")
            ),
        )
    };
    Verdict::new(kind, bearing, said, vec![])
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
fn by_measures(kind: &str, observed: &Observed) -> Verdict {
    let nothing = Measured::default();
    let measured = observed.measured.unwrap_or(&nothing);
    let read = series(measured);
    let mut seen: Vec<MeasureSeen> = vec![];
    let mut said: Vec<String> = vec![];
    let (mut moved, mut against, mut short) = (false, false, false);
    for claimed in observed.measures {
        let (name, way) = measure_claimed(claimed);
        let matching: Vec<&Series> = read
            .iter()
            .filter(|Series { seen: s, .. }| {
                s.measure == name || s.check == name || format!("{}.{}", s.check, s.measure) == name
            })
            .collect();
        if matching.is_empty() {
            short = true;
            said.push(match measured.checks.contains(&name) {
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
            let by = series
                .change
                .as_ref()
                .map(|change| format!(" {}", change.said()))
                .unwrap_or_default();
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
                        format!("{went}{by}, not {claimed}")
                    }
                    (Some(went), _) => {
                        moved = true;
                        format!("{went}{by}")
                    }
                    (None, _) => "within the parent's spread".to_owned(),
                }
            };
            said.push(format!("{both}: {outcome}"));
            seen.push(series.clone());
        }
    }
    // What could not be read might have been a reading of any of them.
    if let Some(why) = measured.unread.first() {
        short = true;
        said.push(format!(
            "{} of the measurements could not be read, the first: {why}",
            measured.unread.len()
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
        measures: seen,
        ..Verdict::new(kind, bearing, said.join("; "), vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a test may have ended where it was looked for: not seen, passed, or failed.
    const ENDS: [Option<&str>; 3] = [None, Some("passed"), Some("failed")];

    fn saw(end: Option<&str>, complete: bool) -> TestsSeen {
        TestsSeen {
            tests: end
                .map(|end| ("app::holds".to_owned(), end.to_owned()))
                .into_iter()
                .collect(),
            complete,
            ..TestsSeen::default()
        }
    }

    /// Over everything that can have been seen of one named test, at the commit, at the
    /// parent and against the parent's code: a fix is borne out only by a test seen to pass
    /// here and to fail there, and a feature only by one that passes here and was looked for
    /// at the parent. What was not seen is never what decides against a claim, unless every
    /// pass said its tests.
    #[test]
    fn a_claim_is_borne_out_only_by_what_was_seen() {
        let named = ["holds".to_owned()];
        // None: the parent was not admitted here, or nothing was run against its code.
        let elsewhere = || std::iter::once(None).chain(ENDS.map(Some));
        let mut borne_out = 0;
        for (here, complete) in ENDS.iter().flat_map(|end| [(*end, true), (*end, false)]) {
            for parent in elsewhere() {
                for against in elsewhere() {
                    let at_commit = saw(here, complete);
                    let at_parent = parent.map(|end| saw(end, true));
                    let ran = against.map(|end| AgainstParent {
                        tests: end
                            .map(|end| ("holds".to_owned(), end.to_owned()))
                            .into_iter()
                            .collect(),
                        said: "it ran".into(),
                    });
                    let observed = Observed {
                        tests: &named,
                        measures: &[],
                        at_commit: &at_commit,
                        at_parent: at_parent.as_ref(),
                        against_parent: ran.as_ref(),
                        measured: None,
                        changed: None,
                    };
                    let case = format!("here {here:?} ({complete}), parent {parent:?}, against {against:?}");
                    let green = here == Some("passed");
                    let red = parent == Some(Some("failed")) || against == Some(Some("failed"));
                    let fix = judge_claim("fix", &observed).bearing;
                    assert_eq!(fix == Bearing::BorneOut, green && red, "a fix, {case}");
                    let new = parent.is_some_and(|end| end != Some("passed"));
                    let feature = judge_claim("feature", &observed).bearing;
                    assert_eq!(feature == Bearing::BorneOut, green && new, "a feature, {case}");
                    borne_out += usize::from(fix == Bearing::BorneOut);
                    if here.is_none() {
                        let unseen = match complete {
                            true => Bearing::NotBorneOut,
                            false => Bearing::Unobserved,
                        };
                        assert_eq!((fix, feature), (unseen, unseen), "{case}");
                    }
                    if green && fix == Bearing::NotBorneOut {
                        assert_eq!(against, Some(Some("passed")), "seen to pass there: {case}");
                    }
                }
            }
        }
        assert!(borne_out > 0);
    }

    /// A measurement that could not be read might have been any of those claimed: with one,
    /// a measure that did not move is unobserved and never not borne out.
    #[test]
    fn a_measurement_that_cannot_be_read_never_decides_against_a_claim() {
        let measures = ["took down".to_owned()];
        let nothing = TestsSeen::default();
        for unread in [vec![], vec!["it is not JSON".to_owned()]] {
            let measured = Measured {
                read: [false, true]
                    .map(|on_commit| crate::Read {
                        check: "bench".into(),
                        measure: "took".into(),
                        how: crate::How {
                            conditions: provable_steps::measurement::Conditions {
                                system: "s".into(),
                                alone: Some(true),
                                borrowed: vec![],
                                beside: vec![],
                            },
                            unit: None,
                            projection: provable_steps::measurement::Projection {
                                name: "p".into(),
                                version: 1,
                            },
                        },
                        on_parent: !on_commit,
                        on_commit,
                        readings: vec![1.0, 2.0, 3.0],
                    })
                    .into(),
                unread: unread.clone(),
                ..Measured::default()
            };
            let verdict = judge_claim(
                "performance",
                &Observed {
                    tests: &[],
                    measures: &measures,
                    at_commit: &nothing,
                    at_parent: None,
                    against_parent: None,
                    measured: Some(&measured),
                    changed: None,
                },
            );
            let expected = match unread.is_empty() {
                true => Bearing::NotBorneOut,
                false => Bearing::Unobserved,
            };
            assert_eq!(verdict.bearing, expected, "{}", verdict.said);
        }
    }
}
