//! Whether an input's newest admitted commit is taken, and whether the commit that takes it
//! may land: what is judged before either.

use crate::{Requirement, admits};
use provable_steps::claims::{Change, Span};
use provable_steps::short;
use provable_steps::take::Differed;

/// What an input's channel offers, against what the repository's branch has.
#[derive(Debug, Clone, Copy)]
pub struct Offer<'a> {
    /// The commit the channel names, and the channel's own commit that names it. An input
    /// may be locked to either.
    pub commit: &'a str,
    pub channel_commit: &'a str,
    /// What the branch's lock has.
    pub locked: &'a str,
    /// Whether that gives the repository the same as what the channel names now.
    pub same: bool,
    /// The branch's commit now, and the one a take of this same commit was refused at, when
    /// the newest take of it ended in a finding.
    pub branch_at: &'a str,
    pub refused_at: Option<&'a str>,
}

/// Why an offer is not taken now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotTaken {
    /// The lock has it.
    Current,
    /// The lock has an earlier commit that gives the same: taking this one would change nothing.
    Same,
    /// It was tried from this commit of the branch and refused: the same two commits come
    /// to the same.
    Held,
}

/// What the lock came to once the input was moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetched {
    /// It has what the channel admitted.
    Admitted,
    /// It has a commit from before that: the input's source lags its channel. Nothing was
    /// learnt, and the next look tries again.
    NotYet,
    /// It has another commit: what the input names is not what the channel admitted.
    Another,
}

impl Offer<'_> {
    fn is(&self, commit: &str) -> bool {
        commit == self.commit || commit == self.channel_commit
    }

    /// Whether it is due.
    pub fn judge(&self) -> Result<(), NotTaken> {
        if self.is(self.locked) {
            return Err(NotTaken::Current);
        }
        if self.same {
            return Err(NotTaken::Same);
        }
        match self.refused_at {
            Some(at) if at == self.branch_at => Err(NotTaken::Held),
            _ => Ok(()),
        }
    }

    /// What the lock came to, which has `got` now; `before`: whether that is a commit
    /// before the admitted one, in the publisher's history or its channel's.
    pub fn judge_fetched(&self, got: &str, before: bool) -> Fetched {
        match (self.is(got), before || got == self.locked) {
            (true, _) => Fetched::Admitted,
            (false, true) => Fetched::NotYet,
            (false, false) => Fetched::Another,
        }
    }
}

/// That one commit may land where its target says, once: be pushed to its branch, or be
/// what its channel is judged to move to ([`crate::judge_move`]). Only this module makes
/// one, of a commit whose every requirement was met, and what is done with it uses it up.
#[derive(Debug, PartialEq, Eq)]
pub struct MayLand {
    commit: String,
}

impl MayLand {
    /// The commit that may land, and no other.
    pub fn commit(&self) -> &str {
        &self.commit
    }
}

/// Whether `commit` may land, from what its target required of it; none when it is not
/// admitted.
pub fn judge_landing(commit: &str, requirements: &[Requirement]) -> Option<MayLand> {
    admits(requirements).then(|| MayLand {
        commit: commit.to_owned(),
    })
}

/// The checks that ended otherwise, said beside what the span claims: a `refactor` claims
/// that nothing ends otherwise, which they contradict; the other kinds might explain them.
pub fn differed_said(differed: &[Differed], span: Option<&Span>) -> Option<String> {
    if differed.is_empty() {
        return None;
    }
    let checks: Vec<String> = differed
        .iter()
        .map(|d| format!("{} ({} then, {} now)", d.check, d.before, d.after))
        .collect();
    let mut said = format!("ended otherwise than before the take: {}", checks.join(", "));
    let claiming: Vec<&Change> = span
        .map(|span| span.commits.iter().filter(|c| !c.claims.changes.is_empty()).collect())
        .unwrap_or_default();
    let line = |change: &&Change| {
        format!(
            "{} {} ({})",
            short(&change.commit),
            change.claims.changes.join(", "),
            change.subject
        )
    };
    let contradicted: Vec<String> = claiming
        .iter()
        .filter(|c| c.claims.changes.iter().any(|kind| kind == "refactor"))
        .map(line)
        .collect();
    let explaining: Vec<String> = claiming
        .iter()
        .filter(|c| c.claims.changes.iter().any(|kind| kind != "refactor"))
        .map(line)
        .collect();
    match explaining.is_empty() {
        true => said.push_str("; no commit it brings claims a change that might explain that"),
        false => said.push_str(&format!("; what might explain it: {}", explaining.join("; "))),
    }
    if !contradicted.is_empty() {
        said.push_str(&format!(
            "; it contradicts what these claim, that nothing ends otherwise: {}",
            contradicted.join("; ")
        ));
    }
    Some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over every way five commits can stand to one another: an offer is taken unless the
    /// lock has it, or a commit that gives the same, or it was refused from this very commit
    /// of the branch, and what is then fetched goes on only when it is what was admitted. A
    /// lock that did not move, or moved to a commit from before, is never a finding against
    /// the two commits.
    #[test]
    fn an_offer_is_refused_only_by_what_was_learnt_of_these_two_commits() {
        let (commit, channel_commit) = ("new", "channel");
        for (locked, same) in [("old", false), ("old", true), ("new", true), ("channel", true)] {
            for refused_at in [None, Some("here"), Some("elsewhere")] {
                let offer = Offer {
                    commit,
                    channel_commit,
                    locked,
                    same,
                    branch_at: "here",
                    refused_at,
                };
                let expected = match (locked, same, refused_at) {
                    ("old", true, _) => Err(NotTaken::Same),
                    ("old", false, Some("here")) => Err(NotTaken::Held),
                    ("old", false, _) => Ok(()),
                    _ => Err(NotTaken::Current),
                };
                assert_eq!(offer.judge(), expected, "{offer:?}");
                for (got, before, came) in [
                    ("new", false, Fetched::Admitted),
                    ("channel", true, Fetched::Admitted),
                    ("older", true, Fetched::NotYet),
                    ("other", false, Fetched::Another),
                ] {
                    assert_eq!(offer.judge_fetched(got, before), came, "{offer:?} {got}");
                }
                if locked == "old" {
                    assert_eq!(offer.judge_fetched(locked, false), Fetched::NotYet);
                }
            }
        }
    }

    /// A commit lands only when everything its target required was met.
    #[test]
    fn a_commit_lands_only_when_all_it_needed_was_met() {
        for bits in 0..8 {
            let requirements: Vec<Requirement> = (0..3)
                .map(|n| Requirement {
                    met: bits >> n & 1 == 1,
                    ..Requirement::default()
                })
                .collect();
            let may = judge_landing("c", &requirements);
            assert_eq!(may.as_ref().map(MayLand::commit), (bits == 7).then_some("c"));
        }
    }
}
