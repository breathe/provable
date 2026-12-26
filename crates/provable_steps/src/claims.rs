//! What a change says it is, read from its commit's trailers (docs/design.md, A change says
//! what it is).
//!
//! A commit's message may end with trailers that say what kind of change it is and what
//! should be observed because of it: `Change: fix` with the `Rule:` that was broken and the
//! `Test:` that states it, `Change: performance` with the `Metric:` that moves, and so on.
//! A claim is a prediction, written with the change and carried by Git. Whether what was
//! recorded bears it out is judged in `provable_judgement`.

use crate::short;
use serde::{Deserialize, Serialize};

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
            "metric" => claims.metrics.push(value),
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
            .map(|change| format!("{} {}: {}", short(&change.commit), change.claims.said(), change.subject))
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
