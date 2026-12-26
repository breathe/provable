//! What a target asks of a commit beyond a pass for each check and each build held: what
//! its channel offers, a lock that contradicts none, authorities that stand on the parent's,
//! and claims that what was observed bears out.
//!
//! A caller finds the facts (whether a path is in the store, its hash, what a lock's writing
//! came to, whether a signature verifies, how each claim was judged); what they come to as a
//! requirement is decided here, where nothing can run.

use crate::Requirement;
use serde::{Deserialize, Serialize};

/// What was found of a check whose outputs a channel offers.
#[derive(Debug, Clone)]
pub struct CheckOffer<'a> {
    pub check: &'a str,
    pub system: &'a str,
    /// Whether the target requires the check on this system.
    pub required: bool,
    /// The check's pass at this commit, and the outputs it names when the check declares any.
    pub pass: Option<(&'a str, Option<&'a str>)>,
    /// Whether those outputs are in this machine's store.
    pub in_store: bool,
    /// Their hash, when they are there, or why it could not be had.
    pub hashed: Option<&'a Result<String, String>>,
}

/// Whether a channel may offer a check's outputs: the target requires the check, its pass at
/// this commit names outputs, and they are in the store with a hash, since the channel
/// names exact bytes. `unmet` names the offer.
pub fn judge_check_offer(mut unmet: Requirement, found: &CheckOffer) -> Requirement {
    let check = found.check;
    let evidence = match found.pass {
        _ if !found.required => Err(format!(
            "it offers the outputs of {check}, which the target does not require on {}",
            found.system
        )),
        None => Err(format!("{check}, whose outputs it offers, has no pass at this commit")),
        Some((_, None)) => Err(format!("{check}, whose outputs it offers, declares no outputs")),
        Some((pass, Some(path))) if !found.in_store => Err(format!(
            "{path}, the outputs of {check} that {pass} names, is no longer in the store; run provable prove {check}"
        )),
        Some((pass, Some(path))) => match found.hashed {
            Some(Ok(_)) => Ok(format!("{path} ({pass})")),
            Some(Err(error)) => Err(format!("{path} could not be hashed: {error}")),
            None => Err(format!("{path} could not be hashed: it was not tried")),
        },
    };
    match evidence {
        Ok(evidence) => {
            unmet.met = true;
            unmet.evidence = Some(evidence);
        }
        Err(why) => unmet.why = Some(why),
    }
    unmet
}

/// A build entry as a binary cache holds it.
#[derive(Debug, Clone)]
pub struct HeldBuild<'a> {
    /// Its output named `out`, when it has one.
    pub out: Option<&'a str>,
    /// The cache that holds it.
    pub cache: &'a str,
    /// Whether the entry is of this machine's system, and whether `out` is in its store.
    pub local: bool,
    pub in_store: bool,
}

/// What was found of a build entry a channel offers.
#[derive(Debug, Clone)]
pub struct BuildOffer<'a> {
    pub build: &'a str,
    pub system: &'a str,
    pub commit: &'a str,
    /// Whether the target requires the build on this system.
    pub required: bool,
    /// The entry as the commit declares it and a cache holds it: none when the commit
    /// declares no such entry, and why it is not held otherwise.
    pub held: Option<Result<HeldBuild<'a>, &'a str>>,
}

/// Whether a channel may offer a build entry: the target requires it, a cache holds it, it
/// has an output named `out`, and for this machine's system that output is here. Another
/// system's is offered on the cache's word: a machine of that system fetches it.
pub fn judge_build_offer(mut unmet: Requirement, found: &BuildOffer) -> Requirement {
    let build = found.build;
    let evidence = match &found.held {
        _ if !found.required => Err(format!(
            "it offers the build entry {build}, which the target does not require on {}",
            found.system
        )),
        None => Err(format!(
            "no build entry {build:?} is declared for {} at {}",
            found.system, found.commit
        )),
        Some(Err(why)) => Err(format!("{build}, which it offers, is not held: {why}")),
        Some(Ok(held)) => match held.out {
            None => Err(format!("{build}, which it offers, has no output named out")),
            Some(path) if held.local && !held.in_store => Err(format!(
                "{path}, the output of {build}, is in {cache} but not in this machine's store; \
                 copy it here (nix copy --from {cache} {path})",
                cache = held.cache
            )),
            Some(path) => Ok(format!("{path} ({} holds it)", held.cache)),
        },
    };
    match evidence {
        Ok(evidence) => {
            unmet.met = true;
            unmet.evidence = Some(evidence);
        }
        Err(why) => unmet.why = Some(why),
    }
    unmet
}

/// A commit's lock for a system, as writing it came to: the record that holds it, written
/// now or there already and the same, or how it contradicts one written before.
pub fn judge_lock(system: &str, written: Result<&str, &str>) -> Requirement {
    Requirement {
        kind: "lock".into(),
        system: system.to_owned(),
        name: "lock".into(),
        met: written.is_ok(),
        evidence: written.ok().map(str::to_owned),
        why: written.err().map(str::to_owned),
        ..Default::default()
    }
}

/// One authority in a commit's lock, as a judgement of the lock needs it.
#[derive(Debug, Clone)]
pub struct LockedAuthority<'a> {
    pub name: &'a str,
    /// Whether the parent's lock has the same key, declared the same.
    pub as_parent: bool,
    /// What an endorsement of it signs.
    pub statement: Vec<u8>,
    /// Who endorsed it, by name, and the signature.
    pub endorsement: Option<(&'a str, &'a str)>,
}

/// Whether a signature (in base64) by a public key over a statement is good, or why that
/// could not be told. The one fact about an endorsement a judgement cannot work out.
pub type Verifies<'a> = dyn Fn(&str, &[u8], &str) -> Result<bool, String> + 'a;

/// Whether a commit's lock may stand on its parent's: each entry new or replaced since the
/// parent is endorsed by a key the parent's lock trusted to endorse (`endorsers`, each by
/// name with its public key). A parent that trusts none lets the lock stand as committed:
/// the one step a person takes by hand. None when it may; why not, otherwise. `verifies`
/// says whether a signature by a public key over a statement is good, or why it could not
/// be told.
pub fn endorsed(
    authorities: &[LockedAuthority],
    endorsers: &[(&str, &str)],
    verifies: &Verifies,
) -> Result<Option<String>, String> {
    if endorsers.is_empty() {
        return Ok(None);
    }
    for authority in authorities.iter().filter(|authority| !authority.as_parent) {
        let name = authority.name;
        let Some((by, signature)) = authority.endorsement else {
            return Ok(Some(format!("{name} is new or replaced, and nothing endorsed it")));
        };
        let Some((_, public)) = endorsers.iter().find(|(endorser, _)| *endorser == by) else {
            return Ok(Some(format!(
                "{name} is endorsed by {by}, which the parent's lock does not trust to endorse"
            )));
        };
        if !verifies(public, &authority.statement, signature)? {
            return Ok(Some(format!("{name}'s endorsement by {by} does not verify")));
        }
    }
    Ok(None)
}

/// The requirement that a commit's authorities stand on its parent's, from what
/// [`endorsed`] came to, or why the locks could not be read. `lock` is the lock's file.
pub fn judge_authorities(lock: &str, judged: Result<Option<String>, String>) -> Requirement {
    let why = judged.unwrap_or_else(Some);
    Requirement {
        kind: "authorities".into(),
        system: String::new(),
        name: lock.to_owned(),
        met: why.is_none(),
        why,
        ..Default::default()
    }
}

/// Whether what was observed bears a claim out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bearing {
    /// Observed, as the claim said.
    BorneOut,
    /// Observed, and not as the claim said: recorded and said, failing nothing.
    NotBorneOut,
    /// What would test it was not observed: said, with what is missing.
    Unobserved,
}

impl Bearing {
    /// For a person.
    pub fn words(self) -> &'static str {
        match self {
            Bearing::BorneOut => "borne out",
            Bearing::NotBorneOut => "not borne out",
            Bearing::Unobserved => "unobserved",
        }
    }
}

/// What a target requires of a commit's claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimsRequired {
    /// No claim is judged `not_borne_out`: what was observed contradicts none.
    Uncontradicted,
    /// Every claim is judged `borne_out`.
    BorneOut,
}

/// The requirement a target makes of a commit's claims, from how each was judged (its kind,
/// what was said of it, and its bearing), or why they could not be judged. The first claim
/// that falls short is the one named.
pub fn judge_claims(required: ClaimsRequired, judged: Result<&[(&str, &str, Bearing)], &str>) -> Requirement {
    let why = match judged {
        Ok(claims) => claims
            .iter()
            .find(|(_, _, bearing)| match required {
                ClaimsRequired::Uncontradicted => *bearing == Bearing::NotBorneOut,
                ClaimsRequired::BorneOut => *bearing != Bearing::BorneOut,
            })
            .map(|(kind, said, _)| format!("{kind}: {said}")),
        Err(why) => Some(format!("the claims could not be judged: {why}")),
    };
    Requirement {
        kind: "claims".into(),
        system: String::new(),
        name: match required {
            ClaimsRequired::Uncontradicted => "uncontradicted",
            ClaimsRequired::BorneOut => "borne_out",
        }
        .into(),
        met: why.is_none(),
        why,
        ..Default::default()
    }
}
