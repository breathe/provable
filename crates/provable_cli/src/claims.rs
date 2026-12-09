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

/// What `message` claims, from its trailers. Keys are read whatever their case.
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
            "test" => claims.tests.push(value),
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
