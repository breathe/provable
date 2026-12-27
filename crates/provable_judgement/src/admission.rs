//! An admission: what a target required of a commit, whether each requirement was met, and
//! the decision that follows. The record and the decision are here, where nothing can run;
//! finding the evidence a requirement stands on is the caller's.

use provable_records::Schema;
use serde::{Deserialize, Serialize};

/// One thing a target requires, and whether the commit meets it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirement {
    /// `check`, `build`, `channel` (an offer of the target's channel), or `lock`: that the
    /// commit's lock for a system contradicts none already written.
    pub kind: String,
    pub system: String,
    pub name: String,
    pub met: bool,
    /// What it stands on: a pass, or the binary cache holding the outputs, signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// Why it is not met.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The same in one fixed word, for a program: absent when none of the words is it, and
    /// `why` alone says what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// For a check met by a pass: the key the pass is under, so the record names the pass
    /// and whoever reads it later can read the pass too (see `evidence`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    /// And the pinned key that signed that pass, when it was taken from another machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    /// Whether the check is a host check, whose pass says nothing of how it was confined.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub host: bool,
}

/// Why a requirement is not met, in one word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Its newest run as it is at this commit failed.
    Failed,
    /// No run of it as it is at this commit is known of, and no machine that was asked for it
    /// is still to answer.
    NotRun,
    /// It could not run: what it consumes has no pass at this commit.
    Blocked,
    /// A machine of its system was asked for it and has not answered.
    NoAnswer,
    /// The machine of its system that was asked says nothing against it, and no pass of it
    /// that this gate can use was shared.
    NotShared,
    /// A pass, or what was seen of one since, is there and cannot be read.
    Unreadable,
}

impl Admission {
    /// What was not met, each by its kind, system and name, in one line; none when all was.
    pub fn short_of(&self) -> Option<String> {
        let short: Vec<String> = self
            .requirements
            .iter()
            .filter(|r| !r.met)
            .map(|r| format!("{} {}/{}", r.kind, r.system, r.name))
            .collect();
        (!short.is_empty()).then(|| format!("{} of {}: {}", short.len(), self.requirements.len(), short.join(", ")))
    }
}

/// The gate's answer for one target and commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    pub target: String,
    pub commit: String,
    /// The flake reference evaluated.
    pub evaluated: String,
    pub run: String,
    pub at: String,
    pub admitted: bool,
    pub requirements: Vec<Requirement>,
    /// Whether the target takes only passes made under provable's own confinement.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_confined: bool,
    /// The keys the target pins for its channel, when it has one: what a move of the channel
    /// to this commit must be signed by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_keys: Option<Vec<String>>,
    /// Where the passes other machines shared were looked for, and the keys one had to be
    /// signed by, when the target pins any: with these, whoever reads the admission later
    /// can read such a pass itself and check its signature (see `evidence`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// What this gate waited for from machines of other systems before it answered: how
    /// long the answer took is part of the answer, and was only printed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waited: Vec<WaitedFor>,
    /// Each refusal of this commit by a machine of another system, the first first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<Refusal>,
}

/// One wait, as an admission records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitedFor {
    pub system: String,
    /// `passes` or `builds`.
    pub what: String,
    pub seconds: u64,
    /// The commit of the wanted ref that asked, or why nothing was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_asked: Option<String>,
    /// When a machine of that system said it took the request, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    /// Whether what was waited for was there when the wait ended.
    pub met: bool,
    /// What the machine asked said was unmet there, when the wait ended on that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

/// An answer by which a machine of another system refused the commit. One that is admitted
/// with any was admitted on a later answer, which someone asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub system: String,
    pub at: String,
    /// What was unmet there, and why.
    pub said: String,
}

/// Where shared passes are, and whose are taken, as an admission records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFrom {
    /// The binary cache they are kept beside the builds of, by its URL.
    pub url: String,
    /// The target's `passKeys`.
    pub keys: Vec<String>,
    /// The authority the cache was read as, by name, when it asks for one: a machine that
    /// reads the passes later has it by its own routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_authority: Option<String>,
}

/// The gate's decision: a commit is admitted when every requirement is met. It reads
/// nothing, so anyone holding an admission record can make it again from the record's own
/// requirements. `proofs/admission.lean` states the same decision (`admits`) and proves
/// what follows from it; a change here is a change there.
pub fn admits(requirements: &[Requirement]) -> bool {
    requirements.iter().all(|requirement| requirement.met)
}

impl Schema for Admission {
    const SCHEMA: &'static str = "provable.admission.v9";
    /// v4 does not say where shared passes were looked for, v5 does not say as which
    /// authority the cache was read, v6 does not say what the gate waited for, v7 does not
    /// list the refusals, and v8 gives no `reason` for what is not met. Before v4 an
    /// admission does not name the passes it rests on.
    const BEFORE: &'static [&'static str] = &[
        "provable.admission.v4",
        "provable.admission.v5",
        "provable.admission.v6",
        "provable.admission.v7",
        "provable.admission.v8",
    ];
}
