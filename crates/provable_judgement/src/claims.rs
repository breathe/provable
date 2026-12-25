//! Whether what was observed bears out what a commit claims of itself.
//!
//! A caller reads the claim from the commit's message, and finds the passes of the commit
//! and of its parent, the run of the commit's tests against its parent's code, the readings
//! of its metrics and the files it changed. What they come to is decided here.

use crate::{Bearing, Measured, MetricSeen, READINGS, Series, series};
use provable_steps::measurement::SENT;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// One claim of a commit, by its kind, and what it was judged to be.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgedClaim {
    pub kind: String,
    pub bearing: Bearing,
    /// Why, in a line.
    pub said: String,
    /// Each test the claim names, as the commit's and its parent's passes saw it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<TestSeen>,
    /// Each metric the claim names, as the commit's and its parent's runs read it, when it
    /// is judged by them.
    #[serde(default, alias = "measures", skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<MetricSeen>,
}

impl JudgedClaim {
    fn new(kind: &str, bearing: Bearing, said: impl Into<String>, tests: Vec<TestSeen>) -> JudgedClaim {
        JudgedClaim {
            kind: kind.to_owned(),
            bearing,
            said: said.into(),
            tests,
            metrics: vec![],
        }
    }

    /// For a person: the kind, how it bore out, and why.
    pub fn line(&self) -> String {
        format!("{}: {}: {}", self.kind, self.bearing.words(), self.said)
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
    /// The tests and the metrics the commit names.
    pub tests: &'a [String],
    pub metrics: &'a [String],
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
///   passes saw ran at the commit and ended the same: none removed, none that ends
///   differently. A test may have moved to another module or crate ([`moved`]), and each
///   that did is named, so a person can see it is the same test.
/// - `dependency`: what changed from the parent is lock files and pinned commits only.
/// - `performance`, and a `fix` that names a metric and no test: a metric it names moved
///   beyond the parent's readings, the way it says.
/// - any other: not judged yet.
pub fn judge_claim(kind: &str, observed: &Observed) -> JudgedClaim {
    match kind {
        "fix" if observed.tests.is_empty() && !observed.metrics.is_empty() => by_metrics(kind, observed),
        "performance" if observed.metrics.is_empty() => {
            JudgedClaim::new(kind, Bearing::Unobserved, "it names no metric (Metric:)", vec![])
        }
        "performance" => by_metrics(kind, observed),
        "fix" => fix(kind, observed),
        "feature" => feature(kind, observed),
        "refactor" => refactor(kind, observed),
        "dependency" => dependency(kind, observed.changed),
        _ => JudgedClaim::new(kind, Bearing::Unobserved, "not judged yet", vec![]),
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

/// The claim judged by the named tests not all passing at the commit; none when they did.
fn not_green(kind: &str, tests: &[TestSeen], at_commit: &TestsSeen) -> Option<JudgedClaim> {
    if tests.is_empty() {
        return Some(JudgedClaim::new(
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
    Some(JudgedClaim::new(kind, bearing, said, tests.to_vec()))
}

/// The names of `tests`, in a line.
fn names<'a>(tests: impl IntoIterator<Item = &'a TestSeen>) -> String {
    let names: Vec<&str> = tests.into_iter().map(|t| t.test.as_str()).collect();
    names.join(", ")
}

fn fix(kind: &str, observed: &Observed) -> JudgedClaim {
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
    JudgedClaim::new(kind, bearing, said, tests)
}

fn feature(kind: &str, observed: &Observed) -> JudgedClaim {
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
    JudgedClaim::new(kind, bearing, said, tests)
}

/// The name of a test's function: what its full name ends with, after the crate, the binary
/// and the modules it is in.
fn function(name: &str) -> &str {
    let name = name.rsplit_once("::").map_or(name, |(_, last)| last);
    name.rsplit_once('$').map_or(name, |(_, last)| last)
}

/// Where the parent's test `name`, which did not run here under that name, went: the test of
/// the same function name here, when it is the only one of that name and the parent's was
/// too. With two on either side, nothing in the records says which went where. The records
/// do not hold what a test says either, so another test given the name of a removed one is
/// taken for it.
fn moved<'a>(name: &str, before: &TestsSeen, here: &'a TestsSeen) -> Option<&'a String> {
    let named = |test: &&String| function(test) == function(name);
    let mut found = here.tests.keys().filter(named);
    let to = found.next()?;
    let one = found.next().is_none() && before.tests.keys().filter(named).count() == 1;
    one.then_some(to)
}

fn refactor(kind: &str, observed: &Observed) -> JudgedClaim {
    let Some(before) = observed.at_parent else {
        return JudgedClaim::new(kind, Bearing::Unobserved, "the parent was not admitted here", vec![]);
    };
    let here = observed.at_commit;
    let mut changed: Vec<&String> = vec![];
    let mut moves: Vec<String> = vec![];
    for (name, outcome) in &before.tests {
        let to = match here.tests.contains_key(name) {
            true => Some(name),
            false => moved(name, before, here),
        };
        match to {
            Some(to) if here.tests.get(to) == Some(outcome) => {
                if to != name {
                    moves.push(format!("{name} to {to}"));
                }
            }
            _ => changed.push(name),
        }
    }
    let moves = match moves.len() {
        0 => String::new(),
        1 => format!("; 1 test moved: {}", moves[0]),
        many => format!("; {many} tests moved: {}", moves.join(", ")),
    };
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
    } else if let Some(first) = changed.first() {
        (
            Bearing::NotBorneOut,
            format!(
                "{} of the parent's tests did not end the same here, the first {first}{moves}",
                changed.len()
            ),
        )
    } else {
        (
            Bearing::BorneOut,
            format!(
                "the {} checks and {} tests of the parent ended the same here{moves}",
                before.checks.len(),
                before.tests.len()
            ),
        )
    };
    JudgedClaim::new(kind, bearing, said, vec![])
}

fn dependency(kind: &str, changed: Option<&Changed>) -> JudgedClaim {
    let Some(Changed { locks, pinned, others }) = changed else {
        return JudgedClaim::new(kind, Bearing::Unobserved, "it has no parent", vec![]);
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
    JudgedClaim::new(kind, bearing, said, vec![])
}

/// Which way a claimed metric is said to move, from the last word of `Metric:`: `down`
/// (or `lower`, `less`, `fewer`), `up` (or `higher`, `more`); none, and either way is the
/// claim. The name is what comes before it: a metric, the check that sends it, or both
/// as `<check>.<metric>`. A check alone is the numbers it sends, and not what provable
/// measured of it, which is named (`used.processor_seconds`).
fn metric_claimed(said: &str) -> (String, Option<&'static str>) {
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

/// A claim judged by the metrics it names (`Metric:`): borne out when one
/// of them moved beyond the parent's readings (the way the claim says, when it says one),
/// not borne out when one moved the other way, or when every one was read enough and none
/// moved; unobserved otherwise, saying what is missing.
fn by_metrics(kind: &str, observed: &Observed) -> JudgedClaim {
    let nothing = Measured::default();
    let measured = observed.measured.unwrap_or(&nothing);
    let read = series(measured);
    let mut seen: Vec<MetricSeen> = vec![];
    let mut said: Vec<String> = vec![];
    let (mut moved, mut against, mut short) = (false, false, false);
    for claimed in observed.metrics {
        let (name, way) = metric_claimed(claimed);
        let matching: Vec<&Series> = read
            .iter()
            .filter(|Series { seen: s, .. }| {
                let sent = s.how.as_ref().is_some_and(|how| how.projection.name == SENT);
                s.metric == name || (sent && s.check == name) || format!("{}.{}", s.check, s.metric) == name
            })
            .collect();
        if matching.is_empty() {
            short = true;
            said.push(match measured.checks.contains(&name) {
                true => format!(
                    "{name} sent no reading: a check sends each number it measures as an event (`provable-event metric name=… value=…`)"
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
                series.metric,
                series.at_parent.said(unit),
                series.at_commit.said(unit)
            );
            let by = series
                .change
                .as_ref()
                .map(|change| format!(" {}", change.said()))
                .unwrap_or_default();
            let unmatched = series.how.as_ref().and_then(|how| how.conditions.unmatched.as_ref());
            let outcome = if series.same_inputs {
                "the check read the same inputs at both, so the commit changed nothing it measures".to_owned()
            } else if let Some(why) = unmatched {
                short = true;
                format!("compared with nothing, since {why}")
            } else if alike.is_some() && (series.at_parent.n == 0 || series.at_commit.n == 0) {
                short = true;
                "on the other side it was read otherwise, and only readings made alike are compared".to_owned()
            } else if series.at_parent.n < READINGS || series.at_commit.n < READINGS {
                short = true;
                format!("too few readings, {READINGS} on each side are compared")
            } else {
                let went = match (series.moved.as_deref(), way) {
                    (Some(went), Some(claimed)) if went != claimed => {
                        against = true;
                        format!("{went}{by}, not {claimed}")
                    }
                    (Some(went), _) => {
                        moved = true;
                        format!("{went}{by}")
                    }
                    (None, _) => "within the parent's spread".to_owned(),
                };
                match series.seen_unequally() {
                    Some(unequally) => format!("{went}, but {unequally}"),
                    None => went,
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
    JudgedClaim {
        metrics: seen,
        ..JudgedClaim::new(kind, bearing, said.join("; "), vec![])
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
                        metrics: &[],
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

    /// What a refactor's tests came to at the parent and at the commit, and the judgement: a
    /// test that moved is the same test when nothing else could be it, and each move is
    /// named. One that is gone, that ends otherwise, or that two could be, is not.
    #[test]
    fn a_refactor_may_move_a_test_and_names_each_move() {
        let seen = |tests: &[(&str, &str)]| TestsSeen {
            tests: tests.iter().map(|(n, o)| ((*n).to_owned(), (*o).to_owned())).collect(),
            complete: true,
            ..TestsSeen::default()
        };
        let judged = |parent: &[(&str, &str)], commit: &[(&str, &str)]| {
            let claim = judge_claim(
                "refactor",
                &Observed {
                    tests: &[],
                    metrics: &[],
                    at_commit: &seen(commit),
                    at_parent: Some(&seen(parent)),
                    against_parent: None,
                    measured: None,
                    changed: None,
                },
            );
            (claim.bearing, claim.said)
        };
        let (kept, passed) = (("app$kept", "passed"), "passed");

        // To another module, to another crate, and out of the only module: each is named.
        let parent = [
            kept,
            ("app$a::one", passed),
            ("app$a::two", passed),
            ("app$a::six", passed),
        ];
        let commit = [
            kept,
            ("app$b::one", passed),
            ("lib$a::two", passed),
            ("app$six", passed),
        ];
        let (bearing, said) = judged(&parent, &commit);
        assert_eq!(bearing, Bearing::BorneOut, "{said}");
        assert!(said.contains("3 tests moved: "), "{said}");
        for moved in [
            "app$a::one to app$b::one",
            "app$a::two to lib$a::two",
            "app$a::six to app$six",
        ] {
            assert!(said.contains(moved), "{said}");
        }
        // Nothing moved, though a test is new: no move is said.
        let (bearing, said) = judged(&[kept], &[kept, ("app$b::one", passed)]);
        assert_eq!(bearing, Bearing::BorneOut);
        assert!(!said.contains("moved"), "{said}");

        let one = ("app$a::one", passed);
        type Tests<'a> = &'a [(&'a str, &'a str)];
        let refused: [(&str, Tests, Tests); 6] = [
            ("gone", &[kept, one], &[kept]),
            ("renamed", &[kept, one], &[kept, ("app$a::first", passed)]),
            ("part of a name", &[kept, one], &[kept, ("app$a::not_one", passed)]),
            ("fails where it went", &[kept, one], &[kept, ("app$b::one", "failed")]),
            (
                "two it could be",
                &[kept, one],
                &[kept, ("app$b::one", passed), ("app$c::one", passed)],
            ),
            // The other was there already, so it is not where this one went.
            (
                "one of two gone",
                &[kept, one, ("app$b::one", passed)],
                &[kept, ("app$b::one", passed)],
            ),
        ];
        for (what, parent, commit) in refused {
            let (bearing, said) = judged(parent, commit);
            assert_eq!(bearing, Bearing::NotBorneOut, "{what}: {said}");
            assert!(
                said.starts_with("1 of the parent's tests") && said.contains("app$a::one") && !said.contains("moved"),
                "{what}: {said}"
            );
        }
    }

    /// What six runs of `bench`, three on either side, read of `metric`, which `projection`
    /// made: 0, 1 and 2 at the parent, and that and `by` at the commit.
    fn six_runs(projection: &str, metric: &str, by: f64) -> Vec<crate::Read> {
        (0..6)
            .map(|run| crate::Read {
                run: run.to_string(),
                check: "bench".into(),
                metric: metric.into(),
                how: crate::How {
                    conditions: provable_steps::measurement::Conditions {
                        system: "s".into(),
                        processor: None,
                        alone: Some(true),
                        borrowed: vec![],
                        selected: vec![],
                        watched: None,
                        unmatched: None,
                        beside: vec![],
                    },
                    unit: None,
                    projection: provable_steps::measurement::Projection {
                        name: projection.into(),
                        version: 1,
                    },
                    way: None,
                },
                on_parent: run < 3,
                on_commit: run >= 3,
                readings: vec![f64::from(run % 3) + if run < 3 { 0.0 } else { by }],
                unseen: vec![],
            })
            .collect()
    }

    /// Over every set of six runs that can have missed something: the judgement says how
    /// many on either side did, and a claim says so in words exactly when some did and
    /// others did not. How much each missed is its own and sets no two apart. What the
    /// readings come to is the same either way.
    #[test]
    fn runs_that_saw_unequally_are_not_compared_without_a_word() {
        for missed in 0_u32..64 {
            let mut read = six_runs(SENT, "took", 10.0);
            for (run, one) in read.iter_mut().enumerate().filter(|(run, _)| missed >> run & 1 == 1) {
                one.unseen = vec![format!("the events lost: {run}")];
            }
            let judged = judged_by(
                "took up",
                &Measured {
                    read,
                    ..Measured::default()
                },
            );
            assert_eq!(judged.bearing, Bearing::BorneOut);
            let (parent, commit) = ((missed & 7).count_ones(), (missed >> 3).count_ones());
            let unseen = &judged.metrics[0].unseen;
            assert_eq!(unseen.len(), usize::from(missed != 0), "{unseen:?}");
            for one in unseen {
                assert_eq!(one.what, "the events lost");
                assert_eq!((one.at_parent, one.at_commit), (parent as usize, commit as usize));
            }
            let said = format!("the events lost ({parent} of 3 at the parent, {commit} of 3 here)");
            assert_eq!(
                judged.said.contains(&said),
                missed != 0 && missed != 63,
                "{}",
                judged.said
            );
        }
    }

    fn judged_by(metric: &str, measured: &Measured) -> JudgedClaim {
        judge_claim(
            "performance",
            &Observed {
                tests: &[],
                metrics: &[metric.to_owned()],
                at_commit: &TestsSeen::default(),
                at_parent: None,
                against_parent: None,
                measured: Some(measured),
                changed: None,
            },
        )
    }

    /// A claim that names a check is of the numbers it sends. What provable measured of it
    /// moved the other way here, and decides nothing until it is named.
    #[test]
    fn a_check_named_alone_is_the_numbers_it_sends() {
        let measured = Measured {
            read: [
                six_runs(SENT, "took", 10.0),
                six_runs("used", "used.processor_seconds", -10.0),
            ]
            .concat(),
            ..Measured::default()
        };
        for (metric, moved) in [
            ("bench up", vec!["took"]),
            ("bench.took up", vec!["took"]),
            ("used.processor_seconds down", vec!["used.processor_seconds"]),
            ("bench.used.processor_seconds down", vec!["used.processor_seconds"]),
        ] {
            let judged = judged_by(metric, &measured);
            assert_eq!(judged.bearing, Bearing::BorneOut, "{metric}: {}", judged.said);
            let seen: Vec<&str> = judged.metrics.iter().map(|seen| seen.metric.as_str()).collect();
            assert_eq!(seen, moved, "{metric}");
        }
    }

    /// A measurement that could not be read might have been any of those claimed: with one,
    /// a metric that did not move is unobserved and never not borne out.
    #[test]
    fn a_measurement_that_cannot_be_read_never_decides_against_a_claim() {
        for unread in [vec![], vec!["it is not JSON".to_owned()]] {
            let measured = Measured {
                read: six_runs("p", "took", 0.0),
                unread: unread.clone(),
                ..Measured::default()
            };
            let judged = judged_by("took down", &measured);
            let expected = match unread.is_empty() {
                true => Bearing::NotBorneOut,
                false => Bearing::Unobserved,
            };
            assert_eq!(judged.bearing, expected, "{}", judged.said);
        }
    }
}
