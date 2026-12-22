//! What a change says it is: a claim, read from its commit's trailers (docs/design.md, A
//! change says what it is).
//!
//! A commit's message may end with trailers that say what kind of change it is and what
//! should be observed because of it: `Change: fix` with the `Rule:` that was broken and the
//! `Test:` that states it, `Change: performance` with the `Metric:` that moves, and so on.
//! A claim is a prediction, written with the change and carried by Git; what tests it is the
//! step records provable already keeps. Here a claim is read, and what the records and the
//! repository say of it is found; whether that bears it out is judged in
//! `provable_judgement`. A span of commits (what a take brings) is read with the claims of
//! each.

use provable_judgement::{AgainstParent, Changed, How, Measured, Observed, Read, TestsSeen, judge_claim, names_test};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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
    /// The metrics it says move (`Metric:`).
    #[serde(default, alias = "measures", skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<String>,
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
            named("metric", &self.metrics),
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
            // Commits before 2026-12-22 say `Measure:`, and stay as they are.
            "metric" | "measure" => claims.metrics.push(value),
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
/// `v1` had no `metrics`, and `v2` no `median` of a metric's readings or `change`; `v3` and
/// before called `metrics` `measures` and `judged` `verdicts`; `v4` did not say how a metric
/// was read or in which runs, and counted each time a run read; `v5` did not say what the readings
/// could not see. All are read as this.
pub const JUDGEMENT_SCHEMA: &str = "provable.claims.v6";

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
    /// Each claim, and what it was judged to be.
    #[serde(alias = "verdicts")]
    pub judged: Vec<JudgedClaim>,
}

impl provable_records::Schema for Judgement {
    const SCHEMA: &'static str = JUDGEMENT_SCHEMA;
    const BEFORE: &'static [&'static str] = &[
        "provable.claims.v1",
        "provable.claims.v2",
        "provable.claims.v3",
        "provable.claims.v4",
        "provable.claims.v5",
    ];
}

pub use provable_judgement::{Bearing, JudgedClaim, READINGS};

/// What was measured of every check in a run on `commit`'s inputs or `parent`'s: each metric
/// it sent, and what it used and how long its tests took.
/// A check's inputs at a commit are the keys of its steps whose run was at that commit with
/// nothing changed in the tree; every step under one of those keys, at whatever commit or
/// none, read the same inputs, and its readings count. A step reused or not started read
/// nothing.
fn measured(state: &Path, parent: Option<&str>, commit: &str) -> Measured {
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
    let mut measured = Measured {
        same_inputs: at_commit
            .intersection(&at_parent)
            .map(|(check, _)| check.clone())
            .collect(),
        ..Measured::default()
    };
    for step in &steps {
        let id = (step.check.clone(), step.key.clone());
        let (on_parent, on_commit) = (at_parent.contains(&id), at_commit.contains(&id));
        if !on_parent && !on_commit {
            continue;
        }
        measured.checks.insert(step.check.clone());
        match crate::measured::of(step.state, &step.record) {
            Ok(measurements) => measured.read.extend(measurements.into_iter().flat_map(|measurement| {
                let of = measurement.of.run;
                let how = (measurement.conditions, measurement.projection);
                let unseen = measurement.unseen;
                measurement.values.into_iter().map(move |value| Read {
                    run: of.clone(),
                    check: step.check.clone(),
                    metric: crate::measured::named(&how.1.name, &value.name),
                    how: How {
                        conditions: how.0.clone(),
                        unit: value.unit,
                        projection: how.1.clone(),
                        way: value.how,
                    },
                    on_parent,
                    on_commit,
                    readings: value.readings,
                    unseen: unseen.clone(),
                })
            })),
            Err(why) => measured.unread.push(why),
        }
    }
    measured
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
/// metrics that was unobserved: a measuring check runs of itself, after the gate, so its
/// readings come later. The judgement is recorded when it is another. None when there
/// is nothing to judge again.
pub fn judge_again(state: &Path, repository: &Path, commit: &str) -> Option<Result<Judgement, String>> {
    let before = newest(state, commit)?;
    let claims = &before.claims;
    let waiting = before.judged.iter().any(|claim| {
        claim.bearing == Bearing::Unobserved
            && !claims.metrics.is_empty()
            && (claim.kind == "performance" || (claim.kind == "fix" && claims.tests.is_empty()))
    });
    if !waiting {
        return None;
    }
    Some(judge(state, repository, &before.target, commit).and_then(|now| {
        if now.judged != before.judged {
            record(state, &now)?;
        }
        Ok(now)
    }))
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
        .filter(|(name, _)| named.iter().any(|test| names_test(name, test)))
        .collect()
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
fn seen(state: &Path, admission: &serde_json::Value) -> TestsSeen {
    let mut seen = TestsSeen {
        complete: true,
        ..TestsSeen::default()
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

/// Judge what `commit` of the repository at `repository` claims
/// ([`provable_judgement::judge_claim`]), from the passes its admission for `target` in
/// `state` stands on and those of its parent's. Nothing is run.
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
    // The commit's tests run against the parent's code (`crate::red`).
    let against_parent = crate::red::newest(state, commit).map(|red| AgainstParent {
        tests: red
            .tests
            .into_iter()
            .filter_map(|test| Some((test.test, test.outcome?)))
            .collect(),
        said: red.said,
    });
    // What the runs read of each metric, only when a metric is claimed: it reads every
    // step record here.
    let measured = (!claims.metrics.is_empty()).then(|| measured(state, parent.as_deref(), commit));
    let changed = match &parent {
        Some(parent) if claims.changes.iter().any(|kind| kind == "dependency") => {
            Some(changed(repository, parent, commit)?)
        }
        _ => None,
    };
    let observed = Observed {
        tests: &claims.tests,
        metrics: &claims.metrics,
        at_commit: &at_commit,
        at_parent: at_parent.as_ref(),
        against_parent: against_parent.as_ref(),
        measured: measured.as_ref(),
        changed: changed.as_ref(),
    };
    let judged = claims.changes.iter().map(|kind| judge_claim(kind, &observed)).collect();
    Ok(Judgement {
        target: target.to_owned(),
        commit: commit.to_owned(),
        parent,
        claims,
        admission: admitted,
        parent_admission: parent_admitted.map(|(name, _)| name),
        judged,
    })
}

/// The files `commit` changed from `parent`. Outside the locks, an input may be pinned by
/// its commit (a manifest's `rev = "…"`): a line that changed only in the commit it names
/// moved the input, and anything else is a change of the tree's own.
fn changed(repository: &Path, parent: &str, commit: &str) -> Result<Changed, String> {
    let mut changed = Changed::default();
    let files = git(repository, &["diff", "--name-only", parent, commit])?;
    for file in files.lines().filter(|file| !file.is_empty()) {
        let kind = if file.ends_with(".lock") {
            &mut changed.locks
        } else if only_pins_moved(&git(repository, &["diff", "-U0", parent, commit, "--", file])?) {
            &mut changed.pinned
        } else {
            &mut changed.others
        };
        kind.push(file.to_owned());
    }
    Ok(changed)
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

fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = crate::git::command()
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
            claims("S\n\nchange:  Performance\nmetric: idle cpu").said(),
            "performance (metric idle cpu)"
        );
        // As commits said it before.
        assert_eq!(
            claims("S\n\nChange: performance\nMeasure: idle cpu"),
            claims("S\n\nChange: performance\nMetric: idle cpu")
        );
    }
}
