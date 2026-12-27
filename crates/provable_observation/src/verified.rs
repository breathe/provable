//! What a deployment proved of a commit's offer, as it says so for those who follow what was
//! proven there rather than what was admitted.

use provable_records::Schema;
use provable_records::project::OfProject;
use serde::{Deserialize, Serialize};

/// What a deployment proved: a commit of a target, the path it offered, and the record of
/// the proof. Published beside the channel's own record on the deployment's verified ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The project whose target it is, as the channel that offered the path names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    /// The admitted commit whose offer was proven.
    pub commit: String,
    /// The store path the deployment's verify command proved.
    pub path: String,
    /// The deployment that proved it, and its record of the proof
    /// (`verifications/<record>` in that deployment's folder).
    pub deployment: String,
    pub record: String,
    /// The channel's commit that offered the path.
    pub channel: String,
}

impl Schema for Verified {
    const SCHEMA: &'static str = "provable.verified.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Verified {
    const UNNAMED: &'static str = "provable.verified.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The record, in the tree of the ref's commit.
pub const FILE: &str = "verification.json";

/// The ref a deployment publishes what it verified to: a channel of its own, for those who
/// follow what was proven there rather than what was admitted.
pub fn reference(target: &str, deployment: &str) -> String {
    format!("refs/provable/verified/{target}/{deployment}")
}
